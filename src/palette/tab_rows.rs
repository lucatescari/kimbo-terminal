//! The ends of a row in the palette's tab list: its number and its status.

use gpui::prelude::*;
use gpui::{div, px, relative, AnyElement};

use crate::look::metrics::{ICON_SIZE, LIST_ROW_GAP};
use crate::look::{text, Look, TokenKey};

/// Tab `ix`'s number, counted from 1.
pub(super) fn number(ix: usize, look: &Look) -> AnyElement {
    text::mono_meta(div())
        .flex_none()
        .min_w(px(ICON_SIZE))
        .text_color(look.color(TokenKey::Fg3))
        .child((ix + 1).to_string())
        .into_any_element()
}

/// What the tab's programs do, cut to fit, before `chord`.
pub(super) fn trailing(
    row: usize,
    status: Option<String>,
    chord: AnyElement,
    look: &Look,
) -> AnyElement {
    let Some(status) = status else {
        return chord;
    };
    let status = text::label(div())
        .debug_selector(move || format!("palette-row-{row}-status"))
        .flex_initial()
        .min_w_0()
        .truncate()
        .text_color(look.color(TokenKey::Fg3))
        .child(status);
    div()
        .flex()
        .flex_initial()
        .min_w_0()
        .max_w(relative(0.6))
        .items_center()
        .gap(px(LIST_ROW_GAP))
        .child(status)
        .child(chord)
        .into_any_element()
}
