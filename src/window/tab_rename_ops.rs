//! The window's side of renaming a tab and of the tab menu
//! ([`crate::chrome::tab_rename`]).

use gpui::prelude::*;
use gpui::{Pixels, Point, Window};

use crate::chrome::tab_rename::{TabMenu, TabRename, FIELD_LABEL, RENAME_ITEM};
use crate::ui::field::{FieldTextSize, QueryField, QueryFieldEvent};
use crate::KimboWindow;

impl KimboWindow {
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
