//! The URL scheme and folders from Finder (decision D).
//!
//! macOS hands the app two kinds of URL through
//! `-[NSApplicationDelegate application:openURLs:]` (gpui's
//! `Application::on_open_urls`):
//!
//! - `kimbo-next://open?path=<percent-encoded absolute path>[&window=new]`
//!   (`kimbo://` in the crossover build). Any web page can trigger it, so it
//!   is untrusted input.
//! - `file://` URLs: a folder dropped on the Dock icon, Finder's Open With,
//!   `open -a`.
//!
//! The only thing a URL can do is open a tab (or a window) in an existing
//! folder. Nothing in it is ever run or typed into a shell: the folder
//! becomes the new shell's working folder through the PTY spawn, never as
//! text. [`parse_open_url`] refuses, before any file system work, anything
//! too long, any control character (an encoded newline or NUL included),
//! broken escapes, bytes that are not UTF-8, unknown actions and
//! parameters, and any `.` or `..` path component; then the path must
//! exist and (through the scheme) be a folder. A batch opens at most
//! [`MAX_OPENS_PER_EVENT`] tabs. Every refused URL is logged at warn and
//! has no other effect. The path checks run in a background task.
//!
//! Ruling P6C-5: a link is untrusted, because a new shell in a folder an
//! attacker chose can run that folder's code (a git prompt running a
//! downloaded repo's `core.fsmonitor`). Links get a rate limit across
//! events ([`MAX_LINK_OPENS`] in [`LINK_WINDOW`]) and each asks first in an
//! in-app dialog ([`ASK_TITLE`]), one at a time. Folders from Finder and
//! the Dock are user gestures and open at once.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, Application, Task, TaskExt as _, WindowHandle};

use crate::confirm::{middle_truncate, printable, ConfirmButton, ConfirmSpec};

use crate::window::{open_fresh_window, open_fresh_window_at, open_launch_windows};
use crate::KimboWindow;

/// The URL scheme this build answers (decision 11): `kimbo-next`, or
/// `kimbo` in the crossover build, which replaces today's app.
pub const URL_SCHEME: &str = if cfg!(feature = "crossover") {
    "kimbo"
} else {
    "kimbo-next"
};

/// The most tabs one batch of URLs opens.
pub const MAX_OPENS_PER_EVENT: usize = 16;

/// The longest URL looked at, in bytes. A path is at most `PATH_MAX`
/// (1024) bytes, so this fits any real one fully percent-encoded with room
/// for the rest of the URL.
pub const MAX_URL_LEN: usize = 4096;

/// The longest decoded path, in bytes: macOS's `PATH_MAX`.
pub const MAX_PATH_LEN: usize = 1024;

/// The most URLs of one batch looked at; the rest are dropped unread.
const MAX_URLS_SCANNED: usize = 256;

/// URL batches waiting for the UI thread.
const QUEUE: usize = 64;

/// What a URL asks for: a tab at `dir` (canonical, an existing folder), in
/// a new window when `new_window`.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenRequest {
    pub dir: PathBuf,
    pub new_window: bool,
    /// From a `kimbo-next://` link (untrusted: rate limited and asked
    /// first), not a `file://` open from Finder or the Dock.
    pub from_link: bool,
}

/// The most link opens in [`LINK_WINDOW`] (ruling P6C-5).
pub const MAX_LINK_OPENS: usize = 16;

/// The sliding window of the link rate limit.
pub const LINK_WINDOW: Duration = Duration::from_secs(10);

/// The most link opens waiting for an answer; more are dropped.
const MAX_ASKS_WAITING: usize = 16;

/// The longest folder path the question shows, in characters.
const ASK_PATH_CHARS: usize = 120;

/// The consent question's copy (ruling P6C-5).
pub const ASK_TITLE: &str = "Open a new tab here?";
pub const ASK_OPEN: &str = "Open";
pub const ASK_CANCEL: &str = "Cancel";

/// How long after the question shows keys are ignored, so a Return typed
/// into the terminal at that moment never answers it.
pub const ASK_KEY_GUARD: Duration = Duration::from_millis(500);

/// The body of the question for `dir`: the path middle-truncated, control
/// and format (bidi) characters removed.
pub fn ask_body(dir: &Path) -> String {
    let path = middle_truncate(&printable(&dir.display().to_string()), ASK_PATH_CHARS);
    format!("A link wants to open {} in {path}.", crate::APP_NAME)
}

/// At most [`MAX_LINK_OPENS`] in any [`LINK_WINDOW`]; one warn log per
/// stretch of drops.
#[derive(Default)]
pub struct LinkRate {
    times: VecDeque<Instant>,
    warned: bool,
}

impl LinkRate {
    /// Whether one more link open at `now` is allowed (and counts it).
    pub fn allow(&mut self, now: Instant) -> bool {
        while self
            .times
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= LINK_WINDOW)
        {
            self.times.pop_front();
        }
        if self.times.len() < MAX_LINK_OPENS {
            self.times.push_back(now);
            self.warned = false;
            return true;
        }
        if !std::mem::replace(&mut self.warned, true) {
            log::warn!(
                "ignoring links: more than {MAX_LINK_OPENS} in {} s",
                LINK_WINDOW.as_secs()
            );
        }
        false
    }
}

impl gpui::Global for LinkRate {}

thread_local! {
    static PATH_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many path checks (canonicalize and metadata) ran on this thread.
#[doc(hidden)]
pub fn path_checks_on_this_thread() -> usize {
    PATH_CHECKS.with(|c| c.get())
}

/// Why a URL opens nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// Neither this build's scheme nor `file`.
    WrongScheme,
    /// An action other than `open`, or a parameter other than `path` and
    /// `window=new`.
    UnknownAction,
    /// The path is not absolute, or has a `.` or `..` component.
    NotAbsolute,
    /// The path does not exist.
    Missing,
    /// Through the scheme, the path is a file, not a folder.
    NotADirectory,
    /// Too long, a control character, a broken escape, bytes that are not
    /// UTF-8, no path or two, a fragment, or a remote `file://` host.
    BadEncoding,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OpenError::WrongScheme => "not a Kimbo or file URL",
            OpenError::UnknownAction => "unknown action or parameter",
            OpenError::NotAbsolute => "not an absolute path without . or ..",
            OpenError::Missing => "no such path",
            OpenError::NotADirectory => "not a folder",
            OpenError::BadEncoding => "malformed URL",
        })
    }
}

/// Reads one URL: `<scheme>://open?path=<percent-encoded absolute
/// path>[&window=new]` or a `file://` URL. Through `file://` a file opens
/// the folder it is in (Finder hands over files too); through the scheme,
/// which a web page can trigger, the path must be a folder.
pub fn parse_open_url(url: &str) -> Result<OpenRequest, OpenError> {
    if url.len() > MAX_URL_LEN {
        return Err(OpenError::BadEncoding);
    }
    let (scheme, rest) = url.split_once("://").ok_or(OpenError::WrongScheme)?;
    let is_kimbo = scheme.eq_ignore_ascii_case(URL_SCHEME);
    let is_file = scheme.eq_ignore_ascii_case("file");
    if !is_kimbo && !is_file {
        return Err(OpenError::WrongScheme);
    }
    // No raw control character, space or non-ASCII byte belongs in a URL.
    if !rest.bytes().all(|b| b.is_ascii_graphic()) || rest.contains('#') {
        return Err(OpenError::BadEncoding);
    }
    if is_file {
        parse_file(rest)
    } else {
        parse_kimbo(rest)
    }
}

fn parse_kimbo(rest: &str) -> Result<OpenRequest, OpenError> {
    let (action, query) = rest.split_once('?').unwrap_or((rest, ""));
    let action = action.strip_suffix('/').unwrap_or(action);
    if !action.eq_ignore_ascii_case("open") {
        return Err(OpenError::UnknownAction);
    }
    let mut path = None;
    let mut new_window = false;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').ok_or(OpenError::BadEncoding)?;
        match (key, value) {
            ("path", value) => {
                if path.replace(decode(value)?).is_some() {
                    return Err(OpenError::BadEncoding);
                }
            }
            ("window", "new") => new_window = true,
            _ => return Err(OpenError::UnknownAction),
        }
    }
    let path = path.ok_or(OpenError::BadEncoding)?;
    let dir = existing_dir(&path, false)?;
    Ok(OpenRequest {
        dir,
        new_window,
        from_link: true,
    })
}

fn parse_file(rest: &str) -> Result<OpenRequest, OpenError> {
    if rest.contains('?') {
        return Err(OpenError::BadEncoding);
    }
    let at = rest.find('/').ok_or(OpenError::NotAbsolute)?;
    let (host, path) = rest.split_at(at);
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return Err(OpenError::BadEncoding);
    }
    let path = decode(path)?;
    let dir = existing_dir(&path, true)?;
    Ok(OpenRequest {
        dir,
        new_window: false,
        from_link: false,
    })
}

/// Strict percent-decoding to UTF-8 with no control character and at most
/// [`MAX_PATH_LEN`] bytes. `+` stays a `+`.
fn decode(text: &str) -> Result<String, OpenError> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).ok_or(OpenError::BadEncoding)?;
            let hex = std::str::from_utf8(hex).map_err(|_| OpenError::BadEncoding)?;
            let byte = u8::from_str_radix(hex, 16).map_err(|_| OpenError::BadEncoding)?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
        if out.len() > MAX_PATH_LEN {
            return Err(OpenError::BadEncoding);
        }
    }
    let text = String::from_utf8(out).map_err(|_| OpenError::BadEncoding)?;
    if text.chars().any(char::is_control) {
        return Err(OpenError::BadEncoding);
    }
    Ok(text)
}

/// `path` as a canonical existing folder. `file_opens_parent`: a file
/// gives the folder it is in.
fn existing_dir(path: &str, file_opens_parent: bool) -> Result<PathBuf, OpenError> {
    if !path.starts_with('/') || path.split('/').any(|c| c == "." || c == "..") {
        return Err(OpenError::NotAbsolute);
    }
    PATH_CHECKS.with(|c| c.set(c.get() + 1));
    let canonical = std::fs::canonicalize(Path::new(path)).map_err(|_| OpenError::Missing)?;
    let meta = std::fs::metadata(&canonical).map_err(|_| OpenError::Missing)?;
    if meta.is_dir() {
        return Ok(canonical);
    }
    match canonical.parent() {
        Some(parent) if file_opens_parent && meta.is_file() => Ok(parent.to_path_buf()),
        _ => Err(OpenError::NotADirectory),
    }
}

/// The URL as a log shows it: at most 200 characters, escaped.
fn shown(url: &str) -> String {
    let cut: String = url.chars().take(200).collect();
    format!("{cut:?}")
}

/// The valid requests of a batch, at most [`MAX_OPENS_PER_EVENT`]; every
/// refused URL is logged at warn. Looks at the first
/// `MAX_URLS_SCANNED` URLs only.
pub fn open_requests(urls: &[String]) -> Vec<OpenRequest> {
    let mut out = Vec::new();
    for url in urls.iter().take(MAX_URLS_SCANNED) {
        if out.len() == MAX_OPENS_PER_EVENT {
            break;
        }
        match parse_open_url(url) {
            Ok(request) => out.push(request),
            Err(error) => log::warn!("ignored URL {}: {error}", shown(url)),
        }
    }
    if urls.len() > MAX_URLS_SCANNED {
        log::warn!(
            "ignored {} URLs past the first {MAX_URLS_SCANNED}",
            urls.len() - MAX_URLS_SCANNED
        );
    }
    out
}

/// Requests that arrived before the first window, and whether it opened.
/// Without this global (tests, the bench) the app counts as started.
#[derive(Default)]
struct Launch {
    started: bool,
    pending: Vec<OpenRequest>,
    /// Batches handed over before the first window whose parse is still
    /// running: they count as waiting, so the launch skips the welcome.
    parsing: usize,
}

impl gpui::Global for Launch {}

/// The app is starting: URLs wait for [`launch`] to open the first window.
pub fn begin_launch(cx: &mut App) {
    cx.set_global(Launch {
        started: false,
        pending: Vec::new(),
        parsing: 0,
    });
}

/// Whether URLs are waiting for the first window, parsed or still being
/// parsed.
pub(crate) fn has_pending(cx: &App) -> bool {
    cx.try_global::<Launch>()
        .is_some_and(|l| !l.started && (!l.pending.is_empty() || l.parsing > 0))
}

/// Opens the launch windows ([`open_launch_windows`]: every saved window,
/// else one), then the requests that arrived before them, each a tab in
/// front of the window in front. Resolves to the first window, `None`
/// when none could open.
pub fn launch(cx: &mut App) -> Task<Option<WindowHandle<KimboWindow>>> {
    let opening = open_launch_windows(cx);
    cx.spawn(async move |cx| {
        let window = match opening.await {
            Ok(windows) => windows.first().copied(),
            Err(error) => {
                log::error!("the main window did not open: {error:#}");
                None
            }
        };
        let pending = cx.update(|cx| {
            let launch = cx.default_global::<Launch>();
            launch.started = true;
            std::mem::take(&mut launch.pending)
        });
        if !pending.is_empty() {
            cx.update(|cx| dispatch(pending, cx)).await;
        }
        window
    })
}

/// Opens what `urls` ask for: up to [`MAX_OPENS_PER_EVENT`] tabs, each in
/// front of the active window (else the first), or in a new window when
/// asked or when none is open, bringing the app to the front. Links are
/// rate limited and each asks first ([`ask_next`]); folders from Finder
/// open at once. Before the first window they wait for it ([`launch`]).
/// The path checks run in a background task, off the UI thread.
pub fn handle_open_urls(urls: Vec<String>, cx: &mut App) {
    parse_then_route(vec![urls], cx).detach();
}

/// Parses `batches` in a background task, then routes them, in order.
fn parse_then_route(batches: Vec<Vec<String>>, cx: &mut App) -> Task<()> {
    // Before the first window the batch counts as waiting until it is
    // routed, so a launch that starts meanwhile shows no welcome.
    let counted = match cx.try_global::<Launch>() {
        Some(l) if !l.started => {
            cx.global_mut::<Launch>().parsing += 1;
            true
        }
        _ => false,
    };
    let parsing = cx
        .background_executor()
        .spawn(async move { batches.iter().map(|b| open_requests(b)).collect::<Vec<_>>() });
    cx.spawn(async move |cx| {
        let parsed = parsing.await;
        cx.update(|cx| {
            if counted {
                let launch = cx.global_mut::<Launch>();
                launch.parsing = launch.parsing.saturating_sub(1);
            }
            for requests in parsed {
                route(requests, cx);
            }
        });
    })
}

/// Requests parsed: links through the rate limit, then to the first
/// window's replay or straight on.
fn route(requests: Vec<OpenRequest>, cx: &mut App) {
    let now = Instant::now();
    let requests: Vec<OpenRequest> = requests
        .into_iter()
        .filter(|r| !r.from_link || cx.default_global::<LinkRate>().allow(now))
        .collect();
    if requests.is_empty() {
        return;
    }
    if cx.try_global::<Launch>().is_some_and(|l| !l.started) {
        let launch = cx.global_mut::<Launch>();
        let room = MAX_OPENS_PER_EVENT.saturating_sub(launch.pending.len());
        launch.pending.extend(requests.into_iter().take(room));
        return;
    }
    dispatch(requests, cx).detach();
}

/// Folders from Finder open at once; links wait for their answer.
fn dispatch(requests: Vec<OpenRequest>, cx: &mut App) -> Task<()> {
    let (links, direct): (Vec<_>, Vec<_>) = requests.into_iter().partition(|r| r.from_link);
    let opening = (!direct.is_empty()).then(|| open_all(direct, cx));
    cx.spawn(async move |cx| {
        if let Some(opening) = opening {
            opening.await;
        }
        if !links.is_empty() {
            cx.update(|cx| {
                let asks = cx.default_global::<Asks>();
                for link in links {
                    if asks.queue.len() < MAX_ASKS_WAITING {
                        asks.queue.push_back(link);
                    } else {
                        log::warn!("ignored a link: too many questions waiting");
                    }
                }
                ask_next(cx);
            });
        }
    })
}

/// Links waiting for the consent question, and where it is asked now.
#[derive(Default)]
struct Asks {
    queue: VecDeque<OpenRequest>,
    asking: Asking,
}

#[derive(Default, Clone, Copy)]
enum Asking {
    #[default]
    Idle,
    /// A window is opening to ask in (none was open).
    Opening,
    In(WindowHandle<KimboWindow>),
}

impl gpui::Global for Asks {}

/// Set once by the self-test (`self_test::run`): nothing may bring the app
/// or a window to the front, so keys typed in another app never reach the
/// test's shells.
static NEVER_ACTIVATE: AtomicBool = AtomicBool::new(false);

/// Turns on "never activate" for the rest of the process. Only
/// `self_test::run` calls it.
pub(crate) fn set_never_activate() {
    NEVER_ACTIVATE.store(true, Ordering::SeqCst);
}

/// Whether the app may bring itself or a window to the front (false in
/// the self-test, [`set_never_activate`]).
pub(crate) fn may_activate() -> bool {
    !NEVER_ACTIVATE.load(Ordering::SeqCst)
}

/// Asks about the next waiting link, unless a question is up: in the
/// active window (else the first; with none, a fresh window opens with its
/// default tab first). Open opens it, Cancel drops it; then the next.
fn ask_next(cx: &mut App) {
    let asking = cx.default_global::<Asks>().asking;
    match asking {
        Asking::Opening => return,
        Asking::In(window) => {
            let still = window
                .update(cx, |root, _, _| root.confirm().is_some())
                .unwrap_or(false);
            if still {
                return;
            }
        }
        Asking::Idle => {}
    }
    let asks = cx.default_global::<Asks>();
    asks.asking = Asking::Idle;
    let Some(request) = asks.queue.pop_front() else {
        return;
    };
    match target_window(cx) {
        Some(window) => ask_in(window, request, cx),
        None => {
            cx.default_global::<Asks>().asking = Asking::Opening;
            let opening = open_fresh_window(cx);
            cx.spawn(async move |cx| {
                let opened = opening.await;
                cx.update(|cx| {
                    cx.default_global::<Asks>().asking = Asking::Idle;
                    match opened {
                        Ok(window) => ask_in(window, request, cx),
                        Err(error) => {
                            log::error!("could not open a window: {error:#}");
                            ask_next(cx);
                        }
                    }
                });
            })
            .detach();
        }
    }
}

/// Shows the question for `request` in `window`. Under another dialog the
/// link is dropped (as a drop there is), and the next is asked.
fn ask_in(window: WindowHandle<KimboWindow>, request: OpenRequest, cx: &mut App) {
    if may_activate() {
        cx.activate(true);
    }
    // Cancel is the default (Enter and Space mean Cancel), and keys wait
    // out the guard: a page's link is never approved by a stray Return.
    let spec = ConfirmSpec {
        default_button: ConfirmButton::Cancel,
        key_guard: ASK_KEY_GUARD,
        ..ConfirmSpec::new(ASK_TITLE, ask_body(&request.dir), ASK_OPEN, ASK_CANCEL)
    };
    let dir = request.dir.clone();
    let asked = window.update(cx, |root, win, cx| {
        if may_activate() {
            win.activate_window();
        }
        // The launch welcome alone gives way to the question.
        root.close_lone_welcome(win, cx);
        root.ask(
            spec,
            move |yes, root, win, cx| {
                if yes {
                    if request.new_window {
                        let opening = open_fresh_window_at(request.dir, cx);
                        cx.spawn(async move |_, cx| match opening.await {
                            Ok(window) if may_activate() => {
                                let _ = window.update(cx, |_, window, _| window.activate_window());
                            }
                            Ok(_) => {}
                            Err(error) => log::error!("could not open a window: {error:#}"),
                        })
                        .detach();
                    } else if !root.open_folder_tab(request.dir, win, cx) {
                        log::warn!("a link's tab did not open");
                    }
                }
                cx.defer(ask_next);
            },
            win,
            cx,
        )
    });
    match asked {
        Ok(true) => {
            cx.default_global::<Asks>().asking = Asking::In(window);
            // The dialog going away without an answer (its window closed)
            // moves on to the next link instead of stalling the queue. After
            // an answer this finds the next question already up, or none.
            let dialog = window
                .update(cx, |root, _, _| root.confirm().cloned())
                .ok()
                .flatten();
            if let Some(dialog) = dialog {
                cx.observe_release(&dialog, |_, cx| cx.defer(ask_next))
                    .detach();
            }
        }
        Ok(false) => {
            log::warn!("ignored a link under a dialog: {}", dir.display());
            ask_next(cx);
        }
        Err(error) => {
            log::warn!("the window closed: {error}");
            ask_next(cx);
        }
    }
}

/// Opens `requests` one after the other, so a window the first opens takes
/// the next.
fn open_all(requests: Vec<OpenRequest>, cx: &mut App) -> Task<()> {
    if may_activate() {
        cx.activate(true);
    }
    cx.spawn(async move |cx| {
        for request in requests {
            let target = if request.new_window {
                None
            } else {
                cx.update(target_window)
            };
            match target {
                Some(window) => {
                    let opened = window.update(cx, |root, window, cx| {
                        // The launch welcome alone gives way to the folder.
                        root.close_lone_welcome(window, cx);
                        let opened = root.open_folder_tab(request.dir.clone(), window, cx);
                        if may_activate() {
                            window.activate_window();
                        }
                        opened
                    });
                    match opened {
                        Ok(true) => {}
                        Ok(false) => log::warn!(
                            "ignored a folder open under a dialog: {}",
                            request.dir.display()
                        ),
                        Err(error) => log::warn!("the window closed: {error}"),
                    }
                }
                None => {
                    let opening = cx.update(|cx| open_fresh_window_at(request.dir, cx));
                    match opening.await {
                        Ok(window) if may_activate() => {
                            let _ = window.update(cx, |_, window, _| window.activate_window());
                        }
                        Ok(_) => {}
                        Err(error) => log::error!("could not open a window: {error:#}"),
                    }
                }
            }
        }
    })
}

/// The active Kimbo window, else the first one. Only open windows: the
/// active one may be the window that just closed.
fn target_window(cx: &mut App) -> Option<WindowHandle<KimboWindow>> {
    let open = cx.windows();
    cx.active_window()
        .filter(|w| open.contains(w))
        .and_then(|w| w.downcast::<KimboWindow>())
        .or_else(|| open.into_iter().find_map(|w| w.downcast::<KimboWindow>()))
}

/// The Dock icon was clicked: with no window open, a fresh one.
pub fn reopen(cx: &mut App) {
    if target_window(cx).is_none() {
        open_fresh_window(cx).detach_and_log_err(cx);
    }
}

/// URL batches from AppKit, waiting for [`OpenUrls::start`].
pub struct OpenUrls {
    rx: async_channel::Receiver<Vec<String>>,
}

/// Registers the app's URL and Dock handlers on `app`, before it runs.
/// URLs that arrive before [`OpenUrls::start`] (at a cold launch AppKit
/// sends them before gpui's launch callback) wait in a bounded queue.
pub fn register(app: &Application) -> OpenUrls {
    let (tx, rx) = async_channel::bounded(QUEUE);
    app.on_open_urls(move |urls| {
        if tx.try_send(urls).is_err() {
            log::warn!("ignored URLs: too many waiting");
        }
    });
    app.on_reopen(reopen);
    OpenUrls { rx }
}

impl OpenUrls {
    /// Hands the batches already waiting to [`handle_open_urls`] now.
    pub fn drain(&self, cx: &mut App) {
        let mut batches = Vec::new();
        while let Ok(urls) = self.rx.try_recv() {
            batches.push(urls);
        }
        if !batches.is_empty() {
            parse_then_route(batches, cx).detach();
        }
    }

    /// Hands every batch to [`handle_open_urls`] on the UI thread.
    pub fn start(self, cx: &mut App) {
        let rx = self.rx;
        cx.spawn(async move |cx| {
            // One batch at a time, so the order holds.
            while let Ok(urls) = rx.recv().await {
                cx.update(|cx| parse_then_route(vec![urls], cx)).await;
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_rate_slides_over_ten_seconds() {
        let mut rate = LinkRate::default();
        let t0 = Instant::now();
        for i in 0..MAX_LINK_OPENS {
            assert!(rate.allow(t0 + Duration::from_millis(i as u64)), "{i}");
        }
        assert!(!rate.allow(t0 + Duration::from_secs(5)), "the 17th in 10 s");
        assert!(!rate.allow(t0 + Duration::from_millis(9_999)));
        // The first one leaves the window at 10 s: room for one more.
        assert!(rate.allow(t0 + LINK_WINDOW));
        assert!(!rate.allow(t0 + LINK_WINDOW));
        assert!(rate.allow(t0 + LINK_WINDOW + Duration::from_millis(1)));
    }

    #[test]
    fn ask_body_strips_and_truncates() {
        assert_eq!(
            ask_body(Path::new("/tmp/a\u{202E}b\u{1B}c")),
            format!("A link wants to open {} in /tmp/abc.", crate::APP_NAME)
        );
        let long = format!("/tmp/{}/end", "x".repeat(300));
        let body = ask_body(Path::new(&long));
        assert!(body.ends_with("x/end."), "{body}");
        assert!(body.contains('…'), "{body}");
        assert!(body.chars().count() < 200, "{body}");
    }
}
