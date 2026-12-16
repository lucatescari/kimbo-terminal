//! Title bar and traffic light colours.

use gpui::{rgb, rgba, Rgba};

use super::geometry::TrafficLight;
use crate::look::{Base, Look, TokenKey};

/// A light's fill. Unfocused: the look's `fg` at 12 %. Focused: the
/// `active` token at rest (the boards' grey) and the macOS colours while
/// the pointer is over the light group (spec ruling 1).
pub fn light_color(light: TrafficLight, focused: bool, hovered_group: bool, look: &Look) -> Rgba {
    if !focused {
        return Rgba {
            a: 0.12,
            ..look.rgba(TokenKey::Fg)
        };
    }
    if !hovered_group {
        return look.rgba(TokenKey::Active);
    }
    match light {
        TrafficLight::Close => rgb(0xff5f57),
        TrafficLight::Minimize => rgb(0xfebc2e),
        TrafficLight::Zoom => rgb(0x28c840),
    }
}

/// The 1 px inner ring of a focused light: `line-strong` around the grey
/// at rest, and the macOS rim (black at 20 %) around the coloured lights.
/// Unfocused lights have none.
pub fn light_ring(focused: bool, hovered_group: bool, look: &Look) -> Option<Rgba> {
    match (focused, hovered_group) {
        (false, _) => None,
        (true, false) => Some(look.rgba(TokenKey::LineStrong)),
        (true, true) => Some(rgba(0x00000033)),
    }
}

/// The bar: the look's `chrome` token, its alpha multiplied by the window
/// opacity.
pub fn bar_background(look: &Look) -> Rgba {
    look.rgba(TokenKey::Chrome)
}

/// How much lighter than `hover` the glass pill's top is, in luminance
/// (0..1): it leans from `hover` towards the theme's lighter end until it
/// is this much lighter ([`GlassPill::top`]). The same step in every
/// theme, dark or light.
pub const GLASS_LIFT: f32 = 14.0 / 255.0;
/// How much darker than `hover` the glass pill's bottom is, the same way
/// towards the theme's darker end ([`GlassPill::bottom`]).
pub const GLASS_SINK: f32 = 4.0 / 255.0;
/// The top edge highlight's alpha in a dark theme: the light end over a
/// dark pill shows at a little.
pub const GLASS_HIGHLIGHT_DARK: f32 = 0.14;
/// The top edge highlight's alpha in a light theme: the light end over a
/// light pill needs nearly all of it to show.
pub const GLASS_HIGHLIGHT_LIGHT: f32 = 0.9;
/// The pill's drop shadow: the `shadow` token's alpha times this.
pub const GLASS_SHADOW: f32 = 0.5;

/// The glass look of the tab in front (Settings, Appearance, Glass tabs):
/// every colour comes from the theme's tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassPill {
    /// The fill at the top: `hover` moved towards the lighter of `fg`
    /// and `surface` by [`GLASS_LIFT`] of luminance.
    pub top: Rgba,
    /// The fill at the bottom: `hover` moved towards the darker of `fg`
    /// and `surface` by [`GLASS_SINK`] of luminance.
    pub bottom: Rgba,
    /// The 1 px line along the inside of the top edge: the lighter of
    /// `fg` and `surface` at [`GLASS_HIGHLIGHT_DARK`] or
    /// [`GLASS_HIGHLIGHT_LIGHT`].
    pub highlight: Rgba,
    /// The ring: `line-strong`.
    pub ring: Rgba,
    /// The drop shadow: `shadow` at [`GLASS_SHADOW`] of its alpha.
    pub shadow: Rgba,
}

/// Relative luminance of an sRGB colour's channels (alpha ignored).
fn luminance(c: Rgba) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// `from` moved towards `to` until its luminance changed by `step` (or all
/// the way, when `to` is closer than that).
fn lean(from: Rgba, to: Rgba, step: f32) -> Rgba {
    let distance = (luminance(to) - luminance(from)).abs();
    let t = if distance > 0.0 {
        (step / distance).min(1.0)
    } else {
        0.0
    };
    mix(from, to, t)
}

/// The glass pill's colours for `look`.
pub fn glass_pill(look: &Look) -> GlassPill {
    let hover = look.rgba(TokenKey::Hover);
    let (fg, surface) = (look.rgba(TokenKey::Fg), look.rgba(TokenKey::Surface));
    let (light, dark) = if luminance(fg) >= luminance(surface) {
        (fg, surface)
    } else {
        (surface, fg)
    };
    let opaque = |c: Rgba| Rgba { a: 1.0, ..c };
    let highlight_alpha = match look.base() {
        Base::Dark => GLASS_HIGHLIGHT_DARK,
        Base::Light => GLASS_HIGHLIGHT_LIGHT,
    };
    let shadow = look.rgba(TokenKey::Shadow);
    GlassPill {
        top: Rgba {
            a: hover.a,
            ..lean(hover, opaque(light), GLASS_LIFT)
        },
        bottom: Rgba {
            a: hover.a,
            ..lean(hover, opaque(dark), GLASS_SINK)
        },
        highlight: Rgba {
            a: highlight_alpha,
            ..light
        },
        ring: look.rgba(TokenKey::LineStrong),
        shadow: Rgba {
            a: shadow.a * GLASS_SHADOW,
            ..shadow
        },
    }
}

/// The look's `fg` token.
pub fn theme_foreground(look: &Look) -> Rgba {
    look.rgba(TokenKey::Fg)
}

/// Straight per-channel blend from `a` (t = 0) to `b` (t = 1).
pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let l = |x: f32, y: f32| x + (y - x) * t;
    Rgba {
        r: l(a.r, b.r),
        g: l(a.g, b.g),
        b: l(a.b, b.b),
        a: l(a.a, b.a),
    }
}

pub fn brighten(c: Rgba, factor: f32) -> Rgba {
    Rgba {
        r: (c.r * factor).clamp(0.0, 1.0),
        g: (c.g * factor).clamp(0.0, 1.0),
        b: (c.b * factor).clamp(0.0, 1.0),
        a: c.a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::Color;
    use kimbo_config::look::builtin;

    fn look(slug: &str, opacity: f32) -> Look {
        Look {
            theme: builtin(slug).expect("builtin theme"),
            opacity,
            ..Look::builtin_default()
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }

    #[test]
    fn focused_at_rest_is_the_active_token() {
        for slug in ["kimbo-dark", "kimbo-light"] {
            let l = look(slug, 1.0);
            for light in TrafficLight::ALL {
                assert_eq!(
                    light_color(light, true, false, &l),
                    l.rgba(TokenKey::Active),
                    "{slug} {light:?}"
                );
            }
        }
    }

    #[test]
    fn focused_with_group_hovered_has_the_macos_colours() {
        let l = look("kimbo-dark", 1.0);
        assert_eq!(
            light_color(TrafficLight::Close, true, true, &l),
            rgb(0xff5f57)
        );
        assert_eq!(
            light_color(TrafficLight::Minimize, true, true, &l),
            rgb(0xfebc2e)
        );
        assert_eq!(
            light_color(TrafficLight::Zoom, true, true, &l),
            rgb(0x28c840)
        );
    }

    #[test]
    fn unfocused_is_fg_at_12_percent() {
        let mut l = look("kimbo-dark", 1.0);
        l.theme.tokens.fg = Color::opaque(0xc0, 0xd0, 0xe0);
        let fg = rgb(0xc0d0e0);
        for light in TrafficLight::ALL {
            for hovered in [false, true] {
                let c = light_color(light, false, hovered, &l);
                assert_eq!((c.r, c.g, c.b), (fg.r, fg.g, fg.b));
                assert!(close(c.a, 0.12), "alpha {}", c.a);
            }
        }
    }

    #[test]
    fn ring_is_line_strong_only_at_rest_and_focused() {
        let l = look("kimbo-dark", 1.0);
        assert_eq!(
            light_ring(true, false, &l),
            Some(l.rgba(TokenKey::LineStrong))
        );
        assert_eq!(light_ring(true, true, &l), Some(rgba(0x00000033)));
        assert_eq!(light_ring(false, false, &l), None);
        assert_eq!(light_ring(false, true, &l), None);
    }

    #[test]
    fn bar_background_multiplies_alpha() {
        let full = bar_background(&look("kimbo-dark", 1.0));
        assert_eq!(full, rgb(0x161616));
        assert!(close(bar_background(&look("kimbo-dark", 0.5)).a, 0.5));
        assert!(close(bar_background(&look("kimbo-dark", 2.0)).a, 1.0));
        assert!(close(bar_background(&look("kimbo-dark", -1.0)).a, 0.0));
        let light = bar_background(&look("kimbo-light", 1.0));
        assert!(light.r > 0.5, "light theme bar should be light");
    }

    /// Dark and Light: the top is lighter than `hover`, the bottom darker
    /// or equal, so the gradient runs light to dark; the highlight is the
    /// theme's light end and lighter than the top; ring and shadow are the
    /// tokens'.
    #[test]
    fn glass_pill_derives_from_the_tokens() {
        for slug in ["kimbo-dark", "kimbo-light"] {
            let l = look(slug, 1.0);
            let g = glass_pill(&l);
            let hover = l.rgba(TokenKey::Hover);
            assert!(
                luminance(g.top) > luminance(hover),
                "{slug}: top {:?}",
                g.top
            );
            assert!(luminance(g.bottom) <= luminance(hover), "{slug}: bottom");
            assert!(
                luminance(g.top) - luminance(g.bottom) > 0.02,
                "{slug}: visible"
            );
            assert!(
                luminance(g.top) - luminance(g.bottom) < 0.12,
                "{slug}: subtle"
            );
            assert_eq!((g.top.a, g.bottom.a), (hover.a, hover.a));
            assert!(
                luminance(g.highlight) > luminance(g.top),
                "{slug}: highlight"
            );
            assert!(g.highlight.a > 0.0 && g.highlight.a < 1.0);
            assert_eq!(g.ring, l.rgba(TokenKey::LineStrong));
            let shadow = l.rgba(TokenKey::Shadow);
            assert!(close(g.shadow.a, shadow.a * GLASS_SHADOW));
        }
        // Exact for the Kimbo pair: hover #262626 and #EDEDEB, 14 levels
        // up and 4 down.
        let to8 = |v: f32| (v * 255.0).round() as u8;
        let g = glass_pill(&look("kimbo-dark", 1.0));
        assert_eq!((to8(g.top.r), to8(g.bottom.r)), (52, 34));
        let g = glass_pill(&look("kimbo-light", 1.0));
        assert_eq!((to8(g.top.g), to8(g.bottom.g)), (251, 233));
        // A theme whose fg is darker than its surface takes surface as
        // the light end.
        let g = glass_pill(&look("kimbo-light", 1.0));
        assert_eq!(
            (g.highlight.r, g.highlight.g, g.highlight.b),
            (1.0, 1.0, 1.0)
        );
    }

    #[test]
    fn theme_foreground_is_the_fg_token() {
        let mut l = look("kimbo-dark", 0.5);
        l.theme.tokens.fg = Color::opaque(0x33, 0x66, 0x99);
        assert_eq!(
            theme_foreground(&l),
            rgb(0x336699),
            "opacity leaves fg alone"
        );
    }

    #[test]
    fn mix_endpoints_and_midpoint() {
        let a = rgb(0x000000);
        let b = rgb(0xffffff);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert!(close(mix(a, b, 0.5).g, 0.5));
        assert_eq!(mix(a, b, 7.0), b);
    }

    #[test]
    fn brighten_matches_css() {
        let c = brighten(rgb(0xff5f57), 0.92);
        let to8 = |v: f32| (v * 255.0).round() as u8;
        assert_eq!((to8(c.r), to8(c.g), to8(c.b)), (235, 87, 80));
        assert_eq!(c.a, 1.0);
        assert_eq!(brighten(rgb(0xffffff), 2.0).r, 1.0);
    }
}
