//! The settings store: one [`SettingsStore`] global holding the settings in
//! effect. A change ([`update`]) is normalised, applied live
//! ([`super::apply::apply`]) and saved: the bytes are built on the UI
//! thread and written on the background executor, newest wins, to Kimbo's
//! data folder (through [`OrderedWriter`], so [`DataPaths::write`]).

use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpui::{App, Global, Task};

use super::model::{
    self, config_bytes, config_file_bytes, normalize, normalize_prefs, prefs_bytes, Loaded,
    Settings,
};
use crate::data::{DataPaths, OrderedWriter, CONFIG_FILE, UI_PREFS_FILE};
use crate::notice::{self, Toast};

/// Where a broken `config.toml` is kept before the first save replaces
/// it (data folder).
pub const CONFIG_BACKUP_FILE: &str = "config.toml.bak";

/// How many of the byte strings issued per file are remembered
/// ([`wrote_bytes`]).
const ISSUED_KEPT: usize = 8;

/// The first retry of a failed save waits this long; each failure after
/// it doubles the wait, up to [`SAVE_RETRY_MAX`].
pub const SAVE_RETRY_FIRST: Duration = Duration::from_secs(1);

/// The longest wait between two retries of a failed save.
pub const SAVE_RETRY_MAX: Duration = Duration::from_secs(30);

/// The text of the toast a failed save shows (once, until a save lands).
pub const SAVE_FAILED: &str = "Couldn't save settings";

/// The toast for a `config.toml` that does not parse (at launch or on a
/// hot reload), once per broken content.
pub const CONFIG_READ_FAILED: &str = "Couldn't read config.toml";

/// The toast for a `ui-prefs.json` that does not parse.
pub const PREFS_READ_FAILED: &str = "Couldn't read ui-prefs.json";

#[derive(Clone, Copy, PartialEq, Eq)]
enum File {
    Config,
    Prefs,
}

impl File {
    fn of(rel: &str) -> Option<File> {
        match rel {
            CONFIG_FILE => Some(File::Config),
            UI_PREFS_FILE => Some(File::Prefs),
            _ => None,
        }
    }
}

struct FileSaver {
    writer: OrderedWriter,
    /// The last byte strings issued, oldest first.
    issued: VecDeque<Vec<u8>>,
    /// The last write failed: the next update saves this file even when
    /// its bytes did not change.
    dirty: bool,
    /// The newest write number whose outcome [`saved`] handled: an older
    /// outcome arriving late is ignored.
    handled: u64,
    /// The wait before the next retry of a failed save.
    retry_delay: Duration,
    /// Bumped by every write queued: a retry timer set before a newer
    /// write finds a different number and does nothing.
    attempt: u64,
    /// The file as it was read or last written: a save lays the settings
    /// over it, so keys this build does not know are kept
    /// ([`config_file_bytes`], [`prefs_bytes`]).
    base: Option<Vec<u8>>,
}

impl FileSaver {
    fn new(data: &DataPaths, rel: &'static str, base: Option<Vec<u8>>) -> Self {
        FileSaver {
            writer: OrderedWriter::new(data.clone(), rel),
            issued: VecDeque::new(),
            dirty: false,
            handled: 0,
            retry_delay: SAVE_RETRY_FIRST,
            attempt: 0,
            base,
        }
    }
}

/// The settings in effect and their savers.
pub struct SettingsStore {
    data: Option<DataPaths>,
    current: Settings,
    config: Option<FileSaver>,
    prefs: Option<FileSaver>,
    /// Own `config.toml` did not parse at start: its bytes go to
    /// [`CONFIG_BACKUP_FILE`] before the first config save.
    config_broken: bool,
    /// The broken bytes, until the backup is written.
    backup: Arc<parking_lot::Mutex<Option<Vec<u8>>>>,
    /// The failed-save toast is up; reset once a save lands.
    save_error_shown: bool,
    /// The read-error toasts of the launch, for the first window.
    launch_toasts: Vec<Toast>,
    /// Per file, the broken bytes whose read-error toast was shown: the
    /// same bytes again show nothing (`Some(vec![])`: an I/O error).
    error_shown: [Option<Vec<u8>>; 2],
    /// The config hot reload ([`super::watch::start`]).
    watch: Option<super::watch::Watch>,
    /// How many hot reload passes ran (test seam).
    reloads: u64,
}

impl Global for SettingsStore {}

impl SettingsStore {
    fn saver(&self, file: File) -> Option<&FileSaver> {
        match file {
            File::Config => self.config.as_ref(),
            File::Prefs => self.prefs.as_ref(),
        }
    }

    fn saver_mut(&mut self, file: File) -> Option<&mut FileSaver> {
        match file {
            File::Config => self.config.as_mut(),
            File::Prefs => self.prefs.as_mut(),
        }
    }

    fn error_shown_mut(&mut self, file: File) -> &mut Option<Vec<u8>> {
        &mut self.error_shown[file as usize]
    }

    fn savers(&self) -> impl Iterator<Item = &FileSaver> {
        self.config.iter().chain(self.prefs.iter())
    }
}

/// Loads the settings from `data` (defaults without) and makes them the
/// store. Applying them at launch is the shell's job
/// (`settings_apply::install`).
pub fn install(cx: &mut App, data: Option<DataPaths>) -> Loaded {
    let loaded = match &data {
        Some(data) => model::load(data),
        None => Loaded {
            settings: Settings::defaults(),
            config_error: None,
            prefs_error: None,
            config_raw: None,
            prefs_raw: None,
        },
    };
    let settings = loaded.settings.clone();
    let config_broken = loaded.config_raw.is_some() && loaded.config_error.is_some();
    let backup = config_broken.then(|| loaded.config_raw.clone()).flatten();
    let mut launch_toasts = Vec::new();
    let mut error_shown: [Option<Vec<u8>>; 2] = [None, None];
    if let Some(error) = &loaded.config_error {
        launch_toasts.push(read_failed_toast(File::Config, error));
        error_shown[File::Config as usize] = Some(loaded.config_raw.clone().unwrap_or_default());
    }
    if let Some(error) = &loaded.prefs_error {
        launch_toasts.push(read_failed_toast(File::Prefs, error));
        error_shown[File::Prefs as usize] = Some(loaded.prefs_raw.clone().unwrap_or_default());
    }
    cx.set_global(SettingsStore {
        config: data
            .as_ref()
            .map(|d| FileSaver::new(d, CONFIG_FILE, loaded.config_raw.clone())),
        prefs: data
            .as_ref()
            .map(|d| FileSaver::new(d, UI_PREFS_FILE, loaded.prefs_raw.clone())),
        data,
        current: settings,
        config_broken,
        backup: Arc::new(parking_lot::Mutex::new(backup)),
        save_error_shown: false,
        launch_toasts,
        error_shown,
        watch: None,
        reloads: 0,
    });
    loaded
}

/// What reaches the rest of the app when the settings change: called with
/// the settings before and after, once a change is the store's current.
/// The shell registers it ([`set_applier`]); settings never names what it
/// applies to.
pub type Applier = fn(&Settings, &Settings, &mut App);

struct ApplierGlobal(Applier);

impl Global for ApplierGlobal {}

/// Registers what applies a change live. Without one a change is stored
/// and saved only.
pub fn set_applier(cx: &mut App, applier: Applier) {
    cx.set_global(ApplierGlobal(applier));
}

fn apply(old: &Settings, new: &Settings, cx: &mut App) {
    if let Some(ApplierGlobal(applier)) = cx.try_global::<ApplierGlobal>() {
        let applier = *applier;
        applier(old, new, cx);
    }
}

/// The settings in effect; the defaults when no store is installed.
pub fn current(cx: &App) -> &Settings {
    static DEFAULTS: OnceLock<Settings> = OnceLock::new();
    match cx.try_global::<SettingsStore>() {
        Some(store) => &store.current,
        None => DEFAULTS.get_or_init(Settings::defaults),
    }
}

/// The folders the store reads and writes (`None`: no store, or no HOME).
pub fn data(cx: &App) -> Option<&DataPaths> {
    cx.try_global::<SettingsStore>()?.data.as_ref()
}

/// A store is installed.
pub fn is_installed(cx: &App) -> bool {
    cx.has_global::<SettingsStore>()
}

/// Changes the settings: `f` mutates a copy, which is normalised, applied
/// live and saved (each file whose bytes changed). Without a store it is
/// applied live and nothing is saved.
pub fn update(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    let old = current(cx).clone();
    let mut new = old.clone();
    f(&mut new);
    normalize(&mut new.config);
    normalize_prefs(&mut new.prefs);
    commit(cx, &old, new, false);
}

/// Back to [`Settings::defaults`], applied live; both files are saved even
/// when unchanged.
pub fn reset(cx: &mut App) {
    let old = current(cx).clone();
    commit(cx, &old, Settings::defaults(), true);
}

/// Takes `new` (read from disk by the hot reload) and applies it; nothing
/// is saved.
pub fn replace_from_disk(cx: &mut App, new: Settings) {
    let old = current(cx).clone();
    if cx.has_global::<SettingsStore>() {
        cx.global_mut::<SettingsStore>().current = new.clone();
    }
    apply(&old, &new, cx);
}

fn commit(cx: &mut App, old: &Settings, new: Settings, force: bool) {
    let has_store = cx.has_global::<SettingsStore>();
    if has_store {
        cx.global_mut::<SettingsStore>().current = new.clone();
    }
    apply(old, &new, cx);
    if !has_store {
        return;
    }
    let config = config_bytes(&new.config);
    let config_dirty = cx
        .global::<SettingsStore>()
        .saver(File::Config)
        .is_some_and(|s| s.dirty);
    if force || config_dirty || config_bytes(&old.config) != config {
        let bytes = config_file_bytes(&new.config, base(cx, File::Config));
        queue(cx, File::Config, bytes);
    }
    let prefs_dirty = cx
        .global::<SettingsStore>()
        .saver(File::Prefs)
        .is_some_and(|s| s.dirty);
    if force || prefs_dirty || old.prefs != new.prefs {
        let bytes = prefs_bytes(&new.prefs, base(cx, File::Prefs));
        queue(cx, File::Prefs, bytes);
    }
}

/// The file's base for the next save ([`FileSaver::base`]).
fn base(cx: &App, file: File) -> Option<&[u8]> {
    cx.global::<SettingsStore>()
        .saver(file)
        .and_then(|s| s.base.as_deref())
}

/// The hot reload read `bytes` from `rel` (written by someone else): the
/// next save lays the settings over them.
pub(crate) fn set_base(cx: &mut App, rel: &str, bytes: &[u8]) {
    let Some(file) = File::of(rel) else {
        return;
    };
    if !cx.has_global::<SettingsStore>() {
        return;
    }
    if let Some(saver) = cx.global_mut::<SettingsStore>().saver_mut(file) {
        saver.base = Some(bytes.to_vec());
    }
}

/// Takes a number for `bytes` on the UI thread and writes them on the
/// background executor; the outcome comes back to [`saved`].
fn queue(cx: &mut App, file: File, bytes: Vec<u8>) {
    queue_with(cx, file, bytes, None);
}

/// [`queue`]; with `report`, the outcome also goes there (`Ok` when the
/// write was skipped for a newer one), and a failure is left to the
/// caller: no toast, no retry.
fn queue_with(
    cx: &mut App,
    file: File,
    bytes: Vec<u8>,
    report: Option<async_channel::Sender<Result<(), String>>>,
) {
    let store = cx.global_mut::<SettingsStore>();
    let backup = (file == File::Config && store.config_broken).then(|| store.backup.clone());
    let Some(saver) = store.saver_mut(file) else {
        return;
    };
    let writer = saver.writer.clone();
    let seq = writer.issue();
    saver.attempt += 1;
    saver.base = Some(bytes.clone());
    if saver.issued.back() != Some(&bytes) {
        if saver.issued.len() == ISSUED_KEPT {
            saver.issued.pop_front();
        }
        saver.issued.push_back(bytes.clone());
    }
    let write = cx.background_executor().spawn(async move {
        if let Some(backup) = backup {
            write_backup(&writer, &backup);
        }
        writer.write(seq, &bytes)
    });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let outcome = write.await;
        let reported = outcome.clone().unwrap_or(Ok(()));
        let quiet = report.is_some();
        cx.update(|cx| saved(cx, file, seq, outcome, quiet));
        if let Some(report) = report {
            report.try_send(reported).ok();
        }
    })
    .detach();
}

/// Open in editor: writes the settings in effect to the own
/// `config.toml` when it does not exist yet, through the config file's
/// ordered writer (so never beside one of the store's saves). Resolves to
/// the outcome; `Ok` too when the file was there. A failure shows no
/// toast of the store's: the caller reports it.
pub fn materialise_config(cx: &mut App) -> Task<Result<(), String>> {
    let path = data(cx).and_then(|d| d.path(CONFIG_FILE));
    let Some(path) = path.filter(|_| cx.global::<SettingsStore>().config.is_some()) else {
        return Task::ready(Err("no settings folder".into()));
    };
    let exists = cx.background_executor().spawn(async move { path.exists() });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        if exists.await {
            return Ok(());
        }
        let (report, outcome) = async_channel::bounded(1);
        cx.update(|cx| {
            let bytes = config_file_bytes(&current(cx).config, base(cx, File::Config));
            queue_with(cx, File::Config, bytes, Some(report));
        });
        outcome
            .recv()
            .await
            .unwrap_or_else(|_| Err("the save did not run".into()))
    })
}

/// Writes the broken own `config.toml` to [`CONFIG_BACKUP_FILE`] once.
fn write_backup(writer: &OrderedWriter, backup: &parking_lot::Mutex<Option<Vec<u8>>>) {
    let mut slot = backup.lock();
    if let Some(bytes) = slot.take() {
        if let Err(error) = writer.data().write(CONFIG_BACKUP_FILE, &bytes) {
            log::warn!("could not keep the broken config.toml: {error:#}");
        }
    }
}

/// Save number `seq` finished (`None`: skipped for a newer one). A
/// failure shows the error toast once, marks the file to be saved again
/// and, with no newer write on its way, retries the newest bytes after a
/// backoff ([`SAVE_RETRY_FIRST`] doubling to [`SAVE_RETRY_MAX`]); a save
/// that lands lets the next failure show the toast again. An outcome
/// older than one already handled is ignored, so a late failure cannot
/// undo a newer write that landed.
///
/// `quiet`: the caller reports a failure itself, and the file is left as
/// it was (not marked to be saved again).
fn saved(cx: &mut App, file: File, seq: u64, outcome: Option<Result<(), String>>, quiet: bool) {
    let Some(outcome) = outcome else { return };
    if !cx.has_global::<SettingsStore>() {
        return;
    }
    let store = cx.global_mut::<SettingsStore>();
    match store.saver_mut(file) {
        Some(saver) if saver.handled >= seq => return,
        Some(saver) => saver.handled = seq,
        None => {}
    }
    let error = match outcome {
        Ok(()) => {
            if let Some(saver) = store.saver_mut(file) {
                saver.dirty = false;
                saver.retry_delay = SAVE_RETRY_FIRST;
                let _ = saver.writer.take_failed();
            }
            store.save_error_shown = false;
            return;
        }
        Err(_) if quiet => return,
        Err(error) => error,
    };
    if let Some(saver) = store.saver_mut(file) {
        saver.dirty = true;
        let _ = saver.writer.take_failed();
    }
    schedule_retry(cx, file);
    let store = cx.global_mut::<SettingsStore>();
    if store.save_error_shown {
        return;
    }
    store.save_error_shown = true;
    notice::show(cx, Toast::error(SAVE_FAILED).detail(error));
}

/// Sets a timer that writes `file`'s newest bytes again, unless a newer
/// write is on its way (its own outcome decides) or is queued before the
/// timer fires. Each retry doubles the next wait.
fn schedule_retry(cx: &mut App, file: File) {
    let store = cx.global_mut::<SettingsStore>();
    let Some(saver) = store.saver_mut(file) else {
        return;
    };
    if saver.writer.pending() {
        return;
    }
    let delay = saver.retry_delay;
    saver.retry_delay = (delay * 2).min(SAVE_RETRY_MAX);
    let attempt = saver.attempt;
    let timer = cx.background_executor().timer(delay);
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        timer.await;
        cx.update(|cx| retry(cx, file, attempt));
    })
    .detach();
}

/// The retry timer of write `attempt` fired: writes the newest bytes
/// again if the file is still dirty and nothing newer was queued.
fn retry(cx: &mut App, file: File, attempt: u64) {
    let Some(store) = cx.try_global::<SettingsStore>() else {
        return;
    };
    let Some(saver) = store.saver(file) else {
        return;
    };
    if !saver.dirty || saver.attempt != attempt || saver.writer.pending() {
        return;
    }
    let Some(bytes) = saver.issued.back().cloned() else {
        return;
    };
    queue(cx, file, bytes);
}

/// Writes every pending save now, on this thread (Quit): the newest bytes
/// issued per file land first and the queued writes are then skipped. A
/// file left dirty by a failed write is written again.
pub fn flush_blocking(cx: &App) {
    let Some(store) = cx.try_global::<SettingsStore>() else {
        return;
    };
    for (file, saver) in [File::Config, File::Prefs]
        .into_iter()
        .filter_map(|f| store.saver(f).map(|s| (f, s)))
    {
        // A file whose last write failed is written again too.
        if !saver.writer.pending() && !saver.dirty {
            continue;
        }
        let Some(bytes) = saver.issued.back() else {
            continue;
        };
        if file == File::Config && store.config_broken {
            write_backup(&saver.writer, &store.backup);
        }
        let seq = saver.writer.issue();
        saver.writer.write(seq, bytes);
    }
}

/// `bytes` is one of the last byte strings issued for `rel` (the hot
/// reload ignores its own writes).
pub(crate) fn wrote_bytes(cx: &App, rel: &str, bytes: &[u8]) -> bool {
    let (Some(store), Some(file)) = (cx.try_global::<SettingsStore>(), File::of(rel)) else {
        return false;
    };
    store
        .saver(file)
        .is_some_and(|s| s.issued.iter().any(|b| b == bytes))
}

/// Where the store's saves of a file stand, for the hot reload.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SaveState {
    /// The file holds the newest bytes saved (or no save was asked for).
    Clean,
    /// A save is on its way to disk: look again once it landed.
    InFlight,
    /// The last save failed and its retry waits for its timer: the file
    /// is older than the settings in effect, and the retry's own write
    /// brings the next event.
    Failed,
}

/// Where the saves of `rel` stand. Unless [`SaveState::Clean`], what the
/// file holds now may be older than the settings in effect, so the hot
/// reload leaves it alone.
pub(crate) fn save_state(cx: &App, rel: &str) -> SaveState {
    let (Some(store), Some(file)) = (cx.try_global::<SettingsStore>(), File::of(rel)) else {
        return SaveState::Clean;
    };
    match store.saver(file) {
        Some(s) if s.writer.pending() => SaveState::InFlight,
        Some(s) if s.dirty => SaveState::Failed,
        _ => SaveState::Clean,
    }
}

/// One hot reload pass ran.
pub(crate) fn count_reload(cx: &mut App) {
    if cx.has_global::<SettingsStore>() {
        cx.global_mut::<SettingsStore>().reloads += 1;
    }
}

/// Test seam: how many hot reload passes ran.
pub fn reloads_run(cx: &App) -> u64 {
    cx.try_global::<SettingsStore>().map_or(0, |s| s.reloads)
}

/// The read-error toasts of the launch, once: the first window shows
/// them.
pub(crate) fn take_launch_toasts(cx: &mut App) -> Vec<Toast> {
    if !cx.has_global::<SettingsStore>() {
        return Vec::new();
    }
    std::mem::take(&mut cx.global_mut::<SettingsStore>().launch_toasts)
}

/// `rel` read fine (or is gone): its next broken content toasts again.
pub(crate) fn read_ok(cx: &mut App, rel: &str) {
    let Some(file) = File::of(rel) else { return };
    if cx.has_global::<SettingsStore>() {
        *cx.global_mut::<SettingsStore>().error_shown_mut(file) = None;
    }
}

/// `rel` holds `bytes` that do not parse (`error`): shows the read-error
/// toast unless it was shown for these bytes already.
pub(crate) fn read_failed(cx: &mut App, rel: &str, bytes: &[u8], error: &str) {
    let Some(file) = File::of(rel) else { return };
    if !cx.has_global::<SettingsStore>() {
        return;
    }
    let shown = cx.global_mut::<SettingsStore>().error_shown_mut(file);
    if shown.as_deref() == Some(bytes) {
        return;
    }
    *shown = Some(bytes.to_vec());
    notice::show(cx, read_failed_toast(file, error));
}

/// The own `config.toml` became broken (`Some`: its bytes go to
/// [`CONFIG_BACKUP_FILE`] before the next config save) or no longer is
/// (`None`: nothing to keep).
pub(crate) fn keep_broken_config(cx: &mut App, bytes: Option<Vec<u8>>) {
    if !cx.has_global::<SettingsStore>() {
        return;
    }
    let store = cx.global_mut::<SettingsStore>();
    store.config_broken = bytes.is_some();
    *store.backup.lock() = bytes;
}

/// Keeps the hot reload's watcher alive as long as the store.
pub(crate) fn set_watch(cx: &mut App, watch: super::watch::Watch) {
    if cx.has_global::<SettingsStore>() {
        cx.global_mut::<SettingsStore>().watch = Some(watch);
    }
}

/// The hot reload runs already.
pub(crate) fn is_watching(cx: &App) -> bool {
    cx.try_global::<SettingsStore>()
        .is_some_and(|s| s.watch.is_some())
}

fn read_failed_toast(file: File, error: &str) -> Toast {
    let message = match file {
        File::Config => CONFIG_READ_FAILED,
        File::Prefs => PREFS_READ_FAILED,
    };
    Toast::error(message).detail(short_error(error))
}

/// A parse error on one line: toml's first line ("TOML parse error at
/// line 1, column 7") and its message lines, without the source excerpt.
fn short_error(error: &str) -> String {
    let mut lines = error.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = lines.next() else {
        return String::new();
    };
    let rest: Vec<&str> = lines
        .filter(|l| {
            let gutter = l
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start();
            !gutter.starts_with('|')
        })
        .collect();
    if rest.is_empty() {
        first.to_string()
    } else {
        format!("{first}: {}", rest.join("; "))
    }
}

/// Test seam: how many settings writes ran, failed ones included.
pub fn saves_run(cx: &App) -> u64 {
    cx.try_global::<SettingsStore>()
        .map_or(0, |s| s.savers().map(|s| s.writer.writes_run()).sum())
}

/// Test seam: a settings write is still pending.
pub fn saves_pending(cx: &App) -> bool {
    cx.try_global::<SettingsStore>()
        .is_some_and(|s| s.savers().any(|s| s.writer.pending()))
}

#[cfg(test)]
mod tests {
    use super::short_error;

    #[test]
    fn short_error_keeps_the_line_and_the_message() {
        let error = "[theme\nname="
            .parse::<toml::Table>()
            .unwrap_err()
            .to_string();
        let short = short_error(&error);
        assert!(short.starts_with("TOML parse error at line "), "{short}");
        assert!(!short.contains('|'), "{short}");
        assert!(!short.contains('\n'), "{short}");
        assert_eq!(short_error("plain"), "plain");
    }
}
