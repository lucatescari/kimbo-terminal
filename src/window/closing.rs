//! Closing a pane, a tab or a window and quitting: the busy check, the
//! question and what is done once it is answered.

use gpui::prelude::*;
use gpui::{AnyWindowHandle, App, Task, WeakEntity, Window};

use kimbo_core::workspace::{BusyPane, CloseTarget, Cmd, ConfirmKind, Msg, Workspace};

use crate::confirm::{busy_now, busy_panes, copy_for, ConfirmEvent};
use crate::controls::{perform, WindowControl};
use crate::pane::Pane;
use crate::panes::PaneId;
use crate::settings;
use crate::KimboWindow;
use crate::QuitPending;

impl KimboWindow {
    /// Closes the focused pane of the tab in front: the one entry point of
    /// ⌘W, File > Close Pane and the palette's Close pane. A tab's last
    /// pane closes the tab. When it runs a program and "Confirm before
    /// quitting" is on, asks first ([`Self::request_close`]). A window with
    /// no terminal closes.
    pub fn request_close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.request_close(CloseTarget::Window, window, cx);
            return;
        }
        let pane = self.tabs.panes(self.tabs.active()).active();
        self.request_close(CloseTarget::Pane(pane), window, cx);
    }

    /// Closes the tab in front with all its panes (⌘⇧W, the palette's
    /// Close tab), asking first when one runs a program. The last tab
    /// closes the window, as does a window with no terminal.
    pub fn request_close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.request_close(CloseTarget::Window, window, cx);
            return;
        }
        self.request_close_tab_at(self.tabs.active(), window, cx);
    }

    /// Closes tab `ix` with all its panes (its x button), asking first
    /// when one runs a program, as ⌘⇧W does.
    pub fn request_close_tab_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.id(ix);
        self.request_close(CloseTarget::Tab(tab), window, cx);
    }

    /// A close macOS starts on this window (not Kimbo's red light or
    /// menus). True lets it close now, after saving the session: nothing
    /// is busy, or "Confirm before quitting" is off. False while a
    /// question or busy check is up here (or a quit anywhere), and when
    /// it asks or checks now; a confirmed close then closes the window
    /// itself.
    pub(super) fn os_close_request(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut cmds = self.ask_to_close(CloseTarget::Window, cx);
        if let [Cmd::CheckBusy(target)] = cmds[..] {
            cmds = self.check_busy(target, window, cx);
        }
        if cmds == [Cmd::Close(CloseTarget::Window)] {
            let entry = self.book_window(cx);
            self.save_final_session(entry, cx);
            return true;
        }
        self.run_cmds(cmds, window, cx);
        false
    }

    /// Closes the window (the red light, Window > Close), asking first
    /// when one of its panes runs a program. The last window then quits
    /// the app.
    pub fn request_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseTarget::Window, window, cx);
    }

    /// A question is up here, or a quit is pending anywhere: a new request
    /// is dropped (the dialog up stays the only one).
    fn close_blocked(&self, cx: &App) -> bool {
        self.overlays.confirm.is_some() || crate::quit_pending(cx)
    }

    /// What closing `target` takes: a busy check first when "Confirm
    /// before quitting" is on.
    fn ask_to_close(&mut self, target: CloseTarget, cx: &App) -> Vec<Cmd> {
        let msg = Msg::CloseRequested {
            target,
            confirm: settings::current(cx).prefs.confirm_quit,
            blocked: self.close_blocked(cx),
        };
        self.workspace.update(msg)
    }

    /// Closes `target`, first asking when "Confirm before quitting" is on
    /// and one of its panes runs a program.
    fn request_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<Self>) {
        let cmds = self.ask_to_close(target, cx);
        self.run_cmds(cmds, window, cx);
    }

    fn run_cmds(&mut self, cmds: Vec<Cmd>, window: &mut Window, cx: &mut Context<Self>) {
        for cmd in cmds {
            match cmd {
                Cmd::CheckBusy(target) => {
                    let next = self.check_busy(target, window, cx);
                    self.run_cmds(next, window, cx);
                }
                Cmd::Ask { target, kind, busy } => self.ask_close(target, kind, &busy, window, cx),
                Cmd::StopConfirming => settings::update(cx, |s| s.prefs.confirm_quit = false),
                Cmd::Close(target) => self.run_close(target, window, cx),
                Cmd::DropQuit => crate::set_quit_pending(cx, QuitPending::None),
            }
        }
    }

    /// Finds the busy panes of `target` and returns what follows from them.
    /// Returns nothing when a PTY lock is taken: the check then runs off
    /// the UI thread, and what follows runs when it answers.
    fn check_busy(
        &mut self,
        target: CloseTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Cmd> {
        let found = {
            let app: &App = cx;
            let panes = match target {
                CloseTarget::App => quit_panes(Some((window.window_handle(), &*self)), app),
                _ => self.close_panes(target, app),
            };
            find_busy(panes, app)
        };
        let check = match found {
            Ok(busy) => return self.busy_found(target, busy, cx),
            Err(check) => check,
        };
        if target == CloseTarget::App {
            // Held by this window: if it goes before the check answers,
            // the pending quit goes with it.
            crate::set_quit_pending(cx, QuitPending::In(window.window_handle()));
        }
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            let busy = check.await;
            this.update_in(cx, |this, window, cx| {
                if target == CloseTarget::App {
                    crate::set_quit_pending(cx, QuitPending::None);
                }
                let cmds = this.busy_found(target, busy, cx);
                this.run_cmds(cmds, window, cx);
            })
            .ok();
        })
        .detach();
        Vec::new()
    }

    fn busy_found(&mut self, target: CloseTarget, busy: Vec<BusyPane>, cx: &App) -> Vec<Cmd> {
        let split = match target {
            CloseTarget::Pane(pane) => self
                .tab_of(pane)
                .is_some_and(|ix| self.tabs.panes(ix).len() > 1),
            _ => false,
        };
        let blocked = self.close_blocked(cx);
        self.workspace.update(Msg::BusyFound {
            busy,
            split,
            blocked,
        })
    }

    /// The panes `target` would close, each with its tab's label.
    fn close_panes<'a>(
        &'a self,
        target: CloseTarget,
        cx: &'a App,
    ) -> Vec<(PaneId, String, &'a Pane)> {
        let tabs: Vec<usize> = match target {
            CloseTarget::Pane(pane) => {
                let Some(ix) = self.tab_of(pane) else {
                    return Vec::new();
                };
                let label = self.tabs.label(ix);
                return self
                    .tabs
                    .panes(ix)
                    .view(pane)
                    .map(|view| (pane, label, view.read(cx).pane()))
                    .into_iter()
                    .collect();
            }
            CloseTarget::Tab(tab) => self.tabs.index_of(tab).into_iter().collect(),
            CloseTarget::Window | CloseTarget::App => (0..self.tabs.len()).collect(),
        };
        let mut list = Vec::new();
        for ix in tabs {
            let label = self.tabs.label(ix);
            let group = self.tabs.panes(ix);
            for id in group.ids() {
                if let Some(view) = group.view(id) {
                    list.push((id, label.clone(), view.read(cx).pane()));
                }
            }
        }
        list
    }

    /// The tab that holds `pane`.
    fn tab_of(&self, pane: PaneId) -> Option<usize> {
        (0..self.tabs.len()).find(|ix| self.tabs.panes(*ix).view(pane).is_some())
    }

    /// Asks before closing `target`. While a quit question shows, every
    /// close and quit request in any window is dropped. The window holds
    /// the pending quit: if it goes without an answer (a path that skips
    /// the question), Quit works again in the others.
    fn ask_close(
        &mut self,
        target: CloseTarget,
        kind: ConfirmKind,
        busy: &[BusyPane],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let quits = target == CloseTarget::App;
        if quits {
            crate::set_quit_pending(cx, QuitPending::In(window.window_handle()));
        }
        let shown = self.confirm_close(
            copy_for(kind, busy),
            move |event, this, window, cx| {
                let ConfirmEvent::Decided {
                    confirmed,
                    dont_ask_again,
                } = event;
                let cmds = this.workspace.update(Msg::Answered {
                    target,
                    confirmed,
                    dont_ask_again,
                });
                this.run_cmds(cmds, window, cx);
            },
            window,
            cx,
        );
        if quits && !shown {
            crate::set_quit_pending(cx, QuitPending::None);
        }
    }

    /// Closes `target` now, if it is still there.
    fn run_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            CloseTarget::Pane(pane) => {
                if let Some(ix) = self.tab_of(pane) {
                    self.close_pane(ix, pane, window, cx);
                }
            }
            CloseTarget::Tab(tab) => {
                if let Some(ix) = self.tabs.index_of(tab) {
                    self.close_tab(ix, window, cx);
                }
            }
            CloseTarget::Window => self.close_window(window, cx),
            CloseTarget::App => self.quit_now(cx),
        }
    }

    /// Quit (⌘Q, the app menu, the palette) with this window in front:
    /// asks here first when "Confirm before quitting" is on and a pane of
    /// any window runs a program (one dialog, here). Then, as before, this
    /// window saves itself, the app saves every window and the
    /// scrollback, flushes the settings, ends every shell and quits.
    pub(super) fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseTarget::App, window, cx);
    }

    /// Quits now: this window saves itself (gpui has it out, so the app
    /// cannot reach it), then [`crate::quit_saving_with`] saves the rest,
    /// ends every shell (this window's through their killers) and quits.
    fn quit_now(&mut self, cx: &mut Context<Self>) {
        self.save_session_blocking(cx);
        settings::store::flush_blocking(cx);
        let mut killers = Vec::new();
        self.tabs
            .for_each_view(cx, |view, _| killers.push(view.pane().killer()));
        crate::quit_saving_with(killers, cx);
    }

    /// Closes the window (red light, Window > Close) after saving the
    /// session, as Quit does.
    fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self.book_window(cx);
        self.save_final_session(entry, cx);
        perform(WindowControl::Close, window, cx);
    }
}

/// Which of `panes` are busy: at once when every PTY lock is free
/// ([`busy_now`]), so an idle close acts in the same turn, else a check
/// off the UI thread ([`busy_panes`]).
fn find_busy(
    panes: Vec<(PaneId, String, &Pane)>,
    cx: &App,
) -> Result<Vec<BusyPane>, Task<Vec<BusyPane>>> {
    let now = busy_now(
        panes
            .iter()
            .map(|(id, label, pane)| (*id, label.clone(), *pane)),
    );
    now.ok_or_else(|| busy_panes(panes.into_iter(), cx))
}

/// Quit with no Kimbo window in front: asks first in the window in front
/// when "Confirm before quitting" is on and a pane runs a program, then
/// quits ([`crate::quit_saving`]).
pub(crate) fn request_quit_app(cx: &mut App) {
    let mut workspace = Workspace::default();
    let cmds = workspace.update(Msg::CloseRequested {
        target: CloseTarget::App,
        confirm: settings::current(cx).prefs.confirm_quit,
        blocked: crate::quit_pending(cx),
    });
    if cmds != [Cmd::CheckBusy(CloseTarget::App)] {
        run_quit_cmds(cmds, cx);
        return;
    }
    let found = {
        let app: &App = cx;
        find_busy(quit_panes(None, app), app)
    };
    let mut answer = move |busy, cx: &mut App| {
        let cmds = workspace.update(Msg::BusyFound {
            busy,
            split: false,
            blocked: false,
        });
        run_quit_cmds(cmds, cx);
    };
    match found {
        Ok(busy) => answer(busy, cx),
        Err(check) => {
            crate::set_quit_pending(cx, QuitPending::App);
            cx.spawn(async move |cx: &mut gpui::AsyncApp| {
                let busy = check.await;
                cx.update(|cx| {
                    crate::set_quit_pending(cx, QuitPending::None);
                    answer(busy, cx);
                });
            })
            .detach();
        }
    }
}

/// The end of [`request_quit_app`]: the question or the quit.
fn run_quit_cmds(cmds: Vec<Cmd>, cx: &mut App) {
    for cmd in cmds {
        match cmd {
            Cmd::Ask { busy, .. } => ask_quit_in_front(busy, cx),
            Cmd::Close(_) => crate::quit_saving(cx),
            Cmd::CheckBusy(_) | Cmd::StopConfirming | Cmd::DropQuit => {}
        }
    }
}

/// Every pane of every Kimbo window, each with its tab's label, windows
/// in the order they opened. `own` is the window gpui has out for the
/// dispatch (the app cannot reach it), read through its root instead.
fn quit_panes<'a>(
    own: Option<(AnyWindowHandle, &'a KimboWindow)>,
    cx: &'a App,
) -> Vec<(PaneId, String, &'a Pane)> {
    let mut roots: Vec<(u64, &KimboWindow)> = Vec::new();
    if let Some((handle, root)) = own {
        roots.push((handle.window_id().as_u64(), root));
    }
    for handle in cx.windows() {
        if own.is_some_and(|(own, _)| own == handle) {
            continue;
        }
        if let Some(root) = handle
            .downcast::<KimboWindow>()
            .and_then(|w| w.read(cx).ok())
        {
            roots.push((handle.window_id().as_u64(), root));
        }
    }
    roots.sort_by_key(|(id, _)| *id);
    roots
        .into_iter()
        .flat_map(|(_, root)| root.close_panes(CloseTarget::Window, cx))
        .collect()
}

/// Ends the shell process tree of every pane in every window the app can
/// reach (Quit, after the save). The window out for a dispatch is
/// skipped: it hands its own over ([`crate::quit_saving_with`]).
pub(crate) fn kill_all_panes(cx: &mut App) {
    for window in cx.windows() {
        if let Some(window) = window.downcast::<KimboWindow>() {
            window
                .update(cx, |root, _, cx| {
                    root.tabs
                        .for_each_view(cx, |view, _| view.pane().kill_tree());
                })
                .ok();
        }
    }
}

/// Asks the quit question for `busy` in the window in front (else the
/// first Kimbo window), and brings that window (and the app) to the
/// front so the question is seen. With no window to ask in, quits.
fn ask_quit_in_front(busy: Vec<BusyPane>, cx: &mut App) {
    let windows = cx.window_stack().unwrap_or_else(|| cx.windows());
    let front = cx
        .active_window()
        .into_iter()
        .chain(windows)
        .find_map(|w| w.downcast::<KimboWindow>());
    let asked = front.map(|w| {
        w.update(cx, |root, window, cx| {
            root.ask_close(CloseTarget::App, ConfirmKind::Quit, &busy, window, cx);
            if root.overlays.confirm.is_some() && crate::os::may_activate() {
                cx.activate(true);
                window.activate_window();
            }
        })
        .is_ok()
    });
    if asked != Some(true) {
        crate::quit_saving(cx);
    }
}
