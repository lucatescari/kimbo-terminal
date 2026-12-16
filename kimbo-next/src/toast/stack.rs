//! The toast column: absolutely positioned, centred, drawn after
//! everything else in the window, deferred layers included (the welcome
//! over Settings, an open listbox).

use gpui::prelude::*;
use gpui::{
    deferred, div, px, Context, ElementId, FontWeight, MouseButton, Role, ScrollEvent,
    SharedString, Window,
};

use super::{ToastAccent, ToastKind, ToastPosition, ToastState};
use crate::look::metrics::{
    LINE, RADIUS_PILL, TAB_ROW_LINE_Y, TOAST_BOTTOM, TOAST_GAP, TOAST_HEIGHT, TOAST_ICON,
    TOAST_MAX_WIDTH, TOAST_PAD_LEFT, TOAST_PAD_RIGHT, TOAST_STACK_GAP, TOAST_TOP_GAP, TOAST_WIDTH,
};
use crate::look::ui::{floating_layer, icon};
use crate::look::widgets::Probe;
use crate::look::{self, text, Icon, TokenKey};
use crate::ui::tokens;
use crate::window::KimboWindow;

/// Slide distance in, and out (towards the edge the stack sits at).
const SLIDE_IN: f32 = 12.0;
const SLIDE_OUT: f32 = 8.0;
const GLYPH: f32 = 14.0;
/// The accent stripe: 3 px wide, 28 high, 6 in from the pill's left edge
/// (inside its curve: the pill is 52 high).
const ACCENT_WIDTH: f32 = 3.0;
const ACCENT_HEIGHT: f32 = 28.0;
const ACCENT_INSET: f32 = 6.0;

/// The column, or `None` with no toast.
pub(crate) fn toast_layer(
    state: &mut ToastState,
    window: &Window,
    cx: &mut Context<KimboWindow>,
) -> Option<impl IntoElement> {
    if state.entries.is_empty() {
        return None;
    }
    let look = look::current(cx).clone();
    let position = state.position;
    let toasts: Vec<_> = state
        .entries
        .iter_mut()
        .map(|entry| {
            // In and out with the kit's motion (instant where it may not
            // run). A leaving toast stays until its removal (it keeps its
            // presses until then, see below).
            let leaving = entry.leaving;
            let presence = {
                let mut f = entry.motion.frame_entering(window, cx);
                let spec = if leaving { tokens::EXIT } else { tokens::ENTER };
                let p = f.value_from("presence", 0.0, if leaving { 0.0 } else { 1.0 }, spec);
                f.finish(window);
                p
            };
            let id = entry.id;
            let toast = &entry.toast;
            let (circle, glyph, glyph_color) = match toast.kind {
                ToastKind::Success => (TokenKey::Accent, Icon::Check, TokenKey::OnAccent),
                ToastKind::Info => (TokenKey::Active, Icon::Info, TokenKey::Fg),
                ToastKind::Error => (TokenKey::Red, Icon::Alert, TokenKey::OnAccent),
            };
            let mut label = toast.message.to_string();
            if let Some(detail) = &toast.detail {
                label.push_str(". ");
                label.push_str(detail);
            }
            let on_click = toast.on_click.clone();
            let accent = toast.accent.map(|a| match a {
                ToastAccent::Perm => look.color(TokenKey::Yellow),
                ToastAccent::Stop => look.color(TokenKey::Green),
            });
            let mut lines = div()
                .flex()
                .flex_col()
                .flex_shrink(1.0)
                .min_w_0()
                .overflow_hidden()
                .child(
                    text::desc(div())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look.color(TokenKey::Fg))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(toast.message.clone()),
                );
            if let Some(detail) = &toast.detail {
                lines = lines.child(
                    text::mono_meta(div())
                        .text_color(look.color(TokenKey::Fg3))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(detail.clone()),
                );
            }
            let mut pill = div()
                .id(ElementId::NamedInteger("toast".into(), id.0))
                .debug_selector(move || format!("toast-{}", id.0))
                .probe_bordered(format!("toast-{}", id.0), LINE)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(TOAST_GAP))
                .min_w(px(TOAST_WIDTH))
                .max_w(px(TOAST_MAX_WIDTH))
                .h(px(TOAST_HEIGHT))
                .pl(px(TOAST_PAD_LEFT))
                .pr(px(TOAST_PAD_RIGHT))
                .rounded(px(RADIUS_PILL))
                .bg(look.color(TokenKey::Surface));
            if !leaving {
                pill = pill
                    .role(Role::Status)
                    .aria_label(SharedString::from(label));
            }
            // What is under a toast never sees its presses, releases or
            // wheel: the terminal listens on the window, not on a hitbox.
            // A leaving toast still shows, so it keeps them too (a double
            // click on a toast never sends half a click to the terminal);
            // it only stops answering them. Moves go through, so a
            // selection drag passing over a toast keeps following the
            // pointer.
            pill = pill
                .occlude()
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation());
            let el = floating_layer(&look, pill)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(TOAST_ICON))
                        .rounded(px(RADIUS_PILL))
                        .bg(look.color(circle))
                        .child(icon(glyph, px(GLYPH), look.color(glyph_color))),
                )
                .when_some(accent, |el, colour| {
                    // Inside the pill's curve, clear of the icon.
                    el.child(
                        div()
                            .absolute()
                            .left(px(ACCENT_INSET))
                            .top(px((TOAST_HEIGHT - ACCENT_HEIGHT) / 2.0))
                            .w(px(ACCENT_WIDTH))
                            .h(px(ACCENT_HEIGHT))
                            .rounded(px(ACCENT_WIDTH / 2.0))
                            .bg(colour)
                            .probe(format!("toast-accent-{}", id.0)),
                    )
                })
                .child(lines)
                .when(on_click.is_some(), |el| {
                    el.child(div().flex_1()).child(icon(
                        Icon::ChevronRight,
                        px(16.0),
                        look.color(TokenKey::Fg3),
                    ))
                })
                .when(!leaving, |el| {
                    el.cursor(crate::ui::cursor::control(false))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(f) = &on_click {
                                f(window, cx);
                            }
                            this.dismiss_toast(id, cx);
                        }))
                })
                .relative();
            // Towards the edge the stack sits at: down at the bottom.
            let sign = match position {
                ToastPosition::Bottom => 1.0,
                ToastPosition::Top => -1.0,
            };
            let slide = if leaving { SLIDE_OUT } else { SLIDE_IN };
            el.opacity(presence)
                .top(px(sign * slide * (1.0 - presence)))
        })
        .collect();
    let column = div()
        .absolute()
        .left_0()
        .right_0()
        .flex()
        .items_center()
        .gap(px(TOAST_STACK_GAP));
    let column = match position {
        // The first (oldest) child is nearest the bottom edge.
        ToastPosition::Bottom => column
            .bottom(px(TOAST_BOTTOM))
            .flex_col_reverse()
            .children(toasts),
        ToastPosition::Top => column
            .top(px(TAB_ROW_LINE_Y + LINE + TOAST_TOP_GAP))
            .flex_col()
            .children(toasts),
    };
    // Deferred above every other deferred layer: an open listbox (1) and
    // the welcome drawn over Settings (2) paint after the normal tree, and
    // a toast must stay visible and clickable over them.
    Some(deferred(column).with_priority(TOAST_PRIORITY))
}

/// The paint order of the toast layer among deferred elements: above the
/// listbox (1) and the welcome over Settings (2).
const TOAST_PRIORITY: usize = 3;
