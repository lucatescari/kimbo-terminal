//! What a window starts from: today's settings, look and tabs, read
//! through [`DataPaths`] (own folder first, then today's Kimbo, read only).
//!
//! `run()` installs a [`Startup`] global ([`install`], which also makes its
//! [`Look`] the shared one); `KimboWindow::new` opens one tab per saved tab
//! and saves its own changes through the same `DataPaths`. Without the
//! global (tests, the bench) a window opens as before: one tab, the
//! built-in look, and nothing is saved.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use crate::data::DataPaths;
use crate::look::{self, sources::load_look, Look};
use crate::session::{SessionFile, ShapeNode};

/// The window session `session_tabs` reads and `save_session` writes.
pub const MAIN_WINDOW: &str = "main";

pub struct Startup {
    pub data: DataPaths,
    /// The look today's settings give ([`load_look`]): own `config.toml`
    /// over today's, the theme from own `themes/`, then today's, then the
    /// built-ins.
    pub look: Look,
    /// One entry per tab: the folder it opens in (`None`: the default).
    pub tabs: Vec<Option<PathBuf>>,
    pub active: usize,
    /// Where a tab with no folder opens (`$HOME`), as in today's Kimbo.
    pub home: Option<PathBuf>,
}

impl gpui::Global for Startup {}

impl Startup {
    pub fn load(data: DataPaths) -> Startup {
        let look = load_look(&data);
        let (tabs, active) = session_tabs(data.load_session().as_ref());
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .filter(|h| h.is_dir());
        Startup {
            data,
            look,
            tabs,
            active,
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

/// Writes session snapshots off the UI thread, one at a time, newest wins:
/// each write takes a number; a write that finds a newer one already on
/// disk is skipped, so a slow older write never lands after a newer one,
/// and two writes never share `DataPaths::write`'s temp file.
#[derive(Clone)]
pub struct SessionWriter {
    data: DataPaths,
    lock: Arc<parking_lot::Mutex<()>>,
    written: Arc<AtomicU64>,
    issued: Arc<AtomicU64>,
    /// The last write that ran failed, and nobody has asked for a retry yet.
    failed: Arc<AtomicBool>,
    /// Writes that ran (not the ones skipped for a newer write).
    ran: Arc<AtomicU64>,
}

impl SessionWriter {
    pub fn new(data: DataPaths) -> Self {
        SessionWriter {
            data,
            lock: Arc::default(),
            written: Arc::default(),
            issued: Arc::default(),
            failed: Arc::default(),
            ran: Arc::default(),
        }
    }

    /// Takes a number for the next write (on the UI thread, in order).
    pub fn issue(&self) -> u64 {
        self.issued.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Writes `session` as write number `seq` unless a newer one is on disk.
    pub fn write(&self, seq: u64, session: &SessionFile) {
        let _one_at_a_time = self.lock.lock();
        if self.written.load(Ordering::SeqCst) >= seq {
            return;
        }
        self.ran.fetch_add(1, Ordering::SeqCst);
        match self.data.save_session(session) {
            Ok(()) => self.failed.store(false, Ordering::SeqCst),
            Err(error) => {
                log::warn!("could not save the session: {error:#}");
                self.failed.store(true, Ordering::SeqCst);
            }
        }
        // `written = seq` is set even after a failure on purpose: it only
        // orders writes (a slow older one must not land after a newer one)
        // and keeps `pending()` from reporting a write that already ran as
        // outstanding. Retrying a failed write is the `failed` flag's job:
        // the caller saves the same snapshot again under a new, higher seq.
        self.written.store(seq, Ordering::SeqCst);
    }

    /// How many writes ran so far, failed ones included.
    pub fn writes_run(&self) -> u64 {
        self.ran.load(Ordering::SeqCst)
    }

    /// True once after a write failed: the caller saves again on its next
    /// tick instead of treating that snapshot as saved.
    pub fn take_failed(&self) -> bool {
        self.failed.swap(false, Ordering::SeqCst)
    }

    /// Some issued write has not finished (or was skipped for a newer one
    /// still running).
    pub fn pending(&self) -> bool {
        self.written.load(Ordering::SeqCst) < self.issued.load(Ordering::SeqCst)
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
