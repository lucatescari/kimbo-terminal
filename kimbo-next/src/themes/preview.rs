//! The colours a theme card's preview draws with: the background, the text
//! and the three accents of the sample prompt, the cursor and the accent.

use gpui::Rgba;
use kimbo_config::look::{Color, LookTheme, TokenKey};

/// The community index's four colours of a theme not installed yet.
pub use kimbo_config::community::ManifestSwatches as Swatches;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewColors {
    pub bg: Rgba,
    pub fg: Rgba,
    /// The sample path, in the theme's blue.
    pub path: Rgba,
    /// The sample branch or success mark, in its green.
    pub ok: Rgba,
    /// The sample number, in its yellow.
    pub num: Rgba,
    pub cursor: Rgba,
    pub accent: Rgba,
}

fn rgba(c: Color) -> Rgba {
    Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: f32::from(c.a) / 255.0,
    }
}

impl PreviewColors {
    /// The preview colours of an installed theme.
    pub fn of(theme: &LookTheme) -> PreviewColors {
        let t = |key| rgba(theme.tokens.get(key));
        PreviewColors {
            bg: t(TokenKey::Bg),
            fg: t(TokenKey::Fg),
            path: t(TokenKey::Blue),
            ok: t(TokenKey::Green),
            num: t(TokenKey::Yellow),
            cursor: t(TokenKey::Cursor),
            accent: t(TokenKey::Accent),
        }
    }

    /// The preview colours of a gallery theme from its index entry: the
    /// four given colours, the path in the accent, the green and yellow
    /// samples in the text colour at 70 %. A colour that does not parse
    /// is Kimbo Dark's.
    pub fn from_swatches(s: &Swatches) -> PreviewColors {
        let dark = super::builtin::builtin("kimbo-dark").expect("kimbo-dark is built in");
        let pick = |hex: &str, key| rgba(Color::parse(hex).unwrap_or(dark.tokens.get(key)));
        let fg = pick(&s.foreground, TokenKey::Fg);
        let accent = pick(&s.accent, TokenKey::Accent);
        let dim = Rgba {
            a: fg.a * 0.7,
            ..fg
        };
        PreviewColors {
            bg: pick(&s.background, TokenKey::Bg),
            fg,
            path: accent,
            ok: dim,
            num: dim,
            cursor: pick(&s.cursor, TokenKey::Cursor),
            accent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::builtin::builtin;

    fn hex(s: &str) -> Rgba {
        rgba(Color::parse(s).unwrap())
    }

    #[test]
    fn preview_colours_come_from_the_theme() {
        let classic = builtin("kimbo-classic-dark").unwrap();
        let p = PreviewColors::of(&classic);
        let t = &classic.tokens;
        assert_eq!(p.bg, hex("#1A1A1A"));
        assert_eq!(p.cursor, hex("#E0E0E0"));
        assert_eq!(p.path, rgba(t.get(TokenKey::Blue)));
        assert_eq!(p.ok, rgba(t.get(TokenKey::Green)));
        assert_eq!(p.num, rgba(t.get(TokenKey::Yellow)));
        assert_eq!(p.path, hex("#569CD6"));
        assert_eq!(p.ok, hex("#6A9955"));
        assert_eq!(p.num, hex("#D7BA7D"));
        assert_eq!(p.fg, rgba(t.get(TokenKey::Fg)));
        assert_eq!(p.accent, rgba(t.get(TokenKey::Accent)));
    }

    #[test]
    fn swatches_fill_the_rest_from_accent_and_fg() {
        let s = Swatches {
            background: "#101010".into(),
            foreground: "#F0F0F0".into(),
            accent: "#FF8800".into(),
            cursor: "#00FF00".into(),
        };
        let p = PreviewColors::from_swatches(&s);
        assert_eq!(p.bg, hex("#101010"));
        assert_eq!(p.fg, hex("#F0F0F0"));
        assert_eq!(p.accent, hex("#FF8800"));
        assert_eq!(p.cursor, hex("#00FF00"));
        assert_eq!(p.path, p.accent);
        let dim = Rgba { a: 0.7, ..p.fg };
        assert_eq!(p.ok, dim);
        assert_eq!(p.num, dim);
        // A colour the index got wrong falls back to Kimbo Dark's.
        let bad = Swatches {
            background: "nope".into(),
            ..s
        };
        let dark = builtin("kimbo-dark").unwrap();
        assert_eq!(
            PreviewColors::from_swatches(&bad).bg,
            rgba(dark.tokens.get(TokenKey::Bg))
        );
    }
}
