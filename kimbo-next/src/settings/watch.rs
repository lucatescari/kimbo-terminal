//! Config hot reload (decision D): a file watcher on Kimbo Next's own
//! folder and on today's folder (read only, watched only when it exists),
//! both non-recursive. An edit of `config.toml` or `ui-prefs.json` there
//! reaches every window as if made in Settings ([`super::store::replace_from_disk`],
//! so [`super::apply::apply`]): every setting applies live, open panes'
//! `[scrollback]` included, except `general.default_shell` for panes
//! already open, `[telemetry]` and the launch-only `startup` and
//! `welcome.show_on_startup`.
//!
//! The watcher is kqueue (notify's `macos_kqueue` backend), not FSEvents:
//! FSEvents drops events without any flag while the system writes many
//! files (a build, an install), so an edit made then was never seen.
//! kqueue reports each change on the watched vnode itself and does not
//! drop. A non-recursive kqueue folder watch only says that the folder's
//! entries changed (a file created, renamed in or deleted), not that a file
//! in it was written, so each settings file that exists is watched too,
//! and watched again ([`Arm::rearm`]) whenever it is replaced (an atomic
//! save renames a new file over it).
//!
//! Threads: notify's own thread only filters paths and pokes a debounce
//! thread, which waits for [`RELOAD_DEBOUNCE`] of quiet, re-arms the file
//! watches and then sends one message over an `async_channel`. The UI
//! thread awaits that channel and runs [`reload`]; nothing on the UI
//! thread ever waits for the watcher.
//!
//! The store's own saves come back as events too. They are ignored: a
//! file whose save is still on its way is looked at again once it landed
//! (so an older save of ours on disk is never taken for an edit), and
//! bytes equal to one the store wrote change nothing.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::Duration;

use gpui::{App, Task};
use notify::{RecursiveMode, Watcher};

use super::model::{self, adopt_font, normalize, prefs_from_json, Settings, UiPrefs};
use super::store::{self, SaveState};
use crate::data::{DataPaths, Source, CONFIG_FILE, UI_PREFS_FILE};

/// Quiet time after the last file event before the files are read.
pub const RELOAD_DEBOUNCE: Duration = Duration::from_millis(150);

type SharedWatcher = Arc<Mutex<notify::RecommendedWatcher>>;

/// The running hot reload, kept in the [`store::SettingsStore`]: dropping
/// it stops the watcher, the debounce thread and the UI task.
pub struct Watch {
    _watcher: SharedWatcher,
    _task: Task<()>,
}

/// What woke the debounce thread.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Poke {
    /// A settings file changed (or the UI side asks to look again).
    File,
    /// A watched folder's entries changed: maybe a settings file was
    /// created, replaced or deleted, maybe another file (the session).
    Dir,
}

/// Starts the hot reload for the installed store: creates the own folder
/// when missing (through [`DataPaths::ensure_own_dir`]) and watches it, and
/// today's folder when it exists. Without a store or without `$HOME` (no
/// [`DataPaths`]) nothing runs; a second call does nothing.
pub fn start(cx: &mut App) {
    let Some(data) = store::data(cx).cloned() else {
        return;
    };
    if store::is_watching(cx) {
        return;
    }
    if let Err(error) = data.ensure_own_dir() {
        log::warn!("settings hot reload: {error:#}");
    }
    let mut dirs: Vec<PathBuf> = [data.own(), data.legacy()]
        .into_iter()
        .filter(|d| d.is_dir())
        .filter_map(|d| std::fs::canonicalize(d).ok())
        .collect();
    // One folder for both (the crossover build): watched once.
    dirs.dedup();
    if dirs.is_empty() {
        return;
    }

    let (poke, pokes) = mpsc::channel::<Poke>();
    let (ready_tx, ready) = async_channel::unbounded::<()>();

    let filter_dirs = dirs.clone();
    let event_poke = poke.clone();
    let handler = move |event: notify::Result<notify::Event>| match event {
        Ok(event) => {
            if event
                .paths
                .iter()
                .any(|p| is_settings_file(p, &filter_dirs))
            {
                let _ = event_poke.send(Poke::File);
            } else if event.paths.iter().any(|p| filter_dirs.contains(p)) {
                let _ = event_poke.send(Poke::Dir);
            }
        }
        Err(error) => log::warn!("settings hot reload: {error}"),
    };
    let mut watcher = match notify::recommended_watcher(handler) {
        Ok(w) => w,
        Err(error) => {
            log::warn!("settings hot reload: no watcher: {error}");
            return;
        }
    };
    for dir in &dirs {
        if let Err(error) = watcher.watch(dir, RecursiveMode::NonRecursive) {
            log::warn!(
                "settings hot reload: cannot watch {}: {error}",
                dir.display()
            );
        }
    }
    let watcher: SharedWatcher = Arc::new(Mutex::new(watcher));
    let mut arm = Arm::new(Arc::downgrade(&watcher), &dirs);
    arm.rearm();

    let spawned = std::thread::Builder::new()
        .name("kimbo-settings-watch".into())
        .spawn(move || debounce(pokes, ready_tx, arm));
    if let Err(error) = spawned {
        log::warn!("settings hot reload: no debounce thread: {error}");
        return;
    }

    let task = cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        while ready.recv().await.is_ok() {
            let again = cx.update(reload_files);
            if again {
                // A save of ours was still on its way: look again after
                // another quiet spell (its own event may have come first).
                // A failed save is not looked at again here: its retry
                // (with a backoff, in the store) writes and so brings an
                // event of its own.
                let _ = poke.send(Poke::File);
            }
        }
    });
    store::set_watch(
        cx,
        Watch {
            _watcher: watcher,
            _task: task,
        },
    );
}

/// The settings file watches: which file (by device and inode) each one
/// was armed on. Holds the watcher weakly, so dropping the [`Watch`] still
/// drops the watcher (and its handler, which ends the debounce thread).
struct Arm {
    watcher: Weak<Mutex<notify::RecommendedWatcher>>,
    files: Vec<PathBuf>,
    seen: HashMap<PathBuf, Option<(u64, u64)>>,
}

impl Arm {
    fn new(watcher: Weak<Mutex<notify::RecommendedWatcher>>, dirs: &[PathBuf]) -> Self {
        let files = dirs
            .iter()
            .flat_map(|d| [d.join(CONFIG_FILE), d.join(UI_PREFS_FILE)])
            .collect();
        Self {
            watcher,
            files,
            seen: HashMap::new(),
        }
    }

    /// Watches every settings file that is not the one watched before (new,
    /// or replaced by a rename). `true` when any file appeared, was
    /// replaced or went away since the last call.
    fn rearm(&mut self) -> bool {
        let Some(watcher) = self.watcher.upgrade() else {
            return false;
        };
        let mut changed = false;
        for file in &self.files {
            let now = std::fs::metadata(file)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| (m.dev(), m.ino()));
            if self.seen.get(file) == Some(&now) {
                continue;
            }
            changed = true;
            if now.is_some() {
                let mut watcher = watcher.lock().unwrap_or_else(|e| e.into_inner());
                if let Err(error) = watcher.watch(file, RecursiveMode::NonRecursive) {
                    log::warn!(
                        "settings hot reload: cannot watch {}: {error}",
                        file.display()
                    );
                }
            }
            self.seen.insert(file.clone(), now);
        }
        changed
    }
}

/// The debounce thread: after a poke, waits until [`RELOAD_DEBOUNCE`]
/// passes with no further poke, re-arms the file watches, then tells the
/// UI thread once when a settings file changed. Ends when the watcher and
/// the UI task are gone (every sender dropped) or the UI side is.
fn debounce(pokes: mpsc::Receiver<Poke>, ready: async_channel::Sender<()>, mut arm: Arm) {
    while let Ok(first) = pokes.recv() {
        let mut file = first == Poke::File;
        loop {
            match pokes.recv_timeout(RELOAD_DEBOUNCE) {
                Ok(p) => file |= p == Poke::File,
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        // Before the UI thread reads the files: an edit after this point
        // reaches a watch, one before it is in what the UI thread reads.
        let replaced = arm.rearm();
        if (file || replaced) && ready.try_send(()).is_err() {
            return;
        }
    }
}

/// `path` is `config.toml` or `ui-prefs.json` directly inside one of the
/// watched folders. The folders are canonical, and so is the parent before
/// comparing: a path may come as `/var/...` for `/private/var/...`.
fn is_settings_file(path: &Path, dirs: &[PathBuf]) -> bool {
    let name_matches = path
        .file_name()
        .is_some_and(|n| n == CONFIG_FILE || n == UI_PREFS_FILE);
    if !name_matches {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    if dirs.iter().any(|d| d == parent) {
        return true;
    }
    std::fs::canonicalize(parent).is_ok_and(|p| dirs.contains(&p))
}

/// Reads `config.toml` and `ui-prefs.json` again (own, else today's, whole
/// file; a deleted own file falls back to today's or the defaults) and
/// applies what changed. Bytes the store wrote itself are ignored. A file
/// that does not parse keeps the settings in effect and shows its error
/// toast, once until the file changes again.
pub fn reload(cx: &mut App) {
    reload_files(cx);
}

/// [`reload`]; `true` when a file was skipped because a save of the
/// store's is still on its way (look again later). A file whose save
/// failed is skipped too, without looking again: the store retries it.
fn reload_files(cx: &mut App) -> bool {
    let Some(data) = store::data(cx).cloned() else {
        return false;
    };
    store::count_reload(cx);
    let current = super::current(cx).clone();
    let mut again = false;
    let config_state = store::save_state(cx, CONFIG_FILE);
    let config = if config_state != SaveState::Clean {
        again |= config_state == SaveState::InFlight;
        current.config.clone()
    } else {
        reload_config(cx, &data).unwrap_or_else(|| current.config.clone())
    };
    let prefs_state = store::save_state(cx, UI_PREFS_FILE);
    let prefs = if prefs_state != SaveState::Clean {
        again |= prefs_state == SaveState::InFlight;
        current.prefs.clone()
    } else {
        reload_prefs(cx, &data).unwrap_or_else(|| current.prefs.clone())
    };
    let new = Settings { config, prefs };
    if new != current {
        store::replace_from_disk(cx, new);
    }
    again
}

/// The config read from disk; `None`: keep the one in effect.
fn reload_config(cx: &mut App, data: &DataPaths) -> Option<kimbo_config::AppConfig> {
    match data.read_with_source(CONFIG_FILE) {
        Err(error) => {
            log::warn!("settings hot reload: could not read config.toml: {error}");
            None
        }
        Ok(None) => {
            store::read_ok(cx, CONFIG_FILE);
            store::keep_broken_config(cx, None);
            Some(Settings::defaults().config)
        }
        Ok(Some((bytes, source))) => {
            let own = source == Source::Own;
            if own && store::wrote_bytes(cx, CONFIG_FILE, &bytes) {
                store::read_ok(cx, CONFIG_FILE);
                return None;
            }
            match model::parse_config(&bytes) {
                Ok(mut config) => {
                    store::read_ok(cx, CONFIG_FILE);
                    if own {
                        store::set_base(cx, CONFIG_FILE, &bytes);
                    }
                    store::keep_broken_config(cx, None);
                    adopt_font(&mut config, own);
                    normalize(&mut config);
                    Some(config)
                }
                Err(error) => {
                    // A broken own file is kept as config.toml.bak before
                    // the next save replaces it; today's is never written.
                    store::keep_broken_config(cx, own.then(|| bytes.clone()));
                    store::read_failed(cx, CONFIG_FILE, &bytes, &error);
                    None
                }
            }
        }
    }
}

/// The prefs read from disk; `None`: keep the ones in effect.
fn reload_prefs(cx: &mut App, data: &DataPaths) -> Option<UiPrefs> {
    match data.read_with_source(UI_PREFS_FILE) {
        Err(error) => {
            log::warn!("settings hot reload: could not read ui-prefs.json: {error}");
            None
        }
        Ok(None) => {
            store::read_ok(cx, UI_PREFS_FILE);
            Some(UiPrefs::default())
        }
        Ok(Some((bytes, source))) => {
            if source == Source::Own && store::wrote_bytes(cx, UI_PREFS_FILE, &bytes) {
                store::read_ok(cx, UI_PREFS_FILE);
                return None;
            }
            match prefs_from_json(&bytes) {
                (prefs, None) => {
                    store::read_ok(cx, UI_PREFS_FILE);
                    store::set_base(cx, UI_PREFS_FILE, &bytes);
                    Some(prefs)
                }
                (_, Some(error)) => {
                    store::read_failed(cx, UI_PREFS_FILE, &bytes, &error);
                    None
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_settings_files_in_watched_folders_count() {
        let tmp = std::env::temp_dir().join(format!("kimbo-watch-filter-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("sub")).unwrap();
        let dir = std::fs::canonicalize(&tmp).unwrap();
        let dirs = vec![dir.clone()];
        assert!(is_settings_file(&dir.join("config.toml"), &dirs));
        assert!(is_settings_file(&dir.join("ui-prefs.json"), &dirs));
        assert!(!is_settings_file(&dir.join(".config.toml.1.tmp"), &dirs));
        assert!(!is_settings_file(&dir.join("session.json"), &dirs));
        assert!(!is_settings_file(&dir.join("sub/config.toml"), &dirs));
        // The same folder through a non-canonical path (/var vs /private/var).
        assert!(is_settings_file(&tmp.join("sub/../config.toml"), &dirs));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
