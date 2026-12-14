// Ported from Ghostty (MIT), src/terminal/color.zig, fraction.zig and
// x11_color.zig at vt-1.0.2.

//! Colours: [`Rgb`], its parser (the specs OSC 4 and OSC 10 to 12 accept),
//! and the [`Palette`] with the dynamic colours.
//!
//! Cells keep the colour a program set (`Color::Palette(i)`, `Color::Rgb`,
//! `Color::Default`); nothing here rewrites a cell. A renderer resolves
//! colours when it draws, with [`Palette::resolve`], so an OSC 4 change
//! recolours text that is already on screen.
//!
//! The semantics follow Ghostty's `DynamicPalette` and `DynamicRGB`:
//!
//! * The palette has a default (the built-in table, or a theme from
//!   [`crate::Terminal::set_default_palette`]) and the current colours. An
//!   OSC 4 change marks its entry modified; a reset puts the default back.
//! * The foreground, background and cursor colours each have an override (set
//!   by OSC 10 to 12, cleared by OSC 110 to 112) and a default (set by the
//!   app). The colour in effect is the override, else the default, else
//!   nothing: Ghostty has no built-in default for them, and neither has
//!   kimbo-vt, so a query before the app or the program set one gets no
//!   reply.

use serde::{Deserialize, Serialize};

use super::x11_colors::X11_COLORS;
use crate::storage::cell::Color;

/// An 8-bit-per-channel colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Rgb { r, g, b }
    }

    /// Parse a colour spec as Ghostty's `RGB.parse` does: `#rgb`, `#rrggbb`,
    /// `#rrrgggbbb`, `#rrrrggggbbbb`, the same without `#` for 3 and 6 digits,
    /// `rgb:r/g/b` with 1 to 4 hex digits per channel, `rgbi:r/g/b` with
    /// decimal fractions, and X11 colour names (ASCII case-insensitive,
    /// spaces allowed). Spaces and tabs around the spec are ignored.
    pub fn parse(value: &[u8]) -> Option<Rgb> {
        let input = trim_blanks(value);
        if input.is_empty() {
            return None;
        }

        if input[0] == b'#' {
            let digits = &input[1..];
            let n = match input.len() {
                4 => 1,
                7 => 2,
                10 => 3,
                13 => 4,
                _ => return None,
            };
            return Some(Rgb {
                r: from_hex(&digits[..n])?,
                g: from_hex(&digits[n..2 * n])?,
                b: from_hex(&digits[2 * n..])?,
            });
        }

        if let Some(rgb) = x11_color(input) {
            return Some(rgb);
        }

        match input.len() {
            3 => {
                return Some(Rgb {
                    r: from_hex(&input[0..1])?,
                    g: from_hex(&input[1..2])?,
                    b: from_hex(&input[2..3])?,
                })
            }
            6 => {
                return Some(Rgb {
                    r: from_hex(&input[0..2])?,
                    g: from_hex(&input[2..4])?,
                    b: from_hex(&input[4..6])?,
                })
            }
            _ => {}
        }

        if input.len() < "rgb:a/a/a".len() || &input[..3] != b"rgb" {
            return None;
        }
        let mut i = 3;
        let intensity = input[i] == b'i';
        if intensity {
            i += 1;
        }
        if input[i] != b':' {
            return None;
        }
        i += 1;

        let channel = |slice: &[u8]| {
            if intensity {
                from_intensity(slice)
            } else {
                from_hex(slice)
            }
        };
        let next = |i: &mut usize| -> Option<u8> {
            let end = *i + input[*i..].iter().position(|&b| b == b'/')?;
            let slice = &input[*i..end];
            *i = end + 1;
            channel(slice)
        };
        let r = next(&mut i)?;
        let g = next(&mut i)?;
        let b = channel(&input[i..])?;
        Some(Rgb { r, g, b })
    }

    /// `rgb:rr/gg/bb`.
    pub fn encode_rgb8(self) -> String {
        format!("rgb:{:02x}/{:02x}/{:02x}", self.r, self.g, self.b)
    }

    /// `rgb:rrrr/gggg/bbbb`, each channel scaled by 257 (0xff is 0xffff), the
    /// form OSC colour replies use.
    pub fn encode_rgb16(self) -> String {
        format!(
            "rgb:{:04x}/{:04x}/{:04x}",
            u16::from(self.r) * 257,
            u16::from(self.g) * 257,
            u16::from(self.b) * 257
        )
    }
}

/// `value` without leading and trailing spaces and tabs.
fn trim_blanks(value: &[u8]) -> &[u8] {
    let blank = |b: &u8| *b == b' ' || *b == b'\t';
    let start = value.iter().position(|b| !blank(b)).unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|b| !blank(b))
        .map_or(start, |i| i + 1);
    &value[start..end]
}

/// A channel of 1 to 4 hex digits, scaled to 8 bits (`f` is 255, `ffff` is
/// 255, `a0a0` is 160). Anything else, a sign or a separator included, is
/// invalid.
fn from_hex(value: &[u8]) -> Option<u8> {
    if value.is_empty() || value.len() > 4 {
        return None;
    }
    let mut n: u32 = 0;
    for &b in value {
        n = n * 16 + char::from(b).to_digit(16)?;
    }
    let divisor: u32 = match value.len() {
        1 => 0xf,
        2 => 0xff,
        3 => 0xfff,
        _ => 0xffff,
    };
    Some((n * 255 / divisor) as u8)
}

/// A decimal fraction in 0 to 1 (`rgbi:`), scaled to 8 bits by truncation.
fn from_intensity(value: &[u8]) -> Option<u8> {
    Some((parse_fraction(value)? * 255.0) as u8)
}

/// Ghostty's `fraction.parse`: an optional sign, decimal digits with an
/// optional point (`0.5`, `.5`, `1.`, `1`), at least one digit, no
/// exponent; `None` outside 0 to 1 (and for `-0.5`, but `-0` passes).
fn parse_fraction(value: &[u8]) -> Option<f64> {
    let mut v = value;
    let mut negative = false;
    match v.first() {
        Some(b'+') => v = &v[1..],
        Some(b'-') => {
            negative = true;
            v = &v[1..];
        }
        _ => {}
    }

    let mut i = 0;
    let mut int_part = 0.0f64;
    while i < v.len() && v[i] != b'.' {
        if !v[i].is_ascii_digit() {
            return None;
        }
        int_part = int_part * 10.0 + f64::from(v[i] - b'0');
        i += 1;
    }

    let mut digits = i;
    let mut frac: u64 = 0;
    let mut scale: u64 = 1;
    if i < v.len() {
        // v[i] is the point.
        i += 1;
        while i < v.len() {
            if !v[i].is_ascii_digit() {
                return None;
            }
            // Stop accumulating after 15 digits so both stay exact in f64.
            if scale < 1_000_000_000_000_000 {
                frac = frac * 10 + u64::from(v[i] - b'0');
                scale *= 10;
            }
            digits += 1;
            i += 1;
        }
    }
    if digits == 0 {
        return None;
    }

    let magnitude = int_part + frac as f64 / scale as f64;
    let result = if negative { -magnitude } else { magnitude };
    // Written so that -0 passes and anything out of range or NaN fails.
    (0.0..=1.0).contains(&result).then_some(result)
}

/// An X11 colour name, ASCII case-insensitive.
fn x11_color(name: &[u8]) -> Option<Rgb> {
    let lower = name.to_ascii_lowercase();
    let lower = std::str::from_utf8(&lower).ok()?;
    let i = X11_COLORS.binary_search_by(|(n, _)| (*n).cmp(lower)).ok()?;
    let [r, g, b] = X11_COLORS[i].1;
    Some(Rgb { r, g, b })
}

/// The built-in 256-colour palette: Ghostty's 16 named colours, the xterm
/// 6x6x6 cube and the 24-step grey ramp.
pub const DEFAULT_PALETTE: [Rgb; 256] = default_palette();

const fn default_palette() -> [Rgb; 256] {
    const NAMED: [[u8; 3]; 16] = [
        [0x1D, 0x1F, 0x21],
        [0xCC, 0x66, 0x66],
        [0xB5, 0xBD, 0x68],
        [0xF0, 0xC6, 0x74],
        [0x81, 0xA2, 0xBE],
        [0xB2, 0x94, 0xBB],
        [0x8A, 0xBE, 0xB7],
        [0xC5, 0xC8, 0xC6],
        [0x66, 0x66, 0x66],
        [0xD5, 0x4E, 0x53],
        [0xB9, 0xCA, 0x4A],
        [0xE7, 0xC5, 0x47],
        [0x7A, 0xA6, 0xDA],
        [0xC3, 0x97, 0xD8],
        [0x70, 0xC0, 0xB1],
        [0xEA, 0xEA, 0xEA],
    ];
    let mut out = [Rgb::new(0, 0, 0); 256];
    let mut i = 0;
    while i < 16 {
        out[i] = Rgb::new(NAMED[i][0], NAMED[i][1], NAMED[i][2]);
        i += 1;
    }
    // The cube.
    let mut r = 0;
    while r < 6 {
        let mut g = 0;
        while g < 6 {
            let mut b = 0;
            while b < 6 {
                out[i] = Rgb::new(level(r), level(g), level(b));
                i += 1;
                b += 1;
            }
            g += 1;
        }
        r += 1;
    }
    // The grey ramp.
    while i < 256 {
        let v = ((i - 232) * 10 + 8) as u8;
        out[i] = Rgb::new(v, v, v);
        i += 1;
    }
    out
}

const fn level(l: u8) -> u8 {
    if l == 0 {
        0
    } else {
        l * 40 + 55
    }
}

/// A colour with an override a program can set and clear and a default the
/// app sets (Ghostty's `DynamicRGB`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DynamicRgb {
    pub(crate) override_: Option<Rgb>,
    pub(crate) default: Option<Rgb>,
}

impl DynamicRgb {
    pub(crate) fn get(&self) -> Option<Rgb> {
        self.override_.or(self.default)
    }

    /// Set the override; whether the colour in effect changed.
    pub(crate) fn set(&mut self, color: Rgb) -> bool {
        let before = self.get();
        self.override_ = Some(color);
        before != self.get()
    }

    /// Clear the override; whether the colour in effect changed.
    pub(crate) fn reset(&mut self) -> bool {
        let before = self.get();
        self.override_ = None;
        before != self.get()
    }
}

/// The 256-colour palette and the foreground, background and cursor colours.
#[derive(Clone, Debug)]
pub struct Palette {
    colors: [Rgb; 256],
    original: [Rgb; 256],
    /// One bit per entry a program changed.
    modified: [u64; 4],
    pub(crate) foreground: DynamicRgb,
    pub(crate) background: DynamicRgb,
    pub(crate) cursor: DynamicRgb,
}

impl Default for Palette {
    fn default() -> Self {
        Palette {
            colors: DEFAULT_PALETTE,
            original: DEFAULT_PALETTE,
            modified: [0; 4],
            foreground: DynamicRgb::default(),
            background: DynamicRgb::default(),
            cursor: DynamicRgb::default(),
        }
    }
}

impl Palette {
    /// The current colour of palette entry `index`.
    pub fn color(&self, index: u8) -> Rgb {
        self.colors[usize::from(index)]
    }

    /// All 256 current colours.
    pub fn colors(&self) -> &[Rgb; 256] {
        &self.colors
    }

    /// The default palette: what a reset restores.
    pub fn defaults(&self) -> &[Rgb; 256] {
        &self.original
    }

    /// Whether a program changed entry `index` (OSC 4) and has not reset it.
    pub fn is_modified(&self, index: u8) -> bool {
        self.modified[usize::from(index) / 64] & (1 << (index % 64)) != 0
    }

    /// How many entries a program changed.
    pub fn modified_count(&self) -> usize {
        self.modified.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// The foreground colour in effect (OSC 10 override, else the default).
    pub fn foreground(&self) -> Option<Rgb> {
        self.foreground.get()
    }

    /// The background colour in effect (OSC 11 override, else the default).
    pub fn background(&self) -> Option<Rgb> {
        self.background.get()
    }

    /// The cursor colour in effect (OSC 12 override, else the default).
    /// `None` means the renderer chooses (usually the foreground).
    pub fn cursor(&self) -> Option<Rgb> {
        self.cursor.get()
    }

    /// The colour a cell colour stands for: the palette entry or the direct
    /// colour. `Color::Default` is `None`; the renderer uses the foreground
    /// or background it prefers (see [`Palette::foreground`]).
    pub fn resolve(&self, color: Color) -> Option<Rgb> {
        match color {
            Color::Default => None,
            Color::Palette(i) => Some(self.colors[usize::from(i)]),
            Color::Rgb(r, g, b) => Some(Rgb { r, g, b }),
        }
    }

    /// Set entry `index`, marking it modified. Whether the colour changed.
    pub(crate) fn set(&mut self, index: u8, color: Rgb) -> bool {
        let slot = &mut self.colors[usize::from(index)];
        let changed = *slot != color;
        *slot = color;
        self.modified[usize::from(index) / 64] |= 1 << (index % 64);
        changed
    }

    /// Put entry `index` back to its default. Whether the colour changed.
    pub(crate) fn reset(&mut self, index: u8) -> bool {
        let i = usize::from(index);
        let changed = self.colors[i] != self.original[i];
        self.colors[i] = self.original[i];
        self.modified[i / 64] &= !(1 << (index % 64));
        changed
    }

    /// Put every entry back to its default. Whether any colour changed.
    pub(crate) fn reset_all(&mut self) -> bool {
        let changed = self.colors != self.original;
        self.colors = self.original;
        self.modified = [0; 4];
        changed
    }

    /// Change the default palette; entries a program changed keep their
    /// colour.
    pub(crate) fn change_default(&mut self, def: [Rgb; 256]) {
        let mut colors = def;
        for (i, slot) in colors.iter_mut().enumerate() {
            if self.is_modified(i as u8) {
                *slot = self.colors[i];
            }
        }
        self.original = def;
        self.colors = colors;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb::new(255, 0, 0);

    // Ghostty: color.zig "palette: default".
    #[test]
    fn palette_default() {
        // The base 16 are Ghostty's named defaults (Name.default).
        let named: [(u8, [u8; 3]); 16] = [
            (0, [0x1D, 0x1F, 0x21]),
            (1, [0xCC, 0x66, 0x66]),
            (2, [0xB5, 0xBD, 0x68]),
            (3, [0xF0, 0xC6, 0x74]),
            (4, [0x81, 0xA2, 0xBE]),
            (5, [0xB2, 0x94, 0xBB]),
            (6, [0x8A, 0xBE, 0xB7]),
            (7, [0xC5, 0xC8, 0xC6]),
            (8, [0x66, 0x66, 0x66]),
            (9, [0xD5, 0x4E, 0x53]),
            (10, [0xB9, 0xCA, 0x4A]),
            (11, [0xE7, 0xC5, 0x47]),
            (12, [0x7A, 0xA6, 0xDA]),
            (13, [0xC3, 0x97, 0xD8]),
            (14, [0x70, 0xC0, 0xB1]),
            (15, [0xEA, 0xEA, 0xEA]),
        ];
        for (i, [r, g, b]) in named {
            assert_eq!(DEFAULT_PALETTE[usize::from(i)], Rgb::new(r, g, b), "{i}");
        }
        // The 6x6x6 cube: 0 or 55 + 40 * level per channel.
        for (n, got) in DEFAULT_PALETTE[16..232].iter().enumerate() {
            let level = |l: usize| if l == 0 { 0 } else { (l * 40 + 55) as u8 };
            assert_eq!(
                *got,
                Rgb::new(level(n / 36), level(n / 6 % 6), level(n % 6)),
                "{}",
                n + 16
            );
        }
        // The grey ramp.
        for (n, got) in DEFAULT_PALETTE[232..].iter().enumerate() {
            let v = (n * 10 + 8) as u8;
            assert_eq!(*got, Rgb::new(v, v, v), "{}", n + 232);
        }
    }

    // Ghostty: color.zig "RGB.parse".
    #[test]
    fn rgb_parse() {
        let ok = |s: &str| Rgb::parse(s.as_bytes());
        assert_eq!(ok("rgbi:1.0/0/0"), Some(RED));
        assert_eq!(ok("rgb:7f/a0a0/0"), Some(Rgb::new(127, 160, 0)));
        assert_eq!(ok("rgb:f/ff/fff"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(ok("#ffffff"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(ok("#fff"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(ok("#fffffffff"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(ok("#ffffffffffff"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(ok("#ff0010"), Some(Rgb::new(255, 0, 16)));
        // Each width scales to 8 bits by its own maximum (kimbo-vt's own
        // check of the four divisors).
        assert_eq!(ok("rgb:fffe/ffff/8000"), Some(Rgb::new(254, 255, 127)));
        assert_eq!(ok("rgb:ffe/fff/800"), Some(Rgb::new(254, 255, 127)));
        assert_eq!(ok("#fffefffffff"), None);
        assert_eq!(ok("#fffefffeffff"), Some(Rgb::new(254, 254, 255)));
        assert_eq!(ok("#fe0"), Some(Rgb::new(255, 238, 0)));
        assert_eq!(ok("0A0B0C"), Some(Rgb::new(10, 11, 12)));
        assert_eq!(ok("FFFFFF"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(ok("FFF"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(ok("#345"), Some(Rgb::new(51, 68, 85)));
        assert_eq!(ok(" #AABBCC   "), Some(Rgb::new(170, 187, 204)));

        assert_eq!(ok("black"), Some(Rgb::new(0, 0, 0)));
        assert_eq!(ok("red"), Some(RED));
        assert_eq!(ok("green"), Some(Rgb::new(0, 255, 0)));
        assert_eq!(ok("blue"), Some(Rgb::new(0, 0, 255)));
        assert_eq!(ok("white"), Some(Rgb::new(255, 255, 255)));

        assert_eq!(ok("LawnGreen"), Some(Rgb::new(124, 252, 0)));
        assert_eq!(ok("medium spring green"), Some(Rgb::new(0, 250, 154)));
        assert_eq!(ok(" Forest Green "), Some(Rgb::new(34, 139, 34)));
        assert_eq!(ok("\tForestGreen\t"), Some(Rgb::new(34, 139, 34)));

        // Invalid format.
        for bad in [
            "",
            "  ",
            "rgb;",
            "rgb:",
            ":a/a/a",
            "a/a/a",
            "rgb:a/a/a/",
            "rgb:00000///",
            "rgb:000/",
            "rgbi:a/a/a",
            "rgb:0.5/0.0/1.0",
            "rgb:not/hex/zz",
            "#",
            "#ff",
            "#ffff",
            "#fffff",
            "#gggggg",
            "#12345",
            "12345",
            "nosuchcolor",
        ] {
            assert_eq!(ok(bad), None, "{bad:?}");
        }
    }

    // Ghostty: color.zig "RGB.parse rejects digit separators".
    #[test]
    fn rgb_parse_rejects_digit_separators() {
        assert_eq!(Rgb::parse(b"rgb:f_f/0/0"), None);
        assert_eq!(Rgb::parse(b"#f_f000000"), None);
    }

    // Ghostty: color.zig "RGB: encode".
    #[test]
    fn rgb_encode() {
        let rgb = Rgb::new(0x01, 0x23, 0xff);
        assert_eq!(rgb.encode_rgb8(), "rgb:01/23/ff");
        assert_eq!(rgb.encode_rgb16(), "rgb:0101/2323/ffff");
    }

    // Ghostty: color.zig "DynamicPalette: init".
    #[test]
    fn dynamic_palette_init() {
        let p = Palette::default();
        assert_eq!(*p.colors(), DEFAULT_PALETTE);
        assert_eq!(*p.defaults(), DEFAULT_PALETTE);
        assert_eq!(p.modified_count(), 0);
    }

    // Ghostty: color.zig "DynamicPalette: set".
    #[test]
    fn dynamic_palette_set() {
        let mut p = Palette::default();
        p.set(0, RED);
        assert_eq!(p.color(0), RED);
        assert!(p.is_modified(0));
        assert_eq!(p.modified_count(), 1);
        assert_eq!(p.defaults()[0], DEFAULT_PALETTE[0]);
    }

    // Ghostty: color.zig "DynamicPalette: reset".
    #[test]
    fn dynamic_palette_reset() {
        let mut p = Palette::default();
        p.set(0, RED);
        assert!(p.is_modified(0));
        p.reset(0);
        assert_eq!(p.color(0), DEFAULT_PALETTE[0]);
        assert!(!p.is_modified(0));
        assert_eq!(p.modified_count(), 0);
    }

    // Ghostty: color.zig "DynamicPalette: resetAll".
    #[test]
    fn dynamic_palette_reset_all() {
        let mut p = Palette::default();
        p.set(0, RED);
        p.set(5, RED);
        p.set(10, RED);
        assert_eq!(p.modified_count(), 3);
        p.reset_all();
        assert_eq!(*p.colors(), DEFAULT_PALETTE);
        assert_eq!(*p.defaults(), DEFAULT_PALETTE);
        assert_eq!(p.modified_count(), 0);
    }

    // Ghostty: color.zig "DynamicPalette: changeDefault with no changes".
    #[test]
    fn dynamic_palette_change_default_with_no_changes() {
        let mut p = Palette::default();
        let mut new_palette = DEFAULT_PALETTE;
        new_palette[0] = Rgb::new(100, 100, 100);
        p.change_default(new_palette);
        assert_eq!(*p.defaults(), new_palette);
        assert_eq!(*p.colors(), new_palette);
        assert_eq!(p.modified_count(), 0);
    }

    // Ghostty: color.zig "DynamicPalette: changeDefault shares the
    // built-in default". Dropped: sharing the built-in table and the
    // allocation behaviour have no counterpart (kimbo-vt copies 768 bytes
    // per terminal); what is kept is that changing the default and then
    // changing back to the built-in one leaves the changed values alone.
    #[test]
    fn dynamic_palette_change_default_back_to_builtin() {
        let mut new_palette = DEFAULT_PALETTE;
        new_palette[0] = Rgb::new(100, 100, 100);
        let mut p = Palette::default();
        p.change_default(new_palette);
        assert_eq!(*p.defaults(), new_palette);

        new_palette[1] = Rgb::new(101, 101, 101);
        p.change_default(new_palette);
        assert_eq!(*p.defaults(), new_palette);

        p.change_default(DEFAULT_PALETTE);
        assert_eq!(*p.defaults(), DEFAULT_PALETTE);
        assert_eq!(*p.colors(), DEFAULT_PALETTE);

        let mut custom = DEFAULT_PALETTE;
        custom[0] = Rgb::new(100, 100, 100);
        p.change_default(custom);
        p.set(2, Rgb::new(1, 2, 3));
        p.change_default(DEFAULT_PALETTE);
        assert_eq!(*p.defaults(), DEFAULT_PALETTE);
        assert_eq!(p.color(0), DEFAULT_PALETTE[0]);
        assert_eq!(p.color(2), Rgb::new(1, 2, 3));
        assert!(p.is_modified(2));
    }

    // Ghostty: color.zig "DynamicPalette: changeDefault preserves changes".
    #[test]
    fn dynamic_palette_change_default_preserves_changes() {
        let mut p = Palette::default();
        p.set(5, RED);
        assert!(p.is_modified(5));

        let mut new_palette = DEFAULT_PALETTE;
        new_palette[0] = Rgb::new(100, 100, 100);
        new_palette[5] = Rgb::new(50, 50, 50);
        p.change_default(new_palette);

        assert_eq!(*p.defaults(), new_palette);
        assert_eq!(p.color(0), new_palette[0]);
        assert_eq!(p.color(5), RED);
        assert!(p.is_modified(5));
        assert_eq!(p.modified_count(), 1);
    }

    // Ghostty: color.zig "DynamicPalette: changeDefault with multiple
    // changes".
    #[test]
    fn dynamic_palette_change_default_with_multiple_changes() {
        let mut p = Palette::default();
        let (red, green, blue) = (RED, Rgb::new(0, 255, 0), Rgb::new(0, 0, 255));
        p.set(1, red);
        p.set(2, green);
        p.set(3, blue);

        let mut new_palette = DEFAULT_PALETTE;
        new_palette[0] = Rgb::new(50, 50, 50);
        new_palette[1] = Rgb::new(60, 60, 60);
        p.change_default(new_palette);

        assert_eq!(p.color(0), new_palette[0]);
        assert_eq!(p.color(1), red);
        assert_eq!(p.color(2), green);
        assert_eq!(p.color(3), blue);
        assert_eq!(p.modified_count(), 3);
    }
}
