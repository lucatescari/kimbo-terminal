//! The search at the top of the dialog's nav. While its field has text,
//! what it finds takes the place of the page list; the page beside it
//! stays, so one result after the other can be looked at.

use gpui::prelude::*;
use gpui::{
    actions, div, px, AnyElement, Context, Entity, Focusable, KeyBinding, Role, ScrollHandle,
    SharedString, Subscription, Window,
};

use super::index::{search, Entry};
use super::SettingsView;
use crate::look::metrics::RADIUS_ROW_TIGHT;
use crate::look::{self, text, TokenKey};
use crate::ui::field::{FieldTextSize, QueryField, QueryFieldEvent};
use crate::ui::{cursor, search_box, Probe};

const LABEL: &str = "Search settings";
const NOTHING: &str = "No results";
const RESULT_PAD_X: f32 = 10.0;
const RESULT_PAD_Y: f32 = 6.0;

const KEY_CONTEXT: &str = "SettingsSearch";

actions!(
    settings_search,
    [
        /// Select the next result (down).
        SelectNext,
        /// Select the previous result (up).
        SelectPrevious,
        /// Go to the selected result (enter).
        GoToSelected,
        /// Empty the field (escape).
        Clear,
    ]
);

pub(super) fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    vec![
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrevious, context),
        KeyBinding::new("enter", GoToSelected, context),
        KeyBinding::new("escape", Clear, context),
    ]
}

pub(super) struct Search {
    field: Entity<QueryField>,
    /// What the text finds; `None` while there is no text.
    found: Option<Vec<Entry>>,
    selected: usize,
    scroll: ScrollHandle,
    _typed: Subscription,
}

impl Search {
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        let field = cx.new(|cx| {
            let mut field = QueryField::new(LABEL.into(), cx).with_text_size(FieldTextSize::Desc);
            field.set_tab_stop(true);
            field
        });
        let typed = cx.subscribe(&field, |this, field, event, cx| {
            let QueryFieldEvent::Changed = event;
            let query = field.read(cx).text().trim().to_string();
            this.search.found = (!query.is_empty()).then(|| search(&query, cx));
            this.search.select(0);
            cx.notify();
        });
        Search {
            field,
            found: None,
            selected: 0,
            scroll: ScrollHandle::new(),
            _typed: typed,
        }
    }

    fn select(&mut self, ix: usize) {
        self.selected = ix;
        self.scroll.scroll_to_item(ix);
    }

    /// Moves the selection by one, not past the ends.
    fn step(&mut self, forward: bool) {
        let count = self.found.as_ref().map_or(0, Vec::len);
        let to = if forward {
            (self.selected + 1).min(count.saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
        self.select(to);
    }
}

impl SettingsView {
    pub fn search_field(&self) -> &Entity<QueryField> {
        &self.search.field
    }

    /// The results shown, best first: title and where each is. `None`
    /// while nothing is searched.
    pub fn results(&self) -> Option<Vec<(SharedString, String)>> {
        let found = self.search.found.as_ref()?;
        Some(
            found
                .iter()
                .map(|entry| (entry.title.clone(), entry.path()))
                .collect(),
        )
    }

    /// ⌘F: the field gets the keys, its text selected.
    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = &self.search.field;
        field.update(cx, |field, cx| field.select_all_text(cx));
        window.focus(&field.focus_handle(cx), cx);
    }

    /// Goes to result `ix`.
    fn open_result(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.search.found.as_ref().and_then(|found| found.get(ix)) else {
            return;
        };
        let entry = entry.clone();
        self.search.select(ix);
        self.go_to(&entry, window, cx);
    }

    pub(super) fn search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let searching = self.search.found.is_some();
        div()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                this.search.step(true);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                this.search.step(false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &GoToSelected, window, cx| {
                this.open_result(this.search.selected, window, cx)
            }))
            // Without text Escape is the dialog's.
            .when(searching, |el| {
                el.on_action(cx.listener(|this, _: &Clear, _, cx| {
                    let field = this.search.field.clone();
                    field.update(cx, |field, cx| field.set_text("", cx));
                }))
            })
            .child(search_box("settings-search", LABEL, &self.search.field, cx))
    }

    /// The results, in place of the page list; `None` while nothing is
    /// searched.
    pub(super) fn result_list(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let found = self.search.found.as_ref()?;
        let look = look::current(cx);
        if found.is_empty() {
            return Some(
                text::desc(div())
                    .id("settings-no-results")
                    .debug_selector(|| "settings-no-results".into())
                    .role(Role::Status)
                    .aria_label(NOTHING)
                    .flex_1()
                    .px(px(RESULT_PAD_X))
                    .py(px(RESULT_PAD_Y))
                    .text_color(look.color(TokenKey::Fg3))
                    .child(NOTHING)
                    .into_any_element(),
            );
        }
        let count = match found.len() {
            1 => "1 result".to_string(),
            n => format!("{n} results"),
        };
        Some(
            div()
                .id("settings-results")
                .debug_selector(|| "settings-results".into())
                .probe("settings-results")
                .role(Role::ListBox)
                .aria_label(count)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.search.scroll)
                .children((0..found.len()).map(|ix| self.result(ix, &found[ix], cx)))
                .into_any_element(),
        )
    }

    fn result(&self, ix: usize, entry: &Entry, cx: &Context<Self>) -> impl IntoElement {
        let look = look::current(cx);
        let hover = look.color(TokenKey::Hover);
        let selected = ix == self.search.selected;
        let name = format!("settings-result-{ix}");
        let path = entry.path();
        div()
            .id(SharedString::from(name.clone()))
            .debug_selector({
                let name = name.clone();
                move || name
            })
            .probe(name)
            .role(Role::ListBoxOption)
            .aria_label(format!("{}, {path}", entry.title))
            .aria_selected(selected)
            .flex_none()
            .px(px(RESULT_PAD_X))
            .py(px(RESULT_PAD_Y))
            .rounded(px(RADIUS_ROW_TIGHT))
            .when(selected, |el| el.bg(hover))
            .hover(move |el| el.bg(hover))
            .cursor(cursor::control(false))
            .on_click(cx.listener(move |this, _, window, cx| this.open_result(ix, window, cx)))
            .child(
                text::desc(div())
                    .text_color(look.color(TokenKey::Fg))
                    .child(entry.title.clone()),
            )
            .child(
                text::label(div())
                    .text_color(look.color(TokenKey::Fg3))
                    .child(path),
            )
    }
}
