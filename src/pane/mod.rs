//! A pane: one shell in a PTY, feeding one [`TerminalEngine`].
//!
//! A reader thread per pane reads the PTY and feeds the engine directly (see
//! [`pump`]). Flow control is the PTY itself: the reader holds no queue of
//! its own, so when the engine falls behind the kernel's PTY buffer fills
//! and the program blocks in `write`, instead of output piling up in memory.
//! One hold of the engine lock feeds what one read returned, at most
//! [`READ_CHUNK`] bytes, and the reader releases it fairly: a thread
//! waiting for the engine (the UI in [`Pane::engine`]) gets it next, before
//! the reader feeds again. So during a flood the UI waits at most one
//! feed of [`READ_CHUNK`] bytes (about a millisecond in a release build,
//! some 15 ms in a debug build). The UI learns about new output through
//! the waker ([`Pane::set_waker`]), at most once per [`FRAME_INTERVAL`].
//!
//! The engine's replies to the program (query answers, the mode 2048 size
//! report after a resize, the mode 2031 colour scheme report after a theme
//! change) go to the PTY at the end of every hold of the engine lock that
//! made them, on the reader thread and on the UI thread alike: the reader
//! after each feed, [`EngineGuard`] when it is dropped. None waits for the
//! program's next output.
//!
//! Input (keys, pastes, mouse reports, the engine's replies) never blocks
//! and is never dropped while it fits: what the tty's input queue does not
//! take at once waits in the pane's pending input (any one write whole,
//! then at most [`MAX_PENDING_INPUT`] bytes behind it), and the reader
//! thread writes it as the PTY becomes writable (it polls for that while
//! input waits), in order.

mod pump;

use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use std::io::Write as _;
use std::os::unix::net::UnixStream;

use kimbo_terminal::{PtyKiller, PtyOptions, PtySession};

use crate::engine::{EngineEvent, TerminalEngine};

/// Bytes the reader asks the PTY for at a time. Also the most output fed
/// to the engine in one hold of its lock.
pub const READ_CHUNK: usize = 64 * 1024;
/// How long a bulk read waits for the next chunk before handing over what
/// it has (`read_coalesced`'s settle time).
pub const READ_SETTLE: Duration = Duration::from_millis(2);
/// The waker is called at most once per this interval.
pub const FRAME_INTERVAL: Duration = Duration::from_millis(8);
/// Engine events kept for [`Pane::take_events`]; older ones are dropped
/// once the app stops taking them.
pub const MAX_QUEUED_EVENTS: usize = 1024;
/// The most payload bytes the queued events may hold. Past it the oldest
/// inline images lose their data and become `too_large` (the app prints the
/// fallback), keeping their place in the queue.
pub const MAX_QUEUED_EVENT_BYTES: usize = 64 * 1024 * 1024;
/// The most input that builds up behind a pending write, for a program
/// that is not reading it. A write into a pane with nothing pending is
/// always taken, whatever its size (a large paste); writes behind it are
/// taken while they add up to at most this, and one that would go past is
/// refused whole, with one warning until the pending input drains.
pub const MAX_PENDING_INPUT: usize = 1024 * 1024;
/// Pending input capacity kept once it has drained.
const KEEP_PENDING_CAPACITY: usize = 64 * 1024;
/// How long `Drop` waits for the reader thread to end.
const DROP_JOIN_WAIT: Duration = Duration::from_secs(2);

/// How to start a pane.
#[derive(Clone, Debug)]
pub struct PaneOptions {
    /// The shell; `$SHELL` or `/bin/zsh` when `None`.
    pub shell: Option<String>,
    /// The working directory; the app's when `None`.
    pub cwd: Option<PathBuf>,
    /// An argv to run before the interactive shell, as
    /// [`PtySession::new`] runs it.
    pub command: Option<Vec<String>>,
    /// As [`PtyOptions::command_interactive`].
    pub command_interactive: bool,
    /// Variables set in the shell's environment on top of the app's.
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    /// Cell size in pixels, for the engine's size reports.
    pub cell_px: (u16, u16),
    /// History the engine keeps. The caller creates the engine with it
    /// ([`PaneOptions::create_engine`]).
    pub scrollback_lines: usize,
    /// Bytes fed to the engine before the shell starts (a restored pane's
    /// scrollback, made safe by `session::restore::replay_bytes`). What
    /// the engine answers or raises while reading them is dropped: no
    /// reply reaches the shell and no event the app.
    pub preload: Option<Vec<u8>>,
}

impl Default for PaneOptions {
    fn default() -> Self {
        PaneOptions {
            shell: None,
            cwd: None,
            command: None,
            command_interactive: false,
            env: Vec::new(),
            cols: 80,
            rows: 24,
            cell_px: (8, 16),
            scrollback_lines: kimbo_config::config::ScrollbackConfig::default().lines,
            preload: None,
        }
    }
}

impl PaneOptions {
    /// A new engine with these options' size and scrollback.
    pub fn create_engine(&self) -> Box<dyn TerminalEngine> {
        crate::engine::new_engine(self.cols, self.rows, self.scrollback_lines)
    }
}

/// Whether the pane's shell still runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaneState {
    Running,
    /// The shell exited, and all its output has been fed. The exit code, or
    /// 128 plus the signal for a shell ended by a signal; `None` when the
    /// status could not be read.
    Exited(Option<i32>),
}

type Waker = Box<dyn Fn() + Send>;

/// Input the PTY did not take yet, oldest first.
#[derive(Default)]
struct PendingInput {
    bytes: VecDeque<u8>,
    /// Bytes at the front of `bytes` left from the write that found
    /// nothing pending (taken whole, whatever its size). The cap counts
    /// only what waits behind them.
    head: usize,
    /// A write was refused since the input last drained (warned once).
    overflowed: bool,
}

/// What the pane and its reader thread share.
struct Shared {
    input: Mutex<PendingInput>,
    /// A `parking_lot` mutex for `unlock_fair`: std's mutex is not fair,
    /// and a reader that relocks at once after each feed would starve a
    /// waiting UI thread during a flood.
    engine: parking_lot::Mutex<Box<dyn TerminalEngine>>,
    state: Mutex<PaneState>,
    bytes_fed: AtomicU64,
    /// Bumped by the reader once per chunk of output fed, under the engine
    /// lock ([`PaneHandle::output_seq`]).
    output_seq: AtomicU64,
    waker: Mutex<Option<Waker>>,
    events: Mutex<VecDeque<EngineEvent>>,
    /// Set by `Drop`: the reader stops at its next wakeup.
    stop: AtomicBool,
    /// The reader polls this together with the PTY; `Drop` writes to its
    /// peer so the reader wakes at once, whatever the PTY does, and so
    /// does a write that leaves input pending.
    wake_rx: UnixStream,
    /// Set by the reader thread as its last act, also on a panic.
    reader_done: Arc<AtomicBool>,
}

fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere must not take the pane down with it: the data
    // behind these locks stays consistent between calls.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One shell in a PTY and the engine it feeds.
pub struct Pane {
    shared: Arc<Shared>,
    pty: Arc<Mutex<PtySession>>,
    /// Kills the shell without the PTY lock, which a writer may hold.
    killer: PtyKiller,
    wake_tx: Arc<UnixStream>,
    reader: Option<JoinHandle<()>>,
    pid: u32,
    /// The folder the shell was started in, resolved; `None` when it
    /// inherits the app's or the folder does not exist.
    start_cwd: Option<PathBuf>,
}

/// Tells whether a pane's reader thread has ended, also after the pane is
/// gone.
#[derive(Clone, Debug)]
pub struct ReaderProbe(Arc<AtomicBool>);

impl ReaderProbe {
    pub fn finished(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Claude Code draws images with kitty graphics only in a terminal whose
/// XTVERSION reply names kitty or Ghostty, or when this variable is `1`
/// (its own setting for terminals off that list). Kimbo sets it rather
/// than answer XTVERSION as another terminal.
pub const CLAUDE_IMAGES_ENV: &str = "CLAUDE_CODE_FORCE_TERMINAL_IMAGES";

/// With this variable `1` (and the fullscreen renderer), Claude Code also
/// shows a thumbnail of each image it reads, in Ghostty and kitty alike.
/// Without it, images stay a `Read image` line in any terminal.
pub const CLAUDE_THUMBNAILS_ENV: &str = "CLAUDE_CODE_IMAGE_THUMBNAILS";

/// The variables [`add_image_env`] sets.
pub const CLAUDE_IMAGE_ENVS: [&str; 2] = [CLAUDE_IMAGES_ENV, CLAUDE_THUMBNAILS_ENV];

/// Sets each of [`CLAUDE_IMAGE_ENVS`] to `1` in a shell's `env` when the
/// engine draws kitty graphics, unless the app's environment
/// (`inherited`) or `env` already has it: a value the user set wins.
pub fn add_image_env(
    env: &mut Vec<(String, String)>,
    kitty_graphics: bool,
    inherited: impl Fn(&str) -> bool,
) {
    if !kitty_graphics {
        return;
    }
    for name in CLAUDE_IMAGE_ENVS {
        if !inherited(name) && !env.iter().any(|(k, _)| k == name) {
            env.push((name.into(), "1".into()));
        }
    }
}

impl Pane {
    /// Start the shell and the reader thread. The engine is resized to the
    /// options' size and cell size before it sees any output.
    pub fn spawn(
        mut engine: Box<dyn TerminalEngine>,
        mut opts: PaneOptions,
    ) -> anyhow::Result<Pane> {
        engine.resize(opts.cols, opts.rows, opts.cell_px);
        if let Some(bytes) = opts.preload.take() {
            engine.feed(&bytes);
            // Replies to queries and events from the replay go nowhere:
            // there is no shell yet, and the app must not act on them.
            drop(engine.take_pty_output());
            let mut events = Vec::new();
            engine.drain_events(&mut events);
            drop(events);
        }
        let start_cwd = opts
            .cwd
            .as_ref()
            .and_then(|dir| std::fs::canonicalize(dir).ok())
            .filter(|dir| dir.is_dir());
        add_image_env(
            &mut opts.env,
            engine.capabilities().kitty_graphics,
            |name| std::env::var_os(name).is_some(),
        );
        // Replaces an inherited value: that is another terminal's version.
        opts.env.push((
            "TERM_PROGRAM_VERSION".into(),
            crate::version::current().version,
        ));
        let pty = PtySession::with_options(PtyOptions {
            shell: opts.shell,
            working_directory: opts.cwd,
            command: opts.command,
            command_interactive: opts.command_interactive,
            env: opts.env,
            size: Some((opts.cols, opts.rows)),
        })?;
        let fd = pty.master_raw_fd();
        let pid = pty.pid();
        let killer = pty.killer();
        let (wake_tx, wake_rx) = UnixStream::pair()?;
        wake_tx.set_nonblocking(true)?;
        wake_rx.set_nonblocking(true)?;
        let pty = Arc::new(Mutex::new(pty));
        let shared = Arc::new(Shared {
            input: Mutex::new(PendingInput::default()),
            engine: parking_lot::Mutex::new(engine),
            state: Mutex::new(PaneState::Running),
            bytes_fed: AtomicU64::new(0),
            output_seq: AtomicU64::new(0),
            waker: Mutex::new(None),
            events: Mutex::new(VecDeque::new()),
            stop: AtomicBool::new(false),
            wake_rx,
            reader_done: Arc::new(AtomicBool::new(false)),
        });
        let reader = {
            let shared = shared.clone();
            let pty = pty.clone();
            std::thread::Builder::new()
                .name(format!("pane-reader-{pid}"))
                .spawn(move || pump::run(&shared, &pty, fd))?
        };
        Ok(Pane {
            shared,
            pty,
            killer,
            wake_tx: Arc::new(wake_tx),
            reader: Some(reader),
            pid,
            start_cwd,
        })
    }

    /// The engine, locked. Hold it briefly: the reader thread waits for it.
    ///
    /// Any engine call may make replies for the program (a resize sends
    /// the mode 2048 report, a theme change the mode 2031 report). The
    /// guard sends them to the PTY when it is dropped, still under the
    /// engine lock, so they go out at once and in order with the reader's.
    pub fn engine(&self) -> EngineGuard<'_> {
        EngineGuard {
            guard: Some(self.shared.engine.lock()),
            pane: self,
        }
    }

    /// Send bytes to the program (keys, pastes, mouse reports). Never
    /// blocks: what the tty's input queue does not take now waits in the
    /// pane and is written, in order, as the program reads. A write is
    /// always taken when nothing is pending. Returns `false` when the
    /// input waiting behind a pending write would go past
    /// [`MAX_PENDING_INPUT`] with these bytes: then none of them is sent (a
    /// paste is refused whole, never cut), and the pane warns once until
    /// its pending input drains.
    pub fn write(&self, bytes: &[u8]) -> bool {
        match queue_input(&self.shared, &self.pty, bytes) {
            Queued::Refused => false,
            Queued::Written => true,
            Queued::Pending => {
                // The reader may be asleep polling for output only.
                (&*self.wake_tx).write_all(&[1]).ok();
                true
            }
        }
    }

    /// Input written by the app that the program has not read yet.
    pub fn pending_input(&self) -> usize {
        lock(&self.shared.input).bytes.len()
    }

    /// Resize the engine and the PTY together. The engine lock is held
    /// across both, so no output is fed between the two. A program that
    /// asked for size reports (mode 2048) gets one after the PTY's size
    /// changed.
    pub fn resize(&self, cols: u16, rows: u16, cell_px: (u16, u16)) {
        let mut engine = self.engine();
        engine.resize(cols, rows, cell_px);
        lock(&self.pty).resize(cols, rows);
    }

    pub fn state(&self) -> PaneState {
        *lock(&self.shared.state)
    }

    /// Called on the reader thread after new output, at most once per
    /// [`FRAME_INTERVAL`], and once more after the last output of a burst
    /// and when the pane ends. It must not block. It is called with no lock
    /// of the pane held, so it may lock the engine or set a new waker.
    pub fn set_waker(&self, f: Box<dyn Fn() + Send>) {
        *lock(&self.shared.waker) = Some(f);
    }

    pub fn bytes_fed(&self) -> u64 {
        self.shared.bytes_fed.load(Ordering::Relaxed)
    }

    /// Move the engine events raised since the last call into `out`,
    /// oldest first. At most [`MAX_QUEUED_EVENTS`] wait here: beyond that the
    /// oldest are dropped, which under a flood can lose bells and
    /// notifications (accepted: the app is not keeping up with them anyway).
    /// Only the newest clipboard write of each kind is kept, since a later
    /// one replaces an earlier one.
    pub fn take_events(&self, out: &mut Vec<EngineEvent>) {
        out.extend(lock(&self.shared.events).drain(..));
    }

    /// Bytes the pane itself holds besides the engine: the reader's buffer
    /// and the events waiting for [`Pane::take_events`]. Output is never
    /// queued; it stays in the kernel's PTY buffer until the engine takes
    /// it.
    pub fn queued_bytes(&self) -> usize {
        let input = lock(&self.shared.input).bytes.capacity();
        let events = lock(&self.shared.events);
        let payload: usize = events.iter().map(event_bytes).sum();
        READ_CHUNK + input + events.len() * std::mem::size_of::<EngineEvent>() + payload
    }

    /// The reader thread has ended (the shell exited, or the pane is being
    /// dropped).
    pub fn reader_finished(&self) -> bool {
        self.shared.reader_done.load(Ordering::SeqCst)
    }

    /// A handle that answers [`Pane::reader_finished`] after the pane is
    /// dropped.
    pub fn reader_probe(&self) -> ReaderProbe {
        ReaderProbe(self.shared.reader_done.clone())
    }

    /// Ends the shell's whole process tree now (SIGHUP, then SIGKILL),
    /// as dropping the pane does.
    pub fn kill_tree(&self) {
        self.killer.kill_tree();
    }

    /// A handle that ends the shell's process tree ([`Pane::kill_tree`])
    /// and may outlive the pane (Quit collects them before it saves).
    pub fn killer(&self) -> PtyKiller {
        self.killer.clone()
    }

    /// A handle on the pane's engine and output counter that other threads
    /// may hold (the session saver serialises through it). It keeps the
    /// engine alive after the pane is gone.
    pub fn handle(&self) -> PaneHandle {
        PaneHandle {
            shared: self.shared.clone(),
            pty: self.pty.clone(),
            wake_tx: self.wake_tx.clone(),
        }
    }

    /// A handle that asks whether a program runs in the foreground
    /// ([`BusyProbe::is_busy`]); other threads may hold it, so the check
    /// can run off the UI thread.
    pub fn busy_probe(&self) -> BusyProbe {
        BusyProbe(Arc::downgrade(&self.pty), self.shared.reader_done.clone())
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The shell's working folder, asked of the OS (`proc_pidinfo` on
    /// macOS); `None` once it has exited or when the OS does not say. A
    /// program that changes folder without the shell (OSC 7 only) is not
    /// seen. Takes the PTY lock briefly: writers hold it only for a
    /// non-blocking write.
    ///
    /// Until the shell has printed anything this is the launch folder (when
    /// one was given): the child `chdir`s there only after `forkpty`
    /// returns, so until then the OS reports the app's own folder, which a
    /// session save or a new tab would otherwise take for the shell's. Any
    /// output comes after `execve`, so after the `chdir`.
    pub fn cwd(&self) -> Option<PathBuf> {
        shell_cwd(self.start_cwd.as_ref(), self.bytes_fed() > 0, || {
            lock(&self.pty).cwd()
        })
    }

    /// The shell's folder right after [`Pane::spawn`]. The child changes to
    /// its launch folder after `forkpty` returns, so asking the OS at once
    /// can still give the app's own folder: this is the launch folder when
    /// one was given (and exists), else [`Pane::cwd`], which is then the
    /// folder the shell inherits.
    pub fn start_cwd(&self) -> Option<PathBuf> {
        self.start_cwd.clone().or_else(|| self.cwd())
    }
}

/// [`Pane::cwd`]: the launch folder `start` while the shell has not
/// `spoken` (it may not have changed to it yet), else what `ask` (the OS)
/// says.
fn shell_cwd(
    start: Option<&PathBuf>,
    spoken: bool,
    ask: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    match start {
        Some(dir) if !spoken => Some(dir.clone()),
        _ => ask(),
    }
}

/// Asks a pane's PTY whether a program other than the shell has the
/// foreground ([`Pane::busy_probe`]). It does not keep the PTY alive.
/// A pane whose output has ended (every process let go of the terminal,
/// "[Process exited]") is never busy: on macOS `tcgetpgrp` then answers a
/// group that is not the shell's.
#[derive(Clone)]
pub struct BusyProbe(std::sync::Weak<Mutex<PtySession>>, Arc<AtomicBool>);

impl BusyProbe {
    /// [`BusyProbe::is_busy`] without waiting: `None` when the PTY lock is
    /// taken right now. One `tcgetpgrp`, so the UI thread may ask.
    pub fn try_now(&self) -> Option<bool> {
        if self.1.load(Ordering::SeqCst) {
            return Some(false);
        }
        let Some(pty) = self.0.upgrade() else {
            return Some(false);
        };
        let busy = match pty.try_lock() {
            Ok(guard) => Some(guard.is_busy()),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner().is_busy()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        busy
    }

    /// The shell waits on a foreground job (`tcgetpgrp` on the PTY is
    /// not the shell's group). False once the pane is gone, and when the
    /// PTY lock stays taken until `deadline`: the check never waits
    /// longer than that.
    pub fn is_busy(&self, deadline: Instant) -> bool {
        if self.1.load(Ordering::SeqCst) {
            return false;
        }
        let Some(pty) = self.0.upgrade() else {
            return false;
        };
        loop {
            match pty.try_lock() {
                Ok(guard) => return guard.is_busy(),
                Err(std::sync::TryLockError::Poisoned(e)) => return e.into_inner().is_busy(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }
}

/// A pane's engine and output counter, shareable across threads
/// ([`Pane::handle`]).
#[derive(Clone)]
pub struct PaneHandle {
    shared: Arc<Shared>,
    pty: Arc<Mutex<PtySession>>,
    wake_tx: Arc<UnixStream>,
}

/// Tells whether a pane's engine and PTY are still held by anyone
/// ([`PaneHandle::probe`]), without holding them.
#[derive(Clone)]
pub struct EngineProbe {
    shared: std::sync::Weak<Shared>,
    pty: std::sync::Weak<Mutex<PtySession>>,
}

impl EngineProbe {
    /// Something (the pane, a handle) still holds the engine or the PTY.
    pub fn alive(&self) -> bool {
        self.shared.strong_count() > 0 || self.pty.strong_count() > 0
    }
}

impl PaneHandle {
    /// A probe that does not keep the engine or the PTY alive.
    pub fn probe(&self) -> EngineProbe {
        EngineProbe {
            shared: Arc::downgrade(&self.shared),
            pty: Arc::downgrade(&self.pty),
        }
    }

    /// Test seam: as if the reader fed a chunk of output.
    #[cfg(test)]
    pub(crate) fn bump_output_seq(&self) {
        self.shared.output_seq.fetch_add(1, Ordering::SeqCst);
    }

    /// Bumped by the reader on every chunk of output it feeds: a pane whose
    /// number did not change since its last saved file has nothing new.
    pub fn output_seq(&self) -> u64 {
        self.shared.output_seq.load(Ordering::SeqCst)
    }

    /// Frees what reading the whole history left decoded, see
    /// [`TerminalEngine::drop_decoded`].
    pub fn drop_decoded(&self) {
        self.shared.engine.lock().drop_decoded();
    }

    /// Runs `f` with the engine locked, for one call only. Replies the
    /// engine made meanwhile go to the program, as [`EngineGuard`] does.
    pub fn with_engine<R>(&self, f: impl FnOnce(&dyn TerminalEngine) -> R) -> R {
        let mut engine = self.shared.engine.lock();
        let out = f(&**engine);
        let queued = queue_engine_replies(&self.shared, &self.pty, &mut **engine);
        parking_lot::MutexGuard::unlock_fair(engine);
        if matches!(queued, Queued::Pending) {
            (&*self.wake_tx).write_all(&[1]).ok();
        }
        out
    }
}

/// The locked engine ([`Pane::engine`]). Dropping it sends the replies the
/// engine made meanwhile to the program, then unlocks.
pub struct EngineGuard<'a> {
    /// `None` only inside `drop`.
    guard: Option<parking_lot::MutexGuard<'a, Box<dyn TerminalEngine>>>,
    pane: &'a Pane,
}

impl Deref for EngineGuard<'_> {
    type Target = Box<dyn TerminalEngine>;

    fn deref(&self) -> &Self::Target {
        self.guard
            .as_ref()
            .expect("engine guard is live until dropped")
    }
}

impl DerefMut for EngineGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.guard
            .as_mut()
            .expect("engine guard is live until dropped")
    }
}

impl Drop for EngineGuard<'_> {
    fn drop(&mut self) {
        let Some(mut engine) = self.guard.take() else {
            return;
        };
        // Lock order: engine, pending input, PTY (as the reader's feed).
        let queued = queue_engine_replies(&self.pane.shared, &self.pane.pty, &mut **engine);
        drop(engine);
        if matches!(queued, Queued::Pending) {
            // The reader may be asleep polling for output only.
            (&*self.pane.wake_tx).write_all(&[1]).ok();
        }
    }
}

/// Sends the replies `engine` holds to the program. Called with the engine
/// locked, after every hold that may have made some, so a reply never
/// waits for the program's next output and replies keep their order.
fn queue_engine_replies(
    shared: &Shared,
    pty: &Mutex<PtySession>,
    engine: &mut dyn TerminalEngine,
) -> Queued {
    let replies = engine.take_pty_output();
    // In order after any pending input; the next poll writes what the PTY
    // does not take now. If the input queue is full (MAX_PENDING_INPUT
    // behind a paste the program is not reading) the reply is dropped,
    // with the pane's one warning.
    queue_input(shared, pty, &replies)
}

/// What [`queue_input`] did with a write.
enum Queued {
    /// All of it went to the PTY.
    Written,
    /// Some or all of it waits for the PTY to become writable.
    Pending,
    /// It did not fit in the pending input: none of it was sent.
    Refused,
}

/// Writes `bytes` to the PTY, keeping what it does not take now after any
/// input already pending. Never blocks. Lock order: pending input, then
/// the PTY.
fn queue_input(shared: &Shared, pty: &Mutex<PtySession>, bytes: &[u8]) -> Queued {
    if bytes.is_empty() {
        return Queued::Written;
    }
    let mut pending = lock(&shared.input);
    // A write of any size is taken when nothing is pending (one paste
    // is held whole, however large); the cap limits only what builds up
    // behind input already waiting. Checked before anything is written,
    // so a refused write sends no byte.
    let behind = pending.bytes.len() - pending.head;
    if !pending.bytes.is_empty() && behind + bytes.len() > MAX_PENDING_INPUT {
        if !pending.overflowed {
            pending.overflowed = true;
            log::warn!(
                "pane: {} bytes of input refused: {} bytes already wait behind a write the program is not reading, at most {} may",
                bytes.len(),
                behind,
                MAX_PENDING_INPUT
            );
        }
        return Queued::Refused;
    }
    let mut rest = bytes;
    let head = pending.bytes.is_empty();
    if head {
        match lock(pty).try_write(bytes) {
            Ok(n) => rest = &bytes[n.min(bytes.len())..],
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => {
                // The program is gone (EIO); the reader ends the pane.
                log::debug!("pane: input not written: {e}");
                return Queued::Written;
            }
        }
        if rest.is_empty() {
            return Queued::Written;
        }
    }
    if head {
        pending.head = rest.len();
    }
    pending.bytes.extend(rest);
    Queued::Pending
}

/// Writes pending input while the PTY takes it. Called by the reader
/// thread when the PTY is writable.
fn flush_input(shared: &Shared, pty: &Mutex<PtySession>) {
    let mut pending = lock(&shared.input);
    while !pending.bytes.is_empty() {
        let written = {
            let (front, _) = pending.bytes.as_slices();
            lock(pty).try_write(front)
        };
        match written {
            Ok(0) => break,
            Ok(n) => {
                pending.bytes.drain(..n);
                pending.head = pending.head.saturating_sub(n);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => {
                log::debug!("pane: pending input dropped: {e}");
                pending.bytes.clear();
                pending.head = 0;
            }
        }
    }
    if pending.bytes.is_empty() {
        pending.overflowed = false;
        if pending.bytes.capacity() > KEEP_PENDING_CAPACITY {
            pending.bytes.shrink_to(KEEP_PENDING_CAPACITY);
        }
    }
}

pub(super) fn event_bytes(ev: &EngineEvent) -> usize {
    match ev {
        EngineEvent::Title(s) | EngineEvent::Cwd(s) => s.len(),
        EngineEvent::Clipboard { data, .. } => data.len(),
        EngineEvent::Notification { title, body } => title.len() + body.len(),
        EngineEvent::InlineImage(img, _) => img.args.len() + img.data.len(),
        EngineEvent::ImagesCleared(tokens) => tokens.len() * std::mem::size_of::<u64>(),
        // At most a sequence of 4 KiB; the count limit holds them.
        EngineEvent::ProgramStatus(_)
        | EngineEvent::Bell
        | EngineEvent::ColorsChanged
        | EngineEvent::RenderHold(_)
        | EngineEvent::Command(_) => 0,
    }
}

impl Drop for Pane {
    /// Ends the shell's whole process tree and waits a bounded time for the
    /// reader thread. The reader is woken through its wake pipe, so it ends
    /// at once even if some process keeps the PTY open. Nothing here waits
    /// for the PTY lock.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        (&*self.wake_tx).write_all(&[1]).ok();
        self.killer.kill_tree();
        let Some(reader) = self.reader.take() else {
            return;
        };
        let deadline = Instant::now() + DROP_JOIN_WAIT;
        while !reader.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        if reader.is_finished() {
            reader.join().ok();
        } else {
            // It keeps its own reference to the PTY, so the fd it reads
            // stays open until it ends.
            log::error!(
                "pane {}: reader thread still running {:?} after drop",
                self.pid,
                DROP_JOIN_WAIT
            );
        }
    }
}

#[cfg(test)]
mod cwd_tests {
    use super::*;

    #[test]
    fn launch_folder_until_the_shell_speaks_then_the_os() {
        let start = PathBuf::from("/launch");
        let app = || Some(PathBuf::from("/app-folder"));
        // Before any output the child may not have changed folder yet.
        assert_eq!(shell_cwd(Some(&start), false, app), Some(start.clone()));
        // After output the OS is right (the user may have cd'd).
        assert_eq!(shell_cwd(Some(&start), true, app), app());
        // No launch folder: the shell inherits the app's, so the OS is right.
        assert_eq!(shell_cwd(None, false, app), app());
    }
}

#[cfg(test)]
mod image_env_tests {
    use super::*;

    #[test]
    fn claude_code_images_are_turned_on_only_by_an_engine_that_draws_them() {
        let one = |k: &str| (k.to_string(), "1".to_string());
        let mut env = vec![("A".to_string(), "b".to_string())];
        add_image_env(&mut env, true, |_| false);
        assert!(env.contains(&one(CLAUDE_IMAGES_ENV)));
        assert!(env.contains(&one(CLAUDE_THUMBNAILS_ENV)));

        let mut env = Vec::new();
        add_image_env(&mut env, false, |_| false);
        assert!(env.is_empty(), "an engine without kitty graphics");

        // The user's own value wins, from the app's environment or the
        // pane's, one variable at a time.
        let mut env = Vec::new();
        add_image_env(&mut env, true, |_| true);
        assert!(env.is_empty());
        let mut env = Vec::new();
        add_image_env(&mut env, true, |k| k == CLAUDE_THUMBNAILS_ENV);
        assert_eq!(env, vec![one(CLAUDE_IMAGES_ENV)]);
        let mut env = vec![(CLAUDE_THUMBNAILS_ENV.to_string(), "0".to_string())];
        add_image_env(&mut env, true, |_| false);
        assert_eq!(
            env,
            vec![
                (CLAUDE_THUMBNAILS_ENV.to_string(), "0".to_string()),
                one(CLAUDE_IMAGES_ENV)
            ]
        );
    }
}
