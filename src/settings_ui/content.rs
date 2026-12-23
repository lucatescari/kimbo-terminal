//! The dialog's right side: the page's heading, its description and its
//! sections of rows.

use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Role};

use super::index::Place;
use super::setting::Section;
use super::{pages, SettingsView};
use crate::look::metrics::{SETTINGS_NAV_WIDTH, SETTINGS_ROW_STACK_BELOW};
use crate::look::{self, text, TokenKey};
use crate::settings;
use crate::ui::{section_label, settings_row_code, Probe};

const CONTENT_PAD_Y: f32 = 32.0;
const CONTENT_PAD_X: f32 = 40.0;
const DESCRIPTION_MARGIN_TOP: f32 = 4.0;
const DESCRIPTION_MARGIN_BOTTOM: f32 = 24.0;
const SECTION_GAP: f32 = 28.0;

/// Test lookup key of the page's row `ix` (in order, across sections).
pub fn row_selector(ix: usize) -> String {
    format!("settings-row-{ix}")
}

impl SettingsView {
    /// The page's heading and the line under it.
    fn heading(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let look = look::current(cx);
        let title = self.page.title();
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            text::heading(div())
                .id("settings-heading")
                .role(Role::Heading)
                .aria_level(1)
                .aria_label(title)
                .text_color(look.color(TokenKey::Fg))
                .child(title)
                .into_any_element(),
        );
        if let Some(description) = self.page.description() {
            // Word by word, so the code spans wrap with the text.
            let words = description_words(description, self.page.description_code());
            children.push(
                text::body(div())
                    .debug_selector(|| "settings-description".into())
                    .mt(px(DESCRIPTION_MARGIN_TOP))
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .text_color(look.color(TokenKey::Fg2))
                    .children(words.into_iter().map(|(word, code)| {
                        if code {
                            text::mono(div())
                                .text_color(look.color(TokenKey::Fg))
                                .child(word)
                                .into_any_element()
                        } else {
                            div().child(word).into_any_element()
                        }
                    }))
                    .into_any_element(),
            );
        }
        children.push(div().h(px(DESCRIPTION_MARGIN_BOTTOM)).into_any_element());
        children
    }

    pub(super) fn content(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let stacked = rows_stack(width);
        let density = settings::current(cx).prefs.density;
        self.heading_shown = self.page.title().into();
        let mut row_ix = 0;
        let sections: Vec<_> = self
            .body
            .sections(cx)
            .into_iter()
            .map(Section::parts)
            .collect();
        self.rows_shown = sections
            .iter()
            .flat_map(|s| &s.rows)
            .map(|r| {
                let description = match (&r.description, &r.code) {
                    (Some(d), Some(c)) => Some(format!("{d}{c}").into()),
                    (d, c) => d.clone().or_else(|| c.clone()),
                };
                (r.title.into(), description)
            })
            .collect();
        self.sections_shown = sections
            .iter()
            .filter_map(|s| s.label.map(Into::into))
            .collect();
        debug_assert!(
            sections
                .iter()
                .filter_map(|section| section.label)
                .eq(pages::groups(self.page).iter().map(|group| group.label)),
            "a page draws exactly the groups it declares"
        );
        let mut children = self.heading(cx);
        for (s, section) in sections.into_iter().enumerate() {
            let count = section.rows.len();
            let mut el = div()
                .flex()
                .flex_col()
                .when(s > 0, |el| el.mt(px(SECTION_GAP)));
            if let Some(label) = section.label {
                el = el.child(self.marked(Place::Section(label), section_label(label), cx));
            }
            if let Some(body) = section.body {
                el = el.child(body);
            }
            for (name, item) in section.items {
                el = el.child(self.marked(Place::Row(name), item, cx));
            }
            for (r, row) in section.rows.into_iter().enumerate() {
                let ix = row_ix;
                row_ix += 1;
                let place = Place::Row(row.title);
                let drawn = settings_row_code(
                    row.title,
                    row.description,
                    row.code,
                    row.control,
                    r + 1 == count,
                    density,
                    stacked,
                )
                .debug_selector(move || row_selector(ix))
                .probe(row_selector(ix));
                el = el.child(self.marked(place, drawn, cx));
            }
            if let Some(footer) = section.footer {
                el = el.child(footer);
            }
            children.push(el.into_any_element());
        }
        div()
            .id("settings-content")
            .debug_selector(|| "settings-content".into())
            .probe_scrolling("settings-content", &self.content_scroll)
            // First in the Tab order.
            .tab_group()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.content_scroll)
            .py(px(CONTENT_PAD_Y))
            .px(px(CONTENT_PAD_X))
            // An inner column that never shrinks: in the scrolling column a
            // long page (Keybinds) otherwise squeezed its children to fit,
            // and the gap under the description went to zero.
            .child(div().flex().flex_col().flex_none().children(children))
    }
}

/// Whether a dialog `width` wide stacks its rows: its content (the
/// dialog less the nav and the content's side padding) is narrower than
/// [`SETTINGS_ROW_STACK_BELOW`].
pub fn rows_stack(width: f32) -> bool {
    width - SETTINGS_NAV_WIDTH - 2.0 * CONTENT_PAD_X < SETTINGS_ROW_STACK_BELOW
}

/// `description` cut into the pieces it wraps at, each with whether it is
/// one of `code` (a code span stays whole). A piece keeps its trailing
/// space, so the pieces drawn side by side read as the sentence.
pub fn description_words(description: &str, code: &[&str]) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut rest = description;
    while !rest.is_empty() {
        // The next code span: the earliest match, the longest at a tie.
        let next = code
            .iter()
            .filter_map(|c| rest.find(c).map(|at| (at, *c)))
            .min_by_key(|(at, c)| (*at, std::cmp::Reverse(c.len())));
        let (plain, span) = match next {
            Some((at, c)) => (&rest[..at], Some(c)),
            None => (rest, None),
        };
        for word in plain.split_inclusive(' ') {
            out.push((word.to_string(), false));
        }
        let Some(c) = span else { break };
        rest = &rest[plain.len() + c.len()..];
        // The text right after the span (a "." or a space) stays with it.
        let tail = rest.find(' ').map_or(rest.len(), |i| i + 1);
        out.push((c.to_string(), true));
        if tail > 0 {
            out.push((rest[..tail].to_string(), false));
        }
        rest = &rest[tail..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{dialog_size, SettingsPage};
    use super::*;

    #[test]
    fn rows_stack_only_in_a_narrow_dialog() {
        // 920 wide: 620 of content, rows side by side.
        assert!(!rows_stack(dialog_size(1280.0, 800.0).0));
        // The narrowest window: 568 wide, 268 of content, rows stacked.
        assert!(rows_stack(dialog_size(600.0, 400.0).0));
        assert!(!rows_stack(220.0 + 80.0 + 440.0));
        assert!(rows_stack(220.0 + 80.0 + 439.0));
    }

    #[test]
    fn description_words_keep_code_spans_whole() {
        let page = SettingsPage::ClaudeCode;
        let words = description_words(page.description().unwrap(), page.description_code());
        let code: Vec<&str> = words
            .iter()
            .filter(|(_, c)| *c)
            .map(|(w, _)| w.as_str())
            .collect();
        assert_eq!(code, ["claude", "~/.claude/", "claude auth status"]);
        let joined: String = words.iter().map(|(w, _)| w.as_str()).collect();
        assert_eq!(joined, page.description().unwrap());
        assert_eq!(
            description_words("a b", &[]),
            [("a ".to_string(), false), ("b".to_string(), false)]
        );
    }
}
