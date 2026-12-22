//! The session every window adds to ([`SessionBook`]) and the one writer
//! that puts it on disk ([`SessionSaver`]).
//!
//! A save writes scrollback files first, each under a new name (a new
//! generation), then `session.json` through the [`OrderedWriter`], then
//! removes the `*.ksb` files no longer named. A crash at any point leaves
//! the last good `session.json` and every file it names on disk.
//!
//! Serialising runs off the UI thread: the periodic save on gpui's
//! background executor, Quit and a window close on a thread of their own
//! that the UI waits for at most [`QUIT_BUDGET`].
//!
//! A pane on the alternate screen (vim, less, htop) shows no main-screen
//! history, so the serialiser returns nothing for it: such
//! a pane keeps its last main-screen file instead of losing it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, Task};

use super::ansi::{serialise_with, MAX_PANE_BYTES};
use super::scrollback_file::{self, SESSIONS_DIR};
use super::SessionWriter;
use super::{SessionFile, WindowEntry, SESSION_VERSION};
use crate::data::DataPaths;
use crate::engine::TerminalEngine;
use crate::pane::PaneHandle;
use kimbo_core::panes::PaneId;

/// How often changed panes' scrollback is saved.
pub const SCROLLBACK_EVERY: Duration = Duration::from_secs(60);
/// How long Quit (and closing a window) waits for the scrollback.
pub const QUIT_BUDGET: Duration = Duration::from_millis(1500);
pub use kimbo_core::session::MAX_SESSION_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveReason {
    Periodic,
    WindowClosed,
    Quit,
}

/// Size caps of one scrollback save.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_pane: usize,
    pub total: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_pane: MAX_PANE_BYTES,
            total: MAX_SESSION_BYTES,
        }
    }
}

/// [`super::ansi::serialise`] for a pane behind its lock: one lock per
/// [`super::ansi::CHUNK_ROWS`] rows, so the reader is never held up long.
pub fn serialise_locked(pane: &PaneHandle, max_bytes: usize) -> Vec<u8> {
    serialise_with(|f| pane.with_engine(|e| f(e)), max_bytes)
}

/// One window as the book holds it: its entry (scrollback names left out)
/// and each tab's panes in leaf order.
#[derive(Clone)]
pub struct BookWindow {
    pub entry: WindowEntry,
    pub panes: Vec<Vec<(PaneId, PaneHandle)>>,
}

/// Every open window's part of the session (a gpui global). Windows write
/// only their own entry; the [`SessionSaver`] writes the whole book.
#[derive(Default)]
pub struct SessionBook {
    windows: BTreeMap<String, BookWindow>,
    /// Keys in the order the windows were opened.
    order: Vec<String>,
    /// The window in front last.
    focused: Option<String>,
    /// Windows that closed (the last session window, the app staying up or
    /// quitting): their entries hold the scrollback names of their final
    /// save and no pane handles, so their engines and PTYs are gone.
    frozen: HashSet<String>,
    /// The keys of the open windows, saved or not (a window with no tab
    /// yet has no entry but keeps its key).
    claimed: HashSet<String>,
}

impl gpui::Global for SessionBook {}

impl SessionBook {
    /// Sets the entry of window `window.entry.key`.
    pub fn set_window(cx: &mut App, window: BookWindow) {
        cx.default_global::<SessionBook>().put(window);
    }

    pub fn remove_window(cx: &mut App, key: &str) {
        cx.default_global::<SessionBook>().remove(key);
    }

    /// Window `key` closed and its final save landed: its entry keeps the
    /// scrollback names of that save and lets go of its pane handles (the
    /// engines and PTYs end with the window). No later save serialises it.
    pub fn freeze(cx: &mut App, key: &str) {
        let core = cx.try_global::<SessionSaver>().map(|s| s.core.clone());
        cx.default_global::<SessionBook>()
            .freeze_with(key, |id| core.as_ref().and_then(|c| c.name_of(id)));
    }

    /// Some window other than `key` is open and saves its session.
    pub fn has_other_live(cx: &App, key: &str) -> bool {
        cx.try_global::<SessionBook>()
            .is_some_and(|b| b.windows.keys().any(|k| k != key && !b.frozen.contains(k)))
    }

    /// Keys no new window may take: those of the open windows and those
    /// the session holds (a closed window kept frozen).
    pub fn taken_keys(cx: &App) -> Vec<String> {
        cx.try_global::<SessionBook>().map_or(Vec::new(), |b| {
            let mut keys: Vec<String> = b.claimed.iter().cloned().collect();
            keys.extend(
                b.windows
                    .keys()
                    .filter(|k| !b.claimed.contains(*k))
                    .cloned(),
            );
            keys
        })
    }

    /// A window opened with `key` (see [`SessionBook::taken_keys`]).
    pub fn claim_key(cx: &mut App, key: &str) {
        cx.default_global::<SessionBook>()
            .claimed
            .insert(key.to_string());
    }

    /// The window keyed `key` is gone: a new window may take the key once
    /// the session no longer holds it.
    pub fn release_key(cx: &mut App, key: &str) {
        if cx.has_global::<SessionBook>() {
            cx.global_mut::<SessionBook>().claimed.remove(key);
        }
    }

    /// Window `key` came to the front: its panes save first under the cap.
    pub fn set_focused(cx: &mut App, key: &str) {
        cx.default_global::<SessionBook>().focused = Some(key.to_string());
    }

    /// The session as it stands, with the scrollback names of the last
    /// scrollback save.
    pub fn snapshot(cx: &App) -> SessionFile {
        let Some(book) = cx.try_global::<SessionBook>() else {
            return empty_session();
        };
        match cx.try_global::<SessionSaver>() {
            Some(saver) => book.snapshot_with(|id| saver.core.name_of(id)),
            None => book.snapshot_with(|_| None),
        }
    }

    pub(crate) fn put(&mut self, window: BookWindow) {
        let key = window.entry.key.clone();
        if !self.order.contains(&key) {
            self.order.push(key.clone());
        }
        self.frozen.remove(&key);
        self.windows.insert(key, window);
    }

    pub(crate) fn remove(&mut self, key: &str) {
        self.windows.remove(key);
        self.order.retain(|k| k != key);
        self.frozen.remove(key);
    }

    pub(crate) fn freeze_with(&mut self, key: &str, name: impl Fn(PaneId) -> Option<String>) {
        let Some(w) = self.windows.get_mut(key) else {
            return;
        };
        for (tab, panes) in w.entry.tabs.iter_mut().zip(&w.panes) {
            tab.tree
                .set_scrollback(&mut panes.iter().map(|(id, _)| name(*id)));
        }
        w.panes = Vec::new();
        self.frozen.insert(key.to_string());
    }

    /// Window order: opened first, first. A window with no tab is left out.
    pub(crate) fn snapshot_with(&self, name: impl Fn(PaneId) -> Option<String>) -> SessionFile {
        let windows = self
            .order
            .iter()
            .filter_map(|k| self.windows.get(k))
            .filter(|w| !w.entry.tabs.is_empty())
            .map(|w| {
                let mut entry = w.entry.clone();
                // A frozen entry has no panes: it keeps its own names.
                for (tab, panes) in entry.tabs.iter_mut().zip(&w.panes) {
                    tab.tree
                        .set_scrollback(&mut panes.iter().map(|(id, _)| name(*id)));
                }
                entry
            })
            .collect::<Vec<WindowEntry>>();
        let focused = self
            .focused
            .clone()
            .filter(|k| windows.iter().any(|w| &w.key == k));
        SessionFile {
            version: SESSION_VERSION,
            windows,
            saved_at: now_ms(),
            focused,
        }
    }

    fn live(&self) -> HashSet<PaneId> {
        self.windows
            .values()
            .flat_map(|w| w.panes.iter().flatten().map(|(id, _)| *id))
            .collect()
    }

    /// Every pane with its window key and leaf number (in the window, tab
    /// after tab), in the order the cap takes them: the focused window
    /// first, then the others as opened; in a window the active tab, then
    /// the others left to right; in a tab the focused pane first.
    fn priority(&self) -> Vec<(String, usize, PaneId, PaneHandle)> {
        let mut keys: Vec<&String> = self.order.iter().collect();
        if let Some(f) = &self.focused {
            if let Some(i) = keys.iter().position(|k| *k == f) {
                let k = keys.remove(i);
                keys.insert(0, k);
            }
        }
        let mut out = Vec::new();
        for key in keys {
            let Some(w) = self.windows.get(key) else {
                continue;
            };
            let mut first_leaf = Vec::with_capacity(w.panes.len());
            let mut n = 0;
            for panes in &w.panes {
                first_leaf.push(n);
                n += panes.len();
            }
            let active = w.entry.active_tab.min(w.panes.len().saturating_sub(1));
            let tabs = std::iter::once(active).chain((0..w.panes.len()).filter(|t| *t != active));
            for t in tabs {
                let Some(panes) = w.panes.get(t) else {
                    continue;
                };
                let focused = w.entry.tabs.get(t).map_or(0, |e| e.focused_leaf);
                let focused = focused.min(panes.len().saturating_sub(1));
                let leaves =
                    std::iter::once(focused).chain((0..panes.len()).filter(|l| *l != focused));
                for l in leaves {
                    if let Some((id, handle)) = panes.get(l) {
                        out.push((key.clone(), first_leaf[t] + l, *id, handle.clone()));
                    }
                }
            }
        }
        out
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn empty_session() -> SessionFile {
    SessionFile {
        version: SESSION_VERSION,
        windows: Vec::new(),
        saved_at: now_ms(),
        focused: None,
    }
}

/// A pane's file as last saved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaneFile {
    /// `None`: the pane saved nothing (empty, or over the total cap).
    pub name: Option<String>,
    /// The pane's [`PaneHandle::output_seq`] when it was serialised.
    pub seq: u64,
    pub raw_len: usize,
}

/// What a pane's turn in a save gave.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Outcome {
    /// It keeps its previous file (unchanged, on the alternate screen, out
    /// of time, or the write failed).
    Kept,
    Saved(PaneFile),
}

/// Serialises a pane at most `max` bytes; `None` when it is on the
/// alternate screen (keep its last main-screen file).
pub(crate) type Source = Box<dyn FnOnce(usize) -> Option<Vec<u8>> + Send>;

pub(crate) struct PaneJob {
    pub id: PaneId,
    pub key: String,
    pub leaf: usize,
    /// Serialise it (else it keeps its previous file).
    pub changed: bool,
    pub seq: u64,
    pub prev: Option<PaneFile>,
    pub source: Source,
}

fn handle_source(h: PaneHandle) -> Source {
    Box::new(move |max| {
        let bytes = serialise_main_screen(|f| h.with_engine(|e| f(e)), max);
        // The rows of a hidden tab are compressed, and reading them left a
        // decoded copy that nothing else would drop while the tab is quiet.
        h.drop_decoded();
        bytes
    })
}

/// [`serialise_with`], but only while the engine shows the main screen:
/// every lock (the shape and each chunk of rows) checks it first, and once
/// the alternate screen is up no more rows are read and the result is
/// `None` (the pane keeps its last main-screen file). Also
/// `None` when the alternate screen is up right after.
pub(crate) fn serialise_main_screen(
    mut with_engine: impl FnMut(&mut dyn FnMut(&dyn TerminalEngine)),
    max: usize,
) -> Option<Vec<u8>> {
    let saw_alt = std::cell::Cell::new(false);
    let bytes = serialise_with(
        |f| {
            with_engine(&mut |e| {
                if saw_alt.get() || e.alt_screen() {
                    saw_alt.set(true);
                    return;
                }
                f(e)
            })
        },
        max,
    );
    let mut alt_after = false;
    with_engine(&mut |e| alt_after = e.alt_screen());
    (!saw_alt.get() && !alt_after).then_some(bytes)
}

/// Runs a save's panes in order: each changed pane is serialised and
/// written under `<key>-<generation>-<leaf>.ksb` with `write`; a pane
/// whose bytes would take the save past `limits.total` saves `None`
/// (unchanged panes count with their previous file). Stops serialising at
/// `deadline`; later panes keep their files. Each result goes to `sink` as
/// it is known.
pub(crate) fn run_files(
    jobs: Vec<PaneJob>,
    generation: u64,
    limits: Limits,
    write: &dyn Fn(&str, &[u8]) -> std::io::Result<()>,
    deadline: Option<Instant>,
    sink: &mut dyn FnMut(PaneId, Outcome),
) {
    let mut total = 0usize;
    for job in jobs {
        let keep = |total: &mut usize| -> Outcome {
            match &job.prev {
                Some(p) if p.name.is_some() && *total + p.raw_len > limits.total => {
                    Outcome::Saved(PaneFile {
                        name: None,
                        seq: p.seq,
                        raw_len: 0,
                    })
                }
                Some(p) => {
                    *total += p.raw_len;
                    Outcome::Kept
                }
                None => Outcome::Kept,
            }
        };
        let out_of_time = deadline.is_some_and(|d| Instant::now() >= d);
        if !job.changed || out_of_time {
            let o = keep(&mut total);
            sink(job.id, o);
            continue;
        }
        let Some(bytes) = (job.source)(limits.max_pane) else {
            let o = keep(&mut total);
            sink(job.id, o);
            continue;
        };
        let none = |seq| {
            Outcome::Saved(PaneFile {
                name: None,
                seq,
                raw_len: 0,
            })
        };
        if bytes.is_empty() || total + bytes.len() > limits.total {
            sink(job.id, none(job.seq));
            continue;
        }
        let name = scrollback_file::file_name(&job.key, generation, job.leaf);
        match write(&name, &bytes) {
            Ok(()) => {
                total += bytes.len();
                sink(
                    job.id,
                    Outcome::Saved(PaneFile {
                        name: Some(name),
                        seq: job.seq,
                        raw_len: bytes.len(),
                    }),
                );
            }
            Err(e) => {
                log::warn!("could not save scrollback {name}: {e}");
                let o = keep(&mut total);
                sink(job.id, o);
            }
        }
    }
}

/// The scrollback file name inside a temp file [`DataPaths::write`] left
/// behind, `.<name>.ksb.<pid>.tmp` exactly; `None` for any other name.
pub(crate) fn leftover_tmp_of(name: &str) -> Option<&str> {
    let inner = name.strip_prefix('.')?.strip_suffix(".tmp")?;
    let (file, pid) = inner.rsplit_once('.')?;
    let pid_ok = !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit());
    (pid_ok && file.ends_with(".ksb") && !file.starts_with('.')).then_some(file)
}

/// The generation in a scrollback file name `<key>-<gen>-<leaf>.ksb`.
/// Generations at or above this in a file name are not ours: one save
/// a second would take millions of years to reach it.
const MAX_SANE_GENERATION: u64 = 1 << 48;

fn generation_of(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(".ksb")?;
    let mut parts = stem.rsplit('-');
    parts.next()?.parse::<usize>().ok()?;
    parts.next()?.parse().ok()
}

#[derive(Default)]
struct SaverState {
    files: HashMap<PaneId, PaneFile>,
    /// The generation of the last scrollback save whose names are in
    /// `files`. Garbage collection never removes a newer file (one a save
    /// still running is writing).
    committed: u64,
    /// The scrollback save whose results count; an older one's are dropped.
    job: u64,
    in_flight: bool,
    /// The app is ending and its final session is written
    /// ([`SessionSaver::seal`]): no later save replaces it.
    sealed: bool,
}

#[cfg(test)]
thread_local! {
    /// Test hook: the next save on this thread panics after its scrollback
    /// files are written and before `session.json` (a crash).
    pub(crate) static PANIC_BEFORE_SESSION_JSON: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// The thread-safe part of the saver.
pub(crate) struct SaverCore {
    data: DataPaths,
    json: SessionWriter,
    state: parking_lot::Mutex<SaverState>,
    generation: AtomicU64,
}

impl SaverCore {
    pub(crate) fn new(data: DataPaths) -> Self {
        // A generation no save could reach (a planted name) is skipped,
        // so the counter never comes near wrapping.
        let highest = data
            .list(SESSIONS_DIR)
            .unwrap_or_default()
            .iter()
            .filter_map(|n| generation_of(n))
            .filter(|g| *g < MAX_SANE_GENERATION)
            .max()
            .unwrap_or(0);
        SaverCore {
            json: SessionWriter::new(data.clone()),
            data,
            state: parking_lot::Mutex::default(),
            generation: AtomicU64::new(highest.saturating_add(1)),
        }
    }

    /// A new generation for file names: above every one on disk at launch
    /// and every one given out since.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst)
    }

    pub(crate) fn name_of(&self, id: PaneId) -> Option<String> {
        self.state
            .lock()
            .files
            .get(&id)
            .and_then(|f| f.name.clone())
    }

    /// The panes of `book` to save for `reason`, in cap order, and a new
    /// job number (which makes any older save's results stale).
    fn plan(&self, book: &SessionBook, reason: SaveReason) -> (u64, Vec<PaneJob>) {
        let mut state = self.state.lock();
        state.job += 1;
        let jobs = book
            .priority()
            .into_iter()
            .map(|(key, leaf, id, handle)| {
                let prev = state.files.get(&id).cloned();
                let seq = handle.output_seq();
                let changed =
                    reason == SaveReason::Quit || prev.as_ref().is_none_or(|p| p.seq != seq);
                PaneJob {
                    id,
                    key,
                    leaf,
                    changed,
                    seq,
                    prev,
                    source: handle_source(handle),
                }
            })
            .collect();
        (state.job, jobs)
    }

    /// Records a save's results unless a newer save started since. Panes
    /// no longer in the book are forgotten. Returns whether it counted.
    fn apply(
        &self,
        job: u64,
        generation: u64,
        results: Vec<(PaneId, Outcome)>,
        live: &HashSet<PaneId>,
    ) -> bool {
        let mut state = self.state.lock();
        if state.job != job {
            return false;
        }
        for (id, o) in results {
            if let Outcome::Saved(f) = o {
                state.files.insert(id, f);
            }
        }
        state.files.retain(|id, _| live.contains(id));
        state.committed = state.committed.max(generation);
        true
    }

    /// Writes `session` (issued as `seq`) and, when that write landed,
    /// removes the `*.ksb` files it does not name, up to generation
    /// `limit`.
    fn write_json_and_gc(&self, seq: u64, session: &SessionFile, limit: u64) {
        if self.json.write(seq, session) {
            self.gc(session, limit);
        }
    }

    /// Removes every regular `*.ksb` file in own `sessions/` that
    /// `session` does not name and whose generation is at most `limit`,
    /// and the same for the `.<name>.ksb.<pid>.tmp` files a cut off write
    /// left. Nothing else: no other name, no folder, no symlink (neither
    /// listed nor removed), never outside the data folder.
    fn gc(&self, session: &SessionFile, limit: u64) {
        let keep: HashSet<&str> = session
            .windows
            .iter()
            .flat_map(|w| w.tabs.iter())
            .flat_map(|t| t.tree.scrollback_names())
            .collect();
        let names = match self.data.list(SESSIONS_DIR) {
            Ok(n) => n,
            Err(e) => {
                log::warn!("could not list {SESSIONS_DIR}: {e}");
                return;
            }
        };
        for name in names {
            // A write cut off mid-way leaves `.<name>.ksb.<pid>.tmp`.
            let file = leftover_tmp_of(&name).unwrap_or(&name);
            if !file.ends_with(".ksb") || keep.contains(file) {
                continue;
            }
            if generation_of(file).unwrap_or(0) > limit {
                continue;
            }
            if let Err(e) = self.data.remove(&format!("{SESSIONS_DIR}/{name}")) {
                log::warn!("could not remove {name}: {e}");
            }
        }
    }

    /// A whole scrollback save on this thread, waiting for the panes at
    /// most until `deadline` (they serialise on a thread of their own).
    /// Writes `session.json` even when no pane changed. Returns the session
    /// written.
    fn save_blocking(
        self: &Arc<Self>,
        book: &SessionBook,
        reason: SaveReason,
        deadline: Option<Instant>,
        limits: Limits,
    ) -> SessionFile {
        let (job, jobs) = self.plan(book, reason);
        self.finish_blocking(job, jobs, deadline, limits, &book.live(), &|core| {
            book.snapshot_with(|id| core.name_of(id))
        })
    }

    /// [`SaverCore::save_blocking`] once the panes are planned: files on a
    /// thread of their own (waited for until `deadline`), the results,
    /// then `snapshot` written as `session.json`, then the collection.
    fn finish_blocking(
        self: &Arc<Self>,
        job: u64,
        jobs: Vec<PaneJob>,
        deadline: Option<Instant>,
        limits: Limits,
        live: &HashSet<PaneId>,
        snapshot: &dyn Fn(&SaverCore) -> SessionFile,
    ) -> SessionFile {
        let count = jobs.len();
        let generation = self.generation();
        let (tx, rx) = mpsc::channel();
        let data = self.data.clone();
        let worker = std::thread::Builder::new()
            .name("session-save".into())
            .spawn(move || {
                let write = |n: &str, b: &[u8]| scrollback_file::write(&data, n, b);
                run_files(jobs, generation, limits, &write, deadline, &mut |id, o| {
                    tx.send((id, o)).ok();
                });
            });
        let mut results = Vec::with_capacity(count);
        if worker.is_ok() {
            while results.len() < count {
                let got = match deadline {
                    Some(d) => rx.recv_timeout(d.saturating_duration_since(Instant::now())),
                    None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                };
                match got {
                    Ok(r) => results.push(r),
                    Err(_) => break,
                }
            }
        }
        if results.len() < count {
            log::warn!(
                "session save: {} of {count} panes not saved in time, they keep their files",
                count - results.len()
            );
        }
        self.apply(job, generation, results, live);
        #[cfg(test)]
        if PANIC_BEFORE_SESSION_JSON.with(|c| c.replace(false)) {
            panic!("test hook: crash before session.json");
        }
        let session = snapshot(self);
        let limit = self.state.lock().committed;
        let seq = self.json.issue();
        self.write_json_and_gc(seq, &session, limit);
        session
    }
}

/// The app's one session writer (a gpui global). See the module docs.
pub struct SessionSaver {
    core: Arc<SaverCore>,
    _timer: Task<()>,
}

impl gpui::Global for SessionSaver {}

impl SessionSaver {
    /// Installs the saver over `data` unless there is one, with its
    /// periodic scrollback save.
    pub fn ensure(cx: &mut App, data: DataPaths) {
        if cx.has_global::<SessionSaver>() {
            return;
        }
        cx.default_global::<SessionBook>();
        let timer = cx.spawn(async move |cx: &mut AsyncApp| loop {
            cx.background_executor().timer(SCROLLBACK_EVERY).await;
            if let Some(save) =
                cx.update(|cx| SessionSaver::save_scrollback(cx, SaveReason::Periodic))
            {
                save.detach();
            }
        });
        cx.set_global(SessionSaver {
            core: Arc::new(SaverCore::new(data)),
            _timer: timer,
        });
    }

    /// Pane `id` was restored from file `name` (`raw_len` bytes): the
    /// session keeps naming that file for it until the pane's next save,
    /// so a shape save or the collection before then never loses it.
    /// `seq` is the pane's [`PaneHandle::output_seq`] now.
    pub fn adopt(cx: &App, id: PaneId, name: String, raw_len: usize, seq: u64) {
        if let Some(saver) = cx.try_global::<SessionSaver>() {
            saver.core.state.lock().files.insert(
                id,
                PaneFile {
                    name: Some(name),
                    seq,
                    raw_len,
                },
            );
        }
    }

    /// The app is ending and its final session was just saved: every
    /// later save does nothing, so a pane the exit ends, a window that
    /// closes or a periodic save never replaces it.
    pub fn seal(cx: &App) {
        if let Some(saver) = cx.try_global::<SessionSaver>() {
            saver.core.state.lock().sealed = true;
        }
    }

    /// A new generation for scrollback file names.
    pub fn generation(&self) -> u64 {
        self.core.generation()
    }

    /// Writes `session.json` from the book, reusing the scrollback names of
    /// the last scrollback save, off the UI thread. `None` without a saver.
    pub fn save_shape(cx: &mut App) -> Option<Task<()>> {
        let core = cx.try_global::<SessionSaver>()?.core.clone();
        if core.state.lock().sealed {
            return None;
        }
        let session = SessionBook::snapshot(cx);
        let limit = core.state.lock().committed;
        let seq = core.json.issue();
        Some(
            cx.background_executor()
                .spawn(async move { core.write_json_and_gc(seq, &session, limit) }),
        )
    }

    /// Saves the scrollback of the panes that printed something since
    /// their last file (every pane for Quit), then `session.json`, then
    /// removes unnamed files. Only Quit blocks (for at most
    /// [`QUIT_BUDGET`]); Periodic and WindowClosed run in the background,
    /// Periodic skipped while another save runs. `None`: nothing to do, or
    /// done already (Quit).
    pub fn save_scrollback(cx: &mut App, reason: SaveReason) -> Option<Task<()>> {
        let core = cx.try_global::<SessionSaver>()?.core.clone();
        let book = cx.try_global::<SessionBook>()?;
        if core.state.lock().sealed {
            return None;
        }
        if reason == SaveReason::Quit {
            core.save_blocking(
                book,
                reason,
                Some(Instant::now() + QUIT_BUDGET),
                Limits::default(),
            );
            return None;
        }
        {
            let mut state = core.state.lock();
            // A window close never waits for (or is dropped behind) a
            // periodic save: its newer job makes that one's results stale.
            if state.in_flight && reason == SaveReason::Periodic {
                return None;
            }
            state.in_flight = true;
        }
        let (job, jobs) = core.plan(book, reason);
        if jobs.iter().all(|j| !j.changed) {
            core.state.lock().in_flight = false;
            return None;
        }
        let generation = core.generation();
        let data = core.data.clone();
        let files = cx.background_executor().spawn(async move {
            let write = |n: &str, b: &[u8]| scrollback_file::write(&data, n, b);
            let mut results = Vec::new();
            run_files(
                jobs,
                generation,
                Limits::default(),
                &write,
                None,
                &mut |id, o| results.push((id, o)),
            );
            results
        });
        Some(cx.spawn(async move |cx: &mut AsyncApp| {
            let results = files.await;
            let commit = cx.update(|cx| {
                let book = cx.try_global::<SessionBook>()?;
                if !core.apply(job, generation, results, &book.live()) {
                    return None;
                }
                let session = SessionBook::snapshot(cx);
                let limit = core.state.lock().committed;
                Some((core.json.issue(), session, limit))
            });
            if let Some((seq, session, limit)) = commit {
                let c = core.clone();
                cx.background_executor()
                    .spawn(async move { c.write_json_and_gc(seq, &session, limit) })
                    .await;
            }
            core.state.lock().in_flight = false;
        }))
    }

    /// The `session.json` writer (clones share its counters).
    pub fn writer(cx: &App) -> Option<SessionWriter> {
        cx.try_global::<SessionSaver>().map(|s| s.core.json.clone())
    }

    /// How many `session.json` writes ran so far.
    pub fn writes_run(cx: &App) -> u64 {
        cx.try_global::<SessionSaver>()
            .map_or(0, |s| s.core.json.writes_run())
    }

    /// A `session.json` write is still running.
    pub fn pending(cx: &App) -> bool {
        cx.try_global::<SessionSaver>()
            .is_some_and(|s| s.core.json.pending())
    }

    /// True once after a `session.json` write failed.
    pub fn take_failed(cx: &App) -> bool {
        cx.try_global::<SessionSaver>()
            .is_some_and(|s| s.core.json.take_failed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{ShapeNode, TabEntry};
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }
    fn setup(tag: &str) -> (TempDir, DataPaths) {
        let dir = std::env::temp_dir().join(format!("kimbo-book-{}-{tag}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let data = DataPaths::for_home(&dir);
        (TempDir(dir), data)
    }

    fn job(id: u32, leaf: usize, bytes: Vec<u8>) -> PaneJob {
        PaneJob {
            id: PaneId(id),
            key: "main".into(),
            leaf,
            changed: true,
            seq: 1,
            prev: None,
            source: Box::new(move |_| Some(bytes)),
        }
    }

    /// A one-window session of `n` single-pane tabs, as the book would
    /// give it, with the pane ids `ids`.
    fn session_of(ids: &[u32], names: &dyn Fn(PaneId) -> Option<String>) -> SessionFile {
        SessionFile {
            version: SESSION_VERSION,
            windows: vec![WindowEntry {
                key: "main".into(),
                bounds: None,
                active_tab: 0,
                tabs: ids
                    .iter()
                    .map(|id| TabEntry {
                        name: None,
                        user_name: None,
                        title_override: None,
                        focused_leaf: 0,
                        tree: ShapeNode::Leaf {
                            cwd: None,
                            scrollback: names(PaneId(*id)),
                            claude: None,
                        },
                    })
                    .collect(),
            }],
            saved_at: 0,
            focused: None,
        }
    }

    /// One Quit-style save through the core, byte sources standing in
    /// for the panes' engines.
    fn save(core: &Arc<SaverCore>, panes: &[(u32, &[u8])]) -> SessionFile {
        let job_no = {
            let mut s = core.state.lock();
            s.job += 1;
            s.job
        };
        let jobs = panes
            .iter()
            .enumerate()
            .map(|(i, (id, b))| job(*id, i, b.to_vec()))
            .collect();
        let live = panes.iter().map(|(id, _)| PaneId(*id)).collect();
        let ids: Vec<u32> = panes.iter().map(|(id, _)| *id).collect();
        core.finish_blocking(
            job_no,
            jobs,
            Some(Instant::now() + QUIT_BUDGET),
            Limits::default(),
            &live,
            &|c| session_of(&ids, &|id| c.name_of(id)),
        )
    }

    fn names(s: &SessionFile) -> Vec<String> {
        s.windows[0]
            .tabs
            .iter()
            .flat_map(|t| {
                t.tree
                    .scrollback_names()
                    .map(String::from)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn crash_before_session_json_keeps_last_good_session() {
        let (_t, data) = setup("crash");
        let core = Arc::new(SaverCore::new(data.clone()));
        let first = save(&core, &[(1, b"one-a\r\n"), (2, b"two-a\r\n")]);
        let g1 = names(&first);
        assert_eq!(g1.len(), 2);

        PANIC_BEFORE_SESSION_JSON.with(|c| c.set(true));
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            save(&core, &[(1, b"one-b\r\n"), (2, b"two-b\r\n")])
        }));
        assert!(crashed.is_err(), "the hook crashed the save");
        // The second save's files were written before the crash.
        let on_disk = data.list(SESSIONS_DIR).unwrap();
        assert_eq!(on_disk.len(), 4, "g1 and g2 files: {on_disk:?}");

        let loaded = data.load_session().expect("the last good session");
        assert_eq!(names(&loaded), g1, "it names the first save's files");
        assert_eq!(
            scrollback_file::read(&data, &g1[0]).as_deref(),
            Some(&b"one-a\r\n"[..])
        );
        assert_eq!(
            scrollback_file::read(&data, &g1[1]).as_deref(),
            Some(&b"two-a\r\n"[..])
        );
    }

    #[test]
    fn gc_only_removes_own_unreferenced_files() {
        let (t, data) = setup("gc");
        let sessions = t.0.join("Library/Application Support/kimbo/sessions");
        let legacy = t.0.join("elsewhere");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&legacy).unwrap();
        scrollback_file::write(&data, "main-0-0.ksb", b"old").unwrap();
        std::fs::write(sessions.join("notes.txt"), "keep").unwrap();
        std::fs::create_dir_all(sessions.join("folder.ksb")).unwrap();
        std::fs::write(sessions.join("folder.ksb/inner-0-0.ksb"), "keep").unwrap();
        std::fs::write(legacy.join("legacy-0-0.ksb"), "legacy").unwrap();
        std::os::unix::fs::symlink(legacy.join("legacy-0-0.ksb"), sessions.join("x-0-0.ksb"))
            .unwrap();

        let core = Arc::new(SaverCore::new(data.clone()));
        let first = save(&core, &[(1, b"a\r\n")]);
        let g1 = names(&first);
        assert!(sessions.join(&g1[0]).exists());
        let second = save(&core, &[(1, b"b\r\n")]);
        let g2 = names(&second);
        assert_ne!(g1, g2, "a new save writes new names");

        assert!(!sessions.join("main-0-0.ksb").exists(), "g0 removed");
        assert!(!sessions.join(&g1[0]).exists(), "g1 removed");
        assert!(sessions.join(&g2[0]).exists(), "the named file stays");
        assert_eq!(
            std::fs::read_to_string(sessions.join("notes.txt")).unwrap(),
            "keep"
        );
        assert!(sessions.join("folder.ksb/inner-0-0.ksb").exists());
        assert!(
            std::fs::symlink_metadata(sessions.join("x-0-0.ksb"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "the symlink itself is skipped"
        );
        assert_eq!(
            std::fs::read_to_string(legacy.join("legacy-0-0.ksb")).unwrap(),
            "legacy"
        );
        let legacy_names: Vec<_> = std::fs::read_dir(&legacy)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(legacy_names.len(), 1, "nothing else in the other folder");
    }

    /// Alternate screen under a race: the pane switches to the alternate
    /// screen between two chunk locks of one serialise. Nothing may be
    /// saved (not the main rows read so far, not the alternate grid).
    #[test]
    fn alt_screen_between_chunks_saves_nothing() {
        let mut engine = crate::engine::new_engine(80, 24, 10_000);
        for i in 0..(3 * super::super::ansi::CHUNK_ROWS) {
            engine.feed(format!("main-line {i}\r\n").as_bytes());
        }
        let engine = std::cell::RefCell::new(engine);
        let mut calls = 0;
        let out = serialise_main_screen(
            |f| {
                calls += 1;
                // Call 1 is the shape, 2 the first chunk of rows; the
                // editor opens before the second chunk.
                if calls == 3 {
                    engine.borrow_mut().feed(b"\x1b[?1049h\x1b[HALT-SECRET\r\n");
                }
                f(&**engine.borrow())
            },
            MAX_PANE_BYTES,
        );
        assert!(calls >= 3, "the serialise took several locks");
        assert_eq!(
            out.as_ref()
                .map(|b| String::from_utf8_lossy(b).into_owned()),
            None,
            "nothing saved once the alternate screen came up mid-save"
        );
    }

    /// A real pane (a `/bin/sh` that is never written to) whose engine
    /// holds `text`.
    fn pane_with(dir: &std::path::Path, text: &str) -> crate::pane::Pane {
        let opts = crate::pane::PaneOptions {
            shell: Some("/bin/sh".into()),
            env: vec![
                ("ENV".into(), String::new()),
                ("HOME".into(), dir.display().to_string()),
            ],
            ..Default::default()
        };
        let pane = crate::pane::Pane::spawn(opts.create_engine(), opts).expect("the shell starts");
        // Let the shell's prompt land: its output is not part of a test.
        let mut last = u64::MAX;
        while pane.handle().output_seq() != last {
            last = pane.handle().output_seq();
            std::thread::sleep(Duration::from_millis(300));
        }
        pane.engine().feed(format!("{text}\r\n").as_bytes());
        pane
    }

    /// Saving a hibernated pane reads its whole history and leaves it as
    /// small as it was; another pane, not hibernated, saves the same.
    #[test]
    fn a_save_leaves_history_compressed() {
        let (dir, _data) = setup("compressed");
        let text: String = (0..5_000)
            .map(|i| format!("line {i} of the history\r\n"))
            .collect();
        let pane = pane_with(&dir.0, &text);
        let awake = pane_with(&dir.0, &text);
        let hot = pane.engine().memory_bytes();
        assert!(pane.engine().hibernate() > 0);
        let small = pane.engine().memory_bytes();
        assert!(small * 2 < hot, "compressed: {hot} -> {small} bytes");

        let bytes = handle_source(pane.handle())(MAX_PANE_BYTES).expect("the main screen");
        let saved = String::from_utf8_lossy(&bytes);
        assert!(saved.contains("line 0 of") && saved.contains("line 4999 of"));
        assert_eq!(pane.engine().memory_bytes(), small);

        let same = handle_source(awake.handle())(MAX_PANE_BYTES).expect("the main screen");
        assert_eq!(same, bytes);
        assert_eq!(awake.engine().memory_bytes(), hot);
    }

    fn book_window(key: &str, panes: &[(PaneId, &crate::pane::Pane)]) -> BookWindow {
        BookWindow {
            entry: WindowEntry {
                key: key.into(),
                bounds: None,
                active_tab: 0,
                tabs: panes
                    .iter()
                    .map(|_| TabEntry {
                        name: Some(key.into()),
                        user_name: None,
                        title_override: None,
                        focused_leaf: 0,
                        tree: ShapeNode::leaf(None),
                    })
                    .collect(),
            },
            panes: panes
                .iter()
                .map(|(id, p)| vec![(*id, p.handle())])
                .collect(),
        }
    }

    fn window_names(s: &SessionFile, key: &str) -> Vec<String> {
        s.windows
            .iter()
            .filter(|w| w.key == key)
            .flat_map(|w| w.tabs.iter())
            .flat_map(|t| {
                t.tree
                    .scrollback_names()
                    .map(String::from)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Two windows: a save after only `main` changed keeps `win-2`'s entry
    /// and file as they were, and a frozen (closed) `win-2` lets go of its
    /// engine, keeps its names, and is not serialised by a later Quit.
    #[test]
    fn untouched_and_frozen_windows_survive_saves_of_the_other() {
        let (t, data) = setup("two-windows");
        let core = Arc::new(SaverCore::new(data.clone()));
        let (a, b) = (PaneId(9001), PaneId(9002));
        let pane_a = pane_with(&t.0, "alpha-one");
        let pane_b = pane_with(&t.0, "bravo-one");
        let mut book = SessionBook::default();
        book.put(book_window("main", &[(a, &pane_a)]));
        book.put(book_window("win-2", &[(b, &pane_b)]));
        let first = core.save_blocking(&book, SaveReason::Quit, None, Limits::default());
        let b_names = window_names(&first, "win-2");
        assert_eq!(b_names.len(), 1, "{first:#?}");

        // Only main prints; a periodic-style save (changed panes only).
        pane_a.engine().feed(b"alpha-two\r\n");
        pane_a.handle().bump_output_seq();
        let second = core.save_blocking(&book, SaveReason::Periodic, None, Limits::default());
        assert_eq!(window_names(&second, "win-2"), b_names, "win-2 untouched");
        assert_ne!(window_names(&second, "main"), window_names(&first, "main"));
        let raw_b = scrollback_file::read(&data, &b_names[0]).expect("win-2's file stays");
        assert!(String::from_utf8_lossy(&raw_b).contains("bravo-one"));

        // win-2 closes: frozen, its pane goes away.
        let probe = pane_b.handle().probe();
        book.freeze_with("win-2", |id| core.name_of(id));
        drop(pane_b);
        assert!(!probe.alive(), "the frozen entry holds no engine");
        let quit = core.save_blocking(&book, SaveReason::Quit, None, Limits::default());
        assert_eq!(window_names(&quit, "win-2"), b_names, "names kept");
        let on_disk = data.list(SESSIONS_DIR).unwrap();
        assert!(on_disk.contains(&b_names[0]), "its file is not collected");
        let b_files = on_disk.iter().filter(|n| n.starts_with("win-2-")).count();
        assert_eq!(
            b_files, 1,
            "Quit did not serialise win-2 again: {on_disk:?}"
        );
    }

    /// A planted file name with an absurd generation neither panics a
    /// debug build nor pushes the counter to where it would wrap.
    #[test]
    fn absurd_generations_on_disk_are_skipped() {
        let (t, data) = setup("gen-max");
        let sessions = t.0.join("Library/Application Support/kimbo/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join(format!("main-{}-0.ksb", u64::MAX)), "x").unwrap();
        std::fs::write(sessions.join("main-7-0.ksb"), "x").unwrap();
        let core = SaverCore::new(data);
        assert_eq!(core.generation(), 8);
    }

    #[test]
    fn gc_removes_leftover_temp_files_of_scrollback_writes_only() {
        let (t, data) = setup("gc-tmp");
        let sessions = t.0.join("Library/Application Support/kimbo/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let leftover = ".main-0-3.ksb.4242.tmp";
        let keep = [
            ".notes.txt.4242.tmp",
            ".main-0-3.ksb.tmp",
            ".main-0-3.ksb.42x.tmp",
            "main-0-3.ksb.4242.tmp",
            ".session.json.4242.tmp",
        ];
        std::fs::write(sessions.join(leftover), "x").unwrap();
        for k in keep {
            std::fs::write(sessions.join(k), "x").unwrap();
        }
        std::os::unix::fs::symlink(
            t.0.join("elsewhere"),
            sessions.join(".main-0-4.ksb.4242.tmp"),
        )
        .unwrap();
        let core = Arc::new(SaverCore::new(data.clone()));
        save(&core, &[(1, b"a\r\n")]);
        assert!(!sessions.join(leftover).exists(), "the leftover went");
        for k in keep {
            assert!(sessions.join(k).exists(), "{k} kept");
        }
        assert!(std::fs::symlink_metadata(sessions.join(".main-0-4.ksb.4242.tmp")).is_ok());
    }

    #[test]
    fn session_total_cap_prefers_front_panes() {
        const MIB: usize = 1024 * 1024;
        let jobs = vec![
            job(1, 0, vec![b'a'; 20 * MIB]),
            job(2, 1, vec![b'b'; 20 * MIB]),
            job(3, 2, vec![b'c'; 20 * MIB]),
        ];
        let written = std::cell::RefCell::new(Vec::new());
        let write = |n: &str, b: &[u8]| {
            written.borrow_mut().push((n.to_string(), b.len()));
            Ok(())
        };
        let mut results = Vec::new();
        let limits = Limits {
            max_pane: 20 * MIB,
            total: 32 * MIB,
        };
        run_files(jobs, 7, limits, &write, None, &mut |id, o| {
            results.push((id, o))
        });
        let saved: Vec<(u32, Option<String>)> = results
            .iter()
            .map(|(id, o)| match o {
                Outcome::Saved(f) => (id.0, f.name.clone()),
                Outcome::Kept => panic!("every pane changed"),
            })
            .collect();
        assert_eq!(
            saved,
            vec![(1, Some("main-7-0.ksb".to_string())), (2, None), (3, None)]
        );
        assert_eq!(
            *written.borrow(),
            vec![("main-7-0.ksb".to_string(), 20 * MIB)]
        );
    }
}
