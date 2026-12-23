//! The notify socket, `~/.kimbo/notify.sock` (Kimbo 1's path): Claude's hook sidecar
//! (`kimbo-claude-notify`) writes one JSON line per event, and the event
//! goes to [`crate::claude::notify::deliver`]. `kimbo show` writes one line
//! too, which goes to [`crate::claude::show::answer`], and gets one back.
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
//!   pane that runs that session now;
//! - a request to show a file can only put a Markdown file beside the
//!   terminal it comes from, without the keys and never over a file the
//!   user opened ([`kimbo_core::showing::decide`]), at most
//!   [`SHOWS_PER_SEC`] a second. Its answer is a yes or a reason, never
//!   anything read from the file;
//! - nothing that arrives here runs anything.
//!
//! On drop (and on Quit or the restart into an update) the listener stops
//! and unlinks the socket only if the file is still the one it bound.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context as _};
use gpui::{App, AsyncApp, Global};
use kimbo_core::showing::{Refusal, Reply, Request};

use crate::claude::notify::{deliver, parse_event_line, NotifyEvent};
use crate::claude::show;
use crate::log_err::ResultExt as _;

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
/// Requests to show a file a second, after a burst of [`SHOW_BURST`]; more
/// are refused.
pub const SHOWS_PER_SEC: f64 = 1.0;
pub const SHOW_BURST: f64 = 3.0;
/// How long the app may take to answer a request.
pub const ANSWER_DEADLINE: Duration = Duration::from_secs(4);
/// Events waiting for the UI; more are dropped.
pub const CHANNEL_CAPACITY: usize = 64;
/// After an accept error (out of file descriptors), the accept loop
/// waits this long before trying again.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);

/// What a peer sent.
pub enum Incoming {
    Event(NotifyEvent),
    Show(Asked),
}

impl Incoming {
    fn parse(line: &str) -> Option<(Incoming, Option<Receiver<Reply>>)> {
        if let Some(request) = Request::parse(line) {
            let (asked, answer) = Asked::new(request);
            return Some((Incoming::Show(asked), Some(answer)));
        }
        parse_event_line(line).map(|event| (Incoming::Event(event), None))
    }
}

/// A request whose sender waits for the answer.
pub struct Asked {
    pub request: Request,
    reply: SyncSender<Reply>,
}

impl Asked {
    /// With the end the answer arrives at.
    pub fn new(request: Request) -> (Asked, Receiver<Reply>) {
        let (reply, answer) = sync_channel(1);
        (Asked { request, reply }, answer)
    }

    /// Nobody may be waiting any more.
    pub fn answer(self, reply: Reply) {
        self.reply.try_send(reply).ok();
    }
}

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

/// How long apart the two liveness probes of an existing socket are.
const PROBE_GAP: Duration = Duration::from_millis(50);

/// Whether nobody listens at the socket `path`: only a refused connection,
/// twice [`PROBE_GAP`] apart, counts as dead. Any other error (no access,
/// a full backlog that does not refuse, a timeout) is an error, never a
/// reason to remove the file.
fn socket_is_dead(path: &Path) -> Result<bool, std::io::Error> {
    for probe in 0..2 {
        match UnixStream::connect(path) {
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
                if probe == 0 {
                    std::thread::sleep(PROBE_GAP);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// Makes `path` free to bind: nothing there is
/// fine; a socket owned by the folder's owner that refuses connections
/// ([`socket_is_dead`]) is removed; a live socket is
/// [`ClearError::AlreadyListening`]; a symlink, any other file, someone
/// else's socket or a probe that fails any other way is refused and left
/// alone.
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
    match socket_is_dead(path) {
        Ok(true) => std::fs::remove_file(path).map_err(ClearError::Io),
        Ok(false) => Err(ClearError::AlreadyListening),
        Err(e) => Err(ClearError::Io(e)),
    }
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

/// `O_NOFOLLOW` from `<fcntl.h>`: the lock file is never opened through
/// a symlink.
#[cfg(target_vendor = "apple")]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(not(target_vendor = "apple"))]
const O_NOFOLLOW: i32 = 0o400000;

/// The lock beside the socket, given back on drop.
struct StartLock(std::fs::File);

impl Drop for StartLock {
    /// Closing the file is not enough: a program started at the same
    /// moment can hold a copy of it, and the lock lasts until the last
    /// copy is closed. Unlocking frees it for all of them.
    fn drop(&mut self) {
        self.0.unlock().log_err();
    }
}

/// Takes an exclusive lock on `<path>.lock` (made 0600, never through a
/// symlink), held while the returned guard lives. Another holder (a second
/// Kimbo starting at the same moment) is an error: this one yields.
fn lock_beside(path: &Path) -> anyhow::Result<StartLock> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let lock_path = PathBuf::from(name);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW)
        .open(&lock_path)
        .with_context(|| format!("opening {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(StartLock(file)),
        Err(std::fs::TryLockError::WouldBlock) => {
            log::info!("notify socket: another Kimbo is starting; this one gets no events");
            bail!(ClearError::AlreadyListening)
        }
        Err(std::fs::TryLockError::Error(e)) => {
            Err(anyhow::Error::from(e).context(format!("locking {}", lock_path.display())))
        }
    }
}

/// A token bucket: `per_sec` a second, after a burst.
struct Rate {
    per_sec: f64,
    burst: f64,
    tokens: f64,
    at: Instant,
}

impl Rate {
    fn new(per_sec: f64, burst: f64, now: Instant) -> Self {
        Rate {
            per_sec,
            burst,
            tokens: burst,
            at: now,
        }
    }

    fn take(&mut self) -> bool {
        self.take_at(Instant::now())
    }

    fn take_at(&mut self, now: Instant) -> bool {
        let refill = now.saturating_duration_since(self.at).as_secs_f64() * self.per_sec;
        self.tokens = (self.tokens + refill).min(self.burst);
        self.at = self.at.max(now);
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
        sink: async_channel::Sender<Incoming>,
    ) -> anyhow::Result<NotifyListener> {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow!("{} has no folder", path.display()))?;
        prepare_dir(dir)?;
        // Two Kimbos starting at once must not unlink each other's socket:
        // the clear and the bind happen under a lock on a file beside it.
        let _lock = lock_beside(&path)?;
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
        let bound = std::fs::symlink_metadata(&path)
            .with_context(|| format!("reading {} after the bind", path.display()))?;
        let id = (bound.dev(), bound.ino());
        // Any failure from here on removes the file this bound, and only
        // that file.
        let cleanup = |e: anyhow::Error| -> anyhow::Error {
            let ours = std::fs::symlink_metadata(&path)
                .is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == id);
            if ours {
                std::fs::remove_file(&path).ok();
            }
            e
        };
        let checked = (|| -> anyhow::Result<()> {
            #[cfg(test)]
            if tests::FAIL_AFTER_BIND.load(Ordering::SeqCst) {
                bail!("test: fail after bind");
            }
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            let meta = std::fs::symlink_metadata(&path)?;
            let dir_meta = std::fs::symlink_metadata(dir)?;
            if !meta.file_type().is_socket()
                || meta.uid() != dir_meta.uid()
                || (meta.dev(), meta.ino()) != id
            {
                bail!("{} changed under us", path.display());
            }
            Ok(())
        })();
        checked.map_err(cleanup)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("kimbo-notify-socket".into())
            .spawn(move || accept_loop(listener, sink, flag))
            .map_err(|e| cleanup(e.into()))?;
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
            std::fs::remove_file(&self.path).ok();
            if woke {
                if let Some(thread) = thread {
                    thread.join().ok();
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
    sink: async_channel::Sender<Incoming>,
    stop: Arc<AtomicBool>,
) {
    let live = Arc::new(AtomicUsize::new(0));
    let now = Instant::now();
    let rates = Arc::new(Rates {
        events: Mutex::new(Rate::new(EVENTS_PER_SEC, EVENT_BURST, now)),
        shows: Mutex::new(Rate::new(SHOWS_PER_SEC, SHOW_BURST, now)),
    });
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
        // The slot is given back when the guard drops: at the reader's
        // end, on a panic, or here when the thread cannot start.
        let slot = Slot::take(&live);
        let (rates, sink) = (rates.clone(), sink.clone());
        let spawned = std::thread::Builder::new()
            .name("kimbo-notify-peer".into())
            .spawn(move || {
                let _slot = slot;
                #[cfg(test)]
                if tests::PANIC_IN_READER.load(Ordering::SeqCst) {
                    panic!("test: reader panics");
                }
                serve(stream, &rates, &sink);
            });
        if let Err(e) = spawned {
            log::debug!("notify socket: no reader thread: {e}");
        }
    }
}

struct Rates {
    events: Mutex<Rate>,
    shows: Mutex<Rate>,
}

/// One connection: hands what it sent to the UI and, for a request, writes
/// the answer back.
fn serve(mut stream: UnixStream, rates: &Rates, sink: &async_channel::Sender<Incoming>) {
    let Some(line) = read_line(&mut stream) else {
        return;
    };
    let Some((incoming, answer)) = Incoming::parse(&line) else {
        log::debug!("notify socket: a line that is no event was dropped");
        return;
    };
    let rate = match incoming {
        Incoming::Event(_) => &rates.events,
        Incoming::Show(_) => &rates.shows,
    };
    let allowed = rate.lock().map(|mut r| r.take()).unwrap_or(false);
    let sent = allowed && sink.try_send(incoming).is_ok();
    if !sent {
        log::debug!("notify socket: a line was dropped (too many)");
    }
    let Some(answer) = answer else {
        return;
    };
    let reply = if sent {
        answer
            .recv_timeout(ANSWER_DEADLINE)
            .unwrap_or(Reply(Err(Refusal::Failed)))
    } else {
        Reply(Err(Refusal::TooMany))
    };
    // As for the read timeout: refused once the peer has closed, and the
    // write fails at once then.
    stream.set_write_timeout(Some(READ_DEADLINE)).ok();
    stream
        .write_all(format!("{}\n", reply.line()).as_bytes())
        .ok();
}

/// One of the [`MAX_CONNECTIONS`] reader slots, given back on drop.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(live: &Arc<AtomicUsize>) -> Slot {
        live.fetch_add(1, Ordering::SeqCst);
        Slot(live.clone())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Reads one line (one event per connection, as the sidecar writes it)
/// within [`READ_DEADLINE`]; `None` for a line over [`MAX_LINE`], one
/// that is not UTF-8, or no line in time.
fn read_line(stream: &mut UnixStream) -> Option<String> {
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
        stream.set_read_timeout(Some(left)).ok();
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
    // EOF without a newline still counts as the line.
    let end = line_end.unwrap_or(buf.len());
    if end > MAX_LINE {
        return None;
    }
    buf.truncate(end);
    String::from_utf8(buf).ok()
}

/// The app's listener while it runs.
#[derive(Default)]
struct NotifySocket {
    listener: Option<NotifyListener>,
    /// How many times [`start`] ran; each start's number.
    starts: u64,
    /// The start whose bind may still become the listener; `None` after
    /// [`stop`].
    live: Option<u64>,
}

impl Global for NotifySocket {}

/// Binds the socket in the app's Claude home ([`crate::claude::env`]) and
/// drains what arrives on the UI thread, events into [`deliver`]. The bind (folder
/// checks, the lock beside the socket, probing a stale one) runs on the
/// background executor, never on the UI thread. Without a home, or when
/// the socket cannot be bound safely, logs and does nothing. A [`stop`]
/// before the bind finished drops the new listener at once (its socket
/// goes with it).
pub fn start(cx: &mut App) {
    let Some(home) = crate::claude::env(cx).home.clone() else {
        return;
    };
    let path = socket_path(home.home());
    let socket = cx.default_global::<NotifySocket>();
    socket.starts += 1;
    let token = socket.starts;
    socket.live = Some(token);
    if token == 1 {
        cx.on_app_quit(|cx| {
            stop(cx);
            async {}
        })
        .detach();
    }
    let (tx, rx) = async_channel::bounded(CHANNEL_CAPACITY);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let bound = cx
            .background_executor()
            .spawn(async move { NotifyListener::spawn(path, tx) })
            .await;
        let listener = match bound {
            Ok(l) => l,
            Err(e) => {
                log::warn!("notify socket not started: {e:#}");
                return;
            }
        };
        let late = cx.update(|cx| {
            let socket = cx.default_global::<NotifySocket>();
            if socket.live == Some(token) {
                socket.listener = Some(listener);
                None
            } else {
                Some(listener)
            }
        });
        if late.is_some() {
            // Stopped (or started again) meanwhile: this one goes.
            drop(late);
            return;
        }
        while let Ok(ev) = rx.recv().await {
            cx.update(|cx| match ev {
                Incoming::Event(event) => deliver(cx, event),
                Incoming::Show(asked) => show::answer(asked, cx),
            });
        }
    })
    .detach();
}

/// Stops listening and removes the socket (Quit, the restart into an
/// update, the app's end). Again does nothing.
pub fn stop(cx: &mut App) {
    if let Some(socket) = cx.try_global::<NotifySocket>() {
        if socket.live.is_some() || socket.listener.is_some() {
            let socket = cx.global_mut::<NotifySocket>();
            socket.live = None;
            socket.listener = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test hook: the next bind fails right after the socket file exists.
    pub(super) static FAIL_AFTER_BIND: AtomicBool = AtomicBool::new(false);
    /// Test hook: every reader thread panics before it reads.
    pub(super) static PANIC_IN_READER: AtomicBool = AtomicBool::new(false);
    /// The tests here that set a hook run one at a time.
    static HOOKS: Mutex<()> = Mutex::new(());

    struct Home(PathBuf);

    impl Home {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("kxu-{tag}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            Home(dir)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn line(session: &str) -> String {
        format!("{{\"session_id\":\"{session}\",\"kind\":\"stop\",\"ts\":1,\"message\":null}}\n")
    }

    fn send(path: &Path, bytes: &[u8]) {
        use std::io::Write as _;
        if let Ok(mut s) = UnixStream::connect(path) {
            s.write_all(bytes).ok();
        }
    }

    /// A program started at the same moment holds a copy of the open lock
    /// file until it runs; the cloned handle stands in for that copy.
    #[test]
    fn the_start_lock_is_free_again_while_a_copy_of_its_file_is_open() {
        let home = Home::new("lock");
        let path = home.0.join("notify.sock");
        let lock = lock_beside(&path).unwrap();
        let _copy = lock.0.try_clone().unwrap();
        assert!(lock_beside(&path).is_err(), "held while the guard lives");
        drop(lock);
        assert!(lock_beside(&path).is_ok(), "free once the guard is gone");
    }

    #[test]
    fn rate_drops_past_the_burst_and_refills() {
        let t0 = Instant::now();
        let mut rate = Rate::new(EVENTS_PER_SEC, EVENT_BURST, t0);
        let burst = EVENT_BURST as usize;
        assert_eq!((0..burst).filter(|_| rate.take_at(t0)).count(), burst);
        assert!(!rate.take_at(t0), "the burst is spent");
        // 10 ms refill 10 events at 1000 a second.
        let later = t0 + Duration::from_millis(10);
        let refilled = (0..100).filter(|_| rate.take_at(later)).count();
        assert_eq!(refilled, (EVENTS_PER_SEC * 0.010).round() as usize);
        // A long pause refills to the burst, not past it.
        let much_later = later + Duration::from_secs(60);
        assert_eq!(
            (0..burst * 2).filter(|_| rate.take_at(much_later)).count(),
            burst
        );
    }

    #[test]
    fn a_failure_after_bind_removes_the_bound_file() {
        let _hooks = HOOKS.lock().unwrap_or_else(|e| e.into_inner());
        let home = Home::new("fab");
        let path = home.0.join(".kimbo").join("notify.sock");
        let (tx, _rx) = async_channel::bounded(4);
        FAIL_AFTER_BIND.store(true, Ordering::SeqCst);
        let got = NotifyListener::spawn(path.clone(), tx);
        FAIL_AFTER_BIND.store(false, Ordering::SeqCst);
        assert!(got.is_err());
        assert!(
            std::fs::symlink_metadata(&path).is_err(),
            "the socket we bound stays behind"
        );
    }

    #[test]
    fn a_panicking_reader_gives_its_slot_back() {
        let _hooks = HOOKS.lock().unwrap_or_else(|e| e.into_inner());
        let home = Home::new("slot");
        let path = home.0.join(".kimbo").join("notify.sock");
        let (tx, rx) = async_channel::bounded(64);
        let _listener = NotifyListener::spawn(path.clone(), tx).unwrap();
        PANIC_IN_READER.store(true, Ordering::SeqCst);
        for i in 0..MAX_CONNECTIONS * 2 {
            send(&path, line(&format!("p{i}")).as_bytes());
        }
        // Every panicking reader has ended.
        std::thread::sleep(Duration::from_millis(300));
        PANIC_IN_READER.store(false, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut got = None;
        while got.is_none() && Instant::now() < deadline {
            send(&path, line("after").as_bytes());
            std::thread::sleep(Duration::from_millis(20));
            while let Ok(incoming) = rx.try_recv() {
                match incoming {
                    Incoming::Event(ev) if ev.session_id == "after" => got = Some(ev),
                    _ => {}
                }
            }
        }
        assert!(
            got.is_some(),
            "the slots leaked: no reader for a valid line"
        );
    }
}
