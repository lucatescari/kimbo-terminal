//! A small confirm dialog: a title, a body and two buttons (the plan's
//! confirm dialog look). The folder open consent (ruling P6C-5) uses it;
//! the close and quit confirmations (plan 6 Task 13) can reuse it.
//!
//! Like the welcome popup it never changes the window itself: it tells its
//! window the answer through [`ConfirmEvent`], and the window closes it.
//!
//! Keys: it takes the focus (on the spec's default button) while it is
//! up, so typing never reaches a terminal. Enter and Space press the
//! focused button, Escape is Cancel, Tab and Shift-Tab move between the
//! two buttons. For the spec's `key_guard` after it shows, every key but
//! Escape is ignored, so a key meant for the terminal never answers it.
//! The focus leaving it while the window is key counts as Cancel.
//!
//! Mouse: its scrim covers the window; nothing beneath sees a press, a
//! move or the wheel. A click on the scrim does nothing (the question
//! stays until it is answered).

use gpui::prelude::*;
use std::time::{Duration, Instant};

use gpui::{
    actions, div, px, App, Context, EventEmitter, FocusHandle, Focusable, KeyBinding, KeyDownEvent,
    MouseButton, Role, ScrollEvent, SharedString, Subscription, Window,
};

use crate::look::metrics::{LINE, RADIUS_DIALOG};
use crate::look::ui::floating_layer;
use crate::look::widgets::{self, button, ButtonKind, Probe};
use crate::look::{self, text, TokenKey};

/// The key context of the dialog's bindings.
pub const KEY_CONTEXT: &str = "Confirm";

actions!(
    confirm,
    [
        /// Answer no (escape).
        CancelConfirm,
        /// Move between the two buttons (tab, shift-tab).
        NextConfirmButton,
    ]
);

/// The dialog's bindings, under [`KEY_CONTEXT`]. A focused button takes
/// Enter itself (it presses that button).
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("escape", CancelConfirm, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", NextConfirmButton, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", NextConfirmButton, Some(KEY_CONTEXT)),
    ]
}

pub const WIDTH: f32 = 440.0;
const PAD: f32 = 28.0;
const GAP: f32 = 16.0;
const MARGIN: f32 = 16.0;
const BUTTON_HEIGHT: f32 = 36.0;
const CANCEL_PAD_X: f32 = 16.0;
const CONFIRM_PAD_X: f32 = 20.0;
const BUTTONS_GAP: f32 = 8.0;

/// One of the dialog's two buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmButton {
    Confirm,
    Cancel,
}

/// What the dialog asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmSpec {
    pub title: SharedString,
    pub body: SharedString,
    /// The primary button.
    pub confirm: SharedString,
    pub cancel: SharedString,
    /// The button focused when the dialog opens: what Enter and Space
    /// press. Untrusted questions (a link's) default to Cancel.
    pub default_button: ConfirmButton,
    /// How long after it shows every key but Escape is ignored.
    pub key_guard: Duration,
}

impl ConfirmSpec {
    /// A question whose confirm button is the default, with no key guard.
    pub fn new(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        confirm: impl Into<SharedString>,
        cancel: impl Into<SharedString>,
    ) -> ConfirmSpec {
        ConfirmSpec {
            title: title.into(),
            body: body.into(),
            confirm: confirm.into(),
            cancel: cancel.into(),
            default_button: ConfirmButton::Confirm,
            key_guard: Duration::ZERO,
        }
    }
}

/// The answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmEvent {
    Answered { yes: bool },
}

/// One confirm dialog.
pub struct ConfirmView {
    spec: ConfirmSpec,
    focus: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    answered: bool,
    /// Keys but Escape are ignored until then.
    keys_from: Instant,
    _focus_out: Subscription,
}

impl EventEmitter<ConfirmEvent> for ConfirmView {}

impl Focusable for ConfirmView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ConfirmView {
    /// Takes the keys, on the default button.
    pub fn new(spec: ConfirmSpec, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let cancel = cx.focus_handle().tab_stop(true);
        let confirm = cx.focus_handle().tab_stop(true);
        let focus_out = cx.on_focus_out(&focus, window, |this, _, window, cx| {
            if window.is_window_active() {
                this.answer(false, cx);
            }
        });
        let keys_from = cx.background_executor().now() + spec.key_guard;
        let this = ConfirmView {
            spec,
            focus,
            cancel,
            confirm,
            answered: false,
            keys_from,
            _focus_out: focus_out,
        };
        window.focus(this.default_handle(), cx);
        this
    }

    fn default_handle(&self) -> &FocusHandle {
        match self.spec.default_button {
            ConfirmButton::Confirm => &self.confirm,
            ConfirmButton::Cancel => &self.cancel,
        }
    }

    /// Whether keys are still ignored (the key guard).
    fn keys_guarded(&self, cx: &App) -> bool {
        cx.background_executor().now() < self.keys_from
    }

    /// What it asks.
    pub fn spec(&self) -> &ConfirmSpec {
        &self.spec
    }

    /// Takes the keys again, on the default button.
    pub fn take_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(self.default_handle(), cx);
    }

    /// The label of the button that has the keys, if any.
    pub fn focused_button(&self, window: &Window) -> Option<SharedString> {
        if self.confirm.is_focused(window) {
            Some(self.spec.confirm.clone())
        } else if self.cancel.is_focused(window) {
            Some(self.spec.cancel.clone())
        } else {
            None
        }
    }

    /// Answers once; later answers are ignored.
    pub fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.answered, true) {
            return;
        }
        cx.emit(ConfirmEvent::Answered { yes });
    }

    fn next_button(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys_guarded(cx) {
            return;
        }
        let next = if self.confirm.is_focused(window) {
            &self.cancel
        } else {
            &self.confirm
        };
        window.focus(next, cx);
    }
}

impl Render for ConfirmView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let viewport = window.viewport_size();
        let title = text::title(div())
            .text_color(look.color(TokenKey::Fg))
            .child(self.spec.title.clone());
        let body = text::body(div().id("confirm-body"))
            .text_color(look.color(TokenKey::Fg2))
            .aria_label(self.spec.body.clone())
            .child(self.spec.body.clone());
        let this = cx.entity().downgrade();
        let cancel = button(
            "confirm-cancel-button",
            self.spec.cancel.clone(),
            ButtonKind::Secondary,
            BUTTON_HEIGHT,
        )
        .pad_x(CANCEL_PAD_X)
        .track_focus(&self.cancel)
        .on_click(move |_, cx| {
            let _ = this.update(cx, |this, cx| this.answer(false, cx));
        });
        let this = cx.entity().downgrade();
        let confirm = button(
            "confirm-ok-button",
            self.spec.confirm.clone(),
            ButtonKind::Primary,
            BUTTON_HEIGHT,
        )
        .pad_x(CONFIRM_PAD_X)
        .track_focus(&self.confirm)
        .on_click(move |_, cx| {
            let _ = this.update(cx, |this, cx| this.answer(true, cx));
        });
        let buttons = div()
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(BUTTONS_GAP))
            .child(
                div()
                    .debug_selector(|| "confirm-cancel".into())
                    .child(cancel),
            )
            .child(div().debug_selector(|| "confirm-ok".into()).child(confirm));

        let card = floating_layer(
            &look,
            div()
                .id("confirm")
                .debug_selector(|| "confirm".into())
                .probe_bordered("confirm", LINE)
                .role(Role::AlertDialog)
                .aria_label(self.spec.title.clone())
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                // The key guard: a button's Enter or Space (its Press
                // action) and every other key but Escape stop here.
                .capture_action(cx.listener(|this, _: &widgets::Press, _, cx| {
                    if this.keys_guarded(cx) {
                        cx.stop_propagation();
                    }
                }))
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key != "escape" && this.keys_guarded(cx) {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .on_action(cx.listener(|this, _: &CancelConfirm, _, cx| this.answer(false, cx)))
                .on_action(cx.listener(|this, _: &NextConfirmButton, window, cx| {
                    this.next_button(window, cx)
                }))
                .capture_action(cx.listener(|this, _: &widgets::FocusNext, window, cx| {
                    cx.stop_propagation();
                    this.next_button(window, cx)
                }))
                .capture_action(cx.listener(|this, _: &widgets::FocusPrev, window, cx| {
                    cx.stop_propagation();
                    this.next_button(window, cx)
                }))
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(GAP))
                .w(px(WIDTH).min(viewport.width - px(2.0 * MARGIN)))
                .p(px(PAD))
                .rounded(px(RADIUS_DIALOG))
                .bg(look.color(TokenKey::Surface)),
        )
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .child(title)
        .child(body)
        .child(buttons);

        // The scrim over the whole window, the card centred.
        div()
            .id("confirm-overlay")
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(look.color(TokenKey::Scrim))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
            .child(card)
    }
}

/// `text` with control characters, Unicode format characters (category
/// Cf: bidi marks, embeddings, overrides and isolates, zero-width
/// characters, the BOM) and the line and paragraph separators removed, so a name cannot hide or reorder what is
/// shown.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| !c.is_control() && !is_format_char(c) && !is_line_break(c))
        .collect()
}

/// Unicode's bidirectional formatting characters (the Arabic letter
/// mark, marks, embeddings, overrides and isolates: U+061C, U+200E,
/// U+200F, U+202A to U+202E, U+2066 to U+2069), which could reorder the
/// text around them. The one list every name and title cleaner uses.
pub fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// The Unicode line and paragraph separators (U+2028, U+2029), which are
/// not control characters but break a line.
fn is_line_break(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}')
}

/// Unicode general category Cf (format characters), Unicode 15.
pub fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{00AD}'
        | '\u{0600}'..='\u{0605}'
        | '\u{061C}'
        | '\u{06DD}'
        | '\u{070F}'
        | '\u{0890}'..='\u{0891}'
        | '\u{08E2}'
        | '\u{180E}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206F}'
        | '\u{FEFF}'
        | '\u{FFF9}'..='\u{FFFB}'
        | '\u{110BD}'
        | '\u{110CD}'
        | '\u{13430}'..='\u{1343F}'
        | '\u{1BCA0}'..='\u{1BCA3}'
        | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0001}'
        | '\u{E0020}'..='\u{E007F}')
}

/// `text` cut to at most `max` characters by replacing its middle with
/// `…`, so both the start and the end of a path stay visible.
pub fn middle_truncate(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max || max < 3 {
        return text.to_string();
    }
    let keep = max - 1;
    let head = keep / 2;
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_drops_controls_and_format_chars() {
        assert_eq!(
            printable("a\u{202E}cod.exe\u{200B}b\u{1B}[31m"),
            "acod.exeb[31m"
        );
        assert_eq!(printable("plain name"), "plain name");
        assert_eq!(printable("\u{2066}x\u{2069}\u{FEFF}\u{00AD}"), "x");
        assert_eq!(printable("a\u{2028}b\u{2029}c"), "abc");
    }

    #[test]
    fn middle_truncation_keeps_both_ends() {
        assert_eq!(middle_truncate("/short", 10), "/short");
        let cut = middle_truncate("/Users/x/aaaaaaaaaaaaaaaaaaaa/end", 16);
        assert_eq!(cut.chars().count(), 16);
        assert!(cut.starts_with("/Users/"), "{cut}");
        assert!(cut.ends_with("a/end"), "{cut}");
        assert!(cut.contains('…'));
    }
}
