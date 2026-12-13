//! Title bar and traffic light colours.

use gpui::{rgb, Rgba};

use super::geometry::TrafficLight;

pub fn light_color(light: TrafficLight, focused: bool, theme_fg: Rgba) -> Rgba {
    if !focused {
        return Rgba {
            a: 0.12,
            ..theme_fg
        };
    }
    match light {
        TrafficLight::Close => rgb(0xff5f57),
        TrafficLight::Minimize => rgb(0xfebc2e),
        TrafficLight::Zoom => rgb(0x28c840),
    }
}

pub fn bar_background(theme: &kimbo_config::JsonResolvedTheme, opacity: f32) -> Rgba {
    // An unparsable hex falls back to black, so a broken theme still gives a
    // visible bar instead of a panic.
    let (r, g, b) = kimbo_config::theme::parse_hex(&theme.titlebar_bg).unwrap_or((0, 0, 0));
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: opacity.clamp(0.0, 1.0),
    }
}

/// The theme's foreground colour, used for unfocused lights. An unparsable
/// hex falls back to white so unfocused lights stay visible on dark bars.
pub fn theme_foreground(theme: &kimbo_config::JsonResolvedTheme) -> Rgba {
    let (r, g, b) = kimbo_config::theme::parse_hex(&theme.foreground).unwrap_or((255, 255, 255));
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: 1.0,
    }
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
    use kimbo_config::JsonTheme;

    fn theme(name: &str) -> kimbo_config::JsonResolvedTheme {
        JsonTheme::builtin(name).expect("builtin theme").resolve()
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }

    #[test]
    fn focused_colours_are_exact() {
        let fg = rgb(0xffffff);
        assert_eq!(light_color(TrafficLight::Close, true, fg), rgb(0xff5f57));
        assert_eq!(light_color(TrafficLight::Minimize, true, fg), rgb(0xfebc2e));
        assert_eq!(light_color(TrafficLight::Zoom, true, fg), rgb(0x28c840));
    }

    #[test]
    fn unfocused_is_fg_at_12_percent() {
        let fg = rgb(0xc0d0e0);
        for l in TrafficLight::ALL {
            let c = light_color(l, false, fg);
            assert_eq!((c.r, c.g, c.b), (fg.r, fg.g, fg.b));
            assert!(close(c.a, 0.12), "alpha {}", c.a);
        }
    }

    #[test]
    fn bar_background_multiplies_alpha() {
        let t = theme("kimbo-dark");
        let full = bar_background(&t, 1.0);
        assert_eq!(full, rgb(0x141414));
        assert!(close(bar_background(&t, 0.5).a, 0.5));
        assert!(close(bar_background(&t, 2.0).a, 1.0));
        assert!(close(bar_background(&t, -1.0).a, 0.0));
        let light = bar_background(&theme("kimbo-light"), 1.0);
        assert!(light.r > 0.5, "light theme bar should be light");
    }

    #[test]
    fn bar_background_bad_hex_falls_back_to_black() {
        let mut t = theme("kimbo-dark");
        t.titlebar_bg = "not-a-colour".into();
        let c = bar_background(&t, 0.5);
        assert_eq!((c.r, c.g, c.b), (0.0, 0.0, 0.0));
        assert!(close(c.a, 0.5));
    }

    #[test]
    fn theme_foreground_parses_hex() {
        let mut t = theme("kimbo-dark");
        t.foreground = "#336699".into();
        assert_eq!(theme_foreground(&t), rgb(0x336699));
        t.foreground = "nope".into();
        assert_eq!(theme_foreground(&t), rgb(0xffffff));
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
