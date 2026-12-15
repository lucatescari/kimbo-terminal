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
//! has no other effect.

use std::path::{Path, PathBuf};

use gpui::{App, Application, Task, TaskExt as _, WindowHandle};

use crate::window::{open_fresh_window, open_fresh_window_at, open_launch_window};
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
const MAX_PATH_LEN: usize = 1024;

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
    Ok(OpenRequest { dir, new_window })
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
}

impl gpui::Global for Launch {}

/// The app is starting: URLs wait for [`launch`] to open the first window.
pub fn begin_launch(cx: &mut App) {
    cx.set_global(Launch {
        started: false,
        pending: Vec::new(),
    });
}

/// Whether URLs are waiting for the first window.
pub(crate) fn has_pending(cx: &App) -> bool {
    cx.try_global::<Launch>()
        .is_some_and(|l| !l.started && !l.pending.is_empty())
}

/// Opens the first window ([`open_launch_window`]: the saved session), then
/// the requests that arrived before it, each a tab in front of the
/// session's. Resolves to the window, `None` when it could not open.
pub fn launch(cx: &mut App) -> Task<Option<WindowHandle<KimboWindow>>> {
    let opening = open_launch_window(cx);
    cx.spawn(async move |cx| {
        let window = match opening.await {
            Ok(window) => Some(window),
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
            cx.update(|cx| open_all(pending, cx)).await;
        }
        window
    })
}

/// Opens what `urls` ask for: up to [`MAX_OPENS_PER_EVENT`] tabs, each in
/// front of the active window (else the first), or in a new window when
/// asked or when none is open, bringing the app to the front. Before the
/// first window they wait for it ([`launch`]).
pub fn handle_open_urls(urls: Vec<String>, cx: &mut App) {
    let requests = open_requests(&urls);
    if requests.is_empty() {
        return;
    }
    if cx.try_global::<Launch>().is_some_and(|l| !l.started) {
        let launch = cx.global_mut::<Launch>();
        let room = MAX_OPENS_PER_EVENT.saturating_sub(launch.pending.len());
        launch.pending.extend(requests.into_iter().take(room));
        return;
    }
    open_all(requests, cx).detach();
}

/// Opens `requests` one after the other, so a window the first opens takes
/// the next.
fn open_all(requests: Vec<OpenRequest>, cx: &mut App) -> Task<()> {
    cx.activate(true);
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
                        let opened = root.open_folder_tab(request.dir.clone(), window, cx);
                        window.activate_window();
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
                        Ok(window) => {
                            let _ = window.update(cx, |_, window, _| window.activate_window());
                        }
                        Err(error) => log::error!("could not open a window: {error:#}"),
                    }
                }
            }
        }
    })
}

/// The active Kimbo window, else the first one.
fn target_window(cx: &mut App) -> Option<WindowHandle<KimboWindow>> {
    cx.active_window()
        .and_then(|w| w.downcast::<KimboWindow>())
        .or_else(|| {
            cx.windows()
                .into_iter()
                .find_map(|w| w.downcast::<KimboWindow>())
        })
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
        while let Ok(urls) = self.rx.try_recv() {
            handle_open_urls(urls, cx);
        }
    }

    /// Hands every batch to [`handle_open_urls`] on the UI thread.
    pub fn start(self, cx: &mut App) {
        let rx = self.rx;
        cx.spawn(async move |cx| {
            while let Ok(urls) = rx.recv().await {
                cx.update(|cx| handle_open_urls(urls, cx));
            }
        })
        .detach();
    }
}
