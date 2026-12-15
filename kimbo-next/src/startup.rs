//! What a window starts from: today's settings, look and tabs, read
//! through [`DataPaths`] (own folder first, then today's Kimbo, read only).
//!
//! `run()` installs a [`Startup`] global ([`install`], which also makes its
//! [`Look`] the shared one); `KimboWindow::new` opens one tab per saved tab
//! and saves its own changes through the same `DataPaths`. Without the
//! global (tests, the bench) a window opens as before: one tab, the
//! built-in look, and nothing is saved.

use std::path::PathBuf;

use crate::data::{DataPaths, OrderedWriter, SESSION_FILE};
use crate::look::{self, Look};
use crate::session::{self, SessionFile, ShapeNode, WindowEntry};
use crate::settings::apply::look_for;
use crate::settings::model::{OpenOnLaunch, Settings};

/// The window session `session_tabs` reads and `save_session` writes.
pub const MAIN_WINDOW: &str = "main";

pub struct Startup {
    pub data: DataPaths,
    /// The look the settings give ([`look_for`]): the theme from own
    /// `themes/`, then today's, then the built-ins.
    pub look: Look,
    /// One entry per tab: the folder it opens in (`None`: the default).
    /// Which tabs depends on `prefs.startup` ([`Startup::load`]).
    pub tabs: Vec<Option<PathBuf>>,
    pub active: usize,
    /// With `OpenOnLaunch::Last`, the saved windows in order: the launch
    /// opens one window per entry ([`crate::open_launch_windows`]), each
    /// with its split trees and scrollback. Empty otherwise (one window
    /// from `tabs`).
    pub windows: Vec<WindowEntry>,
    /// The key of the saved window that was in front last.
    pub focused: Option<String>,
    /// Scrollback bytes the launch may still replay, all restored panes
    /// together (starts at the save's own cap, `MAX_SESSION_BYTES`).
    pub restore_budget: usize,
    /// Panes the launch may still restore, all windows together (starts at
    /// [`crate::session::restore::MAX_RESTORED_PANES`]).
    pub restore_panes_left: usize,
    /// Where a tab with no folder opens (`$HOME`), as in today's Kimbo.
    pub home: Option<PathBuf>,
}

impl gpui::Global for Startup {}

impl Startup {
    /// What a window opens with under `settings`: `Last` opens the saved
    /// tabs, `Home` one tab at home, `Workspace` one tab at
    /// `prefs.last_workspace` when it is an existing folder, else at home.
    pub fn load(data: DataPaths, settings: &Settings) -> Startup {
        let look = look_for(settings, Some(&data));
        let mut windows = Vec::new();
        let mut focused = None;
        let (tabs, active) = match settings.prefs.startup {
            OpenOnLaunch::Last => {
                let session = data.load_session();
                if let Some(s) = &session {
                    windows = s.windows.clone();
                    focused = s.focused.clone();
                }
                session_tabs(session.as_ref())
            }
            OpenOnLaunch::Home => (vec![None], 0),
            OpenOnLaunch::Workspace => (
                vec![settings.prefs.last_workspace.clone().filter(|p| p.is_dir())],
                0,
            ),
        };
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .filter(|h| h.is_dir());
        Startup {
            data,
            look,
            tabs,
            active,
            windows,
            focused,
            restore_budget: crate::session::book::MAX_SESSION_BYTES,
            restore_panes_left: crate::session::restore::MAX_RESTORED_PANES,
            home,
        }
    }

    /// The folder a tab opens in: `cwd`, else [`Startup::home`].
    pub fn launch_dir(&self, cwd: Option<PathBuf>) -> Option<PathBuf> {
        cwd.or_else(|| self.home.clone())
    }
}

/// Sets `startup` as the [`Startup`] global and its look as the shared
/// [`Look`] (every window redraws). Call before opening the main window.
pub fn install(cx: &mut gpui::App, startup: Startup) {
    look::install(cx, startup.look.clone());
    cx.set_global(startup);
}

/// Writes session snapshots off the UI thread, one at a time, newest wins
/// (an [`OrderedWriter`] for `session.json`).
#[derive(Clone)]
pub struct SessionWriter {
    inner: OrderedWriter,
}

impl SessionWriter {
    pub fn new(data: DataPaths) -> Self {
        SessionWriter {
            inner: OrderedWriter::new(data, SESSION_FILE),
        }
    }

    /// Takes a number for the next write (on the UI thread, in order).
    pub fn issue(&self) -> u64 {
        self.inner.issue()
    }

    /// Writes `session` as write number `seq` unless a newer one is on disk.
    /// True when this write ran and landed.
    pub fn write(&self, seq: u64, session: &SessionFile) -> bool {
        matches!(
            self.inner.write(seq, &session::to_bytes(session)),
            Some(Ok(()))
        )
    }

    /// How many writes ran so far, failed ones included.
    pub fn writes_run(&self) -> u64 {
        self.inner.writes_run()
    }

    /// True once after a write failed: the caller saves again on its next
    /// tick instead of treating that snapshot as saved.
    pub fn take_failed(&self) -> bool {
        self.inner.take_failed().is_some()
    }

    /// Some issued write has not finished (or was skipped for a newer one
    /// still running).
    pub fn pending(&self) -> bool {
        self.inner.pending()
    }
}

/// The index of the saved active tab among the tabs that opened (`opened`
/// says, per saved tab, whether its shell started). When the active one
/// failed, the nearest opened tab before it, else the first.
pub fn remap_active(opened: &[bool], active: usize) -> usize {
    let before = opened
        .iter()
        .take(active.saturating_add(1))
        .filter(|o| **o)
        .count();
    before.saturating_sub(1)
}

/// The tabs to open from a saved session: window `"main"` if present, else
/// the first window by key. A tab whose folder is empty or no longer an
/// existing directory opens at the default (`None`). Never empty; the
/// active index is clamped to the last tab.
pub fn session_tabs(session: Option<&SessionFile>) -> (Vec<Option<PathBuf>>, usize) {
    let window = session.and_then(|s| {
        s.windows
            .iter()
            .find(|w| w.key == MAIN_WINDOW)
            .or_else(|| s.windows.first())
    });
    let Some(window) = window else {
        return (vec![None], 0);
    };
    let mut tabs: Vec<Option<PathBuf>> = window
        .tabs
        .iter()
        .map(|t| {
            let cwd = match t.tree.leaves().first() {
                Some(ShapeNode::Leaf { cwd: Some(c), .. }) => c.as_str(),
                _ => return None,
            };
            let p = match cwd.strip_prefix("~/") {
                Some(rest) => {
                    PathBuf::from(std::env::var_os("HOME").filter(|h| !h.is_empty())?).join(rest)
                }
                None => PathBuf::from(cwd),
            };
            p.is_dir().then_some(p)
        })
        .collect();
    if tabs.is_empty() {
        tabs.push(None);
    }
    let active = window.active_tab.min(tabs.len() - 1);
    (tabs, active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{TabEntry, WindowEntry};

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn temp(tag: &str) -> TempDir {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-startup-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    fn window(cwds: &[&str], active_index: usize) -> WindowEntry {
        WindowEntry {
            key: String::new(),
            bounds: None,
            active_tab: active_index,
            tabs: cwds
                .iter()
                .map(|c| TabEntry {
                    name: Some("t".into()),
                    user_name: None,
                    title_override: None,
                    focused_leaf: 0,
                    tree: ShapeNode::leaf((!c.is_empty()).then(|| (*c).to_string())),
                })
                .collect(),
        }
    }
    fn session(windows: Vec<(&str, WindowEntry)>) -> SessionFile {
        SessionFile {
            version: 2,
            windows: windows
                .into_iter()
                .map(|(k, mut w)| {
                    w.key = k.to_string();
                    w
                })
                .collect(),
            saved_at: 0,
            focused: None,
        }
    }

    #[test]
    fn session_tabs_missing_or_empty_cwd_open_at_home() {
        let t = temp("missing");
        let a = t.0.join("a");
        let b = t.0.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let s = session(vec![(
            "main",
            window(
                &[a.to_str().unwrap(), "", "/no/such/dir", b.to_str().unwrap()],
                9,
            ),
        )]);
        assert_eq!(
            session_tabs(Some(&s)),
            (vec![Some(a), None, None, Some(b)], 3)
        );
    }

    #[test]
    fn session_writer_newest_wins() {
        let t = temp("writer");
        let data = DataPaths::new(t.0.join("legacy"), t.0.join("own"));
        let w = SessionWriter::new(data.clone());
        let old = session(vec![("main", window(&["/old"], 0))]);
        let new = session(vec![("main", window(&["/new"], 0))]);
        let (a, b) = (w.issue(), w.issue());
        assert!(w.pending());
        w.write(b, &new);
        w.write(a, &old); // older, finishes last: skipped
        assert!(!w.pending());
        assert_eq!(data.load_session(), Some(new));
        assert!(!t.0.join("legacy").exists());
    }

    #[test]
    fn failed_write_asks_for_a_retry_until_one_lands() {
        let t = temp("retry");
        // `own` sits under a regular file, so every write fails.
        std::fs::write(t.0.join("blocker"), "x").unwrap();
        let data = DataPaths::new(t.0.join("legacy"), t.0.join("blocker/own"));
        let w = SessionWriter::new(data.clone());
        let s = session(vec![("main", window(&["/a"], 0))]);
        assert!(!w.take_failed(), "nothing failed yet");
        w.write(w.issue(), &s);
        assert!(w.take_failed(), "the failed write is reported");
        assert!(!w.take_failed(), "reported once");
        // The folder becomes writable; the retry lands and reports nothing.
        std::fs::remove_file(t.0.join("blocker")).unwrap();
        w.write(w.issue(), &s);
        assert!(!w.take_failed());
        assert_eq!(data.load_session(), Some(s));
    }

    #[test]
    fn remap_active_skips_tabs_that_failed() {
        // Saved active 2; tab 1 failed: the active tab is now index 1.
        assert_eq!(remap_active(&[true, false, true, true], 2), 1);
        // The active one failed: the nearest opened before it.
        assert_eq!(remap_active(&[true, true, false, true], 2), 1);
        // Nothing before it opened: the first.
        assert_eq!(remap_active(&[false, false, true], 1), 0);
        assert_eq!(remap_active(&[true, true, true], 2), 2);
    }

    #[test]
    fn session_tabs_without_session_is_one_home_tab() {
        assert_eq!(session_tabs(None), (vec![None], 0));
        let empty = session(vec![("main", window(&[], 4))]);
        assert_eq!(session_tabs(Some(&empty)), (vec![None], 0));
    }

    #[test]
    fn session_tabs_prefers_main_window() {
        let t = temp("main");
        let a = t.0.join("a");
        let m = t.0.join("m");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&m).unwrap();
        let s = session(vec![
            ("a", window(&[a.to_str().unwrap()], 0)),
            ("main", window(&[m.to_str().unwrap(), ""], 1)),
        ]);
        assert_eq!(session_tabs(Some(&s)), (vec![Some(m), None], 1));
        let only_a = session(vec![("a", window(&[a.to_str().unwrap()], 0))]);
        assert_eq!(session_tabs(Some(&only_a)), (vec![Some(a)], 0));
    }
}
