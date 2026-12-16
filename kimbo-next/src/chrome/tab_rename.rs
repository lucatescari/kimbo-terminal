//! Renaming a tab: a double click on its label, or right click then
//! `Rename`, puts a one-line field in place of the label (13 px, `raised`
//! fill, 1 px `fg` ring, radius 6, at least 8 characters wide, at most
//! 200 px), prefilled with the label and selected.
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
    actions, anchored, deferred, div, point, px, AnyElement, App, Div, Entity, FontWeight,
    KeyBinding, MouseButton, MouseDownEvent, Pixels, Point, Role, Stateful, Subscription, Window,
};
use kimbo_config::look::GEIST;

use crate::look::metrics::{
    LINE, LISTBOX_OPTION_HEIGHT, LISTBOX_PAD, LISTBOX_WINDOW_MARGIN, RADIUS_POPOVER,
    RADIUS_ROW_TIGHT, TAB_LABEL_MAX_WIDTH,
};
use crate::look::ui::floating_layer;
use crate::look::widgets::swallow_mouse;
use crate::look::{text, Look, TokenKey};
use crate::palette::field::{FieldTextSize, QueryField, QueryFieldEvent};
use crate::tabs::TabId;
use crate::KimboWindow;

/// The key context of the field's box.
pub const KEY_CONTEXT: &str = "TabRename";

/// The longest user name, in characters.
pub const TITLE_MAX_CHARS: usize = 64;

/// The menu's only item.
pub const RENAME_ITEM: &str = "Rename";
/// The rename field's placeholder and VoiceOver name.
pub const FIELD_LABEL: &str = "Tab name";

const FIELD_HEIGHT: f32 = 22.0;
const FIELD_PAD_X: f32 = 6.0;
const FIELD_RADIUS: f32 = 6.0;
const MIN_CHARS: usize = 8;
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

/// `raw` as a tab name: control characters (line breaks and tabs
/// included) and bidirectional controls dropped, trimmed, cut to
/// [`TITLE_MAX_CHARS`]. `None` when nothing is left.
pub fn clean_title(raw: &str) -> Option<String> {
    let kept: String = raw
        .chars()
        .filter(|c| !c.is_control() && !crate::confirm::is_bidi_control(*c))
        .collect();
    let cut: String = kept.trim().chars().take(TITLE_MAX_CHARS).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}

/// A rename in progress.
pub struct TabRename {
    tab: TabId,
    field: Entity<QueryField>,
    /// The text the field was prefilled with.
    initial: String,
    _blur: Subscription,
    _changed: Subscription,
}

impl TabRename {
    pub fn tab(&self) -> TabId {
        self.tab
    }
}

/// The open context menu of a tab.
pub struct TabMenu {
    tab: TabId,
    at: Point<Pixels>,
}

impl KimboWindow {
    /// The index of the tab whose name is being edited.
    pub fn renaming_tab(&self) -> Option<usize> {
        let rename = self.tab_rename.as_ref()?;
        self.tabs().index_of(rename.tab)
    }

    /// The open tab menu: its tab's index and its items.
    pub fn tab_menu(&self) -> Option<(usize, Vec<String>)> {
        let menu = self.tab_menu.as_ref()?;
        let ix = self.tabs().index_of(menu.tab)?;
        Some((ix, vec![RENAME_ITEM.to_string()]))
    }

    /// Opens the context menu of tab `ix` at `at`.
    pub(crate) fn open_tab_menu(
        &mut self,
        ix: usize,
        at: Point<Pixels>,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.dialog_open() || ix >= self.tabs().len() {
            return;
        }
        self.tab_menu = Some(TabMenu {
            tab: self.tabs().id(ix),
            at,
        });
        cx.notify();
    }

    /// Closes the tab menu; whether one was open.
    pub(crate) fn close_tab_menu(&mut self, cx: &mut gpui::Context<Self>) -> bool {
        let was = self.tab_menu.take().is_some();
        if was {
            cx.notify();
        }
        was
    }

    /// Starts editing the name of tab `ix`: the field takes the keys.
    pub fn start_rename(&mut self, ix: usize, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.dialog_open() || ix >= self.tabs().len() {
            return;
        }
        self.tab_menu = None;
        if self.tab_rename.is_some() {
            self.commit_rename(window, cx);
        }
        let initial = self.tabs().label(ix);
        let field = cx.new(|cx| {
            let mut field =
                QueryField::new(FIELD_LABEL.into(), cx).with_text_size(FieldTextSize::Desc);
            field.set_text(&initial, cx);
            field.select_all_text(cx);
            field
        });
        let focus = gpui::Focusable::focus_handle(field.read(cx), cx);
        let blur = cx.on_blur(&focus, window, |this, window, cx| {
            this.commit_rename(window, cx)
        });
        let changed = cx.subscribe(&field, |_, _, event, cx| match event {
            // The box follows the text.
            QueryFieldEvent::Changed => cx.notify(),
        });
        self.tab_rename = Some(TabRename {
            tab: self.tabs().id(ix),
            field,
            initial,
            _blur: blur,
            _changed: changed,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Keeps the typed name (an unedited label is no name), and gives the
    /// keys back to the terminal when the field still had them.
    pub fn commit_rename(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let Some(rename) = self.tab_rename.take() else {
            return;
        };
        let text = rename.field.read(cx).text().to_string();
        if text != rename.initial {
            if let Some(ix) = self.tabs().index_of(rename.tab) {
                self.tabs_mut().set_user_name(ix, Some(&text));
            }
        }
        self.end_rename(&rename, window, cx);
        self.autosave_now(cx);
    }

    /// Leaves the name as it was.
    pub fn cancel_rename(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if let Some(rename) = self.tab_rename.take() {
            self.end_rename(&rename, window, cx);
        }
    }

    fn end_rename(
        &mut self,
        rename: &TabRename,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let focus = gpui::Focusable::focus_handle(rename.field.read(cx), cx);
        if focus.is_focused(window) {
            if let Some(view) = self.tabs().active_view().cloned() {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
        }
        cx.notify();
    }
}

/// The field that replaces tab `ix`'s label.
pub fn editor(
    rename: &TabRename,
    look: &Look,
    root: &Entity<KimboWindow>,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let shown = rename.field.read(cx).text().to_string();
    let min = text::shaped_width(
        window,
        &"0".repeat(MIN_CHARS),
        GEIST,
        13.0,
        FontWeight::NORMAL,
    );
    let wide = text::shaped_width(window, &shown, GEIST, 13.0, FontWeight::NORMAL) + px(3.0);
    let width = f32::from(wide.max(min) + px(2.0 * FIELD_PAD_X)).min(TAB_LABEL_MAX_WIDTH);
    let commit = root.downgrade();
    let cancel = root.downgrade();
    let outside = root.downgrade();
    div()
        .id("tab-rename")
        .debug_selector(|| "tab-rename".into())
        // VoiceOver reads it as a text field named for what it edits,
        // with the text typed so far.
        .role(Role::TextInput)
        .aria_label(FIELD_LABEL)
        .aria_value(shown)
        .key_context(KEY_CONTEXT)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .w(px(width))
        .h(px(FIELD_HEIGHT))
        .px(px(FIELD_PAD_X))
        .rounded(px(FIELD_RADIUS))
        .bg(look.color(TokenKey::Raised))
        .on_action(move |_: &Commit, window, cx| {
            let _ = commit.update(cx, |this, cx| this.commit_rename(window, cx));
        })
        .on_action(move |_: &Cancel, window, cx| {
            let _ = cancel.update(cx, |this, cx| this.cancel_rename(window, cx));
        })
        // A press in the field neither selects nor drags the tab.
        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
            cx.stop_propagation()
        })
        .on_mouse_down_out(move |_: &MouseDownEvent, window, cx| {
            let _ = outside.update(cx, |this, cx| this.commit_rename(window, cx));
        })
        .child(rename.field.clone())
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(FIELD_RADIUS))
                .border(px(LINE))
                .border_color(look.color(TokenKey::Fg)),
        )
}

/// The tab menu's popover, when one is open on a tab that is still there.
pub fn menu_overlay(
    menu: Option<&TabMenu>,
    look: &Look,
    root: &Entity<KimboWindow>,
    index_of: impl Fn(TabId) -> Option<usize>,
) -> Option<AnyElement> {
    let menu = menu?;
    let ix = index_of(menu.tab)?;
    let pick = root.downgrade();
    let outside = root.downgrade();
    let item = text::desc(div())
        .id("tab-menu-item")
        .debug_selector(|| format!("tab-menu-item:{RENAME_ITEM}"))
        .role(Role::MenuItem)
        .aria_label(RENAME_ITEM)
        .flex()
        .flex_none()
        .items_center()
        .h(px(LISTBOX_OPTION_HEIGHT))
        .px(px(10.0))
        .rounded(px(RADIUS_ROW_TIGHT))
        .text_color(look.color(TokenKey::Fg))
        .hover({
            let hover = look.color(TokenKey::Hover);
            move |style| style.bg(hover)
        })
        .child(RENAME_ITEM)
        .on_click(move |_, window, cx| {
            let _ = pick.update(cx, |this, cx| this.start_rename(ix, window, cx));
        });
    let list = swallow_mouse(floating_layer(
        look,
        div()
            .id("tab-menu")
            .debug_selector(|| "tab-menu".into())
            .role(Role::Menu)
            .aria_label("Tab menu")
            .occlude()
            .flex()
            .flex_col()
            .w(px(MENU_WIDTH))
            .p(px(LISTBOX_PAD))
            .rounded(px(RADIUS_POPOVER))
            .bg(look.color(TokenKey::Surface)),
    ))
    .on_mouse_down_out(move |_: &MouseDownEvent, _, cx| {
        let _ = outside.update(cx, |this, cx| {
            this.close_tab_menu(cx);
        });
    })
    .child(item);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_title_strips_controls_and_bidi() {
        assert_eq!(clean_title("  api  ").as_deref(), Some("api"));
        assert_eq!(clean_title("a\nb\tc\u{1b}[31m").as_deref(), Some("abc[31m"));
        assert_eq!(
            clean_title("x\u{202E}yz\u{2066}\u{200F}").as_deref(),
            Some("xyz")
        );
        assert_eq!(clean_title(" \n\u{202E} "), None);
        assert_eq!(clean_title(""), None);
    }

    #[test]
    fn clean_title_caps_the_length_in_characters() {
        let long = "é".repeat(TITLE_MAX_CHARS + 30);
        assert_eq!(clean_title(&long).unwrap().chars().count(), TITLE_MAX_CHARS);
    }
}
