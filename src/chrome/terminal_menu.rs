//! The terminal's context menu: a right click the terminal takes (no
//! mouse reporting, or Shift held) opens it at the pointer, after the
//! click selected the word under it (or kept the selection it landed in).
//!
//! Each item runs an existing action on the terminal it was opened on, so
//! it does exactly what its key and the menu bar do: Copy, Paste (the same
//! `paste_clipboard`, so an image-only clipboard reaches Claude Code from
//! here too), Select All, Clear, Split Right, Split Down and Find. Each
//! shows its live shortcut, and an item whose action has no handler there
//! (Copy without a selection) is dimmed and does nothing.
//!
//! The menu is the kit's (the tab menu's look), entering as a popover does
//! (at rest at once with reduced motion), in a deferred layer over the
//! panes, dividers, mascot and HUD. It opens at the pointer and flips at
//! the window's edges. Escape, any other key, a press outside it, or its
//! terminal losing the focus closes it.
//!
//! Test lookup keys: `terminal-menu` and `terminal-menu-item:<label>`.

use gpui::prelude::*;
use gpui::{
    anchored, deferred, point, Action, AnyElement, App, Entity, MouseDownEvent, Pixels, Point,
    WeakEntity, Window,
};

use crate::keys::keymap;
use crate::keys::Chord;
use crate::look::Look;
use crate::term_view::TerminalView;
use crate::ui::{entering, menu_item, menu_panel, menu_separator};
use crate::KimboWindow;

/// The open menu: the terminal it acts on and where it opened.
pub struct TerminalMenu {
    pub(crate) view: WeakEntity<TerminalView>,
    pub(crate) at: Point<Pixels>,
}

/// One row of the menu, as the user sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuRow {
    Item {
        label: &'static str,
        /// Its live shortcut (`⌘C`), if it has one.
        shortcut: Option<String>,
        /// Its action has a handler on the terminal.
        enabled: bool,
    },
    Separator,
}

/// The menu's items in order, `None` for a separator.
fn entries() -> Vec<Option<(&'static str, Box<dyn Action>)>> {
    vec![
        Some(("Copy", Box::new(crate::Copy))),
        Some(("Paste", Box::new(crate::Paste))),
        Some(("Select All", Box::new(crate::SelectAll))),
        None,
        Some(("Clear", Box::new(crate::ClearBuffer))),
        None,
        Some(("Split Right", Box::new(crate::SplitRight))),
        Some(("Split Down", Box::new(crate::SplitDown))),
        Some(("Find…", Box::new(crate::Find))),
    ]
}

/// The live shortcut of `action`: a registry action's chord, else the
/// fixed binding's (⌘C, ⌘V, ⌘A).
fn shortcut(action: &dyn Action, cx: &App) -> Option<String> {
    if let Some(chord) = keymap::chord_for_action(cx, action) {
        return Some(chord.display());
    }
    let bindings = cx.key_bindings();
    let bindings = bindings.borrow();
    let binding = bindings.bindings_for_action(action).last()?;
    let keystroke = binding.keystrokes().first()?;
    Chord::from_keystroke(keystroke.inner()).map(|c| c.display())
}

/// The rows of a menu open on `view`, with each item's enabled state as
/// the terminal's handlers give it now.
pub fn rows(view: &Entity<TerminalView>, window: &Window, cx: &App) -> Vec<MenuRow> {
    let focus = view.read(cx).focus_handle().clone();
    entries()
        .into_iter()
        .map(|entry| match entry {
            None => MenuRow::Separator,
            Some((label, action)) => MenuRow::Item {
                label,
                shortcut: shortcut(action.as_ref(), cx),
                enabled: window.is_action_available_in(action.as_ref(), &focus, cx),
            },
        })
        .collect()
}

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

/// The menu's popover, when one is open on a terminal that has the focus.
pub fn overlay(
    menu: Option<&TerminalMenu>,
    view: Option<Entity<TerminalView>>,
    look: &Look,
    root: &Entity<KimboWindow>,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let menu = menu?;
    let view = view?;
    let outside = root.downgrade();
    let mut list = menu_panel(look, "terminal-menu", "Terminal menu")
        .debug_selector(|| "terminal-menu".into())
        .on_mouse_down_out(move |_: &MouseDownEvent, _, cx| {
            outside
                .update(cx, |this, cx| {
                    this.close_terminal_menu(cx);
                })
                .ok();
        });
    let focus = view.read(cx).focus_handle().clone();
    for (ix, entry) in entries().into_iter().enumerate() {
        let Some((label, action)) = entry else {
            list = list.child(menu_separator(look));
            continue;
        };
        let enabled = window.is_action_available_in(action.as_ref(), &focus, cx);
        let keys = shortcut(action.as_ref(), cx);
        let root = root.downgrade();
        let focus = focus.clone();
        let item = menu_item(("terminal-menu-item", ix), label)
            .selector(format!("terminal-menu-item:{label}"))
            .shortcut(keys)
            .disabled(!enabled)
            .on_click(move |window, cx| {
                root.update(cx, |this, cx| {
                    this.close_terminal_menu(cx);
                })
                .ok();
                // The terminal it opened on takes the action, as its key
                // would send it there.
                window.focus(&focus, cx);
                window.dispatch_action(action.boxed_clone(), cx);
            });
        list = list.child(item);
    }
    let list = entering("terminal-menu-entering", list);
    Some(
        deferred(anchored().position(point(menu.at.x, menu.at.y)).child(list))
            .with_priority(1)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_in_order_with_separators() {
        let labels: Vec<Option<&str>> = entries().iter().map(|e| e.as_ref().map(|e| e.0)).collect();
        assert_eq!(
            labels,
            [
                Some("Copy"),
                Some("Paste"),
                Some("Select All"),
                None,
                Some("Clear"),
                None,
                Some("Split Right"),
                Some("Split Down"),
                Some("Find…"),
            ]
        );
    }
}
