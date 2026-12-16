//! The confirm dialog: a title, a body, an optional checkbox and two
//! buttons (the plan's confirm dialog look). The folder open consent
//! (ruling P6C-5) and the close and quit questions (plan 6 Task 13) use
//! it.
//!
//! Like the welcome popup it never changes the window itself: it tells its
//! window the answer through [`ConfirmEvent`], once, and the window closes
//! it.
//!
//! Keys: it takes the focus (on the spec's default button) while it is
//! up, so typing never reaches a terminal. Enter presses the focused
//! button, Space presses it too or ticks the focused checkbox, Escape is
//! Cancel, Tab and Shift-Tab move through the checkbox, Cancel and the
//! confirm button. For the spec's `key_guard` after it shows, every key
//! but Escape is ignored, so a key meant for the terminal never answers
//! it. The focus leaving it while the window is key counts as Cancel.
//!
//! Mouse: its scrim covers the window; nothing beneath sees a press, a
//! release, a move or the wheel. A click on the scrim cancels when the
//! spec says so (the close and quit questions); else the question stays
//! until it is answered (a link's).

use gpui::prelude::*;
use std::time::{Duration, Instant};

use gpui::{
    actions, div, px, App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, KeyBinding,
    KeyDownEvent, MouseButton, Role, ScrollEvent, SharedString, Subscription, Toggled, Window,
};

use super::{ConfirmCopy, CANCEL, DONT_ASK_AGAIN};
use crate::look::metrics::{LINE, RADIUS_DIALOG, RADIUS_PILL};
use crate::look::ui::{floating_layer, icon};
use crate::look::widgets::{self, button, ButtonKind, Probe};
use crate::look::{self, text, Icon, TokenKey};

/// The key context of the dialog's bindings.
pub const KEY_CONTEXT: &str = "Confirm";
/// The key context of its checkbox.
pub const CHECKBOX_CONTEXT: &str = "ConfirmCheckbox";

actions!(
    confirm,
    [
        /// Answer no (escape).
        CancelConfirm,
        /// The next control (tab).
        NextConfirmButton,
        /// The previous control (shift-tab).
        PrevConfirmButton,
        /// Tick or untick the checkbox (space, enter).
        ToggleConfirmCheckbox,
    ]
);

/// The dialog's bindings, under [`KEY_CONTEXT`]. A focused button takes
/// Enter and Space itself (it presses that button).
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("escape", CancelConfirm, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", NextConfirmButton, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", PrevConfirmButton, Some(KEY_CONTEXT)),
        KeyBinding::new("space", ToggleConfirmCheckbox, Some(CHECKBOX_CONTEXT)),
        KeyBinding::new("enter", ToggleConfirmCheckbox, Some(CHECKBOX_CONTEXT)),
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
const CHECKBOX: f32 = 16.0;
const CHECKBOX_RADIUS: f32 = 4.0;
const CHECKBOX_GAP: f32 = 8.0;
/// The focus ring: 1.5 px `fg`, 2 px outside the control.
const RING: f32 = 1.5;
const RING_OFFSET: f32 = 2.0;

/// One of the dialog's two buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmButton {
    Confirm,
    Cancel,
}

/// What the dialog asks.
#[derive(Clone, Debug, PartialEq)]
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
    /// A checkbox's label (`Don't ask again`), if it has one.
    pub checkbox: Option<SharedString>,
    /// A click on the scrim cancels.
    pub scrim_cancels: bool,
    /// What VoiceOver calls it.
    pub role: Role,
}

impl ConfirmSpec {
    /// A question whose confirm button is the default, with no key guard,
    /// no checkbox, a scrim that ignores clicks, read as an alert.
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
            checkbox: None,
            scrim_cancels: false,
            role: Role::AlertDialog,
        }
    }

    /// A close or quit question: Cancel is the default (a reflexive Enter
    /// never closes anything), with the `Don't ask again` checkbox, and a
    /// click on the scrim cancels.
    pub fn close(copy: ConfirmCopy) -> ConfirmSpec {
        ConfirmSpec {
            default_button: ConfirmButton::Cancel,
            checkbox: Some(DONT_ASK_AGAIN.into()),
            scrim_cancels: true,
            role: Role::Dialog,
            ..ConfirmSpec::new(copy.title, copy.body, copy.confirm, CANCEL)
        }
    }
}

/// The answer, given once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmEvent {
    Decided {
        confirmed: bool,
        /// The checkbox was ticked (also when cancelled).
        dont_ask_again: bool,
    },
}

/// One confirm dialog.
pub struct ConfirmDialog {
    spec: ConfirmSpec,
    focus: FocusHandle,
    checkbox: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    dont_ask_again: bool,
    answered: bool,
    /// A left press started on the scrim (not the card).
    scrim_pressed: bool,
    /// Keys but Escape are ignored until then.
    keys_from: Instant,
    _focus_out: Subscription,
}

impl EventEmitter<ConfirmEvent> for ConfirmDialog {}

impl Focusable for ConfirmDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ConfirmDialog {
    /// Takes the keys, on the default button.
    pub fn new(spec: ConfirmSpec, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let checkbox = cx.focus_handle().tab_stop(true);
        let cancel = cx.focus_handle().tab_stop(true);
        let confirm = cx.focus_handle().tab_stop(true);
        let focus_out = cx.on_focus_out(&focus, window, |this, _, window, cx| {
            if window.is_window_active() {
                this.answer(false, cx);
            }
        });
        let keys_from = cx.background_executor().now() + spec.key_guard;
        let this = ConfirmDialog {
            spec,
            focus,
            checkbox,
            cancel,
            confirm,
            dont_ask_again: false,
            answered: false,
            scrim_pressed: false,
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

    /// The checkbox is ticked.
    pub fn dont_ask_again(&self) -> bool {
        self.dont_ask_again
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

    /// The label of the control (a button or the checkbox) that has the
    /// keys, if any.
    pub fn focused_control(&self, window: &Window) -> Option<SharedString> {
        match &self.spec.checkbox {
            Some(label) if self.checkbox.is_focused(window) => Some(label.clone()),
            _ => self.focused_button(window),
        }
    }

    /// Answers once; later answers are ignored.
    pub fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.answered, true) {
            return;
        }
        cx.emit(ConfirmEvent::Decided {
            confirmed: yes,
            dont_ask_again: self.dont_ask_again,
        });
    }

    fn toggle_checkbox(&mut self, cx: &mut Context<Self>) {
        if self.spec.checkbox.is_none() || self.answered {
            return;
        }
        self.dont_ask_again = !self.dont_ask_again;
        cx.notify();
    }

    /// The tab order: the checkbox (when there is one), Cancel, confirm.
    fn controls(&self) -> Vec<&FocusHandle> {
        let mut order = Vec::with_capacity(3);
        if self.spec.checkbox.is_some() {
            order.push(&self.checkbox);
        }
        order.push(&self.cancel);
        order.push(&self.confirm);
        order
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys_guarded(cx) {
            return;
        }
        let order = self.controls();
        let n = order.len();
        let next = match order.iter().position(|h| h.is_focused(window)) {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None => order
                .iter()
                .position(|h| *h == self.default_handle())
                .unwrap_or(0),
        };
        let handle = order[next].clone();
        window.focus(&handle, cx);
        cx.notify();
    }
}

/// `control` with the focus ring around it while `focused`.
fn ringed(control: impl IntoElement, focused: bool, radius: f32, ring: gpui::Hsla) -> gpui::Div {
    let out = RING + RING_OFFSET;
    div()
        .relative()
        .flex_none()
        .child(control)
        .when(focused, |el| {
            el.child(
                div()
                    .absolute()
                    .top(px(-out))
                    .left(px(-out))
                    .right(px(-out))
                    .bottom(px(-out))
                    .rounded(px(radius + out))
                    .border(px(RING))
                    .border_color(ring),
            )
        })
}

impl Render for ConfirmDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let viewport = window.viewport_size();
        let ring = look.color(TokenKey::Fg);
        let title = text::title(div())
            .text_color(look.color(TokenKey::Fg))
            .child(self.spec.title.clone());
        let body = text::body(div().id("confirm-body"))
            .role(Role::Label)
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
                ringed(cancel, self.cancel.is_focused(window), RADIUS_PILL, ring)
                    .debug_selector(|| "confirm-cancel".into()),
            )
            .child(
                ringed(confirm, self.confirm.is_focused(window), RADIUS_PILL, ring)
                    .debug_selector(|| "confirm-ok".into()),
            );

        let checkbox = self.spec.checkbox.clone().map(|label| {
            let on = self.dont_ask_again;
            let mut square = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(CHECKBOX))
                .rounded(px(CHECKBOX_RADIUS));
            square = if on {
                square.bg(look.color(TokenKey::Accent)).child(icon(
                    Icon::Check,
                    px(CHECKBOX - 2.0 * LINE),
                    look.color(TokenKey::OnAccent),
                ))
            } else {
                square
                    .border(px(LINE))
                    .border_color(look.color(TokenKey::LineStrong))
            };
            let square = ringed(
                square,
                self.checkbox.is_focused(window),
                CHECKBOX_RADIUS,
                ring,
            );
            let row = div()
                .id("confirm-checkbox")
                .debug_selector(|| "confirm-checkbox".into())
                .role(Role::CheckBox)
                .aria_label(label.clone())
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .track_focus(&self.checkbox)
                .key_context(CHECKBOX_CONTEXT)
                .on_action(
                    cx.listener(|this, _: &ToggleConfirmCheckbox, _, cx| this.toggle_checkbox(cx)),
                )
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    // Keys arrive as the toggle action (key down).
                    if !event.is_keyboard() {
                        window.focus(&this.checkbox, cx);
                        this.toggle_checkbox(cx);
                    }
                }))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(CHECKBOX_GAP))
                .cursor_pointer()
                .child(square)
                .child(
                    text::desc(div())
                        .text_color(look.color(TokenKey::Fg2))
                        .child(label),
                );
            div().flex().flex_row().child(row)
        });

        let card = floating_layer(
            &look,
            div()
                .id("confirm")
                .debug_selector(|| "confirm".into())
                .probe_bordered("confirm", LINE)
                .role(self.spec.role)
                .aria_label(self.spec.title.clone())
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                // The key guard: a button's Enter or Space (its Press
                // action), the checkbox's and every other key but Escape
                // stop here.
                .capture_action(cx.listener(|this, _: &widgets::Press, _, cx| {
                    if this.keys_guarded(cx) {
                        cx.stop_propagation();
                    }
                }))
                .capture_action(cx.listener(|this, _: &ToggleConfirmCheckbox, _, cx| {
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
                    this.move_focus(true, window, cx)
                }))
                .on_action(cx.listener(|this, _: &PrevConfirmButton, window, cx| {
                    this.move_focus(false, window, cx)
                }))
                .capture_action(cx.listener(|this, _: &widgets::FocusNext, window, cx| {
                    cx.stop_propagation();
                    this.move_focus(true, window, cx)
                }))
                .capture_action(cx.listener(|this, _: &widgets::FocusPrev, window, cx| {
                    cx.stop_propagation();
                    this.move_focus(false, window, cx)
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
        .children(checkbox)
        .child(buttons);

        // The scrim over the whole window, the card centred. A click on it
        // answers on the release, which it also keeps, so nothing beneath
        // sees half a click.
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.scrim_pressed = true;
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if std::mem::take(&mut this.scrim_pressed) && this.spec.scrim_cancels {
                        this.answer(false, cx);
                    }
                }),
            )
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
            .child(card)
    }
}
