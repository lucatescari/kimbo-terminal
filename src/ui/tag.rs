//! The kit's tag: a short mono label in a small rounded box, for a
//! version or other meta that names a thing (the What's new entries).
//! [`TagKind::Strong`] has a `line-strong` edge and `fg` text, for the one
//! that matters most; [`TagKind::Quiet`] a `line` edge and `fg-2` text.

use gpui::prelude::*;
use gpui::{div, px, Div, SharedString};

use crate::look::metrics::{LINE, RADIUS_KBD};
use crate::look::{text, Look, TokenKey};

pub const TAG_PAD_X: f32 = 8.0;
pub const TAG_PAD_Y: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagKind {
    Strong,
    Quiet,
}

/// A tag reading `label`.
pub fn tag(look: &Look, label: impl Into<SharedString>, kind: TagKind) -> Div {
    let (fg, edge) = match kind {
        TagKind::Strong => (TokenKey::Fg, TokenKey::LineStrong),
        TagKind::Quiet => (TokenKey::Fg2, TokenKey::Line),
    };
    text::mono_meta(div())
        .flex_none()
        .px(px(TAG_PAD_X))
        .py(px(TAG_PAD_Y))
        .rounded(px(RADIUS_KBD))
        .bg(look.color(TokenKey::Raised))
        .border(px(LINE))
        .border_color(look.color(edge))
        .text_color(look.color(fg))
        .child(label.into())
}
