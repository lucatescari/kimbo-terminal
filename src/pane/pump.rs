//! The reader thread: PTY output into the engine, replies back to the PTY,
//! and a coalesced wake for the UI.

use std::io;
use std::os::fd::RawFd;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use std::os::fd::AsRawFd as _;

use std::io::Read as _;

use kimbo_terminal::{read_coalesced_nonblocking, wait_ready_any, PtySession};

use std::collections::VecDeque;

use super::{
    event_bytes, flush_input, lock, queue_engine_replies, PaneState, Shared, FRAME_INTERVAL,
    MAX_QUEUED_EVENTS, MAX_QUEUED_EVENT_BYTES, READ_CHUNK, READ_SETTLE,
};
use crate::engine::{ClipboardKind, EngineEvent, TerminalEngine};

/// How long the reader sleeps in `poll` with nothing to read. `Drop` wakes
/// it through the wake pipe, so this is only a backstop.
const IDLE_POLL: Duration = Duration::from_secs(60);
/// How long to wait for the shell's exit status after its output ended.
const EXIT_STATUS_WAIT: Duration = Duration::from_secs(2);

/// What a pane shows once its engine failed.
const ENGINE_FAILED: &[u8] =
    b"[Kimbo had an internal error in this pane and ended its program]\r\n";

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
    // When an inline image holding the engine's output must be released.
    let mut hold_due: Option<Instant> = None;
    while !shared.stop.load(Ordering::SeqCst) {
        let hold_in = hold_due.map(|t| t.saturating_duration_since(Instant::now()));
        let timeout = match (wake.due_in(), hold_in) {
            (Some(a), Some(b)) => a.min(b),
            (a, b) => a.or(b).unwrap_or(IDLE_POLL),
        };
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
        if hold_due.is_some_and(|t| t <= Instant::now()) {
            // Nobody measured the image in time (a hidden pane, or no
            // view): release it so queries behind it are answered.
            let Ok(due) = expire_hold(shared, pty, &mut events) else {
                break;
            };
            hold_due = due;
            wake.output(shared);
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
        let Ok(due) = feed(shared, pty, &buf[..n], &mut events) else {
            break;
        };
        hold_due = due;
        wake.output(shared);
    }

    if shared.stop.load(Ordering::SeqCst) {
        return;
    }
    let code = exit_status(shared, pty);
    *lock(&shared.state) = PaneState::Exited(code);
    wake.fire(shared);
}

/// The engine panicked; [`with_engine`] cleaned up after it.
struct EngineFailed;

/// Runs `step` in one hold of the engine lock.
///
/// A panic in it leaves the engine changed halfway, and the UI reads the
/// same engine next. So before the lock is released, a new one that says
/// what happened takes its place, and the program is ended: nobody would
/// read its output any more.
///
/// The lock is released fairly: a thread waiting for it (the UI) gets it
/// before this thread can lock it again for the next read. A plain unlock
/// lets the reader, which relocks within microseconds, win the race again
/// and again during a flood.
fn with_engine<R>(
    shared: &Shared,
    pty: &Mutex<PtySession>,
    step: impl FnOnce(&mut dyn TerminalEngine) -> R,
) -> Result<R, EngineFailed> {
    let mut engine = shared.engine.lock();
    let done = catch_unwind(AssertUnwindSafe(|| step(&mut **engine)));
    if done.is_err() {
        log::error!("pane reader: the engine failed; the pane ends");
        let (cols, rows) = engine.size();
        *engine = crate::engine::new_engine(cols, rows, usize::from(rows));
        engine.feed(ENGINE_FAILED);
    }
    parking_lot::MutexGuard::unlock_fair(engine);
    done.map_err(|_| {
        lock(pty).kill_tree();
        EngineFailed
    })
}

/// Feed `bytes` (one read, at most [`READ_CHUNK`]) in one hold of the
/// engine lock, write the engine's replies back and queue its events.
/// Returns when an inline image now holding the output must be released.
fn feed(
    shared: &Shared,
    pty: &Mutex<PtySession>,
    bytes: &[u8],
    events: &mut Vec<EngineEvent>,
) -> Result<Option<Instant>, EngineFailed> {
    let hold_due = with_engine(shared, pty, |engine| {
        engine.feed(bytes);
        let hold_due = engine.expire_image_hold(Instant::now());
        engine.drain_events(events);
        // Under the engine lock, so replies made on the UI thread (resize,
        // theme) and here reach the program in the order they were made.
        let _ = queue_engine_replies(shared, pty, engine);
        shared.output_seq.fetch_add(1, Ordering::SeqCst);
        hold_due
    })?;
    shared
        .bytes_fed
        .fetch_add(bytes.len() as u64, Ordering::Relaxed);
    queue_events(shared, events);
    Ok(hold_due)
}

/// Release an inline image hold whose time ran out, as [`feed`] does with
/// output. Returns when the next hold, if any, must be released.
fn expire_hold(
    shared: &Shared,
    pty: &Mutex<PtySession>,
    events: &mut Vec<EngineEvent>,
) -> Result<Option<Instant>, EngineFailed> {
    let hold_due = with_engine(shared, pty, |engine| {
        let hold_due = engine.expire_image_hold(Instant::now());
        engine.drain_events(events);
        let _ = queue_engine_replies(shared, pty, engine);
        hold_due
    })?;
    queue_events(shared, events);
    Ok(hold_due)
}

/// Move `events` into the pane's queue, within its count and byte caps.
fn queue_events(shared: &Shared, events: &mut Vec<EngineEvent>) {
    if events.is_empty() {
        return;
    }
    let mut queue = lock(&shared.events);
    merge_events(&mut queue, events, MAX_QUEUED_EVENTS);
    cap_event_bytes(&mut queue, MAX_QUEUED_EVENT_BYTES);
}

/// Append `events` to `queue`: the newest clipboard write of a kind
/// replaces the older ones, and past `max` the oldest events are dropped,
/// command events (OSC 133 marks, a shell can send a flood of them) before
/// any other kind.
/// Image clears are never dropped: every clear in the queue and the batch
/// becomes one `ImagesCleared` with all their tokens, last in the queue and
/// outside the count cap. Last is safe because a token names one image and
/// its clear always comes after the image's event.
///
/// Linear in the batch: one release-all can produce over 100k events, and
/// this runs with the queue's lock held.
fn merge_events(queue: &mut VecDeque<EngineEvent>, events: &mut Vec<EngineEvent>, max: usize) {
    // Walk the batch newest first, keeping at most `max` events and only
    // the newest clipboard write of each kind.
    let mut seen: Vec<ClipboardKind> = Vec::new();
    let mut kept: Vec<EngineEvent> = Vec::with_capacity(events.len().min(2 * max));
    // Command and other events are each kept up to `max`; the trim below
    // drops the commands first.
    let (mut commands, mut others) = (0usize, 0usize);
    let mut cleared: Vec<u64> = Vec::new();
    // Clears already queued, oldest first (the queue holds at most one).
    if queue
        .iter()
        .any(|e| matches!(e, EngineEvent::ImagesCleared(_)))
    {
        queue.retain_mut(|e| match e {
            EngineEvent::ImagesCleared(tokens) => {
                cleared.append(tokens);
                false
            }
            _ => true,
        });
    }
    let first_new_clear = cleared.len();
    for ev in events.drain(..).rev() {
        if let EngineEvent::ImagesCleared(mut tokens) = ev {
            // Gathered newest first; put back in order below.
            tokens.reverse();
            cleared.append(&mut tokens);
            continue;
        }
        let count = if matches!(ev, EngineEvent::Command(_)) {
            &mut commands
        } else {
            &mut others
        };
        if *count == max {
            continue;
        }
        if let EngineEvent::Clipboard { kind, .. } = &ev {
            if seen.contains(kind) {
                continue;
            }
            seen.push(*kind);
        }
        *count += 1;
        kept.push(ev);
    }
    if others == max {
        // The batch alone fills the queue.
        queue.clear();
    } else if !seen.is_empty() {
        queue.retain(
            |old| !matches!(old, EngineEvent::Clipboard { kind, .. } if seen.contains(kind)),
        );
    }
    queue.extend(kept.into_iter().rev());
    let mut excess = queue.len().saturating_sub(max);
    if excess > 0 {
        // The oldest command events go first.
        queue.retain(|e| {
            if excess > 0 && matches!(e, EngineEvent::Command(_)) {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }
    queue.drain(..excess);
    if !cleared.is_empty() {
        cleared[first_new_clear..].reverse();
        queue.push_back(EngineEvent::ImagesCleared(cleared));
    }
}

/// Past `max` payload bytes, the oldest inline images lose their data and
/// become `too_large`, in place, until the queue fits (or no image is left
/// to shrink).
fn cap_event_bytes(queue: &mut VecDeque<EngineEvent>, max: usize) {
    let mut total: usize = queue.iter().map(event_bytes).sum();
    for ev in queue.iter_mut() {
        if total <= max {
            return;
        }
        if let EngineEvent::InlineImage(img, _) = ev {
            if !img.data.is_empty() {
                total -= img.data.len();
                img.data = Vec::new();
                img.too_large = true;
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{InlineImage, RowId};

    fn image(n: usize) -> EngineEvent {
        EngineEvent::InlineImage(
            InlineImage {
                args: "inline=0".into(),
                data: vec![b'A'; n],
                too_large: false,
                anchor: RowId(0),
                col: 0,
                token: 0,
            },
            None,
        )
    }

    fn clip(kind: ClipboardKind, tag: u32) -> EngineEvent {
        EngineEvent::Clipboard {
            kind,
            data: tag.to_string().into_bytes(),
        }
    }

    fn tagged_image(tag: u32) -> EngineEvent {
        EngineEvent::InlineImage(
            InlineImage {
                args: tag.to_string(),
                data: Vec::new(),
                too_large: false,
                anchor: RowId(0),
                col: 0,
                token: 0,
            },
            None,
        )
    }

    /// A release-all can queue a huge batch at once. Merging it is linear
    /// (it used to rescan the queue for every clipboard event, with the
    /// lock held), keeps the newest events, and leaves one clipboard write
    /// per kind, the newest.
    #[test]
    fn huge_mixed_batch_merges_fast_and_keeps_the_newest() {
        const N: u32 = 150_000;
        let mut queue: VecDeque<EngineEvent> = VecDeque::new();
        queue.push_back(EngineEvent::Bell);
        queue.push_back(clip(ClipboardKind::Selection, 999_999));
        let mut batch: Vec<EngineEvent> = (0..N)
            .map(|i| {
                if i % 2 == 0 {
                    tagged_image(i)
                } else {
                    clip(ClipboardKind::Standard, i)
                }
            })
            .collect();
        let started = Instant::now();
        merge_events(&mut queue, &mut batch, MAX_QUEUED_EVENTS);
        let took = started.elapsed();
        assert!(batch.is_empty());
        assert!(took < Duration::from_secs(2), "merge took {took:?}");
        // Only the newest Standard clipboard survives, at the very end.
        let clips: Vec<_> = queue
            .iter()
            .filter_map(|e| match e {
                EngineEvent::Clipboard { kind, data } => {
                    Some((*kind, String::from_utf8_lossy(data).into_owned()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(clips, [(ClipboardKind::Standard, (N - 1).to_string())]);
        assert_eq!(queue.len(), MAX_QUEUED_EVENTS);
        // The rest are the newest images, in order.
        let tags: Vec<u32> = queue
            .iter()
            .filter_map(|e| match e {
                EngineEvent::InlineImage(i, _) => Some(i.args.parse().unwrap()),
                _ => None,
            })
            .collect();
        let want: Vec<u32> = (0..N)
            .step_by(2)
            .skip((N / 2) as usize - (MAX_QUEUED_EVENTS - 1))
            .collect();
        assert_eq!(tags, want);
    }

    /// A small batch keeps the plain rule: the queue's older events stay,
    /// a newer clipboard write replaces an older one of the same kind only.
    #[test]
    fn small_batch_replaces_clipboard_of_the_same_kind_only() {
        let mut queue: VecDeque<EngineEvent> = VecDeque::new();
        queue.push_back(clip(ClipboardKind::Standard, 1));
        queue.push_back(EngineEvent::Bell);
        queue.push_back(clip(ClipboardKind::Selection, 2));
        let mut batch = vec![
            clip(ClipboardKind::Standard, 3),
            EngineEvent::Title("t".into()),
            clip(ClipboardKind::Standard, 4),
        ];
        merge_events(&mut queue, &mut batch, MAX_QUEUED_EVENTS);
        assert_eq!(
            Vec::from(queue),
            [
                EngineEvent::Bell,
                clip(ClipboardKind::Selection, 2),
                EngineEvent::Title("t".into()),
                clip(ClipboardKind::Standard, 4),
            ]
        );
    }

    /// Clears are never dropped by the count cap. Every
    /// clear (queued earlier or in the batch, kept or past the cap) ends
    /// up in one `ImagesCleared` after all other events, so it follows
    /// the images it names.
    #[test]
    fn clears_survive_the_cap_as_one_event() {
        let mut queue: VecDeque<EngineEvent> = VecDeque::new();
        queue.push_back(EngineEvent::ImagesCleared(vec![1]));
        queue.push_back(EngineEvent::Bell);
        let mut batch = vec![tagged_image(7), EngineEvent::ImagesCleared(vec![2, 3])];
        batch.extend((0..MAX_QUEUED_EVENTS + 10).map(|_| EngineEvent::Bell));
        batch.push(EngineEvent::ImagesCleared(vec![4]));
        batch.push(EngineEvent::Title("t".into()));
        merge_events(&mut queue, &mut batch, MAX_QUEUED_EVENTS);
        assert!(batch.is_empty());
        let clears: Vec<_> = queue
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ImagesCleared(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(clears, [vec![1, 2, 3, 4]], "one clear with every token");
        assert_eq!(
            queue.back(),
            Some(&EngineEvent::ImagesCleared(vec![1, 2, 3, 4])),
            "the clear comes last"
        );
        assert_eq!(queue.len(), MAX_QUEUED_EVENTS + 1, "outside the count cap");
        assert_eq!(queue[MAX_QUEUED_EVENTS - 1], EngineEvent::Title("t".into()));
    }

    /// A flood of OSC 133 command marks cannot push out a
    /// bell, a notification or a title, queued before it or in the same
    /// batch: past the cap, command events go first.
    #[test]
    fn command_flood_keeps_other_events() {
        use crate::engine::CommandEvent;
        let flood = |n: usize| {
            (0..n).map(|i| {
                EngineEvent::Command(if i % 2 == 0 {
                    CommandEvent::Started
                } else {
                    CommandEvent::Ended { exit: Some(0) }
                })
            })
        };
        let mut queue: VecDeque<EngineEvent> = VecDeque::new();
        queue.push_back(EngineEvent::Title("t".into()));
        let mut batch = vec![EngineEvent::Bell];
        batch.extend(flood(MAX_QUEUED_EVENTS * 3));
        batch.push(EngineEvent::Notification {
            title: "n".into(),
            body: String::new(),
        });
        batch.extend(flood(MAX_QUEUED_EVENTS * 3));
        merge_events(&mut queue, &mut batch, MAX_QUEUED_EVENTS);
        assert_eq!(queue.len(), MAX_QUEUED_EVENTS);
        let others: Vec<_> = queue
            .iter()
            .filter(|e| !matches!(e, EngineEvent::Command(_)))
            .cloned()
            .collect();
        assert_eq!(
            others,
            [
                EngineEvent::Title("t".into()),
                EngineEvent::Bell,
                EngineEvent::Notification {
                    title: "n".into(),
                    body: String::new(),
                },
            ],
            "the bell, the notification and the title stay, in order"
        );
        // The commands kept are the newest.
        assert_eq!(
            queue.back(),
            Some(&EngineEvent::Command(CommandEvent::Ended { exit: Some(0) }))
        );
    }

    /// Images past the byte cap lose their data, oldest first, and keep
    /// their places; the newest stays whole and other events are untouched.
    #[test]
    fn queued_images_are_capped_by_bytes() {
        let mut queue: VecDeque<EngineEvent> = VecDeque::new();
        queue.push_back(image(400));
        queue.push_back(EngineEvent::Bell);
        queue.push_back(image(400));
        queue.push_back(EngineEvent::Title("t".into()));
        queue.push_back(image(400));
        cap_event_bytes(&mut queue, 1000);
        let shape: Vec<_> = queue
            .iter()
            .map(|e| match e {
                EngineEvent::InlineImage(i, _) => format!("img {} {}", i.data.len(), i.too_large),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "img 0 true",
                "Bell",
                "img 400 false",
                "Title(\"t\")",
                "img 400 false"
            ]
        );
        assert!(queue.iter().map(event_bytes).sum::<usize>() <= 1000);
    }
}
