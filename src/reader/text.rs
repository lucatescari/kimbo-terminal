//! A run of marked text: bold, italic, code and links in one paragraph.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    px, AnyElement, App, FontStyle, FontWeight, HighlightStyle, InteractiveText, SharedString,
    StrikethroughStyle, StyledText, UnderlineStyle, Window,
};
use kimbo_config::look::GEIST_MONO;
use kimbo_core::document::Span;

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

/// `spans` as one wrapping text. A link shows where it leads while the
/// pointer is on it: its words may say something else.
pub(super) fn text(id: SharedString, spans: &[Span], look: &Look, on_link: &OnLink) -> AnyElement {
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
    let styled = StyledText::new(text)
        .with_highlights(highlights)
        .with_font_family_overrides(families);
    if links.is_empty() {
        return styled.into_any_element();
    }
    let ranges = links.iter().map(|(range, _)| range.clone()).collect();
    let clicked = links.clone();
    let on_link = on_link.clone();
    InteractiveText::new(id, styled)
        .on_click(ranges, move |ix, window, cx| {
            if let Some((_, link)) = clicked.get(ix) {
                on_link(link, window, cx);
            }
        })
        .tooltip(move |at, _, cx| {
            let (_, link) = links.iter().find(|(range, _)| range.contains(&at))?;
            Some(tooltip(link.clone(), cx))
        })
        .into_any_element()
}
