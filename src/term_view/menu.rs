//! The terminal's context menu: a right click the terminal takes (no
//! mouse reporting, or Shift held) opens it at the pointer, after the
//! click selected the word under it (or kept the selection it landed in).
//!
//! Each item runs an existing action on the terminal it was opened on, so
//! it does exactly what its key and the menu bar do: Copy, Paste (the same
//! `paste_clipboard`, so an image-only clipboard reaches Claude Code from
//! here too), Select All, Clear, Split Right, Split Down and Find. Each
//! shows its live shortcut, and an item whose action has no handler there
//! (Copy without a selection) is dimmed and does nothing. On the name of a
//! file, Read in Kimbo comes first.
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
    anchored, deferred, point, Action, AnyElement, App, Context, Entity, MouseDownEvent, Pixels,
    Point, WeakEntity, Window,
};

use crate::keys::keymap;
use crate::keys::Chord;
use crate::look::Look;
use crate::term_view::TerminalView;
use crate::ui::{entering, menu_item, menu_panel, menu_separator};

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

type Entry = Option<(&'static str, Box<dyn Action>)>;

/// The items every menu has, `None` for a separator.
fn entries() -> Vec<Entry> {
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

/// The items of the menu open on `view`, in order.
fn entries_on(view: &Entity<TerminalView>, cx: &App) -> Vec<Entry> {
    let mut all: Vec<Entry> = Vec::new();
    if view.read(cx).menu_link().is_some() {
        all.push(Some(("Read in Kimbo", Box::new(crate::ReadInKimbo))));
        all.push(None);
    }
    all.extend(entries());
    all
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
    entries_on(view, cx)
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

/// The menu's popover, when one is open on a terminal that has the focus.
/// `close` closes the menu on `root`.
pub fn overlay<V: 'static>(
    menu: Option<&TerminalMenu>,
    view: Option<Entity<TerminalView>>,
    look: &Look,
    root: &Entity<V>,
    close: fn(&mut V, &mut Context<V>),
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let menu = menu?;
    let view = view?;
    let outside = root.downgrade();
    let mut list = menu_panel(look, "terminal-menu", "Terminal menu")
        .debug_selector(|| "terminal-menu".into())
        .on_mouse_down_out(move |_: &MouseDownEvent, _, cx| {
            outside.update(cx, close).ok();
        });
    let focus = view.read(cx).focus_handle().clone();
    for (ix, entry) in entries_on(&view, cx).into_iter().enumerate() {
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
                root.update(cx, close).ok();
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
