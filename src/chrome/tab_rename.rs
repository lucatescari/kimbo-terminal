//! Renaming a tab: a double click on its label, or right click then
//! `Rename`, makes the label editable where it sits: a one-line field in
//! the label's own place and size (13 px, no box of its own), prefilled
//! with the label and selected. While it is open the tab's outline turns
//! `fg-2` and its close button makes room ([`super::tab_row`]).
//!
//! Enter, or a click outside the field, or the field losing focus commits;
//! Escape cancels. Committing empty text clears the user name, so the
//! label falls back to the program title, the folder or the shell. The
//! field is not inside any terminal, so no key typed in it reaches a
//! shell. A name that was not edited is not saved as a user name (Enter on
//! the prefilled label keeps following the program's title).
//!
//! Test lookup keys: `tab-rename` (the field's box), `tab-menu` and
//! `tab-menu-item:Rename` (the context menu).

use gpui::prelude::*;
use gpui::{
    actions, anchored, deferred, div, point, px, AnyElement, App, Context, Div, Entity, KeyBinding,
    MouseButton, MouseDownEvent, Pixels, Point, Role, Stateful, Subscription, Window,
};

use crate::look::metrics::LISTBOX_WINDOW_MARGIN;
use crate::look::Look;
use crate::ui::field::QueryField;
use crate::ui::probe::Probe;
use crate::ui::{entering, menu_item, menu_panel};
use kimbo_core::workspace::TabId;

pub const KEY_CONTEXT: &str = "TabRename";

pub const RENAME_ITEM: &str = "Rename";
/// The rename field's placeholder and VoiceOver name.
pub const FIELD_LABEL: &str = "Tab name";

const FIELD_HEIGHT: f32 = 22.0;
const MENU_WIDTH: f32 = 140.0;

actions!(
    tab_rename,
    [
        /// Keep the typed name (Enter in the field).
        Commit,
        /// Leave the name as it was (Escape in the field).
        Cancel,
    ]
);

pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("enter", Commit, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(KEY_CONTEXT)),
    ]
}

/// A rename in progress.
pub struct TabRename {
    pub(crate) tab: TabId,
    pub(crate) field: Entity<QueryField>,
    /// The text the field was prefilled with.
    pub(crate) initial: String,
    pub(crate) _blur: Subscription,
    pub(crate) _changed: Subscription,
}

impl TabRename {
    pub fn tab(&self) -> TabId {
        self.tab
    }
}

/// The open context menu of a tab.
pub struct TabMenu {
    pub(crate) tab: TabId,
    pub(crate) at: Point<Pixels>,
}

/// What a rename field does on its view `V`: keep the typed name, or
/// leave the name as it was.
pub struct RenameHandlers<V> {
    pub commit: fn(&mut V, &mut Window, &mut Context<V>),
    pub cancel: fn(&mut V, &mut Window, &mut Context<V>),
}

impl<V> Clone for RenameHandlers<V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V> Copy for RenameHandlers<V> {}

/// The field that takes tab `ix`'s label's place: the room the label
/// had, the text where the label's text was.
pub fn editor<V: 'static>(
    rename: &TabRename,
    root: &Entity<V>,
    on: RenameHandlers<V>,
    cx: &App,
) -> Stateful<Div> {
    let shown = rename.field.read(cx).text().to_string();
    let commit = root.downgrade();
    let cancel = root.downgrade();
    let outside = root.downgrade();
    div()
        .id("tab-rename")
        .debug_selector(|| "tab-rename".into())
        .probe("tab-rename")
        // VoiceOver reads it as a text field named for what it edits,
        // with the text typed so far.
        .role(Role::TextInput)
        .aria_label(FIELD_LABEL)
        .aria_value(shown)
        .key_context(KEY_CONTEXT)
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .h(px(FIELD_HEIGHT))
        .on_action(move |_: &Commit, window, cx| {
            commit
                .update(cx, |this, cx| (on.commit)(this, window, cx))
                .ok();
        })
        .on_action(move |_: &Cancel, window, cx| {
            cancel
                .update(cx, |this, cx| (on.cancel)(this, window, cx))
                .ok();
        })
        // A press in the field neither selects nor drags the tab.
        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
            cx.stop_propagation()
        })
        .on_mouse_down_out(move |_: &MouseDownEvent, window, cx| {
            outside
                .update(cx, |this, cx| (on.commit)(this, window, cx))
                .ok();
        })
        .child(rename.field.clone())
}

/// The tab menu's popover, when one is open on a tab that is still there.
/// `rename` starts renaming tab `ix` on `root`, `close` closes the menu.
pub fn menu_overlay<V: 'static>(
    menu: Option<&TabMenu>,
    look: &Look,
    root: &Entity<V>,
    index_of: impl Fn(TabId) -> Option<usize>,
    rename: fn(&mut V, usize, &mut Window, &mut Context<V>),
    close: fn(&mut V, &mut Context<V>),
) -> Option<AnyElement> {
    let menu = menu?;
    let ix = index_of(menu.tab)?;
    let pick = root.downgrade();
    let outside = root.downgrade();
    let item = menu_item("tab-menu-item", RENAME_ITEM)
        .selector(format!("tab-menu-item:{RENAME_ITEM}"))
        .on_click(move |window, cx| {
            pick.update(cx, |this, cx| rename(this, ix, window, cx))
                .ok();
        });
    let list = menu_panel(look, "tab-menu", "Tab menu")
        .debug_selector(|| "tab-menu".into())
        .w(px(MENU_WIDTH))
        .on_mouse_down_out(move |_: &MouseDownEvent, _, cx| {
            outside.update(cx, close).ok();
        })
        .child(item);
    let list = entering("tab-menu-entering", list);
    Some(
        deferred(
            anchored()
                .position(point(menu.at.x, menu.at.y))
                .snap_to_window_with_margin(px(LISTBOX_WINDOW_MARGIN))
                .child(list),
        )
        .with_priority(1)
        .into_any_element(),
    )
}
