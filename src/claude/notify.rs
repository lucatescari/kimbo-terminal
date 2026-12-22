//! Claude's hook events (a session finished, or needs permission) and
//! what they paint: a badge on the tab or the pane, a toast, and, when the
//! window is not in front, a system notification and the alert sound.
//!
//! Events arrive as one JSON line each ([`parse_event_line`]). Every field is
//! untrusted: the session id must look like one, the message is cleaned and
//! cut, and an event only ever paints for a pane that runs that session now
//! ([`ClaudeMonitor::pane_for_session`]); anything else is dropped.
//! [`NotifyRouter::route`] decides what paints, in order.
//!
//! The events come from the notification socket
//! (`claude::notify_socket`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, Global};
use kimbo_claude::notification::{asks, Ask};
use kimbo_core::attention::Need;
use kimbo_core::panes::PaneId;

use super::monitor::ClaudeMonitor;
use crate::host::{self, BadgedPane};
use crate::notice::{self, Toast};
use crate::settings::model::Tri;
use crate::system_alert::{self, clean_text};

/// A stop this soon after a permission notification of the same session
/// is dropped (the user denied, Claude ended the turn).
pub const COALESCE_MS: u64 = 500;
/// The router keeps at most this many sessions' last notification.
pub const MAX_ENTRIES: usize = 500;
pub const TOAST_DURATION: Duration = Duration::from_secs(15);
/// At most one system notification and one alert sound per pane and kind
/// in this long; the badge and the toast still update.
pub const SYSTEM_ALERT_GAP: Duration = Duration::from_secs(5);
/// The longest session id an event may carry (Claude's are UUIDs).
pub const MAX_SESSION_ID: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotifyKind {
    /// Claude finished its turn.
    Stop,
    /// Claude's `Notification` hook (only one that waits for the user paints).
    Notification,
}

/// One hook event.
#[derive(Clone, Debug, PartialEq)]
pub struct NotifyEvent {
    pub session_id: String,
    pub kind: NotifyKind,
    /// The sidecar's clock, ms since the epoch (0 when it sent none).
    pub ts: u64,
    /// The hook's message, cleaned: no control or bidi characters, at
    /// most [`system_alert::MAX_TEXT_CHARS`] characters.
    pub message: Option<String>,
    /// Claude's `notification_type`, when it sent one.
    pub about: Option<String>,
}

/// Parses one line from the sidecar. `None` for anything else: not a JSON
/// object, a missing or malformed session id, a kind other than `stop` or
/// `notification`, a `ts` that is not a whole number, a `message` or `type`
/// that is not a string.
pub fn parse_event_line(line: &str) -> Option<NotifyEvent> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let obj = v.as_object()?;
    let session_id = obj.get("session_id")?.as_str()?;
    if !valid_session_id(session_id) {
        return None;
    }
    let kind = match obj.get("kind")?.as_str()? {
        "stop" => NotifyKind::Stop,
        "notification" => NotifyKind::Notification,
        _ => return None,
    };
    let ts = match obj.get("ts") {
        None | Some(serde_json::Value::Null) => 0,
        Some(t) => t.as_u64()?,
    };
    let message = match obj.get("message") {
        None | Some(serde_json::Value::Null) => None,
        Some(m) => Some(clean_text(m.as_str()?)),
    };
    let about = match obj.get("type") {
        None | Some(serde_json::Value::Null) => None,
        Some(t) => Some(t.as_str()?.to_string()),
    };
    Some(NotifyEvent {
        session_id: session_id.to_string(),
        kind,
        ts,
        message,
        about,
    })
}

/// 1 to [`MAX_SESSION_ID`] characters of ASCII letters, digits, `-`, `_`.
fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SESSION_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The notification settings, each on only when the user turned it on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotifyPrefs {
    pub on_stop: bool,
    pub on_permission: bool,
    pub sound: bool,
}

impl NotifyPrefs {
    pub fn from_settings(cx: &App) -> Self {
        let prefs = &crate::settings::current(cx).prefs;
        NotifyPrefs {
            on_stop: prefs.notify_on_stop == Tri::On,
            on_permission: prefs.notify_on_permission == Tri::On,
            sound: prefs.notify_sound_enabled,
        }
    }
}

/// The filter: which events paint.
#[derive(Default)]
pub struct NotifyRouter {
    /// Each session's last permission notification (`ts`).
    last_notification: HashMap<String, u64>,
}

impl Global for NotifyRouter {}

impl NotifyEvent {
    fn asks(&self) -> Option<Ask> {
        asks(self.about.as_deref(), self.message.as_deref())
    }
}

impl NotifyRouter {
    /// What `ev` paints, or `None` when it is dropped: its setting is
    /// off; a notification with which Claude waits for nothing (before the
    /// coalesce map, so an idle ping never swallows a later stop); a stop
    /// within [`COALESCE_MS`] after a notification of the same session.
    pub fn route(&mut self, ev: &NotifyEvent, prefs: NotifyPrefs) -> Option<NotifyKind> {
        let enabled = match ev.kind {
            NotifyKind::Stop => prefs.on_stop,
            NotifyKind::Notification => prefs.on_permission,
        };
        if !enabled {
            return None;
        }
        match ev.kind {
            NotifyKind::Notification => {
                ev.asks()?;
                self.last_notification.insert(ev.session_id.clone(), ev.ts);
                self.prune(ev.ts);
            }
            NotifyKind::Stop => {
                if let Some(&last) = self.last_notification.get(&ev.session_id) {
                    if ev.ts.saturating_sub(last) < COALESCE_MS {
                        return None;
                    }
                }
            }
        }
        Some(ev.kind)
    }

    /// Keeps the map at [`MAX_ENTRIES`]: over it, entries older than two
    /// coalesce windows before `now` go; still over, the oldest half.
    fn prune(&mut self, now: u64) {
        if self.last_notification.len() <= MAX_ENTRIES {
            return;
        }
        let cutoff = now.saturating_sub(COALESCE_MS * 2);
        self.last_notification.retain(|_, ts| *ts >= cutoff);
        if self.last_notification.len() > MAX_ENTRIES {
            let mut entries: Vec<(String, u64)> = self.last_notification.drain().collect();
            entries.sort_by_key(|(_, ts)| *ts);
            let drop = entries.len() / 2;
            self.last_notification = entries.into_iter().skip(drop).collect();
        }
    }

    /// Sessions remembered (test seam).
    pub fn len(&self) -> usize {
        self.last_notification.len()
    }

    pub fn is_empty(&self) -> bool {
        self.last_notification.is_empty()
    }
}

/// The alert sound: how often it went out, and whether it is heard.
#[derive(Default)]
struct AlertSound {
    played: u64,
    speaker: bool,
}

impl Global for AlertSound {}

/// Lets the alert sound reach the speaker. Only [`crate::run`] calls this.
pub fn enable_sound(cx: &mut App) {
    cx.default_global::<AlertSound>().speaker = true;
}

/// Alert sounds the notifications made (heard or, in tests, counted).
pub fn alert_sounds(cx: &App) -> u64 {
    cx.try_global::<AlertSound>().map_or(0, |s| s.played)
}

fn alert(cx: &mut App) {
    let state = cx.default_global::<AlertSound>();
    state.played += 1;
    if state.speaker {
        crate::platform::alert_sound();
    }
}

/// Paints `ev` ([`NotifyRouter::route`] decides whether): for the pane
/// running its session, a badge on its tab when the tab is hidden, or on
/// the pane when the tab is in front and another pane has the focus; a
/// toast in its window, whose click focuses the pane; when that window is
/// not in front, a system notification (a click on it within
/// [`system_alert::FOCUS_TTL`] focuses the pane) and, with the sound on, the alert
/// sound, at most once per pane and kind every [`SYSTEM_ALERT_GAP`]. An
/// unknown session paints nothing, and neither does a pane the user is
/// looking at.
///
/// Call it outside any window update (as the socket's drain does): inside
/// one, that window is leased and the pane is not found. From a window's
/// handler, `cx.defer` it.
pub fn deliver(cx: &mut App, ev: NotifyEvent) {
    let Some(pane) = ClaudeMonitor::global(cx).pane_for_session(&ev.session_id) else {
        return;
    };
    let Some(window) = host::pane_window(cx, pane) else {
        return;
    };
    let prefs = NotifyPrefs::from_settings(cx);
    let Some(kind) = cx.default_global::<NotifyRouter>().route(&ev, prefs) else {
        return;
    };
    let active = cx.active_window() == Some(window);
    let need = match kind {
        NotifyKind::Stop => Need::Finished,
        NotifyKind::Notification => Need::Reported,
    };
    let Some(BadgedPane {
        label,
        folder: cwd,
        in_front,
    }) = host::badge_pane(cx, window, pane, need)
    else {
        return;
    };
    if active && in_front {
        return;
    }
    let headline = match (kind, ev.asks()) {
        (NotifyKind::Stop, _) => "Claude finished",
        (NotifyKind::Notification, Some(Ask::Answer)) => "Claude is waiting for you",
        (NotifyKind::Notification, _) => "Claude needs permission",
    };
    let mut toast = match kind {
        NotifyKind::Stop => Toast::finished(format!("{headline} in {label}")),
        NotifyKind::Notification => Toast::needs_permission(format!("{headline} in {label}")),
    }
    .duration(TOAST_DURATION)
    // The window is being updated while its toast is clicked: focus once
    // that is over.
    .on_click(move |_, cx| cx.defer(move |cx| host::focus_pane(cx, pane, false)));
    if let Some(message) = ev.message.clone() {
        toast = toast.detail(message);
    }
    notice::show_in(cx, Some(window), toast);
    if active {
        return;
    }
    let now = cx.background_executor().now();
    let gate = cx.default_global::<SystemAlertGate>();
    gate.0
        .retain(|_, at| now.saturating_duration_since(*at) < SYSTEM_ALERT_GAP);
    if gate.0.contains_key(&(pane, kind)) {
        return;
    }
    gate.0.insert((pane, kind), now);
    let body = match cwd {
        Some(cwd) => format!("{label} · {cwd}"),
        None => label,
    };
    let tag = format!("claude-{}-{}", pane.0, ev.ts).into();
    system_alert::show(cx, pane, tag, headline.into(), body);
    if prefs.sound {
        alert(cx);
    }
}

/// When each pane last got a system notification (and sound) per kind.
#[derive(Default)]
struct SystemAlertGate(HashMap<(PaneId, NotifyKind), Instant>);

impl Global for SystemAlertGate {}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(session: &str, kind: NotifyKind, ts: u64, message: Option<&str>) -> NotifyEvent {
        NotifyEvent {
            session_id: session.into(),
            kind,
            ts,
            message: message.map(String::from),
            about: None,
        }
    }

    const PERM: &str = "Claude needs your permission to use Bash";
    const ALL: NotifyPrefs = NotifyPrefs {
        on_stop: true,
        on_permission: true,
        sound: false,
    };

    #[test]
    fn parses_socket_lines() {
        let got = parse_event_line(r#"{"session_id":"abc","kind":"stop","ts":42,"message":null}"#)
            .unwrap();
        assert_eq!(got, ev("abc", NotifyKind::Stop, 42, None));
        let got =
            parse_event_line(r#"{"session_id":"x","kind":"notification","ts":1,"message":"hi"}"#)
                .unwrap();
        assert_eq!(got, ev("x", NotifyKind::Notification, 1, Some("hi")));
        // A missing ts is 0, a missing message none.
        let got = parse_event_line(r#"{"session_id":"x","kind":"stop"}"#).unwrap();
        assert_eq!(got, ev("x", NotifyKind::Stop, 0, None));
        // The sidecar's own line, newline and all.
        let line = format!(
            "{}\n",
            r#"{"kind":"stop","message":null,"session_id":"5a7f9805-2543-4dd9-94ce-9563047d2c26","ts":7}"#
        );
        assert!(parse_event_line(&line).is_some());

        for bad in [
            r#"{"session_id":"x","kind":"other","ts":0,"message":null}"#,
            r#"{"session_id":"x","kind":"weird","ts":0,"message":null}"#,
            r#"{"kind":"stop"}"#,
            r#"{"session_id":"x"}"#,
            r#"{"session_id":42,"kind":"stop"}"#,
            r#"{"session_id":"","kind":"stop"}"#,
            r#"{"session_id":"a b","kind":"stop"}"#,
            r#"{"session_id":"../x","kind":"stop"}"#,
            r#"{"session_id":"x","kind":"stop","ts":-1}"#,
            r#"{"session_id":"x","kind":"stop","ts":"1"}"#,
            r#"{"session_id":"x","kind":"stop","message":5}"#,
            r#"["x","stop"]"#,
            "not json",
            "",
        ] {
            assert!(parse_event_line(bad).is_none(), "{bad}");
        }
        let long = "a".repeat(MAX_SESSION_ID + 1);
        assert!(parse_event_line(&format!(r#"{{"session_id":"{long}","kind":"stop"}}"#)).is_none());
        let longest = "a".repeat(MAX_SESSION_ID);
        assert!(
            parse_event_line(&format!(r#"{{"session_id":"{longest}","kind":"stop"}}"#)).is_some()
        );
    }

    #[test]
    fn messages_are_cleaned_and_cut() {
        let got = parse_event_line(
            "{\"session_id\":\"x\",\"kind\":\"notification\",\"message\":\"need\\u0007s \\u202epermission\\n now\"}",
        )
        .unwrap();
        assert_eq!(got.message.as_deref(), Some("needs permission now"));
        let long = "p".repeat(1000);
        let got = parse_event_line(&format!(
            r#"{{"session_id":"x","kind":"notification","message":"{long}"}}"#
        ))
        .unwrap();
        let message = got.message.unwrap();
        assert_eq!(message.chars().count(), system_alert::MAX_TEXT_CHARS + 1);
        assert!(message.ends_with('…'));
    }

    #[test]
    fn prefs_gate_each_kind() {
        let mut r = NotifyRouter::default();
        let stop_off = NotifyPrefs {
            on_stop: false,
            ..ALL
        };
        assert_eq!(r.route(&ev("s", NotifyKind::Stop, 1, None), stop_off), None);
        let perm_off = NotifyPrefs {
            on_permission: false,
            ..ALL
        };
        assert_eq!(
            r.route(&ev("s", NotifyKind::Notification, 1, Some(PERM)), perm_off),
            None
        );
        assert_eq!(
            r.route(&ev("s", NotifyKind::Stop, 1, None), ALL),
            Some(NotifyKind::Stop)
        );
        assert_eq!(
            r.route(&ev("t", NotifyKind::Notification, 1, Some(PERM)), ALL),
            Some(NotifyKind::Notification)
        );
        assert_eq!(
            r.route(
                &ev("t", NotifyKind::Notification, 1, Some(PERM)),
                NotifyPrefs::default()
            ),
            None,
            "unset settings mean off"
        );
    }

    #[test]
    fn idle_ping_is_filtered() {
        let mut r = NotifyRouter::default();
        let idle = "Claude is waiting for your input";
        assert_eq!(
            r.route(&ev("s", NotifyKind::Notification, 1000, Some(idle)), ALL),
            None
        );
        assert_eq!(
            r.route(&ev("s", NotifyKind::Notification, 1000, None), ALL),
            None,
            "no message: cannot tell it is a permission ask"
        );
        assert_eq!(
            r.route(
                &ev(
                    "s",
                    NotifyKind::Notification,
                    1000,
                    Some("PERMISSION please")
                ),
                ALL
            ),
            Some(NotifyKind::Notification),
            "any case"
        );
        // An idle ping does not poison the coalesce window.
        let mut r = NotifyRouter::default();
        r.route(&ev("s", NotifyKind::Notification, 1000, Some(idle)), ALL);
        assert_eq!(
            r.route(&ev("s", NotifyKind::Stop, 1100, None), ALL),
            Some(NotifyKind::Stop)
        );
        assert!(r.is_empty());
    }

    #[test]
    fn stop_coalesces_within_500ms() {
        let mut r = NotifyRouter::default();
        r.route(&ev("s", NotifyKind::Notification, 1000, Some(PERM)), ALL);
        assert_eq!(r.route(&ev("s", NotifyKind::Stop, 1100, None), ALL), None);
        assert_eq!(
            r.route(&ev("other", NotifyKind::Stop, 1100, None), ALL),
            Some(NotifyKind::Stop),
            "another session"
        );
        let mut r = NotifyRouter::default();
        r.route(&ev("s", NotifyKind::Notification, 1000, Some(PERM)), ALL);
        assert_eq!(
            r.route(&ev("s", NotifyKind::Stop, 1600, None), ALL),
            Some(NotifyKind::Stop)
        );
    }

    #[test]
    fn map_is_capped() {
        let base = 1_000_000;
        let mut r = NotifyRouter::default();
        for i in 0..600u64 {
            let got = r.route(
                &ev(
                    &format!("s-{i}"),
                    NotifyKind::Notification,
                    base + i,
                    Some(PERM),
                ),
                ALL,
            );
            assert!(got.is_some());
            assert!(r.len() <= MAX_ENTRIES);
        }
        // The newest survived: its stop coalesces.
        assert_eq!(
            r.route(&ev("s-599", NotifyKind::Stop, base + 599, None), ALL),
            None
        );
        // The oldest was pruned: its stop paints.
        assert_eq!(
            r.route(&ev("s-0", NotifyKind::Stop, base + 1, None), ALL),
            Some(NotifyKind::Stop)
        );
    }

    #[test]
    fn toast_holds_15s() {
        assert_eq!(TOAST_DURATION, Duration::from_secs(15));
    }
}
