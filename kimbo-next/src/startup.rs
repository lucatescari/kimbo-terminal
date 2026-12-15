//! What a window starts from: today's settings, theme and tabs, read
//! through [`DataPaths`] (own folder first, then today's Kimbo, read only).
//!
//! `run()` installs a [`Startup`] global; `KimboWindow::new` opens one tab
//! per saved tab and saves its own changes through the same `DataPaths`.
//! Without the global (tests, the bench) a window opens as before: one tab,
//! kimbo-dark, and nothing is saved.

use std::path::PathBuf;

use kimbo_config::bridge::BridgeSession;
use kimbo_config::{AppConfig, JsonResolvedTheme};

use crate::data::DataPaths;

/// The window session `session_tabs` reads and `save_session` writes.
pub const MAIN_WINDOW: &str = "main";

pub struct Startup {
    pub data: DataPaths,
    pub config: AppConfig,
    pub theme: JsonResolvedTheme,
    /// One entry per tab: the folder it opens in (`None`: the default).
    pub tabs: Vec<Option<PathBuf>>,
    pub active: usize,
}

impl gpui::Global for Startup {}

impl Startup {
    pub fn load(data: DataPaths) -> Startup {
        let config = data.load_config();
        let theme = data.theme_for(&config);
        let (tabs, active) = session_tabs(data.load_session().as_ref());
        Startup {
            data,
            config,
            theme,
            tabs,
            active,
        }
    }
}

/// The tabs to open from a saved session: window `"main"` if present, else
/// the first window by key. A tab whose folder is empty or no longer an
/// existing directory opens at the default (`None`). Never empty; the
/// active index is clamped to the last tab.
pub fn session_tabs(session: Option<&BridgeSession>) -> (Vec<Option<PathBuf>>, usize) {
    let window = session.and_then(|s| {
        s.windows
            .get(MAIN_WINDOW)
            .or_else(|| s.windows.values().next())
    });
    let Some(window) = window else {
        return (vec![None], 0);
    };
    let mut tabs: Vec<Option<PathBuf>> = window
        .tabs
        .iter()
        .map(|t| {
            let p = PathBuf::from(&t.cwd);
            (!t.cwd.is_empty() && p.is_dir()).then_some(p)
        })
        .collect();
    if tabs.is_empty() {
        tabs.push(None);
    }
    let active = window.active_index.min(tabs.len() - 1);
    (tabs, active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kimbo_config::bridge::{TabSession, WindowSession};
    use std::collections::BTreeMap;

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
    fn window(cwds: &[&str], active_index: usize) -> WindowSession {
        WindowSession {
            tabs: cwds
                .iter()
                .map(|c| TabSession {
                    cwd: (*c).into(),
                    name: "t".into(),
                    user_name: None,
                })
                .collect(),
            active_index,
            saved_at: 0,
        }
    }
    fn session(windows: Vec<(&str, WindowSession)>) -> BridgeSession {
        BridgeSession {
            version: 1,
            windows: windows
                .into_iter()
                .map(|(k, w)| (k.to_string(), w))
                .collect::<BTreeMap<_, _>>(),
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
