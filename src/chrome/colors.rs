//! Title bar and traffic light colours.

use gpui::Rgba;

use super::geometry::TrafficLight;
use crate::look::{system, Look, TokenKey};

/// A light's fill. Unfocused: the look's `fg` at 12 %. Focused: the
/// `active` token at rest (the boards' grey) and the macOS colours while
/// the pointer is over the light group.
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
        TrafficLight::Close => system::close_light(),
        TrafficLight::Minimize => system::minimize_light(),
        TrafficLight::Zoom => system::zoom_light(),
    }
}

/// The 1 px inner ring of a focused light: `line-strong` around the grey
/// at rest, and the macOS rim (black at 20 %) around the coloured lights.
/// Unfocused lights have none.
pub fn light_ring(focused: bool, hovered_group: bool, look: &Look) -> Option<Rgba> {
    match (focused, hovered_group) {
        (false, _) => None,
        (true, false) => Some(look.rgba(TokenKey::LineStrong)),
        (true, true) => Some(system::light_rim()),
    }
}

/// The bar: the look's `chrome` token, its alpha multiplied by the window
/// opacity.
pub fn bar_background(look: &Look) -> Rgba {
    look.rgba(TokenKey::Chrome)
}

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
    use gpui::{rgb, rgba};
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
