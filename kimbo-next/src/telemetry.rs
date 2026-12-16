//! Opt-in crash reports (Settings > Advanced > Privacy).
//!
//! Off by default. The setting is read once at launch, before gpui starts;
//! turning it on takes effect after a restart, turning it off closes the
//! client at once ([`turn_off`]). While it is off no Sentry client
//! is set up at all: nothing is captured and no network call is made.
//! `sentry::init` is never called then, because it would read a
//! `SENTRY_DSN` from the environment.
//!
//! While it is on, only Rust panics are reported. Native crashes are not:
//! there is no minidump reporter (ruling P6C-3).
//!
//! While it is on, every event passes [`scrub`] before it leaves the
//! process: no machine name, no user, the home folder shown as `~`, any
//! other `/Users/<name>` path, `NAME=value` pairs and e-mail addresses
//! redacted. The app never attaches terminal contents, scrollback or
//! command lines to an event. Std panics quote the data they failed on, so
//! a panic's value is its location and its message with every quoted span
//! redacted and an `unwrap()` error payload cut off, at most 200
//! characters; breadcrumb messages too. A panic's message also keeps only
//! its first line, cut before its first ": ", so `expect("ctx")` on an
//! `Err` sends "ctx" and never the error, and an assert sends no operands
//! (ruling P6C-9).

use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use sentry::protocol::Event;
use sentry::ClientOptions;

use crate::data::DataPaths;

/// Sentry ingest DSN, the same as the shipping app's (`src-tauri`). A
/// client DSN is a write-only ingest key, safe to embed.
pub const SENTRY_DSN: &str = "https://91e26e0fae89dda62952208d70b71c94@o4511292110536704.ingest.de.sentry.io/4511529624076368";

/// The environment events are filed under.
pub const ENVIRONMENT: &str = if cfg!(feature = "crossover") {
    "production"
} else {
    "next"
};

/// What replaces a redacted value.
const REDACTED: &str = "[redacted]";

/// Whether the user opted in, from the settings as they are at launch
/// (the own config.toml, else today's). Off when there is no `HOME`.
pub fn enabled_at_launch(data: Option<&DataPaths>) -> bool {
    data.map(|d| {
        crate::settings::model::load(d)
            .settings
            .config
            .telemetry
            .enabled
    })
    .unwrap_or(false)
}

/// The client options: never default PII, `kimbo-next@<version>`, the
/// environment, [`scrub`] before every send. The DSN only when `enabled`;
/// without it the client is disabled and drops every event.
pub fn options(enabled: bool) -> ClientOptions {
    let mut options = ClientOptions::default();
    options.release = Some(Cow::Owned(format!(
        "kimbo-next@{}",
        crate::version::current().version
    )));
    options.environment = Some(Cow::Borrowed(ENVIRONMENT));
    options.send_default_pii = false;
    options.before_send = Some(Arc::new(scrub));
    if enabled {
        options.dsn = SENTRY_DSN.parse().ok();
    }
    options
}

/// Sets up crash reports for the process when `enabled`; keep the guard
/// for the life of the process. `None` when off: no client, nothing sent.
///
/// Panic reports only (ruling P6C-3). There is no native crash reporter:
/// a minidump carries the main thread's stack, which holds the
/// environment, and the module list with home paths, and [`scrub`] cannot
/// clean a binary attachment.
pub fn init(enabled: bool) -> Option<sentry::ClientInitGuard> {
    if !enabled {
        return None;
    }
    let guard = sentry::init(options(true));
    install_location_hook();
    Some(guard)
}

/// Removes what could identify the user from an event: the machine name,
/// the user, and in every string (message, exception values, stack frames,
/// breadcrumbs, tags, extra, contexts) the home folder (shown as `~`), any
/// other `/Users/<name>`, `NAME=value` values and e-mail addresses. An
/// event that cannot be checked is dropped.
pub fn scrub(event: Event<'static>) -> Option<Event<'static>> {
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    scrub_with(event, home.as_deref())
}

fn scrub_with(mut event: Event<'static>, home: Option<&str>) -> Option<Event<'static>> {
    redact_event(&mut event);
    event.server_name = None;
    event.user = None;
    event.request = None;
    let mut value = serde_json::to_value(&event).ok()?;
    scrub_value(&mut value, home);
    let mut scrubbed: Event<'static> = serde_json::from_value(value).ok()?;
    scrubbed.server_name = None;
    scrubbed.user = None;
    Some(scrubbed)
}

fn scrub_value(value: &mut serde_json::Value, home: Option<&str>) {
    match value {
        serde_json::Value::String(s) => {
            let clean = scrub_text(s, home);
            if clean != *s {
                *s = clean;
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                scrub_value(item, home);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values_mut() {
                scrub_value(item, home);
            }
        }
        _ => {}
    }
}

/// `/Users/<name>/`, where the name may hold spaces (`/Users/John Smith/`).
static USERS_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"/Users/[^/\s"'`:;,)\]}]+(?: [^/\s"'`:;,)\]}]+)*/"#).expect("valid regex")
});
/// `/Users/<name>` with no slash after it: a space ends the name.
static USERS_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"/Users/[^/\s"'`:;,)\]}]+"#).expect("valid regex"));
static ENV_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b([A-Za-z][A-Za-z0-9_]*[A-Za-z0-9])=("[^"]*"|'[^']*'|[^\s"',;)\]}]+)"#)
        .expect("valid regex")
});
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    // The top-level domain is letters only, so `kimbo-next@0.1.5` (the
    // release) is not an address.
    Regex::new(r"[A-Za-z0-9._%+-]+@([A-Za-z0-9-]+\.)+[A-Za-z]{2,}\b").expect("valid regex")
});

/// The longest panic or breadcrumb message sent, in characters.
const MAX_MESSAGE_CHARS: usize = 200;

thread_local! {
    /// Where this thread's last panic happened (`file:line`), for
    /// [`scrub`] to put in front of the redacted message.
    static PANIC_AT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Notes each panic's location for the panic event. Installed after
/// Sentry's own hook, so it runs first and the event can carry it.
/// Calling it again only adds a layer that notes the same location.
pub fn install_location_hook() {
    let next = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()));
        PANIC_AT.with(|p| *p.borrow_mut() = at);
        next(info);
    }));
}

/// A char literal as std's `Debug` prints it: `'x'`, `'\''`, `'\u{202e}'`.
static CHAR_LITERAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"'(?:[^'\\]|\\u\{[0-9A-Fa-f]{1,6}\}|\\.)'").expect("valid regex"));
static BACKTICKED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`[^`]*`").expect("valid regex"));

/// A panic or breadcrumb message as it may leave the process: std quotes
/// the data it failed on (a str slice quotes the string, terminal text
/// included), so the message is cut at " of `" and at "value: " (an
/// `unwrap()` on an `Err` prints the error after it, ruling P6C-8), every backtick span and
/// char literal becomes `<redacted>` (a lone backtick redacts the rest),
/// and at most [`MAX_MESSAGE_CHARS`] characters stay.
fn redact_message(text: &str) -> String {
    let text = text.find(" of `").map_or(text, |at| &text[..at]);
    let text = text
        .find("value: ")
        .map_or(text, |at| &text[..at + "value".len()]);
    let out = BACKTICKED.replace_all(text, "<redacted>");
    let mut out = CHAR_LITERAL.replace_all(&out, "<redacted>").into_owned();
    if let Some(at) = out.find('`') {
        out.truncate(at);
        out.push_str("<redacted>");
    }
    match out.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((at, _)) => out[..at].to_string(),
        None => out,
    }
}

/// Exception values and breadcrumb messages redacted
/// ([`redact_message`]); a panic's value first keeps only its first line,
/// cut at its first ": " (ruling P6C-9), and gets the location in front.
fn redact_event(event: &mut Event<'static>) {
    let at = PANIC_AT.with(|p| p.borrow_mut().take());
    for exception in event.exception.values.iter_mut() {
        let Some(value) = exception.value.as_deref() else {
            continue;
        };
        let panic = exception
            .mechanism
            .as_ref()
            .is_some_and(|m| m.ty == "panic");
        // Ruling P6C-9: a panic message keeps only its first line (asserts
        // print `left: <Debug>` below it), cut before its first ": "
        // (`expect("ctx")` on an `Err` prints `ctx: <Debug>`).
        let value = if panic {
            let line = value.lines().next().unwrap_or("");
            line.split_once(": ").map_or(line, |(head, _)| head)
        } else {
            value
        };
        let clean = redact_message(value);
        exception.value = Some(match (&at, panic) {
            (Some(at), true) => format!("{at}: {clean}"),
            _ => clean,
        });
    }
    for crumb in event.breadcrumbs.values.iter_mut() {
        if let Some(message) = crumb.message.as_deref() {
            crumb.message = Some(redact_message(message));
        }
    }
}

/// Turns crash reports off at once (the setting was switched off): the
/// process's client is closed, so every hub that shares it, on any thread,
/// stops sending. Turning them on still needs a restart.
pub fn turn_off() {
    turn_off_in(&sentry::Hub::main());
}

fn turn_off_in(hub: &sentry::Hub) {
    if let Some(client) = hub.client() {
        // No waiting for queued events: the user asked for no more sends.
        client.close(Some(std::time::Duration::ZERO));
    }
    hub.bind_client(None);
}

/// One string, scrubbed.
pub fn scrub_text(text: &str, home: Option<&str>) -> String {
    let mut out = text.to_string();
    if let Some(home) = home
        .map(|h| h.trim_end_matches('/'))
        .filter(|h| h.len() > 1)
    {
        out = replace_home(&out, home);
    }
    out = USERS_DIR.replace_all(&out, "~/").into_owned();
    out = USERS_PATH.replace_all(&out, "~").into_owned();
    out = ENV_PAIR
        .replace_all(&out, format!("${{1}}={REDACTED}").as_str())
        .into_owned();
    EMAIL.replace_all(&out, REDACTED).into_owned()
}

/// `home` replaced by `~` where it is a whole path prefix (followed by
/// `/`, the end, or a character that cannot be part of a path name here).
fn replace_home(text: &str, home: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(home) {
        let after = &rest[at + home.len()..];
        let whole = after
            .chars()
            .next()
            .is_none_or(|c| c == '/' || c.is_whitespace() || "\"'`:;,)]}".contains(c));
        out.push_str(&rest[..at]);
        out.push_str(if whole { "~" } else { home });
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sentry::protocol::{Breadcrumb, Exception, User};
    use sentry::test::TestTransport;
    use sentry::{Client, Hub, Level};

    /// A hub whose client is built from `options`, sending to `transport`
    /// instead of the network.
    /// Panic hooks are process-global and `take_hook` then `set_hook` is
    /// not atomic: two tests that install hooks at once can drop each
    /// other's layer, so every test that panics through a hook holds this.
    fn panic_hook_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn hub_with(mut options: ClientOptions, transport: &Arc<TestTransport>) -> Arc<Hub> {
        options.transport = Some(Arc::new(transport.clone()));
        Arc::new(Hub::new(
            Some(Arc::new(Client::from(options))),
            Arc::new(Default::default()),
        ))
    }

    #[test]
    fn disabled_client_sends_nothing() {
        assert!(options(false).dsn.is_none(), "no DSN while off");
        assert!(init(false).is_none(), "no client while off");
        let transport = TestTransport::new();
        let hub = hub_with(options(false), &transport);
        Hub::run(hub.clone(), || {
            sentry::capture_message("boom", Level::Error);
        });
        assert!(
            !hub.client().expect("a client").is_enabled(),
            "the client is disabled"
        );
        hub.client().unwrap().flush(None);
        assert!(
            transport.fetch_and_clear_envelopes().is_empty(),
            "nothing reached the transport"
        );
    }

    #[test]
    fn enabled_client_scrubs() {
        let transport = TestTransport::new();
        let hub = hub_with(options(true), &transport);
        let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/x".into());
        Hub::run(hub.clone(), || {
            sentry::add_breadcrumb(Breadcrumb {
                message: Some(format!("opened {home}/notes.txt")),
                ..Default::default()
            });
            let mut event = Event::new();
            event.server_name = Some("mac.local".into());
            event.user = Some(User {
                username: Some("x".into()),
                email: Some("x@example.com".into()),
                ..Default::default()
            });
            event.message = Some("/Users/x/proj failed".into());
            event.exception.values.push(Exception {
                ty: "panic".into(),
                value: Some(format!("{home}/proj: TOKEN=abc123 for x@example.com")),
                ..Default::default()
            });
            sentry::capture_event(event);
        });
        hub.client().unwrap().flush(None);
        let events = transport.fetch_and_clear_events();
        assert_eq!(events.len(), 1, "one event sent");
        let event = &events[0];
        assert!(event.server_name.is_none(), "{:?}", event.server_name);
        assert!(event.user.is_none(), "{:?}", event.user);
        assert_eq!(event.message.as_deref(), Some("~/proj failed"));
        assert_eq!(
            event.exception.values[0].value.as_deref(),
            Some("~/proj: TOKEN=[redacted] for [redacted]")
        );
        assert_eq!(
            event.breadcrumbs.values[0].message.as_deref(),
            Some("opened ~/notes.txt")
        );
        assert_eq!(
            event
                .release
                .as_deref()
                .map(|r| r.starts_with("kimbo-next@")),
            Some(true)
        );
        assert_eq!(event.environment.as_deref(), Some(ENVIRONMENT));
        let all = serde_json::to_string(event).unwrap();
        assert!(!all.contains(&home), "no home path anywhere: {all}");
        assert!(!all.contains("mac.local"), "{all}");
        assert!(!all.contains("abc123"), "{all}");
    }

    #[test]
    fn panic_is_captured_when_enabled() {
        let _hooks = panic_hook_lock();
        let transport = TestTransport::new();
        // The defaults `sentry::init` adds: the panic hook, contexts (which
        // fill in the machine name) and stack traces.
        let hub = hub_with(sentry::apply_defaults(options(true)), &transport);
        install_location_hook();
        let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/x".into());
        let message = format!("cannot open {home}/secret/file with API_KEY=s3cr3t");
        Hub::run(hub.clone(), || {
            let result = std::panic::catch_unwind(|| panic!("{message}"));
            assert!(result.is_err());
        });
        hub.client().unwrap().flush(None);
        let events: Vec<_> = transport
            .fetch_and_clear_events()
            .into_iter()
            .filter(|e| e.level == Level::Fatal)
            .collect();
        assert_eq!(events.len(), 1, "one panic event");
        let event = &events[0];
        // The panic's location, then the scrubbed message.
        let value = event.exception.values[0].value.as_deref().unwrap();
        let (at, rest) = value.split_once(": ").expect("location: message");
        assert!(at.starts_with("src/telemetry.rs:"), "{value}");
        assert_eq!(rest, "cannot open ~/secret/file with API_KEY=[redacted]");
        assert!(event.server_name.is_none(), "{:?}", event.server_name);
        let all = serde_json::to_string(event).unwrap();
        assert!(!all.contains(&home), "no home path anywhere");
        assert!(!all.contains("s3cr3t"), "no env value anywhere");
    }

    /// A std panic quotes the data it failed on (a str slice quotes the
    /// whole string, terminal text included): only the location and the
    /// message with every quoted span redacted leave the process.
    #[test]
    fn panic_messages_lose_quoted_data() {
        let _hooks = panic_hook_lock();
        let transport = TestTransport::new();
        let hub = hub_with(sentry::apply_defaults(options(true)), &transport);
        install_location_hook();
        let text = String::from("SECRET-TOKEN \u{e9}");
        Hub::run(hub.clone(), || {
            // Today's std quotes the char; older ones (and the shape the
            // second panic copies) quote the whole string too.
            let end = std::hint::black_box(14);
            let result = std::panic::catch_unwind(|| text[..end].len());
            assert!(result.is_err());
            let result = std::panic::catch_unwind(|| {
                panic!(
                    "byte index 14 is not a char boundary; it is inside '\u{e9}' \
                     (bytes 13..15) of `{text}`"
                )
            });
            assert!(result.is_err());
        });
        hub.client().unwrap().flush(None);
        let events: Vec<_> = transport
            .fetch_and_clear_events()
            .into_iter()
            .filter(|e| e.level == Level::Fatal)
            .collect();
        assert_eq!(events.len(), 2, "two panic events");
        for event in &events {
            let all = serde_json::to_string(event).unwrap();
            assert!(!all.contains("SECRET-TOKEN"), "terminal text sent: {all}");
            assert!(!all.contains('\u{e9}'), "the char sent: {all}");
        }
        let values: Vec<&str> = events
            .iter()
            .map(|e| e.exception.values[0].value.as_deref().unwrap())
            .collect();
        for value in &values {
            assert!(
                value.starts_with("src/telemetry.rs:"),
                "the location first: {value}"
            );
        }
        assert!(
            values[0].ends_with(
                ": end byte index 14 is not a char boundary; it is inside <redacted> (bytes 13..15 of string)"
            ),
            "{}",
            values[0]
        );
        assert!(
            values[1].ends_with(
                ": byte index 14 is not a char boundary; it is inside <redacted> (bytes 13..15)"
            ),
            "{}",
            values[1]
        );
    }

    /// Ruling P6C-8: `unwrap()` on an `Err` prints the error's `Debug`
    /// after "value: " (no backticks around it), so the message is cut
    /// there and the error payload never leaves the process.
    #[test]
    fn unwrap_on_err_sends_no_error_payload() {
        let _hooks = panic_hook_lock();
        let transport = TestTransport::new();
        let hub = hub_with(sentry::apply_defaults(options(true)), &transport);
        install_location_hook();
        Hub::run(hub.clone(), || {
            let result = std::panic::catch_unwind(|| {
                let failed: Result<(), String> =
                    std::hint::black_box(Err("SECRET-TOKEN".to_string()));
                failed.unwrap();
            });
            assert!(result.is_err());
        });
        hub.client().unwrap().flush(None);
        let events: Vec<_> = transport
            .fetch_and_clear_events()
            .into_iter()
            .filter(|e| e.level == Level::Fatal)
            .collect();
        assert_eq!(events.len(), 1, "one panic event");
        let all = serde_json::to_string(&events[0]).unwrap();
        assert!(
            !all.contains("SECRET-TOKEN"),
            "the error payload sent: {all}"
        );
        let value = events[0].exception.values[0].value.as_deref().unwrap();
        assert!(
            value.ends_with(": called <redacted> on an <redacted> value"),
            "{value}"
        );
    }

    /// Ruling P6C-9: `expect("ctx")` on an `Err` prints `ctx: <Debug>`,
    /// so a panic's message is cut at its first ": " and only "ctx" and
    /// the location leave the process.
    #[test]
    fn expect_on_err_sends_no_error_payload() {
        let _hooks = panic_hook_lock();
        let transport = TestTransport::new();
        let hub = hub_with(sentry::apply_defaults(options(true)), &transport);
        install_location_hook();
        Hub::run(hub.clone(), || {
            let result = std::panic::catch_unwind(|| {
                let failed: Result<(), String> =
                    std::hint::black_box(Err("SECRET-TOKEN".to_string()));
                failed.expect("ctx");
            });
            assert!(result.is_err());
        });
        hub.client().unwrap().flush(None);
        let events: Vec<_> = transport
            .fetch_and_clear_events()
            .into_iter()
            .filter(|e| e.level == Level::Fatal)
            .collect();
        assert_eq!(events.len(), 1, "one panic event");
        let all = serde_json::to_string(&events[0]).unwrap();
        assert!(
            !all.contains("SECRET-TOKEN"),
            "the error payload sent: {all}"
        );
        let value = events[0].exception.values[0].value.as_deref().unwrap();
        let (at, rest) = value.split_once(": ").expect("location: message");
        assert!(at.starts_with("src/telemetry.rs:"), "{value}");
        assert_eq!(rest, "ctx");
    }

    /// Ruling P6C-9 for asserts: `assert_eq!` prints `left: <Debug>` and
    /// `right: <Debug>` on later lines, so only the first line is kept.
    #[test]
    fn assert_eq_sends_no_operands() {
        let _hooks = panic_hook_lock();
        let transport = TestTransport::new();
        let hub = hub_with(sentry::apply_defaults(options(true)), &transport);
        install_location_hook();
        Hub::run(hub.clone(), || {
            let result = std::panic::catch_unwind(|| {
                let seen = std::hint::black_box("SECRET-TOKEN".to_string());
                assert_eq!(seen, "other");
            });
            assert!(result.is_err());
        });
        hub.client().unwrap().flush(None);
        let events: Vec<_> = transport
            .fetch_and_clear_events()
            .into_iter()
            .filter(|e| e.level == Level::Fatal)
            .collect();
        assert_eq!(events.len(), 1, "one panic event");
        let all = serde_json::to_string(&events[0]).unwrap();
        assert!(!all.contains("SECRET-TOKEN"), "an operand sent: {all}");
        let value = events[0].exception.values[0].value.as_deref().unwrap();
        let (at, rest) = value.split_once(": ").expect("location: message");
        assert!(at.starts_with("src/telemetry.rs:"), "{value}");
        assert_eq!(rest, "assertion <redacted> failed");
    }

    #[test]
    fn redaction_rules() {
        assert_eq!(
            redact_message("left `a` right `b c` x"),
            "left <redacted> right <redacted> x"
        );
        assert_eq!(
            redact_message("inside '\\'' and 'q' and '\\u{202e}' end"),
            "inside <redacted> and <redacted> and <redacted> end"
        );
        assert_eq!(
            redact_message("byte index 9 is out of bounds of `secret`"),
            "byte index 9 is out of bounds"
        );
        assert_eq!(redact_message("open `abc"), "open <redacted>");
        assert_eq!(
            redact_message("called `Option::unwrap()` value: Some(\"x\")"),
            "called <redacted> value"
        );
        assert_eq!(
            redact_message("don't panic, it's fine"),
            "don't panic, it's fine"
        );
        let long = "x".repeat(500);
        assert_eq!(redact_message(&long).chars().count(), MAX_MESSAGE_CHARS);
    }

    #[test]
    fn scrubber_cleans_a_panic_message() {
        let text = "panicked at /Users/luca/Projects/k/src/a.rs:3: \
                    HOME=/Users/luca PATH=\"/usr/bin:/bin\" mail luca@example.com";
        assert_eq!(
            scrub_text(text, Some("/Users/luca")),
            "panicked at ~/Projects/k/src/a.rs:3: HOME=[redacted] PATH=[redacted] mail [redacted]"
        );
        // Another user's folder, and a home outside /Users.
        assert_eq!(
            scrub_text("read /Users/other/x and /home/me/y", Some("/home/me")),
            "read ~/x and ~/y"
        );
        // The release is not an e-mail address.
        assert_eq!(
            scrub_text("kimbo-next@0.1.5-dev", None),
            "kimbo-next@0.1.5-dev"
        );
        // A longer name that only starts like the home folder stays.
        assert_eq!(
            scrub_text("/opt/lucas/x", Some("/opt/luca")),
            "/opt/lucas/x"
        );
    }

    /// Turning the setting off stops reports at once, also on a hub
    /// another thread made from the main one before (it shares the client).
    #[test]
    fn turning_off_stops_reports_at_once() {
        let transport = TestTransport::new();
        let hub = hub_with(options(true), &transport);
        let other_thread = Arc::new(Hub::new_from_top(&hub));
        Hub::run(hub.clone(), || {
            sentry::capture_message("before", Level::Error)
        });
        hub.client().unwrap().flush(None);
        assert_eq!(transport.fetch_and_clear_events().len(), 1, "on: sent");

        turn_off_in(&hub);
        Hub::run(hub.clone(), || {
            sentry::capture_message("after", Level::Error)
        });
        Hub::run(other_thread.clone(), || {
            sentry::capture_message("after, other thread", Level::Error)
        });
        if let Some(client) = other_thread.client() {
            assert!(!client.is_enabled(), "the shared client is closed");
            client.flush(None);
        }
        assert!(
            transport.fetch_and_clear_envelopes().is_empty(),
            "nothing sent after turning off"
        );
    }

    #[test]
    fn lowercase_env_pairs_are_redacted() {
        assert_eq!(
            scrub_text(
                "via http_proxy=http://u:pw@proxy:8080 and no_proxy='a,b'",
                None
            ),
            "via http_proxy=[redacted] and no_proxy=[redacted]"
        );
        assert_eq!(scrub_text("Api_Key=s3cr3t", None), "Api_Key=[redacted]");
    }

    #[test]
    fn user_folders_with_spaces_scrub_fully() {
        assert_eq!(scrub_text("/Users/John Smith/x", None), "~/x");
        assert_eq!(
            scrub_text("open /Users/John Smith/a b/c.rs:3 failed", None),
            "open ~/a b/c.rs:3 failed"
        );
        // Without a slash after it, a space still ends the name.
        assert_eq!(
            scrub_text("read /Users/other and more", None),
            "read ~ and more"
        );
        assert_eq!(
            scrub_text("at /Users/John Smith/x", Some("/Users/John Smith")),
            "at ~/x"
        );
    }

    /// Ruling P6C-3: no native crash capture. `sentry::init` adds the
    /// integrations from `options` plus the defaults; none of them may be a
    /// minidump or crash handler, and the crates that write minidumps must
    /// not be in the build at all.
    #[test]
    fn enabled_reports_install_no_minidump_handler() {
        let options = sentry::apply_defaults(options(true));
        let names: Vec<&str> = options.integrations.iter().map(|i| i.name()).collect();
        assert!(!names.is_empty(), "the defaults are there: {names:?}");
        for name in &names {
            let name = name.to_ascii_lowercase();
            assert!(
                !name.contains("minidump") && !name.contains("crash"),
                "a native crash integration is installed: {names:?}"
            );
        }
        let lock = include_str!("../Cargo.lock");
        for krate in [
            "sentry-minidump",
            "minidumper-child",
            "minidumper",
            "minidump-writer",
            "crash-handler",
        ] {
            assert!(
                !lock.contains(&format!("name = \"{krate}\"\n")),
                "{krate} is still in Cargo.lock"
            );
        }
        let manifest = include_str!("../Cargo.toml");
        let sentry_line = manifest
            .lines()
            .find(|l| l.starts_with("sentry = ") && l.contains("\"panic\""))
            .expect("the sentry dependency");
        assert!(
            !sentry_line.contains("minidump"),
            "the minidump feature is on: {sentry_line}"
        );
    }
}
