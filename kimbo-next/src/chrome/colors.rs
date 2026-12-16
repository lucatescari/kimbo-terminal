//! Title bar and traffic light colours.

use gpui::{rgb, rgba, Hsla, Rgba};

use super::geometry::TrafficLight;
use crate::look::{Look, TokenKey};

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

/// How much of the window's material the glass tab bar's tint covers:
/// the `chrome` token's own alpha times this (or times the window
/// opacity, when that is lower).
pub const GLASS_TINT: f32 = 0.55;
/// The glass tab bar's tab fills (the tab in front, a hovered tab): the
/// token's alpha times this, so the pill is a denser frost than the bar.
pub const GLASS_FILL: f32 = 0.8;
// The pill is a denser frost than the bar.
const _: () = assert!(GLASS_FILL > GLASS_TINT);

/// The bar (title bar and tab row): the look's `chrome` token, its alpha
/// multiplied by the window opacity. With the glass tab bar, never more
/// than [`GLASS_TINT`] of the token's alpha, so the window's frosted
/// material (the vibrancy behind gpui's view) shows through even when the
/// terminal is opaque.
pub fn bar_background(look: &Look) -> Rgba {
    let mut c = look.rgba(TokenKey::Chrome);
    if look.glass_bar {
        let token = f32::from(look.tokens().get(TokenKey::Chrome).a) / 255.0;
        c.a = c.a.min(token * GLASS_TINT);
    }
    c
}

/// The line under the bar's last row: `line`, or `line-strong` with the
/// glass tab bar (a crisp edge where the frost meets the terminal).
pub fn bar_edge(look: &Look) -> Rgba {
    if look.glass_bar {
        look.rgba(TokenKey::LineStrong)
    } else {
        look.rgba(TokenKey::Line)
    }
}

/// The line between the title bar and the tab row: `line`, or none with
/// the glass tab bar (the two rows read as one pane of glass).
pub fn bar_divider(look: &Look) -> Option<Rgba> {
    (!look.glass_bar).then(|| look.rgba(TokenKey::Line))
}

/// A tab's fill (`fill` as the tab row picks it): as it is, or at
/// [`GLASS_FILL`] of its alpha with the glass tab bar.
pub fn tab_fill(fill: Hsla, look: &Look) -> Hsla {
    if look.glass_bar {
        Hsla {
            a: fill.a * GLASS_FILL,
            ..fill
        }
    } else {
        fill
    }
}

/// The ring of the tab in front: `line`, or `line-strong` with the glass
/// tab bar (the frosted pill's edge).
pub fn tab_ring(look: &Look) -> Hsla {
    if look.glass_bar {
        look.color(TokenKey::LineStrong)
    } else {
        look.color(TokenKey::Line)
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

    fn glass(slug: &str, opacity: f32) -> Look {
        Look {
            glass_bar: true,
            ..look(slug, opacity)
        }
    }

    /// The glass bar keeps the `chrome` colour and lets the material show
    /// through at full opacity; a lower window opacity still wins.
    #[test]
    fn glass_bar_is_the_chrome_tint_over_the_material() {
        for slug in ["kimbo-dark", "kimbo-light"] {
            let opaque = bar_background(&look(slug, 1.0));
            let frosted = bar_background(&glass(slug, 1.0));
            assert_eq!(
                (frosted.r, frosted.g, frosted.b),
                (opaque.r, opaque.g, opaque.b),
                "{slug}: the chrome token's colour"
            );
            assert!(close(opaque.a, 1.0), "{slug}: off, the bar is opaque");
            assert!(close(frosted.a, GLASS_TINT), "{slug}: alpha {}", frosted.a);
            assert!(close(bar_background(&glass(slug, 0.3)).a, 0.3));
        }
    }

    #[test]
    fn glass_bar_edges_and_tabs() {
        let off = look("kimbo-dark", 1.0);
        let on = glass("kimbo-dark", 1.0);
        assert_eq!(bar_edge(&off), off.rgba(TokenKey::Line));
        assert_eq!(bar_edge(&on), on.rgba(TokenKey::LineStrong));
        assert_eq!(bar_divider(&off), Some(off.rgba(TokenKey::Line)));
        assert_eq!(bar_divider(&on), None, "one pane of glass");
        assert_eq!(tab_ring(&off), off.color(TokenKey::Line));
        assert_eq!(tab_ring(&on), on.color(TokenKey::LineStrong));
        let hover = off.color(TokenKey::Hover);
        assert_eq!(tab_fill(hover, &off), hover);
        let frosted = tab_fill(hover, &on);
        assert_eq!(
            (frosted.h, frosted.s, frosted.l),
            (hover.h, hover.s, hover.l)
        );
        assert!(close(frosted.a, GLASS_FILL));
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
