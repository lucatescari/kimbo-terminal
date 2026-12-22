//! A run of marked text: bold, italic, code and links in one paragraph.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    combine_highlights, div, px, AnyElement, App, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, SharedString, StrikethroughStyle, StyledText, TextLayout, UnderlineStyle,
    Window,
};
use kimbo_config::look::GEIST_MONO;
use kimbo_core::document::Span;
use kimbo_core::excerpt::{covered, Found, Place};

use super::row::RowContext;
use crate::look::metrics::LINE;
use crate::look::ui::tooltip;
use crate::look::{Look, TokenKey};

/// Geist has no italic; this face of macOS sits well beside it.
const ITALIC: &str = "Helvetica Neue";

/// Told which link was clicked.
pub(super) type OnLink = Rc<dyn Fn(&str, &mut Window, &mut App)>;

fn style(span: &Span, look: &Look) -> HighlightStyle {
    let mut style = HighlightStyle::default();
    let line = |thickness| px(LINE * thickness);
    if span.bold {
        style.font_weight = Some(FontWeight::SEMIBOLD);
    }
    if span.italic {
        style.font_style = Some(FontStyle::Italic);
    }
    if span.strike {
        style.strikethrough = Some(StrikethroughStyle {
            thickness: line(1.0),
            color: None,
        });
    }
    if span.code {
        style.background_color = Some(look.color(TokenKey::Raised));
    }
    if span.link.is_some() {
        style.color = Some(look.color(TokenKey::Accent));
        style.underline = Some(UnderlineStyle {
            thickness: line(1.0),
            ..UnderlineStyle::default()
        });
    }
    style
}

/// What is marked over the text: the selection and what a search found.
#[derive(Clone, Default)]
pub(super) struct Marks {
    pub selection: Option<(Place, Place)>,
    pub found: Rc<[Found]>,
    pub current: Option<usize>,
}

impl Marks {
    /// The marks in part `part` of row `row`, whose text is `text`.
    fn on(
        &self,
        row: usize,
        part: usize,
        text: &str,
        look: &Look,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let first = self
            .found
            .partition_point(|f| (f.row, f.part) < (row, part));
        let found = self.found[first..]
            .iter()
            .enumerate()
            .take_while(|(_, f)| (f.row, f.part) == (row, part))
            .map(|(ix, f)| {
                let current = self.current == Some(first + ix);
                let mut style = HighlightStyle::default();
                if current {
                    style.background_color = Some(look.color(TokenKey::MatchCurrent));
                    style.color = Some(look.color(TokenKey::OnMatchCurrent));
                } else {
                    style.background_color = Some(look.color(TokenKey::Match));
                }
                (f.range.clone(), style)
            });
        let selected = self
            .selection
            .map(|(from, to)| covered(from, to, row, part, text))
            .filter(|range| !range.is_empty())
            .map(|range| {
                let style = HighlightStyle {
                    background_color: Some(look.color(TokenKey::Selection)),
                    ..HighlightStyle::default()
                };
                (range, style)
            });
        combine_highlights(found, selected).collect()
    }
}

/// A code block's text, on one line each.
pub(super) fn plain(text: &str, ctx: &RowContext<'_>) -> [AnyElement; 2] {
    let marks = ctx.marks.on(ctx.ix, 0, text, ctx.look);
    let styled = StyledText::new(text.to_owned()).with_highlights(marks);
    let note = ctx.drawn.note(ctx.ix, 0, styled.layout().clone());
    [styled.into_any_element(), note.into_any_element()]
}

/// `spans`, part `part` of the row, as one wrapping text. A link shows
/// where it leads while the pointer is on it: its words may say something
/// else.
pub(super) fn text(part: usize, spans: &[Span], ctx: &RowContext<'_>) -> AnyElement {
    let (text, layout) = marked(part, spans, ctx);
    div()
        .child(text)
        .child(ctx.drawn.note(ctx.ix, part, layout))
        .into_any_element()
}

/// [`text`] that can't be selected.
pub(super) fn label(spans: &[Span], ctx: &RowContext<'_>) -> AnyElement {
    marked(0, spans, ctx).0
}

fn marked(part: usize, spans: &[Span], ctx: &RowContext<'_>) -> (AnyElement, TextLayout) {
    let look = ctx.look;
    let mut text = String::new();
    let mut highlights = Vec::new();
    let mut families: Vec<(Range<usize>, SharedString)> = Vec::new();
    let mut links: Vec<(Range<usize>, SharedString)> = Vec::new();
    for span in spans {
        let start = text.len();
        text.push_str(&span.text);
        let range = start..text.len();
        let style = style(span, look);
        if style != HighlightStyle::default() {
            highlights.push((range.clone(), style));
        }
        if span.code {
            families.push((range.clone(), GEIST_MONO.into()));
        } else if span.italic {
            families.push((range.clone(), ITALIC.into()));
        }
        if let Some(link) = &span.link {
            links.push((range, link.clone().into()));
        }
    }
    let marks = ctx.marks.on(ctx.ix, part, &text, look);
    let styled = StyledText::new(text)
        .with_highlights(combine_highlights(highlights, marks))
        .with_font_family_overrides(families);
    let layout = styled.layout().clone();
    if links.is_empty() {
        return (styled.into_any_element(), layout);
    }
    let ranges = links.iter().map(|(range, _)| range.clone()).collect();
    let clicked = links.clone();
    let on_link = ctx.on_link.clone();
    let id = SharedString::from(format!("reader-text:{}:{part}", ctx.ix));
    let text = InteractiveText::new(id, styled)
        .on_click(ranges, move |ix, window, cx| {
            if let Some((_, link)) = clicked.get(ix) {
                on_link(link, window, cx);
            }
        })
        .tooltip(move |at, _, cx| {
            let (_, link) = links.iter().find(|(range, _)| range.contains(&at))?;
            Some(tooltip(link.clone(), cx))
        })
        .into_any_element();
    (text, layout)
}
