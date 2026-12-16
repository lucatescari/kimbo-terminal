//! The pane head (spec 9): a 30 px strip over the terminal, padding 0 14,
//! gap 8, Geist Mono 11, on `bg`. A focused pane shows a 6 px `fg` dot,
//! then `pty<N>` and the cwd with `~` in `fg-2`, separated by a `fg-3` `·`.
//! An unfocused pane has no dot and is all `fg-3`. A pane is focused when
//! it is its tab's focused pane and its window is key.
//!
//! A pane with a badge (Claude finished or needs permission while the user
//! was elsewhere) shows a 6 px dot before `pty<N>` instead: `green` for
//! stop, `yellow` for permission. Test lookup key `pane-badge-<N>`.

use gpui::prelude::*;
use gpui::{div, px, AnyElement, Role};

use super::status_bar::{home, tilde, SEPARATOR};
use crate::look::metrics::{PANE_DOT, PANE_HEAD_GAP, PANE_HEAD_HEIGHT, PANE_HEAD_PAD_X};
use crate::look::widgets::probe::Probe;
use crate::look::{text, Look, TokenKey};
use crate::tabs::{Badge, PaneInfo};

/// The pane's name in the head: `pty<N>`.
pub fn pane_name(info: &PaneInfo) -> String {
    format!("pty{}", info.number)
}

/// The head of the pane `info` describes. `keyed`: it carries the test
/// lookup keys `pane-head`, `pane-head-dot`, `pane-head-name` and
/// `pane-head-cwd` (the tab's focused pane only, so a lookup finds that
/// one; each head is also keyed `pane-head-<id>` by its leaf). `badge`:
/// the pane's badge; a bell gives no head dot.
pub fn pane_head(
    info: &PaneInfo,
    focused: bool,
    keyed: bool,
    badge: Option<Badge>,
    look: &Look,
) -> AnyElement {
    let (badge_colour, badge_label) = match badge {
        Some(Badge::Perm) => (
            Some(look.color(TokenKey::Yellow)),
            "Claude needs permission",
        ),
        Some(Badge::Stop) => (Some(look.color(TokenKey::Green)), "Claude finished"),
        Some(Badge::Bell) | None => (None, ""),
    };
    let fg3 = look.color(TokenKey::Fg3);
    let text_colour = if focused {
        look.color(TokenKey::Fg2)
    } else {
        fg3
    };
    let cwd = info.cwd.as_ref().map(|cwd| tilde(cwd, home().as_deref()));
    text::mono_meta(div())
        .when(keyed, |el| el.debug_selector(|| "pane-head".into()))
        .flex_none()
        .w_full()
        .h(px(PANE_HEAD_HEIGHT))
        .px(px(PANE_HEAD_PAD_X))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(PANE_HEAD_GAP))
        .overflow_hidden()
        .bg(look.color(TokenKey::Bg))
        .when_some(badge_colour, |el, colour| {
            let name = format!("pane-badge-{}", info.number);
            let key = name.clone();
            el.child(
                div()
                    .id(gpui::SharedString::from(name.clone()))
                    .debug_selector(move || key)
                    .probe(name)
                    .role(Role::Image)
                    .aria_label(badge_label)
                    .flex_none()
                    .size(px(PANE_DOT))
                    .rounded_full()
                    .bg(colour),
            )
        })
        .when(focused && badge_colour.is_none(), |el| {
            el.child(
                div()
                    .when(keyed, |el| el.debug_selector(|| "pane-head-dot".into()))
                    .flex_none()
                    .size(px(PANE_DOT))
                    .rounded_full()
                    .bg(look.color(TokenKey::Fg)),
            )
        })
        .child(
            div()
                .when(keyed, |el| el.debug_selector(|| "pane-head-name".into()))
                .flex_none()
                .text_color(text_colour)
                .child(pane_name(info)),
        )
        .when_some(cwd, |el, cwd| {
            el.child(div().flex_none().text_color(fg3).child(SEPARATOR))
                .child(
                    div()
                        .when(keyed, |el| el.debug_selector(|| "pane-head-cwd".into()))
                        .min_w_0()
                        .truncate()
                        .text_color(text_colour)
                        .child(cwd),
                )
        })
        .into_any_element()
}
