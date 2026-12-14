//! The reader thread: PTY output into the engine, replies back to the PTY,
//! and a coalesced wake for the UI.

use std::io;
use std::os::fd::RawFd;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use std::os::fd::AsRawFd as _;

use std::io::Read as _;

use kimbo_terminal::{read_coalesced_nonblocking, wait_ready_any, PtySession};

use super::{
    flush_input, lock, queue_input, PaneState, Shared, FRAME_INTERVAL, MAX_FEED_PER_LOCK,
    MAX_QUEUED_EVENTS, READ_CHUNK, READ_SETTLE,
};
use crate::engine::EngineEvent;

/// How long the reader sleeps in `poll` with nothing to read. `Drop` wakes
/// it through the wake pipe, so this is only a backstop.
const IDLE_POLL: Duration = Duration::from_secs(60);
/// How long to wait for the shell's exit status after its output ended.
const EXIT_STATUS_WAIT: Duration = Duration::from_secs(2);

/// EIO, the same on macOS and Linux: what a PTY master read returns once
/// the slave side closed.
const EIO: i32 = 5;

/// Sets the reader-done flag when the thread ends, panic or not.
struct DoneGuard<'a>(&'a Shared);

impl Drop for DoneGuard<'_> {
    fn drop(&mut self) {
        self.0.reader_done.store(true, Ordering::SeqCst);
    }
}

/// Calls the waker at most once per frame interval, keeping a wake owed
/// when output arrives sooner.
struct Wake {
    last: Option<Instant>,
    owed: bool,
}

impl Wake {
    /// New output was fed.
    fn output(&mut self, shared: &Shared) {
        if self.last.is_none_or(|t| t.elapsed() >= FRAME_INTERVAL) {
            self.fire(shared);
        } else {
            self.owed = true;
        }
    }

    /// Time left before an owed wake is due; `None` when none is owed.
    fn due_in(&self) -> Option<Duration> {
        if !self.owed {
            return None;
        }
        let since = self.last.map_or(FRAME_INTERVAL, |t| t.elapsed());
        Some(FRAME_INTERVAL.saturating_sub(since))
    }

    /// Fire an owed wake whose time has come.
    fn tick(&mut self, shared: &Shared) {
        if self.due_in() == Some(Duration::ZERO) {
            self.fire(shared);
        }
    }

    fn fire(&mut self, shared: &Shared) {
        self.last = Some(Instant::now());
        self.owed = false;
        // Called outside the waker's lock, so the waker may set a new one.
        let Some(waker) = lock(&shared.waker).take() else {
            return;
        };
        waker();
        let mut slot = lock(&shared.waker);
        // A waker set meanwhile replaces this one.
        if slot.is_none() {
            *slot = Some(waker);
        }
    }
}

pub(super) fn run(shared: &Shared, pty: &Mutex<PtySession>, fd: RawFd) {
    let _done = DoneGuard(shared);
    let mut buf = vec![0u8; READ_CHUNK];
    let mut events = Vec::new();
    let mut wake = Wake {
        last: None,
        owed: false,
    };

    // Read until the program's side of the PTY is gone. Everything the
    // program wrote before it exited is read before the end of stream
    // shows up, so the loop ending means all output is in the engine.
    let wake_fd = shared.wake_rx.as_raw_fd();
    while !shared.stop.load(Ordering::SeqCst) {
        let timeout = wake.due_in().unwrap_or(IDLE_POLL);
        // Waits for the PTY to take input too while some is pending.
        let want_write = !lock(&shared.input).bytes.is_empty();
        let (pty_ready, woken) = match wait_ready_any([(fd, want_write), (wake_fd, false)], timeout)
        {
            Ok([pty_ready, woken]) => (pty_ready, woken.readable),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                log::warn!("pane reader: poll failed: {e}");
                break;
            }
        };
        if woken {
            // Drop (the loop condition sees its stop flag) or a write that
            // left input pending (the next poll waits for writable).
            let mut sink = [0u8; 64];
            while matches!((&shared.wake_rx).read(&mut sink), Ok(n) if n > 0) {}
        }
        if pty_ready.writable {
            flush_input(shared, pty);
        }
        if !pty_ready.readable {
            wake.tick(shared);
            continue;
        }
        // The PTY stays non-blocking throughout: a read that toggled the
        // flag would turn a concurrent `Pane::write` into a blocking one.
        let n = match read_coalesced_nonblocking(fd, &mut buf, READ_SETTLE) {
            // End of stream; macOS reports EIO instead once the slave
            // closes.
            Ok(0) => break,
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) =>
            {
                continue
            }
            Err(e) => {
                if e.raw_os_error() != Some(EIO) {
                    log::warn!("pane reader: read failed: {e}");
                }
                break;
            }
        };
        feed(shared, pty, &buf[..n], &mut events);
        wake.output(shared);
    }

    if shared.stop.load(Ordering::SeqCst) {
        return;
    }
    let code = exit_status(shared, pty);
    *lock(&shared.state) = PaneState::Exited(code);
    wake.fire(shared);
}

/// Feed `bytes`, at most [`MAX_FEED_PER_LOCK`] per hold of the engine lock,
/// then write the engine's replies back and queue its events.
fn feed(shared: &Shared, pty: &Mutex<PtySession>, bytes: &[u8], events: &mut Vec<EngineEvent>) {
    for piece in bytes.chunks(MAX_FEED_PER_LOCK) {
        let replies = {
            let mut engine = lock(&shared.engine);
            engine.feed(piece);
            engine.drain_events(events);
            engine.take_pty_output()
        };
        shared
            .bytes_fed
            .fetch_add(piece.len() as u64, Ordering::Relaxed);
        if !replies.is_empty() {
            // In order after any pending input; the next poll writes what
            // the PTY does not take now. If the input queue is full
            // (MAX_PENDING_INPUT behind a paste the program is not
            // reading) the reply is dropped, with the pane's one warning.
            let _ = queue_input(shared, pty, &replies);
        }
        if !events.is_empty() {
            let mut queue = lock(&shared.events);
            for ev in events.drain(..) {
                if let EngineEvent::Clipboard { kind, .. } = &ev {
                    // The newest clipboard write of a kind replaces the
                    // older ones.
                    queue.retain(
                        |old| !matches!(old, EngineEvent::Clipboard { kind: k, .. } if k == kind),
                    );
                }
                queue.push_back(ev);
            }
            let excess = queue.len().saturating_sub(MAX_QUEUED_EVENTS);
            queue.drain(..excess);
        }
    }
}

/// The shell's exit status, waiting a bounded time for it: the PTY can
/// report end of stream a moment before the shell has fully exited.
fn exit_status(shared: &Shared, pty: &Mutex<PtySession>) -> Option<i32> {
    let deadline = Instant::now() + EXIT_STATUS_WAIT;
    loop {
        if let Some(code) = lock(pty).try_wait() {
            return Some(code);
        }
        if Instant::now() >= deadline || shared.stop.load(Ordering::SeqCst) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
