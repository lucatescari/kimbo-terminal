//! The window's side of the terminal's context menu
//! ([`crate::chrome::terminal_menu`]).

use gpui::{App, Entity, Pixels, Point, Window};

use crate::chrome::terminal_menu::{rows, MenuRow, TerminalMenu};
use crate::term_view::TerminalView;
use crate::KimboWindow;

impl KimboWindow {
    /// Opens the terminal menu of `view` at window position `at`
    /// (replacing one already open). Not while a dialog is up.
    pub(crate) fn open_terminal_menu(
        &mut self,
        view: &Entity<TerminalView>,
        at: Point<Pixels>,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.dialog_open() {
            return;
        }
        self.close_tab_menu(cx);
        self.mascot().update(cx, |m, cx| {
            m.close_menu(cx);
        });
        self.terminal_menu = Some(TerminalMenu {
            view: view.downgrade(),
            at,
        });
        cx.notify();
    }

    /// Closes the terminal menu; whether one was open.
    pub(crate) fn close_terminal_menu(&mut self, cx: &mut gpui::Context<Self>) -> bool {
        let was = self.terminal_menu.take().is_some();
        if was {
            cx.notify();
        }
        was
    }

    /// The open terminal menu's rows, for tests and accessibility checks.
    pub fn terminal_menu(&self, window: &Window, cx: &App) -> Option<Vec<MenuRow>> {
        let view = self.terminal_menu.as_ref()?.view.upgrade()?;
        Some(rows(&view, window, cx))
    }

    /// The open menu's terminal, while it still has the focus; else the
    /// menu is dropped (its terminal closed, or another took the keys).
    pub(crate) fn live_terminal_menu(
        &mut self,
        window: &Window,
        cx: &App,
    ) -> Option<Entity<TerminalView>> {
        let view = self.terminal_menu.as_ref()?.view.upgrade();
        let live = view.filter(|v| v.read(cx).focus_handle().is_focused(window));
        if live.is_none() {
            self.terminal_menu = None;
        }
        live
    }
}
