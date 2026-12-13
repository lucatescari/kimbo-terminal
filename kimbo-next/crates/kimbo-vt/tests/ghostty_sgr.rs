// Ported from Ghostty (MIT), src/terminal/sgr.zig, style.zig, Terminal.zig,
// Parser.zig, stream.zig and stream_terminal.zig at vt-1.0.2.

//! Ghostty's SGR tests and the colour OSC tests of its stream handler,
//! driven through the byte stream and read back from the dump.
//!
//! Ghostty's `sgr.zig` tests walk an attribute iterator (`p.next()`), which
//! kimbo-vt does not have: the SGR walk applies each attribute to the pen as
//! it goes. So every test feeds the same parameters (and the same colon
//! separators, written as `sgr`'s `params_sep` bit sets) as one `CSI ... m`,
//! prints a character and looks at the style of that cell. An attribute
//! Ghostty returns as `.unknown` changes nothing, so the tests check what the
//! parameters that follow it did, which is stronger than "it was unknown".
//!
//! Differences in how a palette change is seen are covered at the end:
//! cells keep palette indices, and the palette is read from
//! `Terminal::palette`.

mod common;

use common::*;
use kimbo_vt::storage::cell::{Color, Style, StyleFlags, Underline};
use kimbo_vt::{Event, Rgb, Terminal};

/// `CSI params m` with `:` after the parameters at `colons` and `;` after
/// the others (Ghostty's `params_sep` bit set). A colon after the last
/// parameter is a trailing colon (`CSI 58:4: m`).
fn sgr_bytes(params: &[u16], colons: &[usize]) -> Vec<u8> {
    let mut s = String::from("\x1b[");
    for (i, p) in params.iter().enumerate() {
        s.push_str(&p.to_string());
        if colons.contains(&i) {
            s.push(':');
        } else if i + 1 < params.len() {
            s.push(';');
        }
    }
    s.push('m');
    s.into_bytes()
}

/// All parameters but the last separated by colons (Ghostty's
/// `testParseColon`).
fn all_colons(n: usize) -> Vec<usize> {
    (0..n.saturating_sub(1)).collect()
}

/// The style of a cell printed after `pen` and the SGR `params`.
fn style_after(pen: &[u8], params: &[u16], colons: &[usize]) -> Style {
    let mut t = term(20, 3);
    t.feed(pen);
    t.feed(&sgr_bytes(params, colons));
    t.feed(b"X");
    let d = t.dump();
    assert_eq!(d.active[0].cells[0].text, "X");
    d.active[0].cells[0].style
}

/// `style_after` on a fresh pen with semicolons only.
fn parse(params: &[u16]) -> Style {
    style_after(b"", params, &[])
}

/// `style_after` on a fresh pen with colons between all parameters.
fn parse_colon(params: &[u16]) -> Style {
    style_after(b"", params, &all_colons(params.len()))
}

fn flags(f: StyleFlags) -> Style {
    Style {
        flags: f,
        ..Style::default()
    }
}

fn fg(c: Color) -> Style {
    Style {
        fg: c,
        ..Style::default()
    }
}

fn bg(c: Color) -> Style {
    Style {
        bg: c,
        ..Style::default()
    }
}

fn ul(u: Underline) -> Style {
    Style {
        underline: u,
        ..Style::default()
    }
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb(r, g, b)
}

// Ghostty: sgr.zig "sgr: Attribute C compat" only checks that a C type
// exists; it is skipped in PORTED.md.

// Ghostty: sgr.zig "sgr: Parser".
// Dropped: the attribute Ghostty returns as `.unknown` is not observable;
// what the parameters after it do is asserted instead.
#[test]
fn sgr_parser() {
    // An empty list and a 0 both unset: the pen had bold, italic and a
    // colour, the cell has none of it.
    let pen = b"\x1b[1;3;31m";
    assert_eq!(style_after(pen, &[], &[]), Style::default());
    assert_eq!(style_after(pen, &[0], &[]), Style::default());

    assert_eq!(parse(&[38, 2, 40, 44, 52]), fg(rgb(40, 44, 52)));
    // 38;2;44;52 is too short for a direct colour: 38 is unknown, and the
    // walk goes on with 2 (faint), 44 (background palette 4) and 52 (unknown).
    assert_eq!(
        parse(&[38, 2, 44, 52]),
        Style {
            bg: Color::Palette(4),
            flags: StyleFlags::FAINT,
            ..Style::default()
        }
    );

    assert_eq!(parse(&[48, 2, 40, 44, 52]), bg(rgb(40, 44, 52)));
    // 48 is unknown; 2 faint, 44 bg palette 4, 52 unknown (as for 38).
    assert_eq!(
        parse(&[48, 2, 44, 52]),
        Style {
            bg: Color::Palette(4),
            flags: StyleFlags::FAINT,
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: Parser multiple".
// Dropped: the end of the iterator (`p.next() == null`); there is none.
#[test]
fn sgr_parser_multiple() {
    // The 0 resets what the pen had; the colour comes after it.
    let s = style_after(b"\x1b[1;3m", &[0, 38, 2, 40, 44, 52], &[]);
    assert_eq!(s, fg(rgb(40, 44, 52)));
}

// Ghostty: sgr.zig "sgr: unsupported with colon".
// Dropped: the attribute Ghostty returns as `.unknown` is not observable;
// what the parameters after it do is asserted instead.
#[test]
fn sgr_unsupported_with_colon() {
    // 0:4 is not a valid group (only 4, 38, 48 and 58 take colons): it is
    // skipped whole, so it does not reset the italic pen, and 1 is bold.
    let s = style_after(b"\x1b[3m", &[0, 4, 1], &[0]);
    assert_eq!(s, flags(StyleFlags::ITALIC | StyleFlags::BOLD));
}

// Ghostty: sgr.zig "sgr: unsupported with multiple colon".
// Dropped: the attribute Ghostty returns as `.unknown` is not observable;
// what the parameters after it do is asserted instead.
#[test]
fn sgr_unsupported_with_multiple_colon() {
    let s = style_after(b"\x1b[3m", &[0, 4, 2, 1], &[0, 1]);
    assert_eq!(s, flags(StyleFlags::ITALIC | StyleFlags::BOLD));
}

// Ghostty: sgr.zig "sgr: bold".
#[test]
fn sgr_bold() {
    assert_eq!(parse(&[1]), flags(StyleFlags::BOLD));
    // 22 clears bold and faint together and nothing else.
    let pen = b"\x1b[1;2;3m";
    assert_eq!(style_after(pen, &[22], &[]), flags(StyleFlags::ITALIC));
}

// Ghostty: sgr.zig "sgr: italic".
#[test]
fn sgr_italic() {
    assert_eq!(parse(&[3]), flags(StyleFlags::ITALIC));
    assert_eq!(
        style_after(b"\x1b[1;3m", &[23], &[]),
        flags(StyleFlags::BOLD)
    );
}

// Ghostty: sgr.zig "sgr: underline".
#[test]
fn sgr_underline() {
    assert_eq!(parse(&[4]), ul(Underline::Single));
    assert_eq!(style_after(b"\x1b[4m", &[24], &[]), Style::default());
}

// Ghostty: sgr.zig "sgr: underline styles".
#[test]
fn sgr_underline_styles() {
    assert_eq!(parse_colon(&[4, 2]), ul(Underline::Double));
    assert_eq!(parse_colon(&[4, 0]), ul(Underline::None));
    assert_eq!(parse_colon(&[4, 1]), ul(Underline::Single));
    assert_eq!(parse_colon(&[4, 3]), ul(Underline::Curly));
    assert_eq!(parse_colon(&[4, 4]), ul(Underline::Dotted));
    assert_eq!(parse_colon(&[4, 5]), ul(Underline::Dashed));
}

// Ghostty: sgr.zig "sgr: underline style with more".
#[test]
fn sgr_underline_style_with_more() {
    let s = style_after(b"", &[4, 2, 1], &[0]);
    assert_eq!(
        s,
        Style {
            underline: Underline::Double,
            flags: StyleFlags::BOLD,
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: underline style with too many colons".
// Dropped: the attribute Ghostty returns as `.unknown` is not observable;
// what the parameters after it do is asserted instead.
#[test]
fn sgr_underline_style_with_too_many_colons() {
    // 4:2:3 is not an underline style: it is skipped whole, then 1 is bold.
    let s = style_after(b"", &[4, 2, 3, 1], &[0, 1]);
    assert_eq!(s, flags(StyleFlags::BOLD));
    // And the pen's underline is left alone.
    let s = style_after(b"\x1b[4:3m", &[4, 2, 3, 1], &[0, 1]);
    assert_eq!(
        s,
        Style {
            underline: Underline::Curly,
            flags: StyleFlags::BOLD,
            ..Style::default()
        }
    );
}

// What the "too many colons" skip is for: the group's later parameters must
// not be read as attributes of their own, even where one of them (4, 38, 48,
// 58) would take colons.
#[test]
fn underline_style_with_too_many_colons_skips_the_whole_group() {
    // 4:4:3 is one skipped group, not 4:4 then 3 (curly, italic).
    assert_eq!(style_after(b"", &[4, 4, 3], &[0, 1]), Style::default());
    // 4:38:5:9 is skipped whole, not an underline then a colour.
    assert_eq!(
        style_after(b"", &[4, 38, 5, 9], &[0, 1, 2]),
        Style::default()
    );
    // After the group the next attribute applies.
    assert_eq!(
        style_after(b"", &[4, 4, 3, 1], &[0, 1]),
        flags(StyleFlags::BOLD)
    );
}

// Ghostty: sgr.zig "sgr: blink".
#[test]
fn sgr_blink() {
    assert_eq!(parse(&[5]), flags(StyleFlags::BLINK));
    assert_eq!(parse(&[6]), flags(StyleFlags::BLINK));
    assert_eq!(style_after(b"\x1b[5m", &[25], &[]), Style::default());
    // 25 clears both kinds: kimbo-vt has one blink flag, like Ghostty.
    assert_eq!(style_after(b"\x1b[6m", &[25], &[]), Style::default());
}

// Ghostty: sgr.zig "sgr: inverse".
#[test]
fn sgr_inverse() {
    assert_eq!(parse(&[7]), flags(StyleFlags::INVERSE));
    assert_eq!(style_after(b"\x1b[7m", &[27], &[]), Style::default());
}

// Ghostty: sgr.zig "sgr: strikethrough".
#[test]
fn sgr_strikethrough() {
    assert_eq!(parse(&[9]), flags(StyleFlags::STRIKETHROUGH));
    assert_eq!(style_after(b"\x1b[9m", &[29], &[]), Style::default());
}

// Ghostty: sgr.zig "sgr: 8 color".
#[test]
fn sgr_8_color() {
    // Each attribute on its own, then all four in one sequence.
    assert_eq!(parse(&[31]), fg(Color::Palette(1)));
    assert_eq!(parse(&[43]), bg(Color::Palette(3)));
    assert_eq!(parse(&[90]), fg(Color::Palette(8)));
    assert_eq!(parse(&[103]), bg(Color::Palette(11)));
    let s = parse(&[31, 43, 90, 103]);
    assert_eq!(s.fg, Color::Palette(8), "the later 90 replaces the 31");
    assert_eq!(s.bg, Color::Palette(11), "the later 103 replaces the 43");
}

// Ghostty: sgr.zig "sgr: 256 color".
#[test]
fn sgr_256_color() {
    let s = parse(&[38, 5, 161, 48, 5, 236]);
    assert_eq!(
        s,
        Style {
            fg: Color::Palette(161),
            bg: Color::Palette(236),
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: 256 color underline".
#[test]
fn sgr_256_color_underline() {
    let s = parse(&[58, 5, 9]);
    assert_eq!(
        s,
        Style {
            underline_color: Color::Palette(9),
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: 24-bit bg color".
#[test]
fn sgr_24_bit_bg_color() {
    assert_eq!(parse_colon(&[48, 2, 1, 2, 3]), bg(rgb(1, 2, 3)));
}

// Ghostty: sgr.zig "sgr: underline color".
#[test]
fn sgr_underline_color() {
    let want = Style {
        underline_color: rgb(1, 2, 3),
        ..Style::default()
    };
    assert_eq!(parse_colon(&[58, 2, 1, 2, 3]), want);
    assert_eq!(parse_colon(&[58, 2, 0, 1, 2, 3]), want);
}

// Ghostty: sgr.zig "sgr: reset underline color".
#[test]
fn sgr_reset_underline_color() {
    let pen = b"\x1b[58;2;1;2;3;4m";
    assert_eq!(
        style_after(pen, &[], &[]),
        Style::default(),
        "unset clears it too"
    );
    assert_eq!(
        style_after(pen, &[59], &[]),
        ul(Underline::Single),
        "59 clears only the underline colour"
    );
}

// Ghostty: sgr.zig "sgr: invisible".
#[test]
fn sgr_invisible() {
    assert_eq!(parse(&[8]), flags(StyleFlags::INVISIBLE));
    assert_eq!(parse(&[8, 28]), Style::default());
    assert_eq!(style_after(b"\x1b[8m", &[28], &[]), Style::default());
}

// Ghostty: sgr.zig "sgr: underline, bg, and fg".
#[test]
fn sgr_underline_bg_and_fg() {
    let s = parse(&[4, 38, 2, 255, 247, 219, 48, 2, 242, 93, 147, 4]);
    assert_eq!(
        s,
        Style {
            fg: rgb(255, 247, 219),
            bg: rgb(242, 93, 147),
            underline: Underline::Single,
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: direct color fg missing color".
#[test]
fn sgr_direct_color_fg_missing_color() {
    // This used to crash. 38 is unknown and the 5 that follows is blink.
    assert_eq!(parse(&[38, 5]), flags(StyleFlags::BLINK));
}

// Ghostty: sgr.zig "sgr: direct color bg missing color".
#[test]
fn sgr_direct_color_bg_missing_color() {
    assert_eq!(parse(&[48, 5]), flags(StyleFlags::BLINK));
}

// Ghostty: sgr.zig "sgr: direct fg/bg/underline ignore optional color space".
#[test]
fn sgr_direct_colors_ignore_optional_color_space() {
    // These behaviours were verified against xterm by Ghostty. The colon
    // form skips the optional colour space identifier.
    assert_eq!(parse_colon(&[38, 2, 0, 1, 2, 3]), fg(rgb(1, 2, 3)));
    assert_eq!(parse_colon(&[48, 2, 0, 1, 2, 3]), bg(rgb(1, 2, 3)));
    let ul_color = |c| Style {
        underline_color: c,
        ..Style::default()
    };
    assert_eq!(parse_colon(&[58, 2, 0, 1, 2, 3]), ul_color(rgb(1, 2, 3)));

    // The semicolon form has no colour space: the first value is red. The
    // sixth parameter (3) is blink-less: 3 is italic.
    let italic = StyleFlags::ITALIC;
    assert_eq!(
        parse(&[38, 2, 0, 1, 2, 3]),
        Style {
            fg: rgb(0, 1, 2),
            flags: italic,
            ..Style::default()
        }
    );
    assert_eq!(
        parse(&[48, 2, 0, 1, 2, 3]),
        Style {
            bg: rgb(0, 1, 2),
            flags: italic,
            ..Style::default()
        }
    );
    assert_eq!(
        parse(&[58, 2, 0, 1, 2, 3]),
        Style {
            underline_color: rgb(0, 1, 2),
            flags: italic,
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: direct fg colon with too many colons".
// Dropped: the attribute Ghostty returns as `.unknown` is not observable;
// what the parameters after it do is asserted instead.
#[test]
fn sgr_direct_fg_colon_with_too_many_colons() {
    // 38:2:0:1:2:3:4 has six sub-parameters: skipped whole, then 1 is bold.
    let s = style_after(b"", &[38, 2, 0, 1, 2, 3, 4, 1], &[0, 1, 2, 3, 4, 5]);
    assert_eq!(s, flags(StyleFlags::BOLD));
}

// Ghostty: sgr.zig "sgr: direct fg colon with colorspace and extra param".
#[test]
fn sgr_direct_fg_colon_with_colorspace_and_extra_param() {
    let s = style_after(b"", &[38, 2, 0, 1, 2, 3, 1], &[0, 1, 2, 3, 4]);
    assert_eq!(
        s,
        Style {
            fg: rgb(1, 2, 3),
            flags: StyleFlags::BOLD,
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: direct fg colon no colorspace and extra param".
#[test]
fn sgr_direct_fg_colon_no_colorspace_and_extra_param() {
    let s = style_after(b"", &[38, 2, 1, 2, 3, 1], &[0, 1, 2, 3]);
    assert_eq!(
        s,
        Style {
            fg: rgb(1, 2, 3),
            flags: StyleFlags::BOLD,
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: kakoune input".
#[test]
fn sgr_kakoune_input() {
    // This used to crash. 0, 4:3, 38;2;175;175;215 and 58:2::190:80:70.
    let params = [0, 4, 3, 38, 2, 175, 175, 215, 58, 2, 0, 190, 80, 70];
    let s = style_after(b"\x1b[1m", &params, &[1, 8, 9, 10, 11, 12]);
    assert_eq!(
        s,
        Style {
            fg: rgb(175, 175, 215),
            underline: Underline::Curly,
            underline_color: rgb(190, 80, 70),
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: kakoune input issue underline, fg, and bg".
#[test]
fn sgr_kakoune_input_issue_underline_fg_and_bg() {
    // echo -e "\033[4:3;38;2;51;51;51;48;2;170;170;170;58;2;255;97;136mset
    // everything in one sequence, broken\033[m"
    let params = [
        4, 3, 38, 2, 51, 51, 51, 48, 2, 170, 170, 170, 58, 2, 255, 97, 136,
    ];
    let s = style_after(b"", &params, &[0]);
    assert_eq!(
        s,
        Style {
            fg: rgb(51, 51, 51),
            bg: rgb(170, 170, 170),
            underline: Underline::Curly,
            underline_color: rgb(255, 97, 136),
            ..Style::default()
        }
    );
}

// Ghostty: sgr.zig "sgr: underline colon with trailing separator and short
// slice".
// Dropped: the two `.unknown` attributes are not observable; that the pen
// is unchanged is asserted.
#[test]
fn sgr_underline_colon_with_trailing_separator_and_short_slice() {
    // `CSI 58:4: m`. 58:4 is not a valid underline colour (4 is not 2 or 5)
    // and the 4 with a trailing colon has no sub-parameter. Both are
    // unknown, so the pen is unchanged, and nothing panics.
    let pen = b"\x1b[3m";
    assert_eq!(
        style_after(pen, &[58, 4], &[0, 1]),
        flags(StyleFlags::ITALIC)
    );
    assert_eq!(
        style_after(b"", &[58, 4], &[0, 1]),
        Style::default(),
        "no panic and no attribute"
    );
}

// Ghostty: stream.zig "stream: SGR with 17+ parameters for underline color".
// Dropped: the number of attributes the iterator yields (5) is not
// observable; the style shows that the 17th and 18th parameters were
// parsed, as the last one is the unset.
#[test]
fn stream_sgr_with_17_plus_parameters_for_underline_color() {
    // Kakoune-style SGR with the underline colour as the 17th parameter.
    let mut t = term(20, 3);
    t.feed(b"\x1b[4:3;38;2;51;51;51;48;2;170;170;170;58;2;255;97;136m");
    t.feed(b"A");
    let d = t.dump();
    assert_eq!(
        d.active[0].cells[0].style,
        Style {
            fg: rgb(51, 51, 51),
            bg: rgb(170, 170, 170),
            underline: Underline::Curly,
            underline_color: rgb(255, 97, 136),
            ..Style::default()
        },
        "all 17 parameters were applied"
    );
    t.feed(b"\x1b[4:3;38;2;51;51;51;48;2;170;170;170;58;2;255;97;136;0mB");
    assert_eq!(
        t.dump().active[0].cells[1].style,
        Style::default(),
        "the 18th parameter, a 0, was applied last"
    );
}

// Ghostty: style.zig "Style.withAttribute reset_bold clears bold and faint
// only".
#[test]
fn style_reset_bold_clears_bold_and_faint_only() {
    let s = style_after(b"\x1b[1;2;3m", &[22], &[]);
    assert_eq!(s, flags(StyleFlags::ITALIC));
}

// The remaining attributes and combinations, which Ghostty's tests do not
// all cover. The differential tests in tools/vt-reference check every one
// of these against Ghostty itself.

#[test]
fn every_basic_and_bright_colour() {
    for n in 0..8u16 {
        assert_eq!(parse(&[30 + n]), fg(Color::Palette(n as u8)), "{}", 30 + n);
        assert_eq!(parse(&[40 + n]), bg(Color::Palette(n as u8)), "{}", 40 + n);
        assert_eq!(
            parse(&[90 + n]),
            fg(Color::Palette(8 + n as u8)),
            "{}",
            90 + n
        );
        assert_eq!(
            parse(&[100 + n]),
            bg(Color::Palette(8 + n as u8)),
            "{}",
            100 + n
        );
    }
}

#[test]
fn default_colour_resets() {
    let pen = b"\x1b[31;42;58;5;7m";
    let s = style_after(pen, &[39], &[]);
    assert_eq!(s.fg, Color::Default);
    assert_eq!(s.bg, Color::Palette(2));
    let s = style_after(pen, &[49], &[]);
    assert_eq!(s.fg, Color::Palette(1));
    assert_eq!(s.bg, Color::Default);
    assert_eq!(s.underline_color, Color::Palette(7), "39 and 49 keep it");
}

#[test]
fn overline_and_double_underline() {
    assert_eq!(parse(&[53]), flags(StyleFlags::OVERLINE));
    assert_eq!(style_after(b"\x1b[53m", &[55], &[]), Style::default());
    assert_eq!(parse(&[21]), ul(Underline::Double));
    // 24 clears every underline kind; 21 then 4 leaves a single one.
    assert_eq!(style_after(b"\x1b[4:3m", &[24], &[]), Style::default());
    assert_eq!(parse(&[21, 4]), ul(Underline::Single));
}

#[test]
fn unknown_underline_style_is_single() {
    assert_eq!(parse_colon(&[4, 9]), ul(Underline::Single));
    assert_eq!(parse_colon(&[4, 6]), ul(Underline::Single));
}

#[test]
fn colon_forms_of_the_256_colours() {
    assert_eq!(parse_colon(&[38, 5, 200]), fg(Color::Palette(200)));
    assert_eq!(parse_colon(&[48, 5, 17]), bg(Color::Palette(17)));
    let ul_color = |c| Style {
        underline_color: c,
        ..Style::default()
    };
    assert_eq!(parse_colon(&[58, 5, 99]), ul_color(Color::Palette(99)));
    // A palette index above 255 is truncated, as Ghostty does.
    assert_eq!(parse(&[38, 5, 256 + 7]), fg(Color::Palette(7)));
}

#[test]
fn unknown_parameters_are_skipped_one_at_a_time() {
    // 10 (font), 50, 56 and 108 are unknown: they change nothing and the
    // attributes around them still apply.
    assert_eq!(
        parse(&[1, 10, 50, 56, 108, 3]),
        flags(StyleFlags::BOLD | StyleFlags::ITALIC)
    );
    // A bare 38 or 48 or 58 (no sub-parameter) is unknown.
    assert_eq!(parse(&[38]), Style::default());
    assert_eq!(parse(&[48]), Style::default());
    assert_eq!(parse(&[58]), Style::default());
    assert_eq!(parse(&[1, 38]), flags(StyleFlags::BOLD));
}

#[test]
fn reset_combos_in_one_sequence() {
    let pen = b"\x1b[1;2;3;4;5;7;8;9;53;31;42m";
    // 0 anywhere resets everything before it, and what follows applies.
    assert_eq!(style_after(pen, &[0, 1], &[]), flags(StyleFlags::BOLD));
    assert_eq!(style_after(pen, &[1, 0], &[]), Style::default());
    assert_eq!(
        style_after(pen, &[22, 23, 24, 25, 27, 28, 29, 55, 39, 49], &[]),
        Style::default()
    );
}

#[test]
fn every_attribute_at_once() {
    let s = parse(&[
        1, 2, 3, 4, 5, 7, 8, 9, 53, 38, 2, 10, 20, 30, 48, 5, 99, 58, 2, 1, 2, 3,
    ]);
    assert_eq!(
        s,
        Style {
            fg: rgb(10, 20, 30),
            bg: Color::Palette(99),
            underline_color: rgb(1, 2, 3),
            underline: Underline::Single,
            flags: StyleFlags::BOLD
                | StyleFlags::FAINT
                | StyleFlags::ITALIC
                | StyleFlags::BLINK
                | StyleFlags::INVERSE
                | StyleFlags::INVISIBLE
                | StyleFlags::STRIKETHROUGH
                | StyleFlags::OVERLINE,
        }
    );
}

// The pen applies to the cells printed after the sequence, not before it.
#[test]
fn sgr_applies_to_later_cells_only() {
    let mut t = term(10, 2);
    t.feed(b"a\x1b[1mb\x1b[3mc\x1b[0md");
    let d = t.dump();
    let styles: Vec<Style> = d.active[0].cells[..4].iter().map(|c| c.style).collect();
    assert_eq!(styles[0], Style::default());
    assert_eq!(styles[1], flags(StyleFlags::BOLD));
    assert_eq!(styles[2], flags(StyleFlags::BOLD | StyleFlags::ITALIC));
    assert_eq!(styles[3], Style::default());
}

// ---------------------------------------------------------------------
// Palette and the colour OSCs.

const ST: &str = "\x1b\\";

fn osc(t: &mut Terminal, body: &str) {
    t.feed(format!("\x1b]{body}{ST}").as_bytes());
}

fn rgbc(r: u8, g: u8, b: u8) -> Rgb {
    Rgb::new(r, g, b)
}

// Ghostty: Terminal.zig / color.zig "palette: default".
#[test]
fn the_default_palette_is_ghostty_s() {
    let t = term(10, 3);
    let p = t.palette();
    // The first 16 are Ghostty's named defaults, then the 6x6x6 cube and
    // the grey ramp.
    assert_eq!(p.color(0), rgbc(0x1D, 0x1F, 0x21));
    assert_eq!(p.color(1), rgbc(0xCC, 0x66, 0x66));
    assert_eq!(p.color(15), rgbc(0xEA, 0xEA, 0xEA));
    assert_eq!(p.color(16), rgbc(0, 0, 0));
    assert_eq!(p.color(17), rgbc(0, 0, 95));
    assert_eq!(p.color(21), rgbc(0, 0, 255));
    assert_eq!(p.color(196), rgbc(255, 0, 0));
    assert_eq!(p.color(231), rgbc(255, 255, 255));
    assert_eq!(p.color(232), rgbc(8, 8, 8));
    assert_eq!(p.color(255), rgbc(238, 238, 238));
    assert_eq!(p.foreground(), None);
    assert_eq!(p.background(), None);
    assert_eq!(p.cursor(), None);
}

// Ghostty: stream_terminal.zig "OSC 4 set and reset palette".
#[test]
fn osc_4_set_and_reset_palette() {
    let mut t = term(10, 10);
    let default_color_0 = t.palette().color(0);

    osc(&mut t, "4;0;rgb:ff/00/00");
    assert_eq!(t.palette().color(0), rgbc(0xff, 0, 0));
    assert!(t.palette().is_modified(0));

    osc(&mut t, "104;0");
    assert_eq!(t.palette().color(0), default_color_0);
    assert!(!t.palette().is_modified(0));
}

// Ghostty: stream_terminal.zig "OSC 104 reset all palette colors".
#[test]
fn osc_104_reset_all_palette_colors() {
    let mut t = term(10, 10);
    let originals: Vec<Rgb> = (0..3).map(|i| t.palette().color(i)).collect();

    osc(&mut t, "4;0;rgb:ff/00/00");
    osc(&mut t, "4;1;rgb:00/ff/00");
    osc(&mut t, "4;2;rgb:00/00/ff");
    for i in 0..3 {
        assert!(t.palette().is_modified(i));
    }

    t.feed(b"\x1b]104\x1b\\");
    for i in 0..3u8 {
        assert_eq!(t.palette().color(i), originals[i as usize]);
        assert!(!t.palette().is_modified(i));
    }
}

// Ghostty: stream_terminal.zig "OSC 10 set and reset foreground color".
#[test]
fn osc_10_set_and_reset_foreground_color() {
    let mut t = term(10, 10);
    assert_eq!(t.palette().foreground(), None);
    osc(&mut t, "10;rgb:ff/00/00");
    assert_eq!(t.palette().foreground(), Some(rgbc(0xff, 0, 0)));
    t.feed(b"\x1b]110\x1b\\");
    assert_eq!(t.palette().foreground(), None);
}

// Ghostty: stream_terminal.zig "OSC 11 set and reset background color".
#[test]
fn osc_11_set_and_reset_background_color() {
    let mut t = term(10, 10);
    // Ghostty sets the default from its config; here it is the app's call.
    t.set_default_background(Some(rgbc(0x10, 0x20, 0x30)));

    osc(&mut t, "11;rgb:00/ff/00");
    assert_eq!(t.palette().background(), Some(rgbc(0, 0xff, 0)));

    t.feed(b"\x1b]111\x1b\\");
    assert_eq!(t.palette().background(), Some(rgbc(0x10, 0x20, 0x30)));

    // A reset colour continues to follow later changes of the default.
    t.set_default_background(Some(rgbc(0x40, 0x50, 0x60)));
    assert_eq!(t.palette().background(), Some(rgbc(0x40, 0x50, 0x60)));
}

// Ghostty: stream_terminal.zig "OSC 12 set and reset cursor color".
#[test]
fn osc_12_set_and_reset_cursor_color() {
    let mut t = term(10, 10);
    osc(&mut t, "12;rgb:00/00/ff");
    assert_eq!(t.palette().cursor(), Some(rgbc(0, 0, 0xff)));
    t.feed(b"\x1b]112\x1b\\");
    assert_eq!(t.palette().cursor(), None);
}

// Ghostty: stream_terminal.zig "OSC color query responses". Ghostty's
// handler keeps the last write; this reads every write, which is
// stronger.
#[test]
fn osc_color_query_responses() {
    let mut t = term(10, 10);

    // Nothing is set, so there is nothing to report.
    osc(&mut t, "10;?");
    assert_eq!(t.take_pty_output(), b"");
    osc(&mut t, "11;?");
    assert_eq!(t.take_pty_output(), b"");

    osc(&mut t, "4;2;rgb:12/34/56;2;?");
    assert_eq!(t.take_pty_output(), b"\x1b]4;2;rgb:1212/3434/5656\x1b\\");

    osc(&mut t, "10;rgb:01/02/03");
    osc(&mut t, "11;rgb:04/05/06");
    osc(&mut t, "12;rgb:07/08/09");
    assert_eq!(t.take_pty_output(), b"", "setting is silent");
    osc(&mut t, "10;?;?;?");
    assert_eq!(
        t.take_pty_output(),
        b"\x1b]10;rgb:0101/0202/0303\x1b\\\
          \x1b]11;rgb:0404/0505/0606\x1b\\\
          \x1b]12;rgb:0707/0808/0909\x1b\\"
    );

    // With the cursor colour reset, a cursor query reports the foreground.
    osc(&mut t, "112");
    t.feed(b"\x1b]12;?\x07");
    assert_eq!(t.take_pty_output(), b"\x1b]12;rgb:0101/0202/0303\x07");
}

// Ghostty: stream_terminal.zig "ignores query actions" (the OSC 4 query
// part: the terminal keeps working afterwards).
#[test]
fn osc_4_query_leaves_the_terminal_working() {
    let mut t = term(80, 24);
    t.feed(b"\x1b]4;0;?\x1b\\");
    t.feed(b"Test");
    assert_eq!(plain(&t), "Test");
}

#[test]
fn query_reply_echoes_the_terminator() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]4;1;?\x07");
    assert_eq!(t.take_pty_output(), b"\x1b]4;1;rgb:cccc/6666/6666\x07");
    t.feed(b"\x1b]4;1;?\x1b\\");
    assert_eq!(t.take_pty_output(), b"\x1b]4;1;rgb:cccc/6666/6666\x1b\\");
}

#[test]
fn queries_for_unreported_targets_stay_silent() {
    let mut t = term(10, 3);
    // Special colours (OSC 4 with 256..=259, OSC 5) and the dynamic colours
    // that are not fg, bg or cursor have no reply in Ghostty.
    for body in ["4;256;?", "4;259;?", "5;0;?", "13;?", "14;?", "19;?"] {
        osc(&mut t, body);
        assert_eq!(t.take_pty_output(), b"", "OSC {body}");
    }
}

#[test]
fn a_cancelled_colour_osc_does_nothing() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]4;1;rgb:ff/00/00\x18");
    t.feed(b"\x1b]4;2;rgb:ff/00/00\x1a");
    assert!(!t.palette().is_modified(1));
    assert!(!t.palette().is_modified(2));
    assert_eq!(t.drain_events().count(), 0);
    // And the next one works.
    osc(&mut t, "4;1;rgb:ff/00/00");
    assert!(t.palette().is_modified(1));
}

#[test]
fn colour_osc_split_across_feeds() {
    let mut t = term(10, 3);
    for chunk in [&b"\x1b"[..], b"]4;", b"7;rgb:", b"11/22/33", b"\x1b", b"\\"] {
        t.feed(chunk);
    }
    assert_eq!(t.palette().color(7), rgbc(0x11, 0x22, 0x33));
}

#[test]
fn colour_osc_longer_than_the_buffer_is_dropped() {
    // Ghostty captures at most 2048 bytes of data after "4;"; one more and
    // the whole sequence is invalid.
    let data = |first: &str, len: usize| {
        let mut d = format!("{first};rgb:ff/00/00;9;");
        d.push_str(&"x".repeat(len - d.len()));
        d
    };
    let mut t = term(10, 3);
    osc(&mut t, &format!("4;{}", data("1", 2048)));
    assert!(t.palette().is_modified(1), "2048 bytes of data still parse");

    osc(&mut t, &format!("4;{}", data("3", 2049)));
    assert!(!t.palette().is_modified(3), "2049 bytes are dropped");
    // The terminal still prints afterwards, and the next OSC works.
    t.feed(b"ok");
    assert_eq!(plain(&t), "ok");
    osc(&mut t, "4;3;rgb:ff/00/00");
    assert!(t.palette().is_modified(3));

    // A far longer string is dropped too, and costs no memory.
    let mut huge = String::from("4;5;rgb:ff/00/00;");
    huge.push_str(&"y".repeat(1_000_000));
    osc(&mut t, &huge);
    assert!(!t.palette().is_modified(5));
}

#[test]
fn colours_changed_event() {
    let mut t = term(10, 3);
    osc(&mut t, "4;1;rgb:ff/00/00");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        vec![Event::ColorsChanged]
    );
    osc(&mut t, "10;rgb:01/02/03;rgb:04/05/06");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        vec![Event::ColorsChanged],
        "one event for one sequence"
    );
    osc(&mut t, "104");
    osc(&mut t, "110");
    osc(&mut t, "111");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        vec![Event::ColorsChanged; 3]
    );
    // Resets with nothing to reset, queries and bad input change nothing.
    osc(&mut t, "104");
    osc(&mut t, "110");
    osc(&mut t, "4;1;?");
    osc(&mut t, "4;1;nosuchcolour");
    assert_eq!(t.drain_events().count(), 0);
}

// The brief's check: cells keep palette indices, and the palette is
// resolved when read.
#[test]
fn palette_changes_do_not_rewrite_cells() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[31;44mab\x1b[0m");
    let before = t.dump();
    osc(&mut t, "4;1;rgb:12/34/56;4;rgb:65/43/21");
    let after = t.dump();
    for x in 0..2 {
        assert_eq!(
            before.active[0].cells[x], after.active[0].cells[x],
            "cell {x} keeps its index"
        );
        assert_eq!(after.active[0].cells[x].style.fg, Color::Palette(1));
        assert_eq!(after.active[0].cells[x].style.bg, Color::Palette(4));
    }
    // Resolved at read time, the same cells now show the new colours.
    let p = t.palette();
    assert_eq!(
        p.resolve(after.active[0].cells[0].style.fg),
        Some(rgbc(0x12, 0x34, 0x56))
    );
    assert_eq!(
        p.resolve(after.active[0].cells[0].style.bg),
        Some(rgbc(0x65, 0x43, 0x21))
    );
    // Default colours resolve to nothing: the renderer picks them.
    assert_eq!(p.resolve(Color::Default), None);
    assert_eq!(p.resolve(Color::Rgb(1, 2, 3)), Some(rgbc(1, 2, 3)));
    // The dump carries the palette, so two terminals compare by it.
    assert_eq!(after.palette[1], rgbc(0x12, 0x34, 0x56));
    assert_eq!(before.palette[1], rgbc(0xCC, 0x66, 0x66));
}

// Ghostty: Terminal.zig "Terminal: softReset palette" (through DECSTR).
#[test]
fn soft_reset_resets_the_palette() {
    let mut t = term(10, 10);
    // Nothing changed, so nothing is reported.
    t.feed(b"\x1b[!p");
    assert_eq!(t.drain_events().count(), 0);

    osc(&mut t, "4;1;rgb:ff/00/00;200;rgb:ff/00/00");
    osc(&mut t, "10;rgb:01/02/03");
    t.drain_events().for_each(drop);
    t.feed(b"\x1b[!p");
    assert_eq!(
        t.drain_events().collect::<Vec<_>>(),
        vec![Event::ColorsChanged]
    );
    for i in [1u8, 200] {
        assert!(!t.palette().is_modified(i));
    }
    assert_eq!(t.palette().color(1), rgbc(0xCC, 0x66, 0x66));
    assert_eq!(t.palette().color(200), rgbc(255, 0, 215));
    // Dynamic colours are kept.
    assert_eq!(t.palette().foreground(), Some(rgbc(1, 2, 3)));
}

// Ghostty: Terminal.zig "Terminal: fullReset" resets the palette too (its
// dynamic colours are kept).
#[test]
fn full_reset_resets_the_palette_and_keeps_dynamic_colours() {
    let mut t = term(10, 10);
    osc(&mut t, "4;5;rgb:ff/00/00");
    osc(&mut t, "11;rgb:01/02/03");
    t.feed(b"\x1bc");
    assert!(!t.palette().is_modified(5));
    assert_eq!(t.palette().background(), Some(rgbc(1, 2, 3)));
}

// Two terminals share no colour state.
#[test]
fn palettes_are_per_terminal() {
    let mut a = term(10, 3);
    let b = term(10, 3);
    osc(&mut a, "4;1;rgb:ff/00/00");
    osc(&mut a, "10;rgb:01/02/03");
    assert_eq!(b.palette().color(1), rgbc(0xCC, 0x66, 0x66));
    assert_eq!(b.palette().foreground(), None);
    assert_eq!(a.palette().color(1), rgbc(255, 0, 0));
}

#[test]
fn default_palette_can_be_changed_and_keeps_osc_changes() {
    let mut t = term(10, 3);
    osc(&mut t, "4;5;rgb:ff/00/00");
    let mut def = *t.palette().defaults();
    def[0] = rgbc(100, 100, 100);
    def[5] = rgbc(50, 50, 50);
    t.set_default_palette(def);
    assert_eq!(t.palette().color(0), rgbc(100, 100, 100));
    assert_eq!(
        t.palette().color(5),
        rgbc(255, 0, 0),
        "the OSC change stays"
    );
    osc(&mut t, "104;5");
    assert_eq!(
        t.palette().color(5),
        rgbc(50, 50, 50),
        "reset goes to the new default"
    );
}
