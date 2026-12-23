//! The window's side of [`crate::host::WindowHost`] and of What's new's
//! [`crate::whats_new::Presenter`].

use gpui::{AnyWindowHandle, App, Window};

use kimbo_core::attention::{Need, Raiser};
use kimbo_core::reading::Target;
use kimbo_core::showing::Refusal;

use crate::host::{BadgedPane, HostPane, WindowHost};
use crate::panes::PaneId;
use crate::settings::model::SplitTarget;
use crate::settings_ui::SettingsPage;
use crate::tabs::Tabs;
use crate::whats_new::notes::Entry;
use crate::whats_new::view::ImageLoader;
use crate::whats_new::{OnClose, Presenter};
use crate::KimboWindow;

pub(crate) fn window_host() -> WindowHost {
    WindowHost {
        panes,
        pane_window,
        focus_pane,
        badge_pane,
        open_lineage,
        show_file,
        kill_all_panes: super::kill_all_panes,
        open_about,
    }
}

pub(crate) fn whats_new_presenter() -> Presenter {
    Presenter {
        bubble: show_whats_new_bubble,
        dialog: show_whats_new,
    }
}

fn panes(cx: &App) -> Vec<HostPane> {
    let mut out = Vec::new();
    for window in cx.windows() {
        let Some(window) = window.downcast::<KimboWindow>() else {
            continue;
        };
        let Ok(root) = window.read(cx) else {
            continue;
        };
        let tabs = root.tabs();
        for ix in 0..tabs.len() {
            let group = tabs.panes(ix);
            for id in group.ids() {
                let Some(view) = group.view(id) else {
                    continue;
                };
                out.push(HostPane {
                    id,
                    pid: view.read(cx).pane().pid(),
                    front: ix == tabs.active(),
                    unseen: tabs.unseen_need(ix, id),
                });
            }
        }
    }
    out
}

fn tab_holding(tabs: &Tabs, pane: PaneId) -> Option<usize> {
    (0..tabs.len()).find(|&ix| tabs.panes(ix).ids().contains(&pane))
}

fn pane_window(cx: &App, pane: PaneId) -> Option<AnyWindowHandle> {
    cx.windows().into_iter().find(|w| {
        w.downcast::<KimboWindow>()
            .and_then(|handle| handle.read(cx).ok())
            .is_some_and(|root| tab_holding(root.tabs(), pane).is_some())
    })
}

fn focus_pane(cx: &mut App, pane: PaneId, activate: bool) {
    let Some(handle) = pane_window(cx, pane).and_then(|w| w.downcast::<KimboWindow>()) else {
        return;
    };
    handle
        .update(cx, |root, window, cx| {
            if activate {
                window.activate_window();
            }
            // The dialog has the keys; the pane is not to take them.
            if root.dialog_open() {
                return;
            }
            let tabs = root.tabs();
            let Some(ix) = tab_holding(tabs, pane) else {
                return;
            };
            if tabs.active() != ix {
                root.tabs_mut().focus_ahead(ix, pane, cx);
                root.activate_tab(ix, window, cx);
            }
            root.focus_pane(pane, window, cx);
        })
        .ok();
}

fn badge_pane(
    cx: &mut App,
    window: AnyWindowHandle,
    pane: PaneId,
    need: Need,
) -> Option<BadgedPane> {
    let active = cx.active_window() == Some(window);
    let handle = window.downcast::<KimboWindow>()?;
    handle
        .update(cx, |root, _, cx| {
            let tabs = root.tabs();
            let ix = tab_holding(tabs, pane)?;
            let label = tabs.label(ix);
            let folder = tabs
                .pane_info_for(ix, pane)
                .and_then(|info| info.cwd)
                .and_then(|cwd| cwd.file_name().map(|n| n.to_string_lossy().into_owned()));
            let in_front = tabs.watched(ix, pane, true) && !root.dialog_open();
            root.tabs_mut().mark(ix, pane, Raiser::Claude, need, active);
            cx.notify();
            Some(BadgedPane {
                label,
                folder,
                in_front,
            })
        })
        .ok()
        .flatten()
}

fn open_lineage(
    cx: &mut App,
    pane: PaneId,
    command: Vec<String>,
    target: SplitTarget,
) -> Option<AnyWindowHandle> {
    let handle = cx.windows().into_iter().find_map(|w| {
        let handle = w.downcast::<KimboWindow>()?;
        handle
            .read(cx)
            .is_ok_and(|root| root.tabs().tab_of_pane(pane).is_some())
            .then_some(handle)
    })?;
    let opened = handle
        .update(cx, |root, window, cx| {
            root.open_lineage(pane, command, target, window, cx)
        })
        .unwrap_or(false);
    opened.then_some(handle.into())
}

fn show_file(cx: &mut App, pane: PaneId, file: Target) -> Result<(), Refusal> {
    let handle = pane_window(cx, pane)
        .and_then(|w| w.downcast::<KimboWindow>())
        .ok_or(Refusal::NoPane)?;
    handle
        .update(cx, |root, window, cx| {
            root.show_document(pane, file, window, cx)
        })
        .unwrap_or(Err(Refusal::Failed))
}

fn open_about(window: &mut Window, cx: &mut App) {
    let Some(Some(root)) = window.root::<KimboWindow>() else {
        return;
    };
    // The click runs inside the window's own listener: open Settings
    // once that update ends.
    window.defer(cx, move |window, cx| {
        root.update(cx, |root, cx| {
            root.open_settings(Some(SettingsPage::About), window, cx)
        });
    });
}

fn show_whats_new_bubble(
    window: AnyWindowHandle,
    entries: Vec<Entry>,
    images: ImageLoader,
    on_close: Option<OnClose>,
    cx: &mut App,
) {
    let Some(handle) = window.downcast::<KimboWindow>() else {
        return;
    };
    handle
        .update(cx, |root, window, cx| {
            root.show_whats_new_bubble(entries, images, on_close, window, cx)
        })
        .ok();
}

fn show_whats_new(
    window: AnyWindowHandle,
    entries: Vec<Entry>,
    images: ImageLoader,
    on_close: Option<OnClose>,
    cx: &mut App,
) {
    let Some(handle) = window.downcast::<KimboWindow>() else {
        return;
    };
    handle
        .update(cx, |root, window, cx| {
            root.show_whats_new_then(entries, images, on_close, window, cx)
        })
        .ok();
}
