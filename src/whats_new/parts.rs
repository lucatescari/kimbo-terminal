//! The pieces the bubble and the dialog share: an entry's head (its
//! version as a tag, and its date) and a list of points.

use gpui::prelude::*;
use gpui::{div, px, Div};

use crate::look::{text, Look, TokenKey};
use crate::release_notes::notes::{Entry, Span};
use crate::ui::bullet::bullet;
use crate::ui::tag::{tag, TagKind};
use crate::whats_new::rich::rich;

/// The line height of a point ([`text::desc`]).
const POINT_LINE: f32 = 18.0;
const POINT_GAP: f32 = 6.0;

/// The entry's version as a tag (strong for the newest), then its date.
pub fn entry_head(look: &Look, entry: &Entry, newest: bool) -> Div {
    let kind = if newest {
        TagKind::Strong
    } else {
        TagKind::Quiet
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(tag(look, entry.version.clone(), kind))
        .children(entry.date.clone().map(|date| {
            text::label(div())
                .text_color(look.color(TokenKey::Fg3))
                .child(date)
        }))
}

/// `items` as a list of points in `fg-2`; `id` names their texts.
pub fn points(look: &Look, id: &str, items: &[Vec<Span>]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(POINT_GAP))
        .children(items.iter().enumerate().map(|(i, spans)| {
            text::desc(bullet(
                look,
                POINT_LINE,
                rich(format!("{id}-{i}"), spans, look),
            ))
            .text_color(look.color(TokenKey::Fg2))
        }))
}
