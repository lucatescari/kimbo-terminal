//! The window's handlers for its actions: the menu items, the shortcuts
//! and the palette's rows.

use gpui::prelude::*;
use gpui::{Div, Stateful};

use super::opening::open_fresh_window_from;
use crate::controls::{perform, WindowControl};
use crate::palette::model::PaletteMode;
use crate::panes::SplitDirection;
use crate::settings_ui::SettingsPage;
use crate::term_view::find_bar::{CloseFind, FindNext, FindPrev};
use crate::term_view::FindStep;
use crate::KimboWindow;
use crate::{
    CheckForUpdates, ClearBuffer, ClosePane, CloseTab, CloseWindow, Find, FocusPaneDown,
    FocusPaneLeft, FocusPaneRight, FocusPaneUp, GoToWaitingAgent, MinimizeWindow, NewTab,
    NewWindow, NextTab, OpenSettings, OpenSettingsAppearance, OpenSettingsFont,
    OpenSettingsKeybinds, PrevTab, Quit, ReopenClosedTab, ResumeAllClaude, ResumeClaude,
    SelectTab1, SelectTab2, SelectTab3, SelectTab4, SelectTab5, SelectTab6, SelectTab7, SelectTab8,
    SelectTab9, ShowWhatsNew, SplitDown, SplitRight, ToggleCommandPalette, ToggleFullscreen,
    ToggleProjects, ZoomWindow,
};

type Root = Stateful<Div>;

impl KimboWindow {
    /// Wires every action the window handles to `root`.
    pub(super) fn with_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        let root = root.when(self.overlays.confirm.is_some(), |root| {
            hold_shortcuts(root, cx)
        });
        let root = self.window_actions(root, cx);
        let root = self.view_actions(root, cx);
        let root = self.tab_actions(root, cx);
        self.pane_actions(root, cx)
    }

    /// The window itself, and quitting.
    fn window_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        root.on_action(
            cx.listener(|this, _: &CloseWindow, window, cx| this.request_close_window(window, cx)),
        )
        .on_action(cx.listener(|_, _: &MinimizeWindow, window, cx| {
            perform(WindowControl::Minimize, window, cx)
        }))
        .on_action(
            cx.listener(|_, _: &ZoomWindow, window, cx| perform(WindowControl::Zoom, window, cx)),
        )
        .on_action(cx.listener(|_, _: &ToggleFullscreen, window, cx| {
            perform(WindowControl::ToggleFullscreen, window, cx)
        }))
        // Asks first when a pane runs a program; then saves (a folder
        // changed in the last 2 s is not lost) and quits. The action
        // stops here: the app-level handler is for no window in front.
        .on_action(cx.listener(|this, _: &Quit, window, cx| this.request_quit(window, cx)))
        // ⌘N with this window in front: the new one cascades from it.
        .on_action(cx.listener(|_, _: &NewWindow, window, cx| {
            let display = window.display(cx).map(|d| (d.id(), d.visible_bounds()));
            open_fresh_window_from(window.bounds(), display, cx).detach_and_log_err(cx);
        }))
    }

    /// What shows over the panes, and clearing one.
    fn view_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        root.on_action(cx.listener(|this, _: &ClearBuffer, _, cx| {
            if let Some(view) = this.tabs.active_view() {
                view.update(cx, |view, cx| view.clear_buffer(cx));
            }
        }))
        .on_action(cx.listener(|this, _: &Find, window, cx| this.toggle_find(window, cx)))
        // Only while the bar is open: otherwise Escape in the terminal
        // finds no handler and reaches the program, and the menu shows the
        // match steps disabled.
        .when(self.find_open, |root| {
            root.on_action(
                cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)),
            )
            .on_action(cx.listener(|this, _: &FindNext, _, cx| this.step_find(FindStep::Next, cx)))
            .on_action(cx.listener(|this, _: &FindPrev, _, cx| this.step_find(FindStep::Prev, cx)))
        })
        // ⌘K: closed, open on Commands; open in any mode, close.
        .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
            if this.palette().is_some() {
                this.close_palette(window, cx);
            } else {
                this.open_palette(PaletteMode::Commands, window, cx);
            }
        }))
        // ⌘O: closed, open on Projects; open on Projects, close; open in
        // another mode, switch to Projects.
        .on_action(cx.listener(|this, _: &ToggleProjects, window, cx| {
            let mode = this.palette().map(|p| p.read(cx).mode());
            if mode == Some(PaletteMode::Projects) {
                this.close_palette(window, cx);
            } else {
                this.open_palette(PaletteMode::Projects, window, cx);
            }
        }))
        .on_action(
            cx.listener(|this, _: &OpenSettings, window, cx| this.toggle_settings(window, cx)),
        )
        // Palette rows: open at the page, or switch an open dialog to it.
        .on_action(cx.listener(|this, _: &OpenSettingsAppearance, window, cx| {
            this.open_settings(Some(SettingsPage::Appearance), window, cx)
        }))
        .on_action(cx.listener(|this, _: &OpenSettingsFont, window, cx| {
            this.open_settings(Some(SettingsPage::Font), window, cx)
        }))
        .on_action(cx.listener(|this, _: &OpenSettingsKeybinds, window, cx| {
            this.open_settings(Some(SettingsPage::Keybinds), window, cx)
        }))
        // The result shows in About. A check or a download that runs goes
        // on, as About's own button is off meanwhile.
        .on_action(cx.listener(|this, _: &CheckForUpdates, window, cx| {
            this.open_settings(Some(SettingsPage::About), window, cx);
            if !crate::updater::state::status(cx).busy() {
                crate::updater::state::check(cx, true);
            }
        }))
        .when(crate::release_notes::available(cx), |root| {
            root.on_action(|_: &ShowWhatsNew, window, cx| {
                crate::release_notes::open_latest(window.window_handle(), cx)
            })
        })
    }

    /// Opening, closing and switching tabs. Closing the pane sits here too, as
    /// the last pane closes its tab.
    fn tab_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        root.on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            // Only while this window has a closed tab or a close still
            // being captured: File > Reopen Closed Tab shows disabled
            // otherwise (gpui validates menu items with
            // `is_action_available`).
            .when(
                !self.workspace.closed.is_empty() || self.workspace.closed.pending() > 0,
                |root| {
                    root.on_action(cx.listener(|this, _: &ReopenClosedTab, window, cx| {
                        this.reopen_closed_tab(window, cx)
                    }))
                },
            )
            // A held ⌘W or ⌘⇧W closes once: each repeat of the key would
            // close the next pane or tab, then the window.
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                if !crate::platform::key_is_held() {
                    this.request_close_pane(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if !crate::platform::key_is_held() {
                    this.close_active_tab(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.activate_next(window, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| this.activate_prev(window, cx)))
            .on_action(
                cx.listener(|this, _: &GoToWaitingAgent, _, cx| this.go_to_waiting_agent(cx)),
            )
            .on_action(cx.listener(|this, _: &ResumeClaude, w, cx| this.resume_claude_here(w, cx)))
            .on_action(
                cx.listener(|this, _: &ResumeAllClaude, w, cx| this.resume_all_claude(w, cx)),
            )
            .on_action(cx.listener(|this, _: &SelectTab1, w, cx| this.activate_tab(0, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab2, w, cx| this.activate_tab(1, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab3, w, cx| this.activate_tab(2, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab4, w, cx| this.activate_tab(3, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab5, w, cx| this.activate_tab(4, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab6, w, cx| this.activate_tab(5, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab7, w, cx| this.activate_tab(6, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab8, w, cx| this.activate_tab(7, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab9, w, cx| this.activate_tab(8, w, cx)))
    }

    /// Splitting and moving between panes.
    fn pane_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        root.on_action(cx.listener(|this, _: &SplitRight, window, cx| {
            this.split(SplitDirection::Right, window, cx)
        }))
        .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
            this.split(SplitDirection::Down, window, cx)
        }))
        .on_action(cx.listener(|this, _: &FocusPaneUp, w, cx| this.focus_cycle(false, w, cx)))
        .on_action(cx.listener(|this, _: &FocusPaneLeft, w, cx| this.focus_cycle(false, w, cx)))
        .on_action(cx.listener(|this, _: &FocusPaneDown, w, cx| this.focus_cycle(true, w, cx)))
        .on_action(cx.listener(|this, _: &FocusPaneRight, w, cx| this.focus_cycle(true, w, cx)))
    }
}

/// While a close or quit question shows, the window's own shortcuts wait:
/// nothing changes behind the dialog. Its own keys (Tab, Enter, Space,
/// Escape) are its actions, not these.
fn hold_shortcuts(root: Root, cx: &mut Context<KimboWindow>) -> Root {
    macro_rules! hold {
        ($root:expr, $($action:ty),* $(,)?) => {{
            let root = $root;
            $(let root = root.capture_action(
                cx.listener(|_, _: &$action, _, cx| cx.stop_propagation()),
            );)*
            root
        }};
    }
    hold!(
        root,
        NewTab,
        ReopenClosedTab,
        ClearBuffer,
        Find,
        CloseFind,
        FindNext,
        FindPrev,
        ToggleCommandPalette,
        ToggleProjects,
        OpenSettings,
        OpenSettingsAppearance,
        OpenSettingsFont,
        OpenSettingsKeybinds,
        CheckForUpdates,
        ShowWhatsNew,
        SplitRight,
        SplitDown,
        FocusPaneUp,
        FocusPaneLeft,
        FocusPaneDown,
        FocusPaneRight,
        NextTab,
        PrevTab,
        GoToWaitingAgent,
        ResumeClaude,
        ResumeAllClaude,
        SelectTab1,
        SelectTab2,
        SelectTab3,
        SelectTab4,
        SelectTab5,
        SelectTab6,
        SelectTab7,
        SelectTab8,
        SelectTab9,
    )
}
