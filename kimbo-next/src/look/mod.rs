//! Kimbo's look: the shared [`Look`] (theme tokens, window opacity, the
//! terminal font, the mascot settings), the bundled fonts, metrics, the
//! type scale, icons and the few shared components of spike 1c.
//!
//! There is one `Look` per app, a gpui global. Every window observes it, so
//! a theme or opacity change reaches all windows at once; no window keeps a
//! theme of its own.

pub mod fonts;
pub mod icons;
pub mod metrics;
pub mod sources;
pub mod text;
pub mod ui;
pub mod widgets;

use crate::themes::{
    self,
    builtin::{builtin, BUILTIN_SLUGS},
};
use gpui::{App, Global, Hsla, Rgba};
pub use kimbo_config::look::{Base, Color, TokenKey, Tokens};
use kimbo_config::look::{LookTheme, MascotSettings, TerminalFont, ThemeDirs, ThemeEntry};

pub use icons::{Icon, KimboAssets};

/// The look every window draws with.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub theme: LookTheme,
    /// Window opacity, 0..1: multiplies the alpha of `bg` and `chrome`.
    pub opacity: f32,
    pub font: TerminalFont,
    pub mascot: MascotSettings,
    /// What [`cycle_theme`] steps through, in order.
    pub themes: Vec<ThemeEntry>,
    /// Where `themes` came from; `None`: the built-ins only, nothing on disk
    /// is read.
    pub dirs: Option<ThemeDirs>,
}

impl Global for Look {}

fn kimbo_dark() -> LookTheme {
    builtin("kimbo-dark").expect("kimbo-dark is built in")
}

impl Look {
    /// Kimbo Dark at full opacity, the default font and mascot, the four
    /// built-in themes, no folders. What tests and `--bench` run with.
    pub fn builtin_default() -> Look {
        let themes = BUILTIN_SLUGS
            .iter()
            .filter_map(|slug| builtin(slug))
            .map(|t| ThemeEntry {
                slug: t.slug,
                name: t.name,
                base: t.base,
                origin: t.origin,
            })
            .collect();
        Look {
            theme: kimbo_dark(),
            opacity: 1.0,
            font: TerminalFont::default(),
            mascot: MascotSettings::default(),
            themes,
            dirs: None,
        }
    }

    pub fn tokens(&self) -> &Tokens {
        &self.theme.tokens
    }

    pub fn base(&self) -> Base {
        self.theme.base
    }

    /// The colour of `key` as gpui draws it. The only place a token
    /// becomes a gpui colour: `bg` and `chrome` have their alpha multiplied
    /// by the window opacity, every other token (surfaces, lines, anything
    /// floating) keeps its own.
    pub fn color(&self, key: TokenKey) -> Hsla {
        self.rgba(key).into()
    }

    /// [`Self::color`] as straight RGBA.
    pub fn rgba(&self, key: TokenKey) -> Rgba {
        let c = self.theme.tokens.get(key);
        let mut a = f32::from(c.a) / 255.0;
        if matches!(key, TokenKey::Bg | TokenKey::Chrome) {
            a *= self.opacity.clamp(0.0, 1.0);
        }
        Rgba {
            r: f32::from(c.r) / 255.0,
            g: f32::from(c.g) / 255.0,
            b: f32::from(c.b) / 255.0,
            a,
        }
    }
}

/// Installs [`Look::builtin_default`] unless a `Look` is already set.
pub fn init(cx: &mut App) {
    if !cx.has_global::<Look>() {
        cx.set_global(Look::builtin_default());
    }
}

/// The look in effect. Panics if none was installed ([`crate::init`]
/// installs the built-in one).
pub fn current(cx: &App) -> &Look {
    cx.global::<Look>()
}

/// Replaces the look and redraws every window.
pub fn install(cx: &mut App, look: Look) {
    cx.set_global(look);
    cx.refresh_windows();
}

/// Switches every window to `theme`.
pub fn set_theme(cx: &mut App, theme: LookTheme) {
    cx.global_mut::<Look>().theme = theme;
    cx.refresh_windows();
}

/// The theme after the current one in [`Look::themes`], wrapping; the first
/// one when the current theme is not listed.
pub fn cycle_theme(cx: &mut App) {
    let look = current(cx);
    if look.themes.is_empty() {
        return;
    }
    let next = look
        .themes
        .iter()
        .position(|e| e.slug == look.theme.slug)
        .map_or(0, |i| (i + 1) % look.themes.len());
    let slug = look.themes[next].slug.clone();
    let theme = match &look.dirs {
        Some(dirs) => themes::load(&slug, dirs),
        None => builtin(&slug).unwrap_or_else(kimbo_dark),
    };
    set_theme(cx, theme);
}

/// Switches every window to `font` (each window pushes it to its panes).
pub fn set_font(cx: &mut App, font: TerminalFont) {
    cx.global_mut::<Look>().font = font;
    cx.refresh_windows();
}

/// Shows, hides or moves the mascot in every window.
pub fn set_mascot(cx: &mut App, mascot: MascotSettings) {
    cx.global_mut::<Look>().mascot = mascot;
    cx.refresh_windows();
}

/// Sets the window opacity of every window, clamped to 0..1.
pub fn set_opacity(cx: &mut App, opacity: f32) {
    cx.global_mut::<Look>().opacity = opacity.clamp(0.0, 1.0);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn bg_and_chrome_follow_opacity_surface_does_not() {
        let look = Look {
            opacity: 0.5,
            ..Look::builtin_default()
        };
        let close = |a: f32, b: f32| (a - b).abs() < 0.001;
        assert!(close(look.color(TokenKey::Bg).a, 0.5));
        assert!(close(look.color(TokenKey::Chrome).a, 0.5));
        assert!(close(look.color(TokenKey::Surface).a, 1.0));
        assert!(close(look.color(TokenKey::Line).a, 0x12 as f32 / 255.0));
        assert!(close(look.rgba(TokenKey::Bg).a, 0.5));
    }

    #[gpui::test]
    fn cycle_order_is_the_entry_list(cx: &mut TestAppContext) {
        cx.update(|cx| {
            install(cx, Look::builtin_default());
            let slugs: Vec<&str> = current(cx).themes.iter().map(|e| e.slug.as_str()).collect();
            assert_eq!(slugs, BUILTIN_SLUGS);
            assert_eq!(current(cx).theme.slug, "kimbo-dark");
            for slug in &BUILTIN_SLUGS[1..] {
                cycle_theme(cx);
                assert_eq!(current(cx).theme, builtin(slug).unwrap());
            }
            cycle_theme(cx);
            assert_eq!(current(cx).theme, builtin("kimbo-dark").unwrap());
        });
    }
}
