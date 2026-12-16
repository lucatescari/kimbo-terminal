//! The welcome popup: a few shortcuts and two buttons, shown in the first
//! window at launch while `welcome.show_on_startup` is on, and from the
//! General page of Settings (today's `welcome-popup.ts`, the board's
//! look).
//!
//! Like the palette and Settings it never changes the window itself: it
//! asks its window to close it through [`WelcomeEvent`]. Its caps show the
//! chords the actions have now, so a rebind shows here at once.
//!
//! Keys: it takes the focus (on Got it) while it is up, so typing never
//! reaches a terminal. Enter presses the focused button, Escape is Got it,
//! Tab and Shift-Tab move between the two buttons. The focus leaving it
//! while the window is key (a command key that focuses a terminal, the
//! palette, Settings) closes it, as Got it does.
//!
//! Mouse: its scrim covers the window. A press and release on the scrim
//! closes it; nothing beneath sees a press, a move or the wheel.

use gpui::prelude::*;
use gpui::{
    actions, div, px, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyBinding,
    MouseButton, Role, ScrollEvent, SharedString, Subscription, Window,
};

use crate::keys::keymap;
use crate::look::metrics::{LINE, RADIUS_DIALOG};
use crate::look::ui::{floating_layer, key_cap};
use crate::look::widgets::{self, button, ButtonKind, Probe};
use crate::look::{self, text, TokenKey};

/// The key context of the popup's bindings
/// ([`crate::keys::keymap`]'s `fixed_bindings`).
pub const KEY_CONTEXT: &str = "Welcome";

actions!(
    welcome,
    [
        /// Close the popup, keeping it for the next launch (enter, escape).
        GotIt,
        /// Move between the two buttons (tab, shift-tab).
        NextButton,
    ]
);

/// The popup's bindings, under [`KEY_CONTEXT`]. A focused button takes
/// Enter itself (it presses that button).
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("enter", GotIt, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", GotIt, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", NextButton, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", NextButton, Some(KEY_CONTEXT)),
    ]
}

/// The rows: label and the registry action whose chord the caps show.
pub const ROWS: [(&str, &str); 7] = [
    ("Command palette", "command_palette"),
    ("New tab", "new_tab"),
    ("Split pane right", "split_vertical"),
    ("Split pane down", "split_horizontal"),
    ("Close pane", "close_pane"),
    ("Settings", "settings"),
    ("Quit", "quit"),
];

pub const TITLE: &str = "Welcome to Kimbo";
pub const NEVER: &str = "Don't show again";
pub const OK: &str = "Got it";
const BODY_BEFORE: &str = "Press";
const BODY_AFTER: &str = "any time to run a command. A few shortcuts to get you started:";

pub const WIDTH: f32 = 520.0;
const PAD: f32 = 28.0;
const GAP: f32 = 16.0;
/// The card's top in a window tall enough (the board: 140 at 800).
const TOP: f32 = 140.0;
/// The card keeps this far from the window's edges.
const MARGIN: f32 = 16.0;
const LOGO: f32 = 44.0;
const LOGO_RADIUS: f32 = 12.0;
const LOGO_TEXT: f32 = 14.0;
const ROW_HEIGHT: f32 = 36.0;
const CAP_GAP: f32 = 3.0;
const BUTTON_HEIGHT: f32 = 36.0;
const NEVER_PAD_X: f32 = 16.0;
const OK_PAD_X: f32 = 20.0;
const BUTTONS_GAP: f32 = 8.0;
const BUTTONS_PAD_TOP: f32 = 8.0;
const BODY_LINE: f32 = 21.0;
/// The card's height: the padding, the logo, the title (28), two body
/// lines, the rows, the buttons, and the gaps between the six.
pub const HEIGHT: f32 = 2.0 * PAD
    + LOGO
    + 28.0
    + 2.0 * BODY_LINE
    + ROWS.len() as f32 * ROW_HEIGHT
    + BUTTONS_PAD_TOP
    + BUTTON_HEIGHT
    + 5.0 * GAP;

/// The card's top in a window `h` high: [`TOP`] when the card fits below
/// it with [`MARGIN`] to spare, else centred, at least [`MARGIN`] down.
pub fn card_top(h: f32) -> f32 {
    if TOP + HEIGHT + MARGIN <= h {
        TOP
    } else {
        ((h - HEIGHT) / 2.0).max(MARGIN)
    }
}

/// Test lookup key of row `n`.
pub fn row_selector(n: usize) -> String {
    format!("welcome-row-{n}")
}

/// What the popup asks its window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WelcomeEvent {
    /// Close it; `never_again`: Don't show again (save the opt-out).
    Dismiss { never_again: bool },
}

/// The welcome popup of one window.
pub struct WelcomeView {
    focus: FocusHandle,
    never: FocusHandle,
    ok: FocusHandle,
    /// A primary press landed on the scrim (a release there closes).
    scrim_press: bool,
    /// The rows as last drawn: label and caps (for tests: the headless
    /// renderer has no text to read back).
    rows_shown: Vec<(String, Vec<String>)>,
    /// The body's cap as last drawn.
    body_cap_shown: Option<String>,
    /// The scrim and card entering.
    modal: crate::ui::ModalMotion,
    _focus_out: Subscription,
}

impl EventEmitter<WelcomeEvent> for WelcomeView {}

impl Focusable for WelcomeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WelcomeView {
    /// Takes the keys, on Got it.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let never = cx.focus_handle().tab_stop(true);
        let ok = cx.focus_handle().tab_stop(true);
        // The focus leaving the popup while the window is key closes it
        // (Got it). A window that stops being key keeps it.
        let focus_out = cx.on_focus_out(&focus, window, |_, _, window, cx| {
            if window.is_window_active() {
                cx.emit(WelcomeEvent::Dismiss { never_again: false })
            }
        });
        window.focus(&ok, cx);
        WelcomeView {
            focus,
            never,
            ok,
            scrim_press: false,
            rows_shown: Vec::new(),
            body_cap_shown: None,
            modal: crate::ui::ModalMotion::new(),
            _focus_out: focus_out,
        }
    }

    /// Takes the keys again, on Got it (the window became key with them
    /// elsewhere).
    pub fn take_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.ok, cx);
    }

    /// The rows as last drawn: label and caps.
    pub fn rows_shown(&self) -> Vec<(String, Vec<String>)> {
        self.rows_shown.clone()
    }

    /// The body's cap as last drawn (`None`: the palette has no chord).
    pub fn body_cap_shown(&self) -> Option<String> {
        self.body_cap_shown.clone()
    }

    /// The label of the button that has the keys, if any.
    pub fn focused_button(&self, window: &Window) -> Option<&'static str> {
        if self.ok.is_focused(window) {
            Some(OK)
        } else if self.never.is_focused(window) {
            Some(NEVER)
        } else {
            None
        }
    }

    fn next_button(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if self.ok.is_focused(window) {
            &self.never
        } else {
            &self.ok
        };
        window.focus(next, cx);
    }
}

fn caps(cx: &App, id: &str) -> Vec<String> {
    keymap::active_chord(cx, id)
        .map(|chord| chord.display_parts())
        .unwrap_or_default()
}

impl Render for WelcomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = self.modal.presence(window, cx);
        let look = look::current(cx).clone();
        let viewport = window.viewport_size();
        let top = card_top(f32::from(viewport.height));

        self.rows_shown = ROWS
            .iter()
            .map(|(label, id)| (label.to_string(), caps(cx, id)))
            .collect();
        self.body_cap_shown =
            keymap::active_chord(cx, "command_palette").map(|chord| chord.display_parts().concat());

        let logo = text::mono(div())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(LOGO))
            .rounded(px(LOGO_RADIUS))
            .bg(look.color(TokenKey::Accent))
            .text_size(px(LOGO_TEXT))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(look.color(TokenKey::OnAccent))
            .child(">_<");
        let title = text::title(div())
            .text_color(look.color(TokenKey::Fg))
            .child(TITLE);
        // The body wraps word by word, with the cap inline.
        let mut body = text::body(div())
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x(px(4.0))
            .line_height(px(BODY_LINE))
            .text_color(look.color(TokenKey::Fg2))
            .child(BODY_BEFORE);
        if let Some(cap) = &self.body_cap_shown {
            body = body.child(key_cap(cap.clone()).color(TokenKey::Fg));
        }
        body = body.children(BODY_AFTER.split(' ').map(|word| div().child(word)));
        let count = self.rows_shown.len();
        let rows = self
            .rows_shown
            .iter()
            .enumerate()
            .map(|(n, (label, parts))| {
                div()
                    .debug_selector(move || row_selector(n))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(ROW_HEIGHT))
                    .when(n + 1 < count, |el| {
                        el.border_b(px(LINE))
                            .border_color(look.color(TokenKey::Line))
                    })
                    .child(
                        text::body(div())
                            .text_color(look.color(TokenKey::Fg))
                            .child(SharedString::from(label.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(CAP_GAP))
                            .children(parts.iter().map(|p| key_cap(p.clone()))),
                    )
            });
        let this = cx.entity().downgrade();
        let never = button(
            "welcome-never-button",
            NEVER,
            ButtonKind::Secondary,
            BUTTON_HEIGHT,
        )
        .pad_x(NEVER_PAD_X)
        .text_color(TokenKey::Fg2)
        .track_focus(&self.never)
        .on_click(move |_, cx| {
            let _ = this.update(cx, |_, cx| {
                cx.emit(WelcomeEvent::Dismiss { never_again: true })
            });
        });
        let this = cx.entity().downgrade();
        let ok = button("welcome-ok-button", OK, ButtonKind::Primary, BUTTON_HEIGHT)
            .pad_x(OK_PAD_X)
            .track_focus(&self.ok)
            .on_click(move |_, cx| {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(WelcomeEvent::Dismiss { never_again: false })
                });
            });
        let buttons = div()
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(BUTTONS_GAP))
            .pt(px(BUTTONS_PAD_TOP))
            .child(div().debug_selector(|| "welcome-never".into()).child(never))
            .child(
                div()
                    .debug_selector(|| "welcome-ok".into())
                    .probe("welcome-ok")
                    .child(ok),
            );

        let card = floating_layer(
            &look,
            div()
                .id("welcome")
                .debug_selector(|| "welcome".into())
                .probe_bordered("welcome", LINE)
                .role(Role::Dialog)
                .aria_label(TITLE)
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                .on_action(cx.listener(|_, _: &GotIt, _, cx| {
                    cx.emit(WelcomeEvent::Dismiss { never_again: false })
                }))
                .on_action(
                    cx.listener(|this, _: &NextButton, window, cx| this.next_button(window, cx)),
                )
                // A button's own Tab moves through the whole window; here
                // it moves between the two buttons.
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
                .mt(px(top))
                .p(px(PAD))
                .rounded(px(RADIUS_DIALOG))
                .bg(look.color(TokenKey::Surface)),
        )
        // A press inside stays inside: the scrim must not take it.
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .child(logo)
        .child(title)
        .child(body)
        .child(div().flex().flex_col().children(rows))
        .child(buttons);
        let card = crate::ui::dialog_card(card, presence);

        // The scrim over the whole window.
        div()
            .id("welcome-overlay")
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .flex_col()
            .items_center()
            .bg(crate::ui::scrim(&look, presence))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.scrim_press = true;
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.scrim_press) {
                        cx.emit(WelcomeEvent::Dismiss { never_again: false });
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_sits_where_the_board_has_it() {
        assert_eq!(card_top(800.0), 140.0);
        // A 600 high window: centred.
        assert_eq!(card_top(600.0), (600.0 - HEIGHT) / 2.0);
        assert_eq!(card_top(400.0), 16.0);
    }
}
