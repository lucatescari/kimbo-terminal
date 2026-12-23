//! Drawing one row of a document.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    div, img, px, AnyElement, ClipboardItem, Div, FontWeight, ImageSource, ObjectFit, RenderImage,
    SharedString,
};
use kimbo_core::document::{Align, Column, Kind, Marker, Row, Span};

use super::selecting::Drawn;
use super::size::TextSize;
use super::text::{label, plain, text, Marks, OnLink};
use crate::look::cell_font::no_ligatures;
use crate::look::metrics::{LINE, RADIUS_KBD, RADIUS_SM};
use crate::look::ui::icon;
use crate::look::{text as type_scale, Icon, Look, TokenKey};
use crate::notice::{self, Toast};
use crate::ui::{icon_button, Probe};

/// Beside the text.
const PAD_X: f32 = 24.0;
/// A line of running text.
const LINE_HEIGHT: f32 = 22.0;
const INDENT: f32 = 22.0;
const GAP: f32 = 12.0;
const TIGHT_GAP: f32 = 4.0;
const HEADING_GAP: f32 = 26.0;
const QUOTE_BAR: f32 = 3.0;
const QUOTE_GAP: f32 = 13.0;
const CODE_PAD: f32 = 12.0;
const CODE_HEAD_PAD: f32 = 5.0;
/// A line of code.
const CODE_LINE: f32 = 20.0;
/// The width of a digit of a line's number.
const DIGIT: f32 = 7.6;
const NUMBER_GAP: f32 = 16.0;
const CELL_PAD_X: f32 = 10.0;
const CELL_PAD_Y: f32 = 6.0;
const BOX: f32 = 14.0;
const COPY: f32 = 22.0;
const PICTURE_MAX_HEIGHT: f32 = 480.0;

/// What a row needs besides itself.
pub(super) struct RowContext<'a> {
    pub ix: usize,
    /// The row above is in a quote too: their bars join.
    pub quote_goes_on: bool,
    pub look: &'a Look,
    pub on_link: &'a OnLink,
    pub marks: &'a Marks,
    pub drawn: &'a Drawn,
    pub size: TextSize,
    /// The loaded picture, for a picture's row.
    pub picture: Option<Arc<RenderImage>>,
    /// Its line's number, and the last one in the file, for a file shown
    /// line by line.
    pub line: Option<u32>,
    pub last_line: Option<u32>,
    /// The file was opened at this line.
    pub marked: bool,
}

pub(super) fn row(row: &Row, ctx: &RowContext<'_>) -> AnyElement {
    let look = ctx.look;
    let bars = (0..row.quotes).map(|_| {
        div()
            .flex_none()
            .w(px(QUOTE_BAR))
            .mr(px(QUOTE_GAP))
            .bg(look.color(TokenKey::LineStrong))
    });
    let gap = gap(row, ctx.ix);
    let apart = row.quotes > 0 && !ctx.quote_goes_on;
    let (above, gap) = if apart { (gap, 0.0) } else { (0.0, gap) };
    let content = div()
        .flex_1()
        .min_w_0()
        .pt(px(gap))
        .child(content(&row.kind, ctx));
    let marker = (row.indent > 0).then(|| {
        div()
            .flex_none()
            .w(ctx.size.px(INDENT * row.indent as f32))
            .pt(px(gap))
            .flex()
            .justify_end()
            .children(row.marker.map(|m| marker(m, ctx)))
    });
    div()
        .w_full()
        .px(px(PAD_X))
        .pt(px(above))
        .flex()
        .debug_selector(|| format!("reader-row:{}", ctx.ix))
        .probe(format!("reader-row:{}", ctx.ix))
        .children(bars)
        .children(marker)
        .child(content)
        .into_any_element()
}

fn gap(row: &Row, ix: usize) -> f32 {
    let joined = matches!(
        &row.kind,
        Kind::Code { first: false, .. } | Kind::TableRow { head: false, .. }
    );
    match &row.kind {
        _ if joined => 0.0,
        _ if ix == 0 => GAP,
        Kind::Line { .. } => 0.0,
        Kind::Heading(..) => HEADING_GAP,
        _ if row.tight => TIGHT_GAP,
        _ => GAP,
    }
}

fn body(ctx: &RowContext<'_>) -> Div {
    sized(type_scale::body(div()), 14.0, LINE_HEIGHT, ctx.size)
        .text_color(ctx.look.color(TokenKey::Fg))
}

fn sized(el: Div, text: f32, line: f32, size: TextSize) -> Div {
    el.text_size(size.px(text)).line_height(size.px(line))
}

fn marker(marker: Marker, ctx: &RowContext<'_>) -> AnyElement {
    let look = ctx.look;
    let slot = body(ctx)
        .h(ctx.size.px(LINE_HEIGHT))
        .pr(px(8.0))
        .flex()
        .items_center()
        .text_color(look.color(TokenKey::Fg3));
    match marker {
        Marker::Bullet => slot.child("•"),
        Marker::Number(n) => slot.child(format!("{n}.")),
        Marker::Task(done) => slot.pr(px(6.0)).child(
            div()
                .size(ctx.size.px(BOX))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .border(px(LINE))
                .border_color(look.color(TokenKey::Fg3))
                .when(done, |el| {
                    el.bg(look.color(TokenKey::Accent))
                        .border_color(look.color(TokenKey::Accent))
                        .child(icon(
                            Icon::Check,
                            ctx.size.px(BOX - 2.0),
                            look.color(TokenKey::OnAccent),
                        ))
                }),
        ),
    }
    .into_any_element()
}

fn content(kind: &Kind, ctx: &RowContext<'_>) -> AnyElement {
    let look = ctx.look;
    match kind {
        Kind::Heading(level, spans) => heading(*level, ctx.size)
            .text_color(look.color(TokenKey::Fg))
            .child(text(0, spans, ctx))
            .into_any_element(),
        Kind::Text(spans) => body(ctx)
            .min_h(ctx.size.px(LINE_HEIGHT))
            .child(text(0, spans, ctx))
            .into_any_element(),
        Kind::Rule => div()
            .my(px(GAP))
            .h(px(LINE))
            .w_full()
            .bg(look.color(TokenKey::LineStrong))
            .into_any_element(),
        Kind::Code { .. } => code(kind, ctx),
        Kind::Line { text, first } => line(text, *first, ctx),
        Kind::TableRow {
            columns,
            cells,
            head,
            last,
        } => {
            let cells = columns
                .iter()
                .zip(cells)
                .enumerate()
                .map(|(i, (c, spans))| {
                    cell(*c, text(i, spans, ctx))
                        .when(i > 0, |el| el.border_l(px(LINE)))
                        .border_color(look.color(TokenKey::Line))
                });
            sized(body(ctx), 13.0, 20.0, ctx.size)
                .flex()
                .border_color(look.color(TokenKey::Line))
                .border_x(px(LINE))
                .border_b(px(LINE))
                .when(*head, |el| {
                    el.border_t(px(LINE))
                        .rounded_t(px(RADIUS_SM))
                        .bg(look.color(TokenKey::Surface))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(*last, |el| el.rounded_b(px(RADIUS_SM)))
                .children(cells)
                .into_any_element()
        }
        Kind::Image { src, alt } => match &ctx.picture {
            Some(picture) => img(ImageSource::Render(picture.clone()))
                .max_w_full()
                .max_h(px(PICTURE_MAX_HEIGHT))
                .object_fit(ObjectFit::Contain)
                .rounded(px(RADIUS_SM))
                .into_any_element(),
            None => unloaded(src, alt, ctx),
        },
    }
}

fn heading(level: u8, size: TextSize) -> Div {
    let (el, text, line) = match level {
        1 => (type_scale::title(div()), 22.0, 28.0),
        2 => (type_scale::input(div()), 18.0, 26.0),
        3 => (type_scale::input(div()), 16.0, 24.0),
        _ => (type_scale::body_medium(div()), 14.0, 20.0),
    };
    sized(el, text, line, size).font_weight(FontWeight::SEMIBOLD)
}

/// A picture that is not shown, such as one on the web: its description,
/// as a link to it.
fn unloaded(src: &str, alt: &str, ctx: &RowContext<'_>) -> AnyElement {
    let name = if alt.is_empty() { src } else { alt };
    let spans = [
        Span {
            text: "Picture: ".into(),
            ..Span::default()
        },
        Span {
            text: name.into(),
            link: Some(src.into()),
            ..Span::default()
        },
    ];
    body(ctx)
        .text_color(ctx.look.color(TokenKey::Fg3))
        .child(label(&spans, ctx))
        .into_any_element()
}

fn cell(column: Column, text: AnyElement) -> Div {
    let mut el = div()
        .flex_basis(px(0.0))
        .min_w_0()
        .px(px(CELL_PAD_X))
        .py(px(CELL_PAD_Y))
        .child(text);
    el.style().flex_grow = Some(f32::from(column.weight));
    match column.align {
        Align::Left => el,
        Align::Center => el.text_center(),
        Align::Right => el.text_right(),
    }
}

/// A line of a file, wrapped, after its number.
fn line(text: &str, first: bool, ctx: &RowContext<'_>) -> AnyElement {
    let look = ctx.look;
    let digits = ctx.last_line.unwrap_or(1).ilog10() + 1;
    let number = ctx.line.filter(|_| first).map(|n| n.to_string());
    let color = if ctx.marked {
        TokenKey::Accent
    } else {
        TokenKey::Fg3
    };
    let number = div()
        .flex_none()
        .w(ctx.size.px(DIGIT * digits.max(2) as f32))
        .mr(px(NUMBER_GAP))
        .text_right()
        .text_color(look.color(color))
        .children(number);
    code_text(ctx)
        .flex()
        .min_h(ctx.size.px(CODE_LINE))
        .when(ctx.marked, |el| el.bg(look.color(TokenKey::Raised)))
        .child(number)
        .child(div().flex_1().min_w_0().children(plain(text, ctx)))
        .into_any_element()
}

/// Code reads as it is written: no arrow in place of ` ->`.
fn code_text(ctx: &RowContext<'_>) -> Div {
    sized(type_scale::mono(div()), 12.5, CODE_LINE, ctx.size)
        .font_features(no_ligatures())
        .text_color(ctx.look.color(TokenKey::Fg))
}

fn code(kind: &Kind, ctx: &RowContext<'_>) -> AnyElement {
    let Kind::Code {
        language,
        text,
        whole,
        first,
        last,
    } = kind
    else {
        return div().into_any_element();
    };
    let look = ctx.look;
    let whole = whole.clone();
    let lines = code_text(ctx)
        .id(SharedString::from(format!("reader-code:{}", ctx.ix)))
        .px(px(CODE_PAD))
        .when(*last, |el| el.pb(px(CODE_PAD)))
        .overflow_x_scroll()
        // A wheel turned over it still scrolls the document.
        .restrict_scroll_to_axis()
        .whitespace_nowrap()
        .children(plain(text, ctx));
    let copy = icon_button(
        SharedString::from(format!("reader-copy:{}", ctx.ix)),
        Icon::Copy,
        COPY,
        "Copy code",
    )
    .radius(RADIUS_KBD)
    .on_click(move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(whole.to_string()));
        notice::show(cx, Toast::success("Code copied"));
    });
    // In a line of its own, so the button never covers code.
    let head = first.then(|| {
        type_scale::mono_meta(div())
            .pl(px(CODE_PAD))
            .pr(px(CODE_HEAD_PAD))
            .pt(px(CODE_HEAD_PAD))
            .flex()
            .items_center()
            .justify_between()
            .text_color(look.color(TokenKey::Fg3))
            .child(language.clone().unwrap_or_default())
            .child(copy)
    });
    div()
        .bg(look.color(TokenKey::Surface))
        .when(*first, |el| el.rounded_t(px(RADIUS_SM)))
        .when(*last, |el| el.rounded_b(px(RADIUS_SM)))
        .children(head)
        .child(lines)
        .into_any_element()
}
