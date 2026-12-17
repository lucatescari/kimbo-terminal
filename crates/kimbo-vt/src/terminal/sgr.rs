// Ported from Ghostty (MIT), src/terminal/sgr.zig and the attribute table of
// src/terminal/style.zig (`Style.withAttribute`) at vt-1.0.2.

//! SGR (Select Graphic Rendition): `CSI ... m` applied to the pen.
//!
//! [`apply`] walks the parameters exactly as Ghostty's `sgr.Parser` does and
//! applies each attribute to the style as it goes, so there is no attribute
//! list to allocate on the hot path. What it takes from Ghostty:
//!
//! * No parameters, or `0`, unsets everything. The attributes are the usual
//!   ones: 1 to 9 (5 and 6 both blink), 21 (double underline), 22 to 25 and
//!   27 to 29 (the resets; 22 clears bold and faint together), 30 to 37 and
//!   90 to 97 (foreground), 39, 40 to 47 and 100 to 107 (background), 49,
//!   53 and 55 (overline) and 59 (underline colour reset).
//! * A colon after a parameter is allowed only for `4`, `38`, `48` and `58`.
//!   Any other colon group (`0:4`) is skipped whole, not applied.
//! * `4:x` is an underline style (0 none, 1 single, 2 double, 3 curly,
//!   4 dotted, 5 dashed, any other number single); `4:x:y` and a `4:` with
//!   nothing after it are skipped.
//! * `38`, `48` and `58` take `5;n` (palette, truncated to 8 bits) or `2`
//!   with a direct colour: three semicolon-separated values, or after a
//!   colon `2:r:g:b` or `2:space:r:g:b` (the colour space id is ignored).
//!   Too few values, or a colon group of another length, is skipped whole.
//!   An unknown attribute consumes only its own parameter, so a bare `38`
//!   lets the parameters after it apply on their own.
//! * Unknown parameters (`10`, `50`, `108`) do nothing.

use crate::parser::Params;
use crate::storage::cell::{Color, Style, StyleFlags, Underline};

/// Apply one SGR sequence to `style`, walking the parameters as Ghostty's
/// `sgr.Parser` does: how many parameters each attribute consumes, colon
/// subparameters, and unknown attributes (skipped one parameter or one colon
/// group at a time).
pub(crate) fn apply(style: &mut Style, params: &Params) {
    let p = params.as_slice();
    if p.is_empty() {
        *style = Style::default();
        return;
    }
    let colon_after = |i: usize| params.is_colon_after(i);
    // Colons following parameter `i`, as Ghostty's `countColon`.
    let count_colons = |i: usize| {
        let mut n = 0;
        let mut j = i;
        while j + 1 < p.len() && colon_after(j) {
            n += 1;
            j += 1;
        }
        n
    };

    let mut i = 0;
    while i < p.len() {
        let slice = &p[i..];
        let colon = colon_after(i);
        i += 1;

        if colon && !matches!(slice[0], 4 | 38 | 48 | 58) {
            // Unknown colon group: skip its subparameters.
            while colon_after(i) {
                i += 1;
            }
            i += 1;
            continue;
        }

        let f = &mut style.flags;
        match slice[0] {
            0 => *style = Style::default(),
            1 => f.insert(StyleFlags::BOLD),
            2 => f.insert(StyleFlags::FAINT),
            3 => f.insert(StyleFlags::ITALIC),
            4 => {
                if !colon {
                    style.underline = Underline::Single;
                } else if slice.len() >= 2 {
                    if colon_after(i) {
                        // 4:x:y is not an underline style.
                        i += count_colons(i) + 1;
                    } else {
                        i += 1;
                        style.underline = match slice[1] {
                            0 => Underline::None,
                            2 => Underline::Double,
                            3 => Underline::Curly,
                            4 => Underline::Dotted,
                            5 => Underline::Dashed,
                            _ => Underline::Single,
                        };
                    }
                }
            }
            5 | 6 => f.insert(StyleFlags::BLINK),
            7 => f.insert(StyleFlags::INVERSE),
            8 => f.insert(StyleFlags::INVISIBLE),
            9 => f.insert(StyleFlags::STRIKETHROUGH),
            21 => style.underline = Underline::Double,
            22 => f.remove(StyleFlags::BOLD | StyleFlags::FAINT),
            23 => f.remove(StyleFlags::ITALIC),
            24 => style.underline = Underline::None,
            25 => f.remove(StyleFlags::BLINK),
            27 => f.remove(StyleFlags::INVERSE),
            28 => f.remove(StyleFlags::INVISIBLE),
            29 => f.remove(StyleFlags::STRIKETHROUGH),
            n @ 30..=37 => style.fg = Color::Palette((n - 30) as u8),
            39 => style.fg = Color::Default,
            n @ 40..=47 => style.bg = Color::Palette((n - 40) as u8),
            49 => style.bg = Color::Default,
            53 => f.insert(StyleFlags::OVERLINE),
            55 => f.remove(StyleFlags::OVERLINE),
            59 => style.underline_color = Color::Default,
            n @ 90..=97 => style.fg = Color::Palette((n - 82) as u8),
            n @ 100..=107 => style.bg = Color::Palette((n - 92) as u8),
            n @ (38 | 48 | 58) => {
                if let Some(color) = extended_color(slice, colon, &mut i, count_colons) {
                    match n {
                        38 => style.fg = color,
                        48 => style.bg = color,
                        _ => style.underline_color = color,
                    }
                }
            }
            _ => {}
        }
    }
}

/// The colour of a 38, 48 or 58 attribute starting at `slice[0]`, advancing
/// `i` past the parameters it uses. `None` leaves `i` past the attribute
/// alone (or past a malformed colon group), which makes it an unknown
/// attribute, as in Ghostty.
fn extended_color(
    slice: &[u16],
    colon: bool,
    i: &mut usize,
    count_colons: impl Fn(usize) -> usize,
) -> Option<Color> {
    match slice.get(1)? {
        5 if slice.len() >= 3 => {
            *i += 2;
            Some(Color::Palette(slice[2] as u8))
        }
        2 if slice.len() >= 5 => {
            let rgb = |k: usize| Color::Rgb(slice[k] as u8, slice[k + 1] as u8, slice[k + 2] as u8);
            if !colon {
                *i += 4;
                return Some(rgb(2));
            }
            match count_colons(*i) {
                3 => {
                    *i += 4;
                    Some(rgb(2))
                }
                // With a colour space id: 38:2:<id>:r:g:b.
                4 => {
                    *i += 5;
                    Some(rgb(3))
                }
                n => {
                    *i += n + 1;
                    None
                }
            }
        }
        _ => None,
    }
}
