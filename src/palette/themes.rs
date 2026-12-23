//! The palette's Themes mode: one row per installed theme, ranked by name
//! with the palette's own [`rank`]. Moving the selection previews nothing; Enter applies the theme through
//! the settings, in every window, and Escape changes nothing.

use gpui::prelude::*;
use gpui::{div, px, AnyElement, App, Hsla, Rgba};
use kimbo_config::look::Base;

use kimbo_core::matching::rank;

use super::model::score_command;
use crate::look::metrics::LINE;
use crate::look::{self, text, Look, TokenKey};
use crate::themes::library::{installed_of, InstalledTheme, ThemeLibrary};
use crate::themes::preview::PreviewColors;

/// The swatch: a circle in the theme's `bg`.
const SWATCH: f32 = 16.0;
/// The dot in the theme's `accent` at the swatch's centre.
const SWATCH_DOT: f32 = 6.0;
/// Between the `Active` pill and the base word.
const TRAILING_GAP: f32 = 8.0;

/// The installed themes in the library's order, plus the active one when
/// the library does not list it (so the theme in use always has a row).
pub fn theme_rows(cx: &App) -> Vec<InstalledTheme> {
    let mut out = ThemeLibrary::installed(cx).to_vec();
    let active = &look::current(cx).theme;
    if !out.iter().any(|t| t.slug == active.slug) {
        out.push(installed_of(active.clone()));
    }
    out
}

/// The rows for query `q` (trimmed and lower-cased by the caller): every
/// theme in order for an empty query, else the names ranked as the
/// palette ranks its commands.
pub fn filter_themes(themes: &[InstalledTheme], q: &str) -> Vec<usize> {
    if q.is_empty() {
        return (0..themes.len()).collect();
    }
    let scores: Vec<u32> = themes
        .iter()
        .map(|t| score_command(&t.name, &[], "", q))
        .collect();
    rank(&scores)
}

/// The word a row shows on its right: `Dark` or `Light`.
pub fn base_word(base: Base) -> &'static str {
    match base {
        Base::Light => "Light",
        _ => "Dark",
    }
}

fn color(c: Rgba) -> Hsla {
    c.into()
}

/// The 16 px swatch: the theme's `bg` circle with a 1 px `line-strong`
/// ring and a 6 px dot in its `accent` at the centre.
pub fn swatch(row: usize, p: &PreviewColors, look: &Look) -> AnyElement {
    div()
        .debug_selector(move || format!("palette-row-{row}-swatch"))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(SWATCH))
        .rounded_full()
        .bg(color(p.bg))
        .border(px(LINE))
        .border_color(look.color(TokenKey::LineStrong))
        .child(
            div()
                .size(px(SWATCH_DOT))
                .rounded_full()
                .bg(color(p.accent)),
        )
        .into_any_element()
}

/// The row's right side: `Active` on the current theme, then `Dark` or
/// `Light` in 12 px `fg-3`.
pub fn trailing(theme: &InstalledTheme, active: bool, look: &Look) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(TRAILING_GAP))
        .when(active, |el| {
            el.child(crate::ui::active_badge(
                format!("theme-active:{}", theme.slug),
                look,
            ))
        })
        .child(
            text::label(div())
                .text_color(look.color(TokenKey::Fg3))
                .child(base_word(theme.base)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::builtin::{builtin, BUILTIN_SLUGS};

    fn builtins() -> Vec<InstalledTheme> {
        BUILTIN_SLUGS
            .iter()
            .map(|s| installed_of(builtin(s).unwrap()))
            .collect()
    }

    #[test]
    fn empty_query_lists_all_in_order_and_a_query_ranks_names() {
        let themes = builtins();
        assert_eq!(filter_themes(&themes, ""), [0, 1, 2, 3]);
        let hits = filter_themes(&themes, "classic l");
        let names: Vec<&str> = hits.iter().map(|&i| themes[i].name.as_str()).collect();
        assert_eq!(names, [themes[3].name.as_str()]);
        assert!(filter_themes(&themes, "zzz").is_empty());
    }

    #[test]
    fn base_words() {
        assert_eq!(base_word(Base::Dark), "Dark");
        assert_eq!(base_word(Base::Light), "Light");
    }
}
