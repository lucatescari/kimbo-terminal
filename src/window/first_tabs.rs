//! The tabs a window opens with: one per folder, or a saved window's.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{App, Window};
use kimbo_core::settings::ClaudeResume;

use super::opening::{free_window_key, is_later_window_key};
use super::Opening;
use crate::look::Look;
use crate::panes::PaneId;
use crate::session::book::SessionBook;
use crate::session::WindowEntry;
use crate::settings;
use crate::startup::{remap_active, Startup, MAIN_WINDOW};
use crate::tabs::Tabs;
use crate::KimboWindow;

/// What a new window's tabs come from.
pub(super) enum TabsPlan {
    /// One tab per folder, and the index of the tab in front.
    Dirs(Vec<Option<PathBuf>>, usize),
    /// A saved window.
    Saved {
        entry: WindowEntry,
        data: crate::data::DataPaths,
        home: Option<PathBuf>,
    },
}

/// The scrollback files restored panes came from: the pane, the file's
/// name and its raw length.
type Adopted = Vec<(PaneId, String, usize)>;

impl TabsPlan {
    /// What `opening` opens. With a [`Startup`] global (the app) the main
    /// window gets the restored tabs, without one (tests, the bench)
    /// `None`: one tab. A fresh window opens one tab in the default folder
    /// either way.
    pub(super) fn new(opening: &Opening, cx: &App) -> Option<Self> {
        match opening {
            // Without a `Startup` global too: the folder decides.
            Opening::FreshAt(dir) => Some(TabsPlan::Dirs(vec![Some(dir.clone())], 0)),
            _ => cx.try_global::<Startup>().map(|s| {
                let dirs = || -> TabsPlan {
                    let dirs: Vec<Option<PathBuf>> =
                        s.tabs.iter().map(|t| s.launch_dir(t.clone())).collect();
                    TabsPlan::Dirs(dirs, s.active)
                };
                match opening {
                    Opening::Session => dirs(),
                    Opening::Restore(n) => match s.windows.get(*n) {
                        Some(entry) => TabsPlan::Saved {
                            entry: entry.clone(),
                            data: s.data.clone(),
                            home: s.home.clone(),
                        },
                        None => dirs(),
                    },
                    Opening::Fresh | Opening::FreshAt(_) => {
                        TabsPlan::Dirs(vec![s.launch_dir(None)], 0)
                    }
                }
            }),
        }
    }

    /// Opens the tabs and brings the right one to the front.
    pub(super) fn open(
        self,
        tabs: &mut Tabs,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> Adopted {
        let (opened, adopted, active) = match self {
            TabsPlan::Dirs(cwds, active) => {
                let opened = cwds
                    .into_iter()
                    .map(|cwd| open_one(tabs, cwd, look, window, cx))
                    .collect();
                (opened, Vec::new(), active)
            }
            TabsPlan::Saved { entry, data, home } => {
                let (opened, adopted) = restore_tabs(&entry, &data, home, tabs, look, window, cx);
                (opened, adopted, entry.active_tab)
            }
        };
        let active = remap_active(&opened, active);
        if !tabs.is_empty() && active.min(tabs.len() - 1) != tabs.active() {
            tabs.activate(active.min(tabs.len() - 1), window, cx);
        }
        adopted
    }
}

/// The window's key in the session: `main`, its saved one when that is
/// free, else a new one.
pub(super) fn window_key(opening: &Opening, plan: Option<&TabsPlan>, cx: &App) -> String {
    let taken = SessionBook::taken_keys(cx);
    match (opening, plan) {
        (Opening::Restore(0), _) => MAIN_WINDOW.to_string(),
        (Opening::Restore(_), Some(TabsPlan::Saved { entry, .. }))
            if is_later_window_key(&entry.key) && !taken.contains(&entry.key) =>
        {
            entry.key.clone()
        }
        _ => free_window_key(&taken),
    }
}

/// One tab in `cwd`. False (and logged) when its shell did not start.
fn open_one(
    tabs: &mut Tabs,
    cwd: Option<PathBuf>,
    look: &Look,
    window: &mut Window,
    cx: &mut Context<KimboWindow>,
) -> bool {
    let result = tabs.new_tab_at(cwd, look, window, cx);
    if let Err(error) = &result {
        log::error!("could not start the terminal: {error:#}");
    }
    result.is_ok()
}

/// Restores `entry`'s tabs within the launch's scrollback and pane budgets.
/// Returns, per saved tab, whether it opened, and the files it used.
fn restore_tabs(
    entry: &WindowEntry,
    data: &crate::data::DataPaths,
    home: Option<PathBuf>,
    tabs: &mut Tabs,
    look: &Look,
    window: &mut Window,
    cx: &mut Context<KimboWindow>,
) -> (Vec<bool>, Adopted) {
    let mut opened = Vec::new();
    let mut adopted = Vec::new();
    let mut budget = cx.global::<Startup>().restore_budget;
    let mut panes_left = cx.global::<Startup>().restore_panes_left;
    let automatic = settings::current(cx).prefs.claude_resume == ClaudeResume::Automatic;
    let mut starts_left = cx.global::<Startup>().claude_starts_left;
    if !automatic {
        starts_left = 0;
    }
    for tab in &entry.tabs {
        // Past the launch's pane cap: the tab is dropped.
        if panes_left == 0 {
            crate::session::restore::note_pane_cap();
            opened.push(false);
            continue;
        }
        let restored = tabs.restore_tab(
            tab,
            data,
            home.as_deref(),
            &mut budget,
            &mut panes_left,
            &mut starts_left,
            look,
            window,
            cx,
        );
        match restored {
            Ok(files) => {
                adopted.extend(files);
                opened.push(true);
            }
            // That tab opens as one default pane.
            Err(error) => {
                log::error!("could not restore a tab: {error:#}");
                opened.push(open_one(tabs, home.clone(), look, window, cx));
            }
        }
    }
    // Every tab past the cap: the window still gets one
    // default pane.
    if tabs.is_empty() && opened.iter().all(|o| !o) && !opened.is_empty() {
        opened = vec![open_one(tabs, home.clone(), look, window, cx)];
    }
    let startup = cx.global_mut::<Startup>();
    startup.restore_budget = budget;
    startup.restore_panes_left = panes_left;
    if automatic {
        startup.claude_starts_left = starts_left;
    }
    (opened, adopted)
}
