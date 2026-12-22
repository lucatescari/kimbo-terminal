//! The design's type scale as style builders: `text::body(div())`.
//! Each sets family, size, line height and weight; colour is the caller's.

use gpui::{div, px, Div, FontWeight, IntoElement, ParentElement, Pixels, Styled, TextRun, Window};
use kimbo_config::look::{GEIST, GEIST_MONO};

fn style<E: Styled>(
    el: E,
    family: &'static str,
    size: f32,
    line: Option<f32>,
    weight: FontWeight,
) -> E {
    let el = el
        .font_family(family)
        .text_size(px(size))
        .font_weight(weight);
    match line {
        Some(line) => el.line_height(px(line)),
        None => el,
    }
}

/// 24 / 32, 500: settings page title.
pub fn heading<E: Styled>(el: E) -> E {
    style(el, GEIST, 24.0, Some(32.0), FontWeight::MEDIUM)
}

/// 22 / 28, 500: welcome title.
pub fn title<E: Styled>(el: E) -> E {
    style(el, GEIST, 22.0, Some(28.0), FontWeight::MEDIUM)
}

/// 16 / 24, 400: palette search.
pub fn input<E: Styled>(el: E) -> E {
    style(el, GEIST, 16.0, Some(24.0), FontWeight::NORMAL)
}

/// 14 / 20, 400: rows, options, page descriptions.
pub fn body<E: Styled>(el: E) -> E {
    style(el, GEIST, 14.0, Some(20.0), FontWeight::NORMAL)
}

/// 14 / 20, 500: emphasised labels.
pub fn body_medium<E: Styled>(el: E) -> E {
    style(el, GEIST, 14.0, Some(20.0), FontWeight::MEDIUM)
}

/// 13 / 18, 400: row descriptions, tabs, buttons, the title bar.
pub fn desc<E: Styled>(el: E) -> E {
    style(el, GEIST, 13.0, Some(18.0), FontWeight::NORMAL)
}

/// 12 / 18, 400: group labels, palette footer (callers that want 500 set
/// the weight after).
pub fn label<E: Styled>(el: E) -> E {
    style(el, GEIST, 12.0, Some(18.0), FontWeight::NORMAL)
}

/// Geist Mono 12.5 / 20, 400: terminal, previews.
pub fn mono<E: Styled>(el: E) -> E {
    style(el, GEIST_MONO, 12.5, Some(20.0), FontWeight::NORMAL)
}

/// Geist Mono 11, 400: key caps, status bar, pane head, counts. The
/// design gives no line height; the parent's applies.
pub fn mono_meta<E: Styled>(el: E) -> E {
    style(el, GEIST_MONO, 11.0, None, FontWeight::NORMAL)
}

/// The width `text` shapes to in `family` at `size` and `weight`, with
/// the fraction kept.
pub fn shaped_width(
    window: &Window,
    text: &str,
    family: &'static str,
    size: f32,
    weight: FontWeight,
) -> Pixels {
    let mut font = gpui::font(family);
    font.weight = weight;
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .layout_line(text, px(size), &[run], None)
        .width
}

/// `width` rounded up to a whole device pixel, for a box whose text may be
/// cut with an ellipsis. gpui rounds a box to the nearest device pixel, so
/// a box at the shaped width can end up narrower than its text and cut it.
pub fn whole_width(window: &Window, width: Pixels) -> Pixels {
    let scale = window.scale_factor();
    px((f32::from(width) * scale).ceil() / scale)
}

/// `text` (a text element) in a box exactly `width` wide.
///
/// gpui's text element rounds its own width up to a whole pixel, so a row
/// of labels drifts right by up to a pixel per label against the design,
/// whose CSS keeps the fraction. In this box the text keeps its rounded
/// width (it may overhang by less than a pixel, which draws nothing) and
/// the layout uses the shaped one.
pub fn exact_width(text: impl IntoElement, width: Pixels) -> Div {
    div().flex_none().w(width).child(text)
}
