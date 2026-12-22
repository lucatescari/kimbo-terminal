//! The find bar (⌘F): a pill over the bottom right of the focused pane
//! with the query field, the count, the `Aa` (match case) and `.*`
//! (regular expression) toggles, and the previous, next and close
//! buttons.
//!
//! The bar searches its target pane ([`TerminalView::find`]): every edit
//! and toggle runs `Restart`, Enter and the down arrow button step to the
//! next match, Shift+Enter and the up arrow button to the previous one.
//! ⌘G and ⌘⇧G do the same while the bar is open, also from the terminal
//! (the window handles them there). The bar follows the target's
//! [`TerminalEvent::FindUpdated`] (output, ⌘L) to keep the count current.
//! The window owns the bar ([`crate::KimboWindow`]): it keeps it
//! while closed, so the query and toggles survive, points it at the focused
//! pane and closes it on Escape ([`CloseFind`]) or the close button
//! ([`FindBarEvent::Close`]).
//!
//! Keys: the bar's key context is [`KEY_CONTEXT`], and its bindings sit in
//! [`key_bindings`]. The field is not inside the
//! terminal's element, so no key typed in it reaches the shell.
//!
//! Test lookup keys (`VisualTestContext::debug_bounds`): `find-bar`,
//! `find-field`, `find-count`, `find-case`, `find-regex`, `find-prev`,
//! `find-next`, `find-close`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    actions, canvas, div, px, App, Bounds, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, KeyBinding, MouseButton, Pixels, Role, SharedString, Stateful, Subscription,
    Toggled, WeakEntity, Window,
};

use crate::keys::Chord;
use crate::look::metrics::{
    FIND_BAR_GAP, FIND_BAR_HEIGHT, FIND_BAR_PAD_LEFT, FIND_BAR_PAD_RIGHT, FIND_COUNT_PAD_X,
    FIND_SEPARATOR_HEIGHT, FIND_SEPARATOR_MARGIN, FIND_TOGGLE_HEIGHT, FIND_TOGGLE_PAD_X,
    ICON_BUTTON_FIND_BAR, ICON_SIZE, LINE, RADIUS_PILL,
};
use crate::look::{self, text, ui, Icon, Look, TokenKey};
use crate::term_view::{FindStatus, FindStep};
use crate::ui::field::{FieldTextSize, QueryField, QueryFieldEvent};
use crate::{TerminalEvent, TerminalView};
use kimbo_core::text::search::FindQuery;

/// The key context the bar's bindings use.
pub const KEY_CONTEXT: &str = "FindBar";

/// The keys of [`FindNext`] and [`FindPrev`] in the whole window, reserved
/// in [`crate::keys::RESERVED`].
const NEXT_KEY: &str = "cmd-g";
const PREV_KEY: &str = "cmd-shift-g";

/// The bar's keys, while its field has focus, Escape in the terminal,
/// which closes an open bar, and ⌘G and ⌘⇧G. The window handles
/// [`CloseFind`], [`FindNext`] and [`FindPrev`] only while the bar is open;
/// otherwise they have no handler and Escape reaches the program.
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(NEXT_KEY, FindNext, None),
        KeyBinding::new(PREV_KEY, FindPrev, None),
        KeyBinding::new("enter", FindNext, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-enter", FindPrev, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", CloseFind, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", CloseFind, Some(crate::term_view::KEY_CONTEXT)),
    ]
}

/// The field's label and placeholder, and the bar's search role label.
pub const FIND_LABEL: &str = "Find in pane";

actions!(
    find_bar,
    [
        /// The next match, wrapping (⌘G, and Enter in the bar).
        FindNext,
        /// The previous match, wrapping (⌘⇧G, and Shift+Enter in the bar).
        FindPrev,
        /// Close the find bar (Escape in the bar, or in the terminal while
        /// the bar is open).
        CloseFind,
        /// Toggle `Aa`, match case.
        ToggleMatchCase,
        /// Toggle `.*`, regular expression.
        ToggleRegex,
    ]
);

/// What the bar tells its window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindBarEvent {
    /// The close button was pressed.
    Close,
}

/// Where the bar and its toggles were laid out in the last frame (test
/// seams: the headless renderer has no debug bounds).
#[derive(Clone, Default)]
pub struct FindBarBoxes {
    pub bar: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub case: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub regex: Rc<Cell<Option<Bounds<Pixels>>>>,
}

pub struct FindBar {
    field: Entity<QueryField>,
    match_case: bool,
    regex: bool,
    target: Option<WeakEntity<TerminalView>>,
    status: FindStatus,
    boxes: FindBarBoxes,
    _field_events: Subscription,
    target_events: Option<Subscription>,
}

impl EventEmitter<FindBarEvent> for FindBar {}

impl Focusable for FindBar {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.read(cx).focus_handle(cx)
    }
}

impl FindBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field =
            cx.new(|cx| QueryField::new(FIND_LABEL.into(), cx).with_text_size(FieldTextSize::Desc));
        let field_events = cx.subscribe_in(&field, window, |bar, _, event, _, cx| match event {
            QueryFieldEvent::Changed => bar.run(FindStep::Restart, cx),
        });
        FindBar {
            field,
            match_case: false,
            regex: false,
            target: None,
            status: empty_status(),
            boxes: FindBarBoxes::default(),
            _field_events: field_events,
            target_events: None,
        }
    }

    pub fn field(&self) -> &Entity<QueryField> {
        &self.field
    }

    /// The query as the toggles and the field make it.
    pub fn query(&self, cx: &App) -> FindQuery {
        FindQuery {
            text: self.field.read(cx).text().to_string(),
            case_sensitive: self.match_case,
            regex: self.regex,
        }
    }

    /// `Aa` is on.
    pub fn match_case(&self) -> bool {
        self.match_case
    }

    /// `.*` is on.
    pub fn regex(&self) -> bool {
        self.regex
    }

    /// The target's find status as last read.
    pub fn status(&self) -> FindStatus {
        self.status
    }

    /// The count the bar shows: `1/3`, `No matches`, `0/0`.
    pub fn count_text(&self) -> String {
        self.status.text()
    }

    pub fn boxes(&self) -> &FindBarBoxes {
        &self.boxes
    }

    pub fn target(&self) -> Option<WeakEntity<TerminalView>> {
        self.target.clone()
    }

    /// Points the bar at `target`: the old target's find is cleared, and
    /// the new one searches the query at once when it is not empty.
    pub fn set_target(
        &mut self,
        target: Option<WeakEntity<TerminalView>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(old) = self.target.take().and_then(|t| t.upgrade()) {
            old.update(cx, |view, cx| view.clear_find(cx));
        }
        self.target_events = target.as_ref().and_then(|t| t.upgrade()).map(|view| {
            cx.subscribe(&view, |bar, view, event, cx| {
                if *event == TerminalEvent::FindUpdated {
                    bar.status = view.read(cx).find_status();
                    cx.notify();
                }
            })
        });
        self.target = target;
        self.run(FindStep::Restart, cx);
    }

    /// Searches the target with the current query, moving by `step`.
    pub(crate) fn run(&mut self, step: FindStep, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.status = match self.target.as_ref().and_then(|t| t.upgrade()) {
            Some(view) if !query.text.is_empty() => {
                view.update(cx, |view, cx| view.find(&query, step, cx))
            }
            Some(view) => {
                view.update(cx, |view, cx| view.clear_find(cx));
                empty_status()
            }
            None => empty_status(),
        };
        cx.notify();
    }

    fn toggle_match_case(&mut self, cx: &mut Context<Self>) {
        self.match_case = !self.match_case;
        self.run(FindStep::Restart, cx);
    }

    fn toggle_regex(&mut self, cx: &mut Context<Self>) {
        self.regex = !self.regex;
        self.run(FindStep::Restart, cx);
    }

    /// A toggle: 24 high, padding 0 7, pill, `mono_meta`; off no fill and
    /// `fg-2`, on `active` and `fg`, hover `hover`.
    fn toggle(
        &self,
        look: &Look,
        id: &'static str,
        glyph: &'static str,
        label: &'static str,
        on: bool,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    ) -> Stateful<Div> {
        let hover = look.color(TokenKey::Hover);
        let (fill, colour) = if on {
            (Some(look.color(TokenKey::Active)), look.color(TokenKey::Fg))
        } else {
            (None, look.color(TokenKey::Fg2))
        };
        text::mono_meta(div())
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::Button)
            .aria_label(label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .cursor(crate::ui::cursor::control(false))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(FIND_TOGGLE_HEIGHT))
            .px(px(FIND_TOGGLE_PAD_X))
            .rounded(px(RADIUS_PILL))
            .text_color(colour)
            .whitespace_nowrap()
            .when_some(fill, |el, fill| el.bg(fill))
            .when(!on, move |el| el.hover(move |s| s.bg(hover)))
            .tooltip(move |_, cx| ui::tooltip(label.into(), cx))
            .child(glyph)
            .child(
                canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
    }
}

impl FindBar {
    /// The count, or that the pattern is invalid.
    fn count(&self, look: &Look) -> Stateful<Div> {
        let count = SharedString::from(self.count_text());
        let colour = if self.status.bad_pattern {
            TokenKey::Red
        } else {
            TokenKey::Fg3
        };
        text::mono_meta(div())
            .id("find-count")
            .debug_selector(|| "find-count".into())
            .role(Role::Status)
            .aria_label(count.clone())
            .flex_none()
            .px(px(FIND_COUNT_PAD_X))
            .whitespace_nowrap()
            .text_color(look.color(colour))
            .child(count)
    }

    /// The previous, next and close buttons.
    fn buttons(look: &Look, cx: &mut Context<Self>) -> [Stateful<Div>; 3] {
        let button = |id: &'static str, glyph: Icon, label: &'static str, key: String| {
            let tip = SharedString::from(format!("{label} ({key})"));
            ui::icon_button(look, id, glyph, ICON_BUTTON_FIND_BAR, RADIUS_PILL, label)
                .debug_selector(move || id.into())
                .tooltip(move |_, cx| ui::tooltip(tip.clone(), cx))
        };
        let shown = |key| Chord::parse(key).map_or_else(String::new, |chord| chord.display());
        [
            button(
                "find-prev",
                Icon::ArrowUp,
                "Previous match",
                shown(PREV_KEY),
            )
            .on_click(cx.listener(|bar, _, _, cx| bar.run(FindStep::Prev, cx))),
            button("find-next", Icon::ArrowDown, "Next match", shown(NEXT_KEY))
                .on_click(cx.listener(|bar, _, _, cx| bar.run(FindStep::Next, cx))),
            button("find-close", Icon::Close, "Close find", "Esc".into())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(FindBarEvent::Close))),
        ]
    }
}

fn empty_status() -> FindStatus {
    FindStatus {
        empty: true,
        ..FindStatus::default()
    }
}

impl Render for FindBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let query: SharedString = self.field.read(cx).text().to_string().into();
        let bar_box = self.boxes.bar.clone();
        let field = self.field.clone();
        let case = self
            .toggle(
                &look,
                "find-case",
                "Aa",
                "Match case",
                self.match_case,
                self.boxes.case.clone(),
            )
            .on_click(cx.listener(|bar, _, _, cx| bar.toggle_match_case(cx)));
        let regex = self
            .toggle(
                &look,
                "find-regex",
                ".*",
                "Regular expression",
                self.regex,
                self.boxes.regex.clone(),
            )
            .on_click(cx.listener(|bar, _, _, cx| bar.toggle_regex(cx)));
        let [prev, next, close] = Self::buttons(&look, cx);
        ui::floating_layer(&look, div())
            .id("find-bar")
            .debug_selector(|| "find-bar".into())
            .role(Role::Search)
            .aria_label(FIND_LABEL)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|bar, _: &FindNext, _, cx| bar.run(FindStep::Next, cx)))
            .on_action(cx.listener(|bar, _: &FindPrev, _, cx| bar.run(FindStep::Prev, cx)))
            .on_action(cx.listener(|bar, _: &ToggleMatchCase, _, cx| bar.toggle_match_case(cx)))
            .on_action(cx.listener(|bar, _: &ToggleRegex, _, cx| bar.toggle_regex(cx)))
            // The bar takes the pointer: nothing under it (the terminal)
            // sees a press, and a press anywhere in it leaves the keys in
            // the field (the pane's own capture handler focused the
            // terminal first).
            .occlude()
            .on_any_mouse_down(cx.listener(|bar, _, window, cx| {
                let focus = bar.field.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                cx.stop_propagation();
            }))
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .min_w_0()
            .h(px(FIND_BAR_HEIGHT))
            .pl(px(FIND_BAR_PAD_LEFT))
            .pr(px(FIND_BAR_PAD_RIGHT))
            .gap(px(FIND_BAR_GAP))
            .overflow_hidden()
            .rounded(px(RADIUS_PILL))
            .bg(look.color(TokenKey::Surface))
            .text_color(look.color(TokenKey::Fg2))
            .child(
                // Absolute children sit inside the 1 px edge: reach over
                // it, so the box is the bar's border box.
                canvas(move |b, _, _| bar_box.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .top(px(-LINE))
                    .left(px(-LINE))
                    .right(px(-LINE))
                    .bottom(px(-LINE)),
            )
            .child(ui::icon(
                Icon::Search,
                px(ICON_SIZE),
                look.color(TokenKey::Fg2),
            ))
            .child(
                div()
                    .id("find-field")
                    .debug_selector(|| "find-field".into())
                    .role(Role::TextInput)
                    .aria_label(FIND_LABEL)
                    .aria_value(query)
                    .aria_placeholder(FIND_LABEL)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(field),
            )
            .child(self.count(&look))
            .child(case)
            .child(regex)
            .child(
                div()
                    .flex_none()
                    .w(px(LINE))
                    .h(px(FIND_SEPARATOR_HEIGHT))
                    .mx(px(FIND_SEPARATOR_MARGIN))
                    .bg(look.color(TokenKey::LineStrong)),
            )
            .child(prev)
            .child(next)
            .child(close)
    }
}
