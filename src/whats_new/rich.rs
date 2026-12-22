//! An entry's text as gpui text: bold, inline code and links styled, https
//! links open in the browser.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    px, AnyElement, FontWeight, HighlightStyle, InteractiveText, SharedString, StyledText,
    UnderlineStyle,
};

use crate::look::metrics::LINE;
use crate::look::{Look, TokenKey};
use crate::release_notes::notes::Span;

/// Whether a link to `url` may be clicked. The notes come from the network
/// and nothing shows where a link leads, so one that could open a file or
/// another app stays plain text.
fn may_open(url: &str) -> bool {
    url.get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
}

/// `spans` as one wrapping text: bold, code and https links styled, those
/// links open in the browser.
pub fn rich(id: String, spans: &[Span], look: &Look) -> AnyElement {
    let mut text = String::new();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    for span in spans {
        let start = text.len();
        text.push_str(&span.text);
        let range = start..text.len();
        let mut style = HighlightStyle::default();
        if span.bold {
            style.font_weight = Some(FontWeight::SEMIBOLD);
        }
        if span.code {
            style.background_color = Some(look.color(TokenKey::Raised));
        }
        if let Some(url) = span.link.as_ref().filter(|url| may_open(url)) {
            style.color = Some(look.color(TokenKey::Accent));
            style.underline = Some(UnderlineStyle {
                thickness: px(LINE),
                ..UnderlineStyle::default()
            });
            links.push((range.clone(), url.clone()));
        }
        if style != HighlightStyle::default() {
            highlights.push((range, style));
        }
    }
    let styled = StyledText::new(text).with_highlights(highlights);
    if links.is_empty() {
        return styled.into_any_element();
    }
    let (ranges, urls): (Vec<_>, Vec<_>) = links.into_iter().unzip();
    InteractiveText::new(SharedString::from(id), styled)
        .on_click(ranges, move |ix, _, cx| {
            if let Some(url) = urls.get(ix) {
                cx.open_url(url);
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_may_open() {
        assert!(may_open("https://github.com/x"));
        assert!(may_open("HTTPS://github.com/x"));
        for url in [
            "http://github.com/x",
            "file:///System/Applications/Calculator.app",
            "kimbo://x",
            "smb://host/share",
            "javascript:alert(1)",
            " https://github.com/x",
            "https:/x",
            "httpsé://x",
            "",
        ] {
            assert!(!may_open(url), "{url}");
        }
    }
}
