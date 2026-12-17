//! The kit's callout tail: the small triangle that makes a floating card
//! point at what it is about (the What's new bubble at the badge).
//!
//! It is drawn in the card's fill with its two slanted edges in
//! `line-strong`, like the card's own edge. It is [`TAIL_H`] plus a line
//! high and overlaps the card by that line, so the card's edge does not
//! show across its base: place it with [`tail_overlap`].

use gpui::prelude::*;
use gpui::{canvas, div, point, px, Div, Hsla, PathBuilder};

use crate::look::metrics::LINE;
use crate::look::{Look, TokenKey};

/// The tail's base width and its height.
pub const TAIL_W: f32 = 14.0;
pub const TAIL_H: f32 = 7.0;

/// Which way the tail points, away from its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointing {
    /// The card is below what it points at.
    Up,
    /// The card is above it.
    Down,
}

/// A tail pointing `pointing`, in a card of `fill` (a token of `look`).
pub fn callout_tail(look: &Look, fill: TokenKey, pointing: Pointing) -> impl IntoElement {
    let fill: Hsla = look.color(fill);
    let edge = look.color(TokenKey::LineStrong);
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let (tip_y, base_y) = match pointing {
                Pointing::Up => (b.top(), b.bottom()),
                Pointing::Down => (b.bottom(), b.top()),
            };
            let tip = point(b.center().x, tip_y);
            let (l, r) = (point(b.left(), base_y), point(b.right(), base_y));
            let mut body = PathBuilder::fill();
            body.move_to(l);
            body.line_to(tip);
            body.line_to(r);
            body.close();
            if let Ok(path) = body.build() {
                window.paint_path(path, fill);
            }
            let mut line = PathBuilder::stroke(px(LINE));
            line.move_to(l);
            line.line_to(tip);
            line.line_to(r);
            if let Ok(path) = line.build() {
                window.paint_path(path, edge);
            }
        },
    )
    .flex_none()
    .w(px(TAIL_W))
    .h(px(TAIL_H + LINE))
}

/// `tail` in a row, its centre `centre_x` from the row's left edge, and
/// pulled a line into the card it sits on (`pointing` away from it).
pub fn tail_overlap(tail: impl IntoElement, centre_x: f32, pointing: Pointing) -> Div {
    let row = div()
        .flex()
        .flex_row()
        .child(div().flex_none().w(px((centre_x - TAIL_W / 2.0).max(0.0))))
        .child(tail);
    match pointing {
        Pointing::Up => row.mb(px(-LINE)),
        Pointing::Down => row.mt(px(-LINE)),
    }
}
