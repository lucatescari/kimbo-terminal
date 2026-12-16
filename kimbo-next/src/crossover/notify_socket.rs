//! Today's notify socket, `~/.kimbo/notify.sock`: Claude's hook sidecar
//! (`kimbo-claude-notify`) writes one JSON line per event, and the event
//! goes to [`crate::claude::notify::deliver`]. Crossover build only.
//!
//! Every peer is untrusted, so:
//! - the folder is ours and 0700 (made so, or tightened; a symlink or a
//!   folder we cannot close is refused), the socket 0600;
//! - nothing is bound over a symlink, a plain file or someone else's
//!   socket; a stale socket is removed only when it is ours and dead; a
//!   live one means another Kimbo listens, and this one yields;
//! - a connection gets one line of at most [`MAX_LINE`] bytes within
//!   [`READ_DEADLINE`] in all, on its own short-lived thread, and at most
//!   [`MAX_CONNECTIONS`] are read at once (more are closed at once);
//! - lines parse strictly ([`parse_event_line`]) and at most
//!   [`EVENTS_PER_SEC`] a second (burst [`EVENT_BURST`]) reach the UI,
//!   through a channel the UI drains, never blocking either side: a
//!   full channel drops the event;
//! - an event can only paint a badge, a toast or a notification for a
//!   pane that runs that session now. It never runs anything.
//!
//! On drop (and on Quit or the restart into an update) the listener stops
//! and unlinks the socket only if the file is still the one it bound.

use std::io::{ErrorKind, Read};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context as _};
use gpui::{App, AsyncApp, Global};

use crate::claude::notify::{deliver, parse_event_line, NotifyEvent};

/// The longest line read; a longer one is dropped with its connection.
pub const MAX_LINE: usize = 64 * 1024;
/// Readers alive at once; another connection is closed at once.
pub const MAX_CONNECTIONS: usize = 32;
/// A connection's whole time to send its line.
pub const READ_DEADLINE: Duration = Duration::from_secs(2);
/// Events a second that reach the UI, after a burst of [`EVENT_BURST`];
/// more are dropped. Claude sends a handful a minute: the cap only bounds
/// what a flood costs the UI, and refills fast enough that a real event
/// right after a flood still gets through.
pub const EVENTS_PER_SEC: f64 = 1000.0;
pub const EVENT_BURST: f64 = 1000.0;
/// Events waiting for the UI; more are dropped.
pub const CHANNEL_CAPACITY: usize = 64;
/// After an accept error (out of file descriptors), the accept loop
/// waits this long before trying again.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);

/// `<home>/.kimbo/notify.sock`, where the sidecar writes.
pub fn socket_path(home: &Path) -> PathBuf {
    home.join(".kimbo").join("notify.sock")
}

/// Why the socket's path cannot be used.
#[derive(Debug)]
pub enum ClearError {
    /// Another process (a second Kimbo) listens there.
    AlreadyListening,
    /// Something not ours, or not a socket, is there.
    Unsafe(&'static str),
    Io(std::io::Error),
}

impl std::fmt::Display for ClearError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClearError::AlreadyListening => write!(f, "another Kimbo listens"),
            ClearError::Unsafe(why) => write!(f, "refused: {why}"),
            ClearError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ClearError {}

/// Makes `path` free to bind (today's rule, stricter): nothing there is
/// fine; a socket owned by the folder's owner that nobody listens on is
/// removed; a live socket is [`ClearError::AlreadyListening`]; a symlink,
/// any other file or someone else's socket is refused and left alone.
pub fn clear_stale_socket(path: &Path) -> Result<(), ClearError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(ClearError::Io(e)),
    };
    let kind = meta.file_type();
    if kind.is_symlink() {
        return Err(ClearError::Unsafe("a symlink at the socket's path"));
    }
    if !kind.is_socket() {
        return Err(ClearError::Unsafe("not a socket at the socket's path"));
    }
    let owner = path
        .parent()
        .and_then(|d| std::fs::symlink_metadata(d).ok())
        .map(|d| d.uid());
    if owner != Some(meta.uid()) {
        return Err(ClearError::Unsafe("someone else's socket"));
    }
    if UnixStream::connect(path).is_ok() {
        return Err(ClearError::AlreadyListening);
    }
    std::fs::remove_file(path).map_err(ClearError::Io)
}

/// Makes the socket's folder, or checks the one there: a real folder
/// (not a symlink), closed to 0700. Tightening the mode only works for
/// its owner, so a folder that stays open afterwards is refused.
fn prepare_dir(dir: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("creating {}", dir.display()))?;
        }
        Err(e) => return Err(e.into()),
        Ok(m) if !m.file_type().is_dir() => {
            bail!("{} is not a folder (or is a symlink)", dir.display())
        }
        Ok(_) => {}
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    if meta.permissions().mode() & 0o777 != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("closing {} to its owner", dir.display()))?;
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() || meta.permissions().mode() & 0o777 != 0o700 {
        bail!("{} stays open to others", dir.display());
    }
    Ok(())
}

/// A token bucket: [`EVENTS_PER_SEC`], burst [`EVENT_BURST`].
struct Rate {
    tokens: f64,
    at: Instant,
}

impl Rate {
    fn new() -> Self {
        Rate {
            tokens: EVENT_BURST,
            at: Instant::now(),
        }
    }

    fn take(&mut self) -> bool {
        let now = Instant::now();
        let refill = now.duration_since(self.at).as_secs_f64() * EVENTS_PER_SEC;
        self.tokens = (self.tokens + refill).min(EVENT_BURST);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// The listener thread; dropping it stops the thread and unlinks the
/// socket if the file there is still the one it bound.
pub struct NotifyListener {
    path: PathBuf,
    /// The bound socket's (device, inode).
    id: (u64, u64),
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl NotifyListener {
    /// Binds `path` and starts listening on its own thread; every event
    /// goes to `sink` (dropped when it is full or closed). `Err` when the
    /// path cannot be used safely, or another Kimbo listens (logged, the
    /// app runs on without events).
    pub fn spawn(
        path: PathBuf,
        sink: async_channel::Sender<NotifyEvent>,
    ) -> anyhow::Result<NotifyListener> {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow!("{} has no folder", path.display()))?;
        prepare_dir(dir)?;
        match clear_stale_socket(&path) {
            Ok(()) => {}
            Err(ClearError::AlreadyListening) => {
                log::info!("notify socket: another Kimbo listens; this one gets no events");
                bail!(ClearError::AlreadyListening);
            }
            Err(e) => bail!("notify socket at {}: {e}", path.display()),
        }
        let listener =
            UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let meta = std::fs::symlink_metadata(&path)?;
        let dir_meta = std::fs::symlink_metadata(dir)?;
        if !meta.file_type().is_socket() || meta.uid() != dir_meta.uid() {
            bail!("{} changed under us", path.display());
        }
        let id = (meta.dev(), meta.ino());
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("kimbo-notify-socket".into())
            .spawn(move || accept_loop(listener, sink, flag))?;
        log::info!("notify socket listening at {}", path.display());
        Ok(NotifyListener {
            path,
            id,
            stop,
            thread: Some(thread),
        })
    }
}

impl NotifyListener {
    /// Whether the file at the path is still the socket this bound.
    fn still_ours(&self) -> bool {
        std::fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == self.id)
    }
}

impl Drop for NotifyListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let thread = self.thread.take();
        if self.still_ours() {
            // Wake the blocking accept, which then sees the flag, and
            // remove our file.
            let woke = UnixStream::connect(&self.path).is_ok();
            let _ = std::fs::remove_file(&self.path);
            if woke {
                if let Some(thread) = thread {
                    let _ = thread.join();
                }
            }
        }
        // Someone else's file sits at the path now: it is left alone, and
        // the accept thread, which nothing can wake, ends at the next
        // connection that reaches it or with the app.
    }
}

fn accept_loop(
    listener: UnixListener,
    sink: async_channel::Sender<NotifyEvent>,
    stop: Arc<AtomicBool>,
) {
    let live = Arc::new(AtomicUsize::new(0));
    let rate = Arc::new(Mutex::new(Rate::new()));
    loop {
        let accepted = listener.accept();
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let stream = match accepted {
            Ok((stream, _)) => stream,
            Err(e) => {
                log::debug!("notify socket: accept failed: {e}");
                std::thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
        };
        if live.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            // Closed at once.
            drop(stream);
            continue;
        }
        live.fetch_add(1, Ordering::SeqCst);
        let (live2, rate, sink) = (live.clone(), rate.clone(), sink.clone());
        let spawned = std::thread::Builder::new()
            .name("kimbo-notify-peer".into())
            .spawn(move || {
                if let Some(ev) = read_event(stream) {
                    let allowed = rate.lock().map(|mut r| r.take()).unwrap_or(false);
                    if allowed {
                        if sink.try_send(ev).is_err() {
                            log::debug!("notify socket: event dropped (UI behind)");
                        }
                    } else {
                        log::debug!("notify socket: event dropped (rate)");
                    }
                }
                live2.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            live.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Reads one line (one event per connection, as the sidecar writes it)
/// within [`READ_DEADLINE`]; `None` for a line over [`MAX_LINE`], one
/// that is not UTF-8 or does not parse, or no line in time.
fn read_event(mut stream: UnixStream) -> Option<NotifyEvent> {
    let deadline = Instant::now() + READ_DEADLINE;
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let line_end = loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        if left.is_zero() {
            return None;
        }
        // macOS refuses the option (EINVAL) once the peer has closed; a
        // read then returns at once, so the error is ignored.
        let _ = stream.set_read_timeout(Some(left));
        let n = match stream.read(&mut chunk) {
            Ok(0) => break None,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        let start = buf.len();
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf[start..].iter().position(|&b| b == b'\n') {
            break Some(start + i);
        }
        if buf.len() > MAX_LINE {
            log::debug!("notify socket: line over {MAX_LINE} bytes dropped");
            return None;
        }
    };
    // EOF without a newline still counts as the line, as today's reader.
    let end = line_end.unwrap_or(buf.len());
    if end > MAX_LINE {
        return None;
    }
    let line = std::str::from_utf8(&buf[..end]).ok()?;
    let ev = parse_event_line(line);
    if ev.is_none() {
        log::debug!("notify socket: a line that is no event was dropped");
    }
    ev
}

/// The app's listener while it runs.
struct NotifySocket(Option<NotifyListener>);

impl Global for NotifySocket {}

/// Binds the socket in the app's Claude home ([`crate::claude::env`]) and
/// drains its events into [`deliver`] on the UI thread. Without a home,
/// or when the socket cannot be bound safely, logs and does nothing.
pub fn start(cx: &mut App) {
    let Some(home) = crate::claude::env(cx).home.clone() else {
        return;
    };
    let path = socket_path(home.home());
    let (tx, rx) = async_channel::bounded(CHANNEL_CAPACITY);
    let listener = match NotifyListener::spawn(path, tx) {
        Ok(l) => l,
        Err(e) => {
            log::warn!("notify socket not started: {e:#}");
            return;
        }
    };
    cx.set_global(NotifySocket(Some(listener)));
    cx.on_app_quit(|cx| {
        stop(cx);
        async {}
    })
    .detach();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(ev) = rx.recv().await {
            cx.update(|cx| deliver(cx, ev));
        }
    })
    .detach();
}

/// Stops listening and removes the socket (Quit, the restart into an
/// update, the app's end). Again does nothing.
pub fn stop(cx: &mut App) {
    if let Some(socket) = cx.try_global::<NotifySocket>() {
        if socket.0.is_some() {
            cx.global_mut::<NotifySocket>().0 = None;
        }
    }
}
