//! The settings store: one [`SettingsStore`] global holding the settings in
//! effect. A change ([`update`]) is normalised, applied live
//! ([`super::apply::apply`]) and saved: the bytes are built on the UI
//! thread and written on the background executor, newest wins, to Kimbo
//! Next's own folder only (through [`OrderedWriter`], so
//! [`DataPaths::write`]). Today's folder is only read, at [`install`].

use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

use gpui::{App, Global};

use super::apply::{self, apply, look_for, terminal_options};
use super::model::{
    self, config_bytes, normalize, normalize_prefs, prefs_to_json, Loaded, Settings,
};
use crate::data::{DataPaths, OrderedWriter, Source, CONFIG_FILE, UI_PREFS_FILE};
use crate::keys::keymap;
use crate::look;
use crate::toast::{self, Toast};

/// Where a broken own `config.toml` is kept before the first save
/// replaces it (own folder).
pub const CONFIG_BACKUP_FILE: &str = "config.toml.bak";

/// How many of the byte strings issued per file are remembered
/// ([`wrote_bytes`]).
const ISSUED_KEPT: usize = 8;

/// The text of the toast a failed save shows (once, until a save lands).
pub const SAVE_FAILED: &str = "Couldn't save settings";

#[derive(Clone, Copy, PartialEq, Eq)]
enum File {
    Config,
    Prefs,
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
}

impl FileSaver {
    fn new(data: &DataPaths, rel: &'static str) -> Self {
        FileSaver {
            writer: OrderedWriter::new(data.clone(), rel),
            issued: VecDeque::new(),
            dirty: false,
            handled: 0,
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
    /// What went wrong reading the files at start (Task 6 shows it).
    #[allow(dead_code)] // read by the hot reload block (Task 6)
    load_error: Option<String>,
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

    fn savers(&self) -> impl Iterator<Item = &FileSaver> {
        self.config.iter().chain(self.prefs.iter())
    }
}

/// Loads the settings from `data` (defaults without), makes them the store
/// and applies them: the [`look::Look`], the [`crate::term_view::TerminalOptions`],
/// the shell and history new panes start with, and the keymap.
pub fn install(cx: &mut App, data: Option<DataPaths>) -> Loaded {
    let loaded = match &data {
        Some(data) => model::load(data),
        None => Loaded {
            settings: Settings::defaults(),
            config_source: None,
            config_error: None,
            prefs_error: None,
            config_raw: None,
            prefs_raw: None,
        },
    };
    let settings = loaded.settings.clone();
    look::install(cx, look_for(&settings, data.as_ref()));
    cx.set_global(terminal_options(&settings));
    apply::set_launch(&settings, cx);
    keymap::install(cx, &settings.config.keybindings.bindings);
    let config_broken = loaded.config_source == Some(Source::Own) && loaded.config_error.is_some();
    let backup = config_broken.then(|| loaded.config_raw.clone()).flatten();
    cx.set_global(SettingsStore {
        config: data.as_ref().map(|d| FileSaver::new(d, CONFIG_FILE)),
        prefs: data.as_ref().map(|d| FileSaver::new(d, UI_PREFS_FILE)),
        data,
        current: settings,
        config_broken,
        backup: Arc::new(parking_lot::Mutex::new(backup)),
        save_error_shown: false,
        load_error: loaded
            .config_error
            .clone()
            .or_else(|| loaded.prefs_error.clone()),
    });
    loaded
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
        queue(cx, File::Config, config);
    }
    let prefs = prefs_to_json(&new.prefs);
    let prefs_dirty = cx
        .global::<SettingsStore>()
        .saver(File::Prefs)
        .is_some_and(|s| s.dirty);
    if force || prefs_dirty || old.prefs != new.prefs {
        queue(cx, File::Prefs, prefs);
    }
}

/// Takes a number for `bytes` on the UI thread and writes them on the
/// background executor; the outcome comes back to [`saved`].
fn queue(cx: &mut App, file: File, bytes: Vec<u8>) {
    let store = cx.global_mut::<SettingsStore>();
    let backup = (file == File::Config && store.config_broken).then(|| store.backup.clone());
    let Some(saver) = store.saver_mut(file) else {
        return;
    };
    let writer = saver.writer.clone();
    let seq = writer.issue();
    if saver.issued.len() == ISSUED_KEPT {
        saver.issued.pop_front();
    }
    saver.issued.push_back(bytes.clone());
    let write = cx.background_executor().spawn(async move {
        if let Some(backup) = backup {
            write_backup(&writer, &backup);
        }
        writer.write(seq, &bytes)
    });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let outcome = write.await;
        cx.update(|cx| saved(cx, file, seq, outcome));
    })
    .detach();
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
/// failure shows the error toast once and marks the file to be saved
/// again; a save that lands lets the next failure show the toast again.
/// An outcome older than one already handled is ignored, so a late
/// failure cannot undo a newer write that landed.
fn saved(cx: &mut App, file: File, seq: u64, outcome: Option<Result<(), String>>) {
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
                let _ = saver.writer.take_failed();
            }
            store.save_error_shown = false;
            return;
        }
        Err(error) => error,
    };
    if let Some(saver) = store.saver_mut(file) {
        saver.dirty = true;
        let _ = saver.writer.take_failed();
    }
    if store.save_error_shown {
        return;
    }
    store.save_error_shown = true;
    toast::show(cx, Toast::error(SAVE_FAILED).detail(error));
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
#[allow(dead_code)] // used by the hot reload block (Task 6)
pub(crate) fn wrote_bytes(cx: &App, rel: &str, bytes: &[u8]) -> bool {
    let Some(store) = cx.try_global::<SettingsStore>() else {
        return false;
    };
    let file = match rel {
        CONFIG_FILE => File::Config,
        UI_PREFS_FILE => File::Prefs,
        _ => return false,
    };
    store
        .saver(file)
        .is_some_and(|s| s.issued.iter().any(|b| b == bytes))
}

/// What went wrong reading the files at start, once (Task 6 shows it).
#[allow(dead_code)] // used by the hot reload block (Task 6)
pub(crate) fn take_load_error(cx: &mut App) -> Option<String> {
    if !cx.has_global::<SettingsStore>() {
        return None;
    }
    cx.global_mut::<SettingsStore>().load_error.take()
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
