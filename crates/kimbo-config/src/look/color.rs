//! 8-bit sRGB colours and the Oklab maths the theme resolver needs.

/// 8-bit sRGB with straight alpha. Parsed from `#RRGGBB` or `#RRGGBBAA`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub fn opaque(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }

    /// `#RRGGBB` or `#RRGGBBAA`, case-insensitive. Nothing else.
    pub fn parse(s: &str) -> Option<Color> {
        let hex = s.strip_prefix('#')?;
        if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(Color {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if hex.len() == 8 { byte(6)? } else { 255 },
        })
    }

    /// Uppercase, 6 digits when opaque, else 8.
    pub fn to_hex(&self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// Same colour with alpha set to `pct` percent, rounded half away from
    /// zero to 8 bits.
    pub fn with_alpha_pct(self, pct: f64) -> Color {
        let a = (pct / 100.0 * 255.0).round().clamp(0.0, 255.0) as u8;
        Color { a, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

fn to_linear(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(l: f64) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.003_130_8 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round().clamp(0.0, 255.0) as u8
}

pub fn to_oklab(c: Color) -> Oklab {
    let (r, g, b) = (to_linear(c.r), to_linear(c.g), to_linear(c.b));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    Oklab {
        l: 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        a: 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        b: 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    }
}

/// Opaque result. L is clamped to 0..1 before conversion, channels to 0..255.
pub fn from_oklab(c: Oklab) -> Color {
    let l_ = c.l.clamp(0.0, 1.0);
    let l = (l_ + 0.396_337_777_4 * c.a + 0.215_803_757_3 * c.b).powi(3);
    let m = (l_ - 0.105_561_345_8 * c.a - 0.063_854_172_8 * c.b).powi(3);
    let s = (l_ - 0.089_484_177_5 * c.a - 1.291_485_548_0 * c.b).powi(3);
    Color::opaque(
        from_linear(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s),
        from_linear(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s),
        from_linear(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s),
    )
}

/// Straight interpolation of L, a, b from `x` (t = 0) to `y` (t = 1).
pub fn mix(x: Color, y: Color, t: f64) -> Color {
    let (p, q) = (to_oklab(x), to_oklab(y));
    from_oklab(Oklab {
        l: p.l + (q.l - p.l) * t,
        a: p.a + (q.a - p.a) * t,
        b: p.b + (q.b - p.b) * t,
    })
}

fn luminance(c: Color) -> f64 {
    0.2126 * to_linear(c.r) + 0.7152 * to_linear(c.g) + 0.0722 * to_linear(c.b)
}

/// WCAG 2 contrast ratio (alpha ignored), always >= 1.
pub fn contrast(x: Color, y: Color) -> f64 {
    let (p, q) = (luminance(x), luminance(y));
    let (hi, lo) = if p >= q { (p, q) } else { (q, p) };
    (hi + 0.05) / (lo + 0.05)
}

pub fn oklab_distance(x: Color, y: Color) -> f64 {
    let (p, q) = (to_oklab(x), to_oklab(y));
    ((p.l - q.l).powi(2) + (p.a - q.a).powi(2) + (p.b - q.b).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_hex6_and_hex8() {
        assert_eq!(
            Color::parse("#1a1a1a"),
            Some(Color {
                r: 0x1A,
                g: 0x1A,
                b: 0x1A,
                a: 255
            })
        );
        assert_eq!(Color::parse("#FFFFFF12").unwrap().a, 0x12);
        for bad in ["#fff", "rgb(1,2,3)", "red", "1a1a1a", "#1a1a1g", ""] {
            assert_eq!(Color::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn alpha_percent_rounds_to_8_bits() {
        let fg = Color::opaque(0xD4, 0xD4, 0xD4);
        assert_eq!(
            [7.0, 13.0, 14.0, 9.0, 20.0, 12.0].map(|p| fg.with_alpha_pct(p).a),
            [0x12, 0x21, 0x24, 0x17, 0x33, 0x1F]
        );
    }

    #[test]
    fn hex_round_trip_and_case() {
        assert_eq!(Color::parse("#ffffff12").unwrap().to_hex(), "#FFFFFF12");
        assert_eq!(Color::parse("#abcdef").unwrap().to_hex(), "#ABCDEF");
    }

    #[test]
    fn oklab_round_trips_every_grey() {
        for v in 0..=255u8 {
            let c = Color::opaque(v, v, v);
            assert_eq!(from_oklab(to_oklab(c)), c);
        }
    }

    #[test]
    fn oklab_l_of_1a1a1a() {
        assert!((to_oklab(Color::parse("#1A1A1A").unwrap()).l - 0.2178).abs() < 5e-5);
    }

    #[test]
    fn contrast_matches_spec_examples() {
        let c = |a: &str, b: &str| contrast(Color::parse(a).unwrap(), Color::parse(b).unwrap());
        assert!((c("#D4D4D4", "#1A1A1A") - 11.74).abs() < 0.01);
        assert!((c("#828282", "#1A1A1A") - 4.53).abs() < 0.01);
        assert!((c("#1A1A1A", "#569CD6") - 5.90).abs() < 0.01);
    }
}
