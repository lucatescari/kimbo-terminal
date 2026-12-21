//! Closing a pane, a tab or a window and quitting: the busy check, the
//! question and what is done once it is answered.

use gpui::prelude::*;
use gpui::{AnyWindowHandle, App, WeakEntity, Window};

use crate::confirm::{busy_now, busy_panes, copy_for, BusyPane, ConfirmEvent, ConfirmKind};
use crate::controls::{perform, WindowControl};
use crate::pane::Pane;
use crate::panes::PaneId;
use crate::settings;
use crate::tabs::TabId;
use crate::KimboWindow;
use crate::QuitPending;

/// What a close request closes ([`KimboWindow::request_close_pane`] and
/// its siblings). Pane and tab by identity: the busy check may answer a
/// moment later, when indices have moved.
#[derive(Clone, Copy, Debug)]
enum CloseTarget {
    Pane(PaneId),
    Tab(TabId),
    Window,
}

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
        if self.close_blocked(cx) {
            return false;
        }
        if settings::current(cx).prefs.confirm_quit {
            let idle = {
                let app: &App = cx;
                let list = self.close_panes(CloseTarget::Window, app);
                busy_now(
                    list.iter()
                        .map(|(id, label, pane)| (*id, label.clone(), *pane)),
                )
                .is_some_and(|busy| busy.is_empty())
            };
            if !idle {
                self.request_close(CloseTarget::Window, window, cx);
                return false;
            }
        }
        let entry = self.book_window(cx);
        self.save_final_session(entry, cx);
        true
    }

    /// Closes the window (the red light, Window > Close), asking first
    /// when one of its panes runs a program. The last window then quits
    /// the app.
    pub fn request_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseTarget::Window, window, cx);
    }

    /// A close or quit is being asked or checked here, or a quit anywhere:
    /// a new request is dropped (the dialog up stays the only one).
    fn close_blocked(&self, cx: &App) -> bool {
        self.overlays.confirm.is_some() || self.close_check || crate::quit_pending(cx)
    }

    /// Closes `target`, first asking when "Confirm before quitting" is on
    /// and one of its panes runs a program.
    /// The busy check answers in this turn when every PTY lock is free
    /// ([`busy_now`]), so an idle close acts at once; otherwise it runs off
    /// the UI thread ([`busy_panes`]) and the close follows its answer.
    fn request_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_blocked(cx) {
            return;
        }
        if !settings::current(cx).prefs.confirm_quit {
            self.run_close(target, window, cx);
            return;
        }
        let found = {
            let app: &App = cx;
            let list = self.close_panes(target, app);
            match busy_now(
                list.iter()
                    .map(|(id, label, pane)| (*id, label.clone(), *pane)),
            ) {
                Some(busy) => Ok(busy),
                None => Err(busy_panes(list.into_iter(), app)),
            }
        };
        match found {
            Ok(busy) => self.decide_close(target, busy, window, cx),
            Err(check) => {
                self.close_check = true;
                cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
                    let busy = check.await;
                    this.update_in(cx, |this, window, cx| {
                        this.close_check = false;
                        if this.close_blocked(cx) {
                            return;
                        }
                        this.decide_close(target, busy, window, cx);
                    })
                    .ok();
                })
                .detach();
            }
        }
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
            CloseTarget::Window => (0..self.tabs.len()).collect(),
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

    /// The busy check answered: nothing busy closes now, else the
    /// question for `target` is asked. `Don't ask again` turns the
    /// preference off whatever the answer.
    fn decide_close(
        &mut self,
        target: CloseTarget,
        busy: Vec<BusyPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if busy.is_empty() {
            self.run_close(target, window, cx);
            return;
        }
        let kind = match target {
            CloseTarget::Pane(pane) => match self.tab_of(pane) {
                Some(ix) if self.tabs.panes(ix).len() > 1 => ConfirmKind::ClosePane,
                _ => ConfirmKind::CloseTab { busy: busy.len() },
            },
            CloseTarget::Tab(_) => ConfirmKind::CloseTab { busy: busy.len() },
            CloseTarget::Window => ConfirmKind::CloseWindow,
        };
        self.confirm_close(
            copy_for(kind, &busy),
            move |event, this, window, cx| {
                let ConfirmEvent::Decided {
                    confirmed,
                    dont_ask_again,
                } = event;
                if dont_ask_again {
                    settings::update(cx, |s| s.prefs.confirm_quit = false);
                }
                if confirmed {
                    this.run_close(target, window, cx);
                }
            },
            window,
            cx,
        );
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
        }
    }

    /// Quit (⌘Q, the app menu, the palette) with this window in front:
    /// asks here first when "Confirm before quitting" is on and a pane of
    /// any window runs a program (one dialog, here). Then, as before, this
    /// window saves itself, the app saves every window and the
    /// scrollback, flushes the settings, ends every shell and quits.
    pub(super) fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_blocked(cx) {
            return;
        }
        if !settings::current(cx).prefs.confirm_quit {
            self.quit_now(cx);
            return;
        }
        let found = {
            let app: &App = cx;
            let list = quit_panes(Some((window.window_handle(), &*self)), app);
            match busy_now(
                list.iter()
                    .map(|(id, label, pane)| (*id, label.clone(), *pane)),
            ) {
                Some(busy) => Ok(busy),
                None => Err(busy_panes(list.into_iter(), app)),
            }
        };
        match found {
            Ok(busy) if busy.is_empty() => self.quit_now(cx),
            Ok(busy) => self.ask_quit(busy, window, cx),
            Err(check) => {
                // Held by this window: if it goes before the check
                // answers, the pending quit goes with it.
                crate::set_quit_pending(cx, QuitPending::In(window.window_handle()));
                cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
                    let busy = check.await;
                    this.update_in(cx, |this, window, cx| {
                        crate::set_quit_pending(cx, QuitPending::None);
                        if busy.is_empty() {
                            this.quit_now(cx);
                        } else {
                            this.ask_quit(busy, window, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Asks the quit question for `busy` over this window. While it shows,
    /// every close and quit request in any window is dropped. The window
    /// holds the pending quit: if it goes without an answer (a path that
    /// skips the question), Quit works again in the others.
    pub(crate) fn ask_quit(
        &mut self,
        busy: Vec<BusyPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::set_quit_pending(cx, QuitPending::In(window.window_handle()));
        let shown = self.confirm_close(
            copy_for(ConfirmKind::Quit, &busy),
            |event, this, _, cx| {
                let ConfirmEvent::Decided {
                    confirmed,
                    dont_ask_again,
                } = event;
                if dont_ask_again {
                    settings::update(cx, |s| s.prefs.confirm_quit = false);
                }
                if confirmed {
                    this.quit_now(cx);
                } else {
                    crate::set_quit_pending(cx, QuitPending::None);
                }
            },
            window,
            cx,
        );
        if !shown {
            crate::set_quit_pending(cx, QuitPending::None);
        }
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

/// Every pane of every Kimbo window, each with its tab's label, windows
/// in the order they opened. `own` is the window gpui has out for the
/// dispatch (the app cannot reach it), read through its root instead.
pub(crate) fn quit_panes<'a>(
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
pub(crate) fn ask_quit_in_front(busy: Vec<BusyPane>, cx: &mut App) {
    let windows = cx.window_stack().unwrap_or_else(|| cx.windows());
    let front = cx
        .active_window()
        .into_iter()
        .chain(windows)
        .find_map(|w| w.downcast::<KimboWindow>());
    let asked = front.map(|w| {
        w.update(cx, |root, window, cx| {
            root.ask_quit(busy, window, cx);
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
