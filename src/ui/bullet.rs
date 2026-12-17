//! The kit's bullet: one item of a list, a small round dot in `fg-3`
//! before its text, the dot on the text's first line. The text keeps the
//! style of the element it is put in (the caller sets size and colour).

use gpui::prelude::*;
use gpui::{div, px, Div};

use crate::look::{Look, TokenKey};

/// The dot's size, and the gap between it and the text.
pub const BULLET_DOT: f32 = 4.0;
pub const BULLET_GAP: f32 = 10.0;

/// `content` as a list item whose text is `line_height` px a line.
pub fn bullet(look: &Look, line_height: f32, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_row()
        .gap(px(BULLET_GAP))
        .child(
            div()
                .flex_none()
                .mt(px((line_height - BULLET_DOT) / 2.0))
                .size(px(BULLET_DOT))
                .rounded(px(BULLET_DOT / 2.0))
                .bg(look.color(TokenKey::Fg3)),
        )
        .child(div().flex_1().min_w_0().child(content))
}
