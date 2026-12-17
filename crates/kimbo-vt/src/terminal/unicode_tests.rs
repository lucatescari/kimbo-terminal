// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Ghostty's tests of wide characters, grapheme clusters and zero-width
//! codepoints. They look inside the terminal (the width role of each cell,
//! the codepoints stored on it, the pending wrap, row dirty flags and style
//! counts), so they live in the crate.
//!
//! Ghostty's tests create terminals with its library defaults, where mode
//! 2027 is off; `term` does the same (`GraphemeWidthMethod::Legacy`). A test
//! that sets mode 2027 in Ghostty sends `CSI ? 2027 h` here. `t.print(c)`
//! is feeding the UTF-8 of `c`. Ghostty's fresh rows are not dirty, so
//! `term` starts with clean dirty flags.

use super::*;
use crate::storage::cell::{CellContent, Wide};
use crate::storage::page::GRAPHEME_MAX_LEN;

pub(super) fn term(cols: u16, rows: u16) -> Terminal {
    let mut t = Terminal::new(
        cols,
        rows,
        Config {
            grapheme_width_method: GraphemeWidthMethod::Legacy,
            ..Config::default()
        },
    );
    clear_dirty(&mut t);
    t
}

/// `t.print(cp)`.
pub(super) fn p(t: &mut Terminal, cp: u32) {
    let c = char::from_u32(cp).expect("a scalar value");
    let mut buf = [0u8; 4];
    t.feed(c.encode_utf8(&mut buf).as_bytes());
}

/// `t.printString(s)`: `\n` is CR LF.
pub(super) fn ps(t: &mut Terminal, s: &str) {
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            t.feed(b"\r\n");
        }
        t.feed(line.as_bytes());
    }
}

pub(super) fn graphemes_on(t: &mut Terminal) {
    t.feed(b"\x1b[?2027h");
}

pub(super) fn graphemes_off(t: &mut Terminal) {
    t.feed(b"\x1b[?2027l");
}

pub(super) fn wraparound(t: &mut Terminal, on: bool) {
    t.feed(if on { b"\x1b[?7h" } else { b"\x1b[?7l" });
}

/// `t.setCursorPos(row, col)`, 1-based.
pub(super) fn pos(t: &mut Terminal, row: u16, col: u16) {
    t.feed(format!("\x1b[{row};{col}H").as_bytes());
}

/// `t.setLeftAndRightMargin(left, right)` with DECLRMM on.
pub(super) fn lr(t: &mut Terminal, left: u16, right: u16) {
    t.feed(b"\x1b[?69h");
    t.feed(format!("\x1b[{left};{right}s").as_bytes());
}

/// `t.setTopAndBottomMargin(top, bottom)`.
pub(super) fn tb(t: &mut Terminal, top: u16, bottom: u16) {
    t.feed(format!("\x1b[{top};{bottom}r").as_bytes());
}

fn active(t: &Terminal, y: u16) -> RowRef<'_> {
    let first = t.core.screen.pages.scrollback_rows();
    t.core.screen.pages.row(first + usize::from(y))
}

/// The width role of active cell `(x, y)`.
pub(super) fn wide(t: &Terminal, x: u16, y: u16) -> Wide {
    active(t, y).cell(x).wide()
}

/// The codepoints of active cell `(x, y)`: base first, then the ones
/// Ghostty keeps in its grapheme map. Empty for an empty cell.
pub(super) fn cps(t: &Terminal, x: u16, y: u16) -> Vec<u32> {
    let row = active(t, y);
    match row.cell(x).content() {
        CellContent::Empty => vec![],
        CellContent::Char(c) => vec![u32::from(c)],
        CellContent::Grapheme(g) => row.grapheme(g).iter().map(|&c| u32::from(c)).collect(),
    }
}

/// The base codepoint of a cell, 0 when empty (Ghostty's
/// `content.codepoint.data`).
pub(super) fn cp(t: &Terminal, x: u16, y: u16) -> u32 {
    cps(t, x, y).first().copied().unwrap_or(0)
}

/// Whether the cell carries codepoints besides its base (`hasGrapheme`).
pub(super) fn has_grapheme(t: &Terminal, x: u16, y: u16) -> bool {
    cps(t, x, y).len() > 1
}

/// The codepoints after the base (`lookupGrapheme`).
pub(super) fn grapheme(t: &Terminal, x: u16, y: u16) -> Vec<u32> {
    cps(t, x, y).into_iter().skip(1).collect()
}

pub(super) fn xy(t: &Terminal) -> (u16, u16) {
    (t.core.screen.cursor.x, t.core.screen.cursor.y)
}

pub(super) fn pending(t: &Terminal) -> bool {
    t.core.screen.cursor.pending_wrap
}

pub(super) fn dirty(t: &Terminal, y: u16) -> bool {
    active(t, y).meta().dirty
}

pub(super) fn clear_dirty(t: &mut Terminal) {
    for y in 0..t.core.rows() {
        t.core.screen.pages.active_row_mut(y).clear_dirty();
    }
}

pub(super) fn plain(t: &Terminal) -> String {
    t.dump().plain_text()
}

pub(super) fn wrapped(t: &Terminal, y: u16) -> bool {
    active(t, y).soft_wrapped()
}

fn styles_in_use(t: &Terminal) -> usize {
    active(t, 0).interned().styles
}

fn graphemes_in_use(t: &Terminal) -> usize {
    active(t, 0).interned().graphemes
}

// Ghostty: Terminal.zig "Terminal: zero-width character at start".
#[test]
fn zero_width_character_at_start() {
    let mut t = term(80, 80);
    p(&mut t, 0x200D);
    assert_eq!(xy(&t), (0, 0));
    assert!(!dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: zero-width character attaches to pending wrap cell".
#[test]
fn zero_width_character_attaches_to_pending_wrap_cell() {
    let mut t = term(2, 2);
    graphemes_off(&mut t);
    p(&mut t, 'x' as u32);
    p(&mut t, 'å' as u32);
    p(&mut t, 0x0332);
    assert_eq!(plain(&t), "xå̲");
}

// Ghostty: Terminal.zig "Terminal: caps zero-width codepoints attached to one cell".
// Dropped: the page's grapheme capacity staying the same (kimbo-vt interns
// clusters and has no grapheme byte capacity).
#[test]
fn caps_zero_width_codepoints_attached_to_one_cell() {
    let mut t = term(2, 2);
    graphemes_off(&mut t);
    p(&mut t, 'A' as u32);
    for _ in 0..GRAPHEME_MAX_LEN * 4 {
        p(&mut t, 0x0301);
    }
    assert_eq!(grapheme(&t, 0, 0).len(), GRAPHEME_MAX_LEN);
}

// Ghostty: Terminal.zig "Terminal: print wide char".
#[test]
fn print_wide_char() {
    let mut t = term(80, 80);
    p(&mut t, 0x1F600);
    assert_eq!(xy(&t), (2, 0));
    assert_eq!(cp(&t, 0, 0), 0x1F600);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(wide(&t, 1, 0), Wide::SpacerTail);
    assert!(dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: print wide char at edge creates spacer head".
#[test]
fn print_wide_char_at_edge_creates_spacer_head() {
    let mut t = term(10, 10);
    pos(&mut t, 1, 10);
    p(&mut t, 0x1F600);
    assert_eq!(xy(&t), (2, 1));
    assert_eq!(wide(&t, 9, 0), Wide::SpacerHead);
    assert_eq!(cp(&t, 0, 1), 0x1F600);
    assert_eq!(wide(&t, 0, 1), Wide::Wide);
    assert_eq!(wide(&t, 1, 1), Wide::SpacerTail);
    assert!(dirty(&t, 0));
    assert!(dirty(&t, 1));
}

// Ghostty: Terminal.zig "Terminal: print wide char with 1-column width".
#[test]
fn print_wide_char_with_1_column_width() {
    let mut t = term(1, 2);
    p(&mut t, 0x1F600);
    assert!(dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: print wide char in single-width terminal".
#[test]
fn print_wide_char_in_single_width_terminal() {
    let mut t = term(1, 80);
    p(&mut t, 0x1F600);
    assert_eq!(xy(&t), (0, 0));
    assert!(pending(&t));
    assert_eq!(cp(&t, 0, 0), 0);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert!(dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: print over wide char at 0,0".
#[test]
fn print_over_wide_char_at_0_0() {
    let mut t = term(80, 80);
    p(&mut t, 0x1F600);
    pos(&mut t, 0, 0);
    p(&mut t, 'A' as u32);
    assert_eq!(xy(&t), (1, 0));
    assert_eq!(cp(&t, 0, 0), 'A' as u32);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(cp(&t, 1, 0), 0);
    assert_eq!(wide(&t, 1, 0), Wide::Narrow);
    assert!(dirty(&t, 0));
    assert!(!dirty(&t, 1));
}

// Ghostty: Terminal.zig "Terminal: print over wide char at col 0 corrupts previous row".
#[test]
fn print_over_wide_char_at_col_0_corrupts_previous_row() {
    let mut t = term(10, 3);
    for _ in 0..10 {
        p(&mut t, 0x4E2D);
    }
    pos(&mut t, 2, 1);
    p(&mut t, 'A' as u32);
    assert_eq!(wide(&t, 0, 1), Wide::Narrow);
    assert_eq!(wide(&t, 8, 0), Wide::Wide);
    assert_eq!(wide(&t, 9, 0), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: print over wide spacer tail".
#[test]
fn print_over_wide_spacer_tail() {
    let mut t = term(5, 5);
    p(&mut t, '橋' as u32);
    pos(&mut t, 1, 2);
    p(&mut t, 'X' as u32);
    assert_eq!(cp(&t, 0, 0), 0);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(cp(&t, 1, 0), 'X' as u32);
    assert_eq!(wide(&t, 1, 0), Wide::Narrow);
    assert_eq!(plain(&t), " X");
    assert!(dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: print over wide char with bold".
#[test]
fn print_over_wide_char_with_bold() {
    let mut t = term(80, 80);
    t.feed(b"\x1b[1m");
    p(&mut t, 0x1F600);
    assert_eq!(styles_in_use(&t), 1);
    pos(&mut t, 0, 0);
    t.feed(b"\x1b[0m");
    p(&mut t, 'A' as u32);
    assert_eq!(styles_in_use(&t), 0);
    assert!(dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: print over wide char with bg color".
#[test]
fn print_over_wide_char_with_bg_color() {
    let mut t = term(80, 80);
    t.feed(b"\x1b[48;2;255;0;0m");
    p(&mut t, 0x1F600);
    assert_eq!(styles_in_use(&t), 1);
    pos(&mut t, 0, 0);
    t.feed(b"\x1b[0m");
    p(&mut t, 'A' as u32);
    assert_eq!(styles_in_use(&t), 0);
    assert!(dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: print multicodepoint grapheme, disabled mode 2027".
#[test]
fn print_multicodepoint_grapheme_disabled_mode_2027() {
    let mut t = term(80, 80);
    for c in [0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467] {
        p(&mut t, c);
    }
    assert_eq!(xy(&t), (6, 0));
    assert_eq!(cps(&t, 0, 0), [0x1F468, 0x200D]);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(cps(&t, 1, 0), [] as [u32; 0]);
    assert_eq!(wide(&t, 1, 0), Wide::SpacerTail);
    assert_eq!(cps(&t, 2, 0), [0x1F469, 0x200D]);
    assert_eq!(wide(&t, 2, 0), Wide::Wide);
    assert_eq!(wide(&t, 3, 0), Wide::SpacerTail);
    assert!(!has_grapheme(&t, 3, 0));
    assert_eq!(cps(&t, 4, 0), [0x1F467]);
    assert_eq!(wide(&t, 4, 0), Wide::Wide);
    assert_eq!(wide(&t, 5, 0), Wide::SpacerTail);
    assert!(!has_grapheme(&t, 5, 0));
    assert!(dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: enabling grapheme mode handles stored breaks".
#[test]
fn enabling_grapheme_mode_handles_stored_breaks() {
    let mut t = term(5, 1);
    graphemes_off(&mut t);
    p(&mut t, 'a' as u32);
    p(&mut t, 0x200B);
    graphemes_on(&mut t);
    p(&mut t, 0x0301);
    assert_eq!(plain(&t), "a\u{200B}\u{301}");
}

/// Ghostty's `expectGraphemeWidthParity`: printing `cps` one at a time
/// with mode 2027 moves the cursor by the sum of the cluster widths
/// `unicode::grapheme_width` measures.
fn expect_grapheme_width_parity(cps: &[u32]) {
    let mut t = term(80, 5);
    graphemes_on(&mut t);
    let chars: Vec<char> = cps.iter().map(|&c| char::from_u32(c).unwrap()).collect();
    let mut expected = 0;
    let mut i = 0;
    while i < chars.len() {
        let (len, width) = crate::unicode::grapheme_width(&chars[i..]);
        assert!(len > 0);
        i += len;
        expected += u16::from(width);
    }
    for &c in cps {
        p(&mut t, c);
    }
    assert_eq!(xy(&t), (expected, 0), "{cps:x?}");
}

// Ghostty: Terminal.zig "Terminal: graphemeWidth parity".
#[test]
fn grapheme_width_parity() {
    expect_grapheme_width_parity(&[0x2764, 0xFE0F]);
    expect_grapheme_width_parity(&['x' as u32, 0xFE0F, 0xFE0F]);
    expect_grapheme_width_parity(&[0x231A, 0xFE0E, 0xFE0F]);
    expect_grapheme_width_parity(&[0x1F3F4, 0x200D, 0x2620, 0xFE0F]);
    expect_grapheme_width_parity(&[0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467]);
    expect_grapheme_width_parity(&[0x23, 0xFE0F, 0x20E3]);
    expect_grapheme_width_parity(&['1' as u32, 0x20E3]);
    expect_grapheme_width_parity(&[0x1F44B, 0x1F3FF]);
    expect_grapheme_width_parity(&[0x261D, 0x1F3FB]);
    expect_grapheme_width_parity(&[0x1F575, 0x1F3FB, 0x200D, 0x2642, 0xFE0F]);
    expect_grapheme_width_parity(&[0x1F1E6, 0x1F1E7, 0x1F1E8]);
    expect_grapheme_width_parity(&['a' as u32, 'b' as u32]);
    expect_grapheme_width_parity(&[0x0301, 0x0302]);
}

// Ghostty: Terminal.zig "Terminal: VS16 doesn't make character with 2027 disabled".
#[test]
fn vs16_doesnt_make_character_with_2027_disabled() {
    let mut t = term(5, 5);
    graphemes_off(&mut t);
    p(&mut t, 0x2764);
    p(&mut t, 0xFE0F);
    assert_eq!(plain(&t), "❤️");
    assert_eq!(cps(&t, 0, 0), [0x2764, 0xFE0F]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: ignored VS16 doesn't mark dirty".
// Dropped: the row staying clean. With mode 2027 off Ghostty stores the
// VS16 on the heart without marking the row dirty; kimbo-vt marks it,
// because the cell's text changed and its renderer redraws dirty rows
// only. What stays: the VS16 is stored and does not widen the cell.
#[test]
fn ignored_vs16_doesnt_mark_dirty() {
    let mut t = term(5, 5);
    graphemes_off(&mut t);
    p(&mut t, 0x2764);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    p(&mut t, 0xFE0F);
    assert_eq!(cps(&t, 0, 0), [0x2764, 0xFE0F]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(xy(&t), (1, 0));
}

// Ghostty: Terminal.zig "Terminal: print invalid VS16 non-grapheme".
#[test]
fn print_invalid_vs16_non_grapheme() {
    let mut t = term(80, 80);
    p(&mut t, 'x' as u32);
    p(&mut t, 0xFE0F);
    assert_eq!(xy(&t), (1, 0));
    assert_eq!(cps(&t, 0, 0), ['x' as u32]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(cp(&t, 1, 0), 0);
}

// Ghostty: Terminal.zig "Terminal: invalid VS16 doesn't mark dirty".
#[test]
fn invalid_vs16_doesnt_mark_dirty() {
    let mut t = term(5, 5);
    graphemes_off(&mut t);
    p(&mut t, 'x' as u32);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    p(&mut t, 0xFE0F);
    assert!(!dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: variation selectors apply to preceding codepoint".
#[test]
fn variation_selectors_apply_to_preceding_codepoint() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    for c in [0x1F3F4, 0x200D, 0x2620, 0xFE0F] {
        p(&mut t, c);
    }
    assert_eq!(cp(&t, 0, 0), 0x1F3F4);
    assert_eq!(grapheme(&t, 0, 0), [0x200D, 0x2620, 0xFE0F]);
}

// Ghostty: Terminal.zig "Terminal: print multicodepoint grapheme, mode 2027".
#[test]
fn print_multicodepoint_grapheme_mode_2027() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    for c in [0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467] {
        p(&mut t, c);
    }
    assert_eq!(xy(&t), (2, 0));
    assert!(dirty(&t, 0));
    assert_eq!(cp(&t, 0, 0), 0x1F468);
    assert_eq!(grapheme(&t, 0, 0).len(), 4);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(cp(&t, 1, 0), 0);
    assert!(!has_grapheme(&t, 1, 0));
    assert_eq!(wide(&t, 1, 0), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: keypad sequence VS15".
#[test]
fn keypad_sequence_vs15() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    p(&mut t, 0x23);
    p(&mut t, 0xFE0E);
    assert_eq!(xy(&t), (1, 0));
    assert!(dirty(&t, 0));
    assert_eq!(cp(&t, 0, 0), 0x23);
    assert!(has_grapheme(&t, 0, 0));
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: keypad sequence VS16".
#[test]
fn keypad_sequence_vs16() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    p(&mut t, 0x23);
    p(&mut t, 0xFE0F);
    assert_eq!(xy(&t), (2, 0));
    assert!(dirty(&t, 0));
    assert_eq!(cp(&t, 0, 0), 0x23);
    assert!(has_grapheme(&t, 0, 0));
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
}

// Ghostty: Terminal.zig "Terminal: Fitzpatrick skin tone next valid base".
#[test]
fn fitzpatrick_skin_tone_next_valid_base() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    p(&mut t, 0x1F44B);
    p(&mut t, 0x1F3FF);
    assert_eq!(xy(&t), (2, 0));
    assert!(dirty(&t, 0));
    assert_eq!(cp(&t, 0, 0), 0x1F44B);
    assert!(has_grapheme(&t, 0, 0));
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
}

// Ghostty: Terminal.zig "Terminal: Fitzpatrick skin tone widens a narrow base like VS16".
#[test]
fn fitzpatrick_skin_tone_widens_a_narrow_base_like_vs16() {
    let bases = [
        0x261D, 0x26F9, 0x270C, 0x270D, 0x1F3CB, 0x1F3CC, 0x1F574, 0x1F575, 0x1F590,
    ];
    // (x, wraparound, base_x, base_y, wide, cursor_x, cursor_y, pending)
    let cases = [
        (0, true, 0, 0, true, 2, 0, false),
        (0, false, 0, 0, true, 2, 0, false),
        (1, true, 1, 0, true, 2, 0, true),
        (1, false, 1, 0, true, 2, 0, true),
        (2, true, 0, 1, true, 2, 1, false),
        (2, false, 2, 0, false, 2, 0, true),
    ];
    let seconds = [0xFE0F, 0x1F3FB, 0x1F3FC, 0x1F3FD, 0x1F3FE, 0x1F3FF];
    for (x, wrap, base_x, base_y, is_wide, cx, cy, pend) in cases {
        for base in bases {
            for second in seconds {
                let mut t = term(3, 5);
                graphemes_on(&mut t);
                wraparound(&mut t, wrap);
                pos(&mut t, 1, x + 1);
                p(&mut t, base);
                p(&mut t, second);
                let what = format!("x={x} wrap={wrap} {base:x} {second:x}");
                assert_eq!(xy(&t), (cx, cy), "{what}");
                assert_eq!(pending(&t), pend, "{what}");
                assert_eq!(cp(&t, base_x, base_y), base, "{what}");
                if is_wide {
                    assert_eq!(wide(&t, base_x, base_y), Wide::Wide, "{what}");
                    assert_eq!(grapheme(&t, base_x, base_y), [second], "{what}");
                    assert_eq!(wide(&t, base_x + 1, base_y), Wide::SpacerTail, "{what}");
                    if base_y == 1 {
                        assert_eq!(wide(&t, 2, 0), Wide::SpacerHead, "{what}");
                    }
                } else {
                    assert_eq!(wide(&t, base_x, base_y), Wide::Narrow, "{what}");
                    assert!(!has_grapheme(&t, base_x, base_y), "{what}");
                }
            }
        }
    }
}

// Ghostty: Terminal.zig "Terminal: Fitzpatrick skin tone next to non-base".
#[test]
fn fitzpatrick_skin_tone_next_to_non_base() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    p(&mut t, 0x22);
    p(&mut t, 0x1F3FF);
    p(&mut t, 0x22);
    assert_eq!(xy(&t), (4, 0));
    assert!(dirty(&t, 0));
    assert_eq!(cps(&t, 0, 0), [0x22]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(cps(&t, 1, 0), [0x1F3FF]);
    assert_eq!(wide(&t, 1, 0), Wide::Wide);
    assert_eq!(cps(&t, 3, 0), [0x22]);
    assert_eq!(wide(&t, 3, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: multicodepoint grapheme marks dirty on every codepoint".
#[test]
fn multicodepoint_grapheme_marks_dirty_on_every_codepoint() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    for c in [0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467] {
        p(&mut t, c);
        assert!(dirty(&t, 0), "{c:x}");
        clear_dirty(&mut t);
    }
    assert_eq!(xy(&t), (2, 0));
}

// Ghostty: Terminal.zig "Terminal: VS15 to make narrow character".
#[test]
fn vs15_to_make_narrow_character() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    p(&mut t, 0x2614);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    assert_eq!(xy(&t), (2, 0));
    p(&mut t, 0xFE0E);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    assert_eq!(xy(&t), (1, 0));
    assert_eq!(plain(&t), "☔︎");
    assert_eq!(cps(&t, 0, 0), [0x2614, 0xFE0E]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: VS15 on already narrow emoji".
#[test]
fn vs15_on_already_narrow_emoji() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    p(&mut t, 0x26C8);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    p(&mut t, 0xFE0E);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    assert_eq!(xy(&t), (1, 0));
    assert_eq!(plain(&t), "⛈︎");
    assert_eq!(cps(&t, 0, 0), [0x26C8, 0xFE0E]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: print invalid VS15 following emoji is wide".
#[test]
fn print_invalid_vs15_following_emoji_is_wide() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    p(&mut t, 0x1F9E0);
    p(&mut t, 0xFE0E);
    assert_eq!(xy(&t), (2, 0));
    assert_eq!(cps(&t, 0, 0), [0x1F9E0]);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(cp(&t, 1, 0), 0);
    assert_eq!(wide(&t, 1, 0), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: print invalid VS15 in emoji ZWJ sequence".
#[test]
fn print_invalid_vs15_in_emoji_zwj_sequence() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    for c in [0x1F469, 0xFE0E, 0x200D, 0x1F466] {
        p(&mut t, c);
    }
    assert_eq!(xy(&t), (2, 0));
    assert_eq!(cp(&t, 0, 0), 0x1F469);
    assert_eq!(grapheme(&t, 0, 0), [0x200D, 0x1F466]);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(cp(&t, 1, 0), 0);
    assert_eq!(wide(&t, 1, 0), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: VS15 to make narrow character with pending wrap".
#[test]
fn vs15_to_make_narrow_character_with_pending_wrap() {
    let mut t = term(4, 5);
    graphemes_on(&mut t);
    assert!(t.core.modes.get(Mode::Wraparound));
    p(&mut t, 0x1F34B);
    p(&mut t, 0x2614);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    assert_eq!(xy(&t), (3, 0));
    assert!(pending(&t));
    p(&mut t, 0xFE0E);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    assert_eq!(xy(&t), (3, 0));
    assert!(!pending(&t));
    assert_eq!(plain(&t), "🍋☔︎");
    assert_eq!(cps(&t, 2, 0), [0x2614, 0xFE0E]);
    assert_eq!(wide(&t, 2, 0), Wide::Narrow);
    assert_eq!(cp(&t, 0, 0), 0x1F34B);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(cp(&t, 1, 0), 0);
    assert_eq!(wide(&t, 1, 0), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: VS15 narrows wide cell under cursor with wraparound disabled".
#[test]
fn vs15_narrows_wide_cell_under_cursor_with_wraparound_disabled() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    wraparound(&mut t, false);
    pos(&mut t, 1, 4);
    p(&mut t, 0x2614);
    lr(&mut t, 1, 4);
    pos(&mut t, 1, 4);
    p(&mut t, 0xFE0E);
    assert_eq!(xy(&t).0, 3);
    assert!(!pending(&t));
    assert_eq!(wide(&t, 3, 0), Wide::Narrow);
    assert!(has_grapheme(&t, 3, 0));
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: VS15 narrows wide cell under restored pending cursor".
#[test]
fn vs15_narrows_wide_cell_under_restored_pending_cursor() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    lr(&mut t, 1, 4);
    pos(&mut t, 1, 4);
    p(&mut t, 'X' as u32);
    assert!(pending(&t));
    t.feed(b"\x1b7");
    lr(&mut t, 1, 5);
    pos(&mut t, 1, 4);
    p(&mut t, 0x2614);
    t.feed(b"\x1b8");
    assert!(pending(&t));
    p(&mut t, 0xFE0E);
    assert_eq!(xy(&t).0, 4);
    assert!(!pending(&t));
    assert_eq!(wide(&t, 3, 0), Wide::Narrow);
    assert!(has_grapheme(&t, 3, 0));
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: VS16 to make wide character on next line".
#[test]
fn vs16_to_make_wide_character_on_next_line() {
    let mut t = term(3, 5);
    graphemes_on(&mut t);
    t.feed(b"\x1b[2C");
    p(&mut t, '#' as u32);
    assert_eq!(xy(&t).0, 2);
    assert!(pending(&t));
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    p(&mut t, 0xFE0F);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    assert_eq!(xy(&t), (2, 1));
    assert!(!pending(&t));
    assert_eq!(cp(&t, 2, 0), 0);
    assert!(!has_grapheme(&t, 2, 0));
    assert_eq!(wide(&t, 2, 0), Wide::SpacerHead);
    assert_eq!(cp(&t, 0, 1), '#' as u32);
    assert_eq!(grapheme(&t, 0, 1), [0xFE0F]);
    assert_eq!(wide(&t, 0, 1), Wide::Wide);
    assert_eq!(cp(&t, 1, 1), 0);
    assert!(!has_grapheme(&t, 1, 1));
    assert_eq!(wide(&t, 1, 1), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: grapheme transfer when widening wraps to the next line".
#[test]
fn grapheme_transfer_when_widening_wraps_to_the_next_line() {
    let mut t = term(3, 5);
    graphemes_on(&mut t);
    t.feed(b"\x1b[2C");
    p(&mut t, 0x263A);
    p(&mut t, 0x200D);
    p(&mut t, 0x2764);
    assert_eq!(wide(&t, 2, 0), Wide::SpacerHead);
    assert!(wrapped(&t, 0));
    assert_eq!(cp(&t, 0, 1), 0x263A);
    assert_eq!(wide(&t, 0, 1), Wide::Wide);
    assert_eq!(grapheme(&t, 0, 1), [0x200D, 0x2764]);
    assert_eq!(wide(&t, 1, 1), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: grapheme transfer when widening wraps below the scroll region".
#[test]
fn grapheme_transfer_when_widening_wraps_below_the_scroll_region() {
    let mut t = term(3, 3);
    graphemes_on(&mut t);
    tb(&mut t, 1, 2);
    pos(&mut t, 3, 3);
    p(&mut t, 0x2764);
    p(&mut t, 0x200D);
    p(&mut t, 0x1F44D);
    assert_eq!(cp(&t, 0, 2), 0x2764);
    assert_eq!(grapheme(&t, 0, 2), [0x200D, 0x1F44D]);
}

// Ghostty: Terminal.zig "Terminal: grapheme transfer when widening scrolls a single row".
#[test]
fn grapheme_transfer_when_widening_scrolls_a_single_row() {
    for alternate in [false, true] {
        for margins in [false, true] {
            let mut t = term(5, 1);
            graphemes_on(&mut t);
            if alternate {
                t.feed(b"\x1b[?1047h");
            }
            pos(&mut t, 1, 5);
            p(&mut t, 'a' as u32);
            p(&mut t, 0x0301);
            t.feed(b"\x1bD");
            if margins {
                lr(&mut t, 3, 0);
            }
            pos(&mut t, 1, 5);
            p(&mut t, 0x2764);
            p(&mut t, 0x200D);
            p(&mut t, 0x1F44D);
            let x = if margins { 2 } else { 0 };
            let what = format!("alternate={alternate} margins={margins}");
            assert_eq!(cp(&t, x, 0), 0x2764, "{what}");
            assert_eq!(grapheme(&t, x, 0), [0x200D, 0x1F44D], "{what}");
            if !alternate {
                let d = t.dump();
                assert_eq!(d.scrollback[0].cells[4].text, "a\u{301}", "{what}");
            }
        }
    }
}

// Ghostty: Terminal.zig "Terminal: VS16 to make wide character with pending wrap".
#[test]
fn vs16_to_make_wide_character_with_pending_wrap() {
    let mut t = term(3, 5);
    graphemes_on(&mut t);
    t.feed(b"\x1b[1C");
    p(&mut t, '#' as u32);
    assert_eq!(xy(&t).0, 2);
    assert!(!pending(&t));
    p(&mut t, 0xFE0F);
    assert_eq!(xy(&t), (2, 0));
    assert!(pending(&t));
    assert_eq!(cp(&t, 1, 0), '#' as u32);
    assert_eq!(grapheme(&t, 1, 0), [0xFE0F]);
    assert_eq!(wide(&t, 1, 0), Wide::Wide);
    assert_eq!(cp(&t, 2, 0), 0);
    assert!(!has_grapheme(&t, 2, 0));
    assert_eq!(wide(&t, 2, 0), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: VS16 to make wide character with mode 2027".
#[test]
fn vs16_to_make_wide_character_with_mode_2027() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    p(&mut t, 0x2764);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    p(&mut t, 0xFE0F);
    assert!(dirty(&t, 0));
    assert_eq!(plain(&t), "❤️");
    assert_eq!(cps(&t, 0, 0), [0x2764, 0xFE0F]);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
}

// Ghostty: Terminal.zig "Terminal: VS16 repeated with mode 2027".
#[test]
fn vs16_repeated_with_mode_2027() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    for c in [0x2764, 0xFE0F, 0x2764, 0xFE0F] {
        p(&mut t, c);
    }
    assert!(dirty(&t, 0));
    assert_eq!(plain(&t), "❤️❤️");
    assert_eq!(cps(&t, 0, 0), [0x2764, 0xFE0F]);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(cps(&t, 2, 0), [0x2764, 0xFE0F]);
    assert_eq!(wide(&t, 2, 0), Wide::Wide);
}

// Ghostty: Terminal.zig "Terminal: print invalid VS16 grapheme".
#[test]
fn print_invalid_vs16_grapheme() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    p(&mut t, 'x' as u32);
    p(&mut t, 0xFE0F);
    assert_eq!(xy(&t), (1, 0));
    assert_eq!(cps(&t, 0, 0), ['x' as u32]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(cp(&t, 1, 0), 0);
    assert_eq!(wide(&t, 1, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: print invalid VS16 with second char".
#[test]
fn print_invalid_vs16_with_second_char() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    p(&mut t, 'x' as u32);
    p(&mut t, 0xFE0F);
    p(&mut t, 'y' as u32);
    assert_eq!(xy(&t), (2, 0));
    assert_eq!(cps(&t, 0, 0), ['x' as u32]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(cps(&t, 1, 0), ['y' as u32]);
    assert_eq!(wide(&t, 1, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: print grapheme ò (o with nonspacing mark) should be narrow".
#[test]
fn print_grapheme_o_with_nonspacing_mark_should_be_narrow() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    p(&mut t, 'o' as u32);
    p(&mut t, 0x0300);
    assert_eq!(xy(&t), (1, 0));
    assert_eq!(cp(&t, 0, 0), 'o' as u32);
    assert_eq!(grapheme(&t, 0, 0), [0x0300]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: print Devanagari grapheme should be wide".
#[test]
fn print_devanagari_grapheme_should_be_wide() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    for c in [0x0915, 0x094D, 0x200D, 0x0937] {
        p(&mut t, c);
    }
    assert_eq!(xy(&t), (2, 0));
    assert_eq!(cp(&t, 0, 0), 0x0915);
    assert_eq!(grapheme(&t, 0, 0), [0x094D, 0x200D, 0x0937]);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(wide(&t, 1, 0), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: print Devanagari grapheme should be wide on next line".
#[test]
fn print_devanagari_grapheme_should_be_wide_on_next_line() {
    let mut t = term(3, 5);
    graphemes_on(&mut t);
    t.feed(b"\x1b[2C");
    for c in [0x0915, 0x094D, 0x200D] {
        p(&mut t, c);
    }
    assert_eq!(xy(&t).0, 2);
    assert!(pending(&t));
    p(&mut t, 0x0937);
    assert_eq!(xy(&t), (2, 1));
    assert!(!pending(&t));
    assert_eq!(cp(&t, 2, 0), 0);
    assert!(!has_grapheme(&t, 2, 0));
    assert_eq!(wide(&t, 2, 0), Wide::SpacerHead);
    assert_eq!(cp(&t, 0, 1), 0x0915);
    assert_eq!(grapheme(&t, 0, 1), [0x094D, 0x200D, 0x0937]);
    assert_eq!(wide(&t, 0, 1), Wide::Wide);
    assert_eq!(wide(&t, 1, 1), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: print Devanagari grapheme should be wide on next page".
// The page boundary is ROWS_PER_PAGE rows here (Ghostty's is a byte size).
#[test]
fn print_devanagari_grapheme_should_be_wide_on_next_page() {
    let (cols, rows) = (80u16, 24u16);
    let mut t = term(cols, rows);
    graphemes_on(&mut t);
    t.feed(format!("\x1b[{}B", rows - 1).as_bytes());
    // Scroll until the bottom row is the first row of the second page.
    let scrolls = crate::storage::page::ROWS_PER_PAGE - usize::from(rows);
    for _ in 0..scrolls {
        t.feed(b"\x1bD");
    }
    t.feed(format!("\x1b[{}C", cols - 1).as_bytes());
    assert_eq!(xy(&t), (cols - 1, rows - 1));
    for c in [0x0915, 0x094D, 0x200D] {
        p(&mut t, c);
    }
    assert_eq!(xy(&t).0, cols - 1);
    assert!(pending(&t));
    p(&mut t, 0x0937);
    assert_eq!(xy(&t), (2, rows - 1));
    assert!(!pending(&t));
    assert_eq!(cp(&t, cols - 1, rows - 2), 0);
    assert!(!has_grapheme(&t, cols - 1, rows - 2));
    assert_eq!(wide(&t, cols - 1, rows - 2), Wide::SpacerHead);
    assert_eq!(cp(&t, 0, rows - 1), 0x0915);
    assert_eq!(grapheme(&t, 0, rows - 1), [0x094D, 0x200D, 0x0937]);
    assert_eq!(wide(&t, 0, rows - 1), Wide::Wide);
    assert_eq!(wide(&t, 1, rows - 1), Wide::SpacerTail);
}

/// Ghostty's `plainStringUnwrapped`: soft-wrapped rows joined without a
/// line break.
fn unwrapped(t: &Terminal) -> String {
    let d = t.dump();
    let mut out = String::new();
    for row in &d.active {
        if row.soft_wrapped {
            for cell in row.cells.iter().filter(|c| c.width > 0) {
                out.push_str(if cell.text.is_empty() {
                    " "
                } else {
                    &cell.text
                });
            }
        } else {
            out.push_str(&row.text());
            out.push('\n');
        }
    }
    out.trim_end_matches('\n').to_string()
}

// Ghostty: Terminal.zig "Terminal: print invalid VS16 with second char (combining)".
#[test]
fn print_invalid_vs16_with_second_char_combining() {
    let mut t = term(80, 80);
    graphemes_on(&mut t);
    p(&mut t, 'n' as u32);
    p(&mut t, 0xFE0F);
    p(&mut t, 0x0303);
    assert_eq!(xy(&t), (1, 0));
    assert_eq!(cps(&t, 0, 0), ['n' as u32, 0x0303]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(cp(&t, 1, 0), 0);
    assert_eq!(wide(&t, 1, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: overwrite grapheme should clear grapheme data".
#[test]
fn overwrite_grapheme_should_clear_grapheme_data() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    p(&mut t, 0x26C8);
    p(&mut t, 0xFE0E);
    assert!(dirty(&t, 0));
    clear_dirty(&mut t);
    pos(&mut t, 1, 1);
    p(&mut t, 'A' as u32);
    assert!(dirty(&t, 0));
    assert_eq!(plain(&t), "A");
    assert_eq!(cps(&t, 0, 0), ['A' as u32]);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: overwrite multicodepoint grapheme clears grapheme data".
#[test]
fn overwrite_multicodepoint_grapheme_clears_grapheme_data() {
    let mut t = term(10, 10);
    graphemes_on(&mut t);
    for c in [0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467] {
        p(&mut t, c);
    }
    assert_eq!(xy(&t), (2, 0));
    assert_eq!(graphemes_in_use(&t), 1);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    p(&mut t, 'X' as u32);
    assert!(dirty(&t, 0));
    assert_eq!(xy(&t), (1, 0));
    assert_eq!(graphemes_in_use(&t), 0);
    assert_eq!(plain(&t), "X");
}

// Ghostty: Terminal.zig "Terminal: overwrite multicodepoint grapheme tail clears grapheme data".
#[test]
fn overwrite_multicodepoint_grapheme_tail_clears_grapheme_data() {
    let mut t = term(10, 10);
    graphemes_on(&mut t);
    for c in [0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467] {
        p(&mut t, c);
    }
    assert_eq!(xy(&t), (2, 0));
    assert_eq!(graphemes_in_use(&t), 1);
    pos(&mut t, 1, 2);
    p(&mut t, 'X' as u32);
    assert_eq!(plain(&t), " X");
    assert_eq!(xy(&t), (2, 0));
    assert_eq!(graphemes_in_use(&t), 0);
}

// Ghostty: Terminal.zig "Terminal: print breaks valid grapheme cluster with Prepend + ASCII for speed".
#[test]
fn print_breaks_valid_grapheme_cluster_with_prepend_and_ascii_for_speed() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    p(&mut t, '_' as u32);
    p(&mut t, 0x0600);
    p(&mut t, '1' as u32);
    assert_eq!(xy(&t), (3, 0));
    assert_eq!(cps(&t, 1, 0), [0x0600]);
    assert_eq!(wide(&t, 1, 0), Wide::Narrow);
    assert_eq!(cps(&t, 2, 0), ['1' as u32]);
    assert_eq!(wide(&t, 2, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: print single shift is used up by a combining character".
#[test]
fn print_single_shift_is_used_up_by_a_combining_character() {
    for cluster in [false, true] {
        let mut t = term(10, 2);
        if cluster {
            graphemes_on(&mut t);
        } else {
            graphemes_off(&mut t);
        }
        // G2 is British; SS2 single-shifts it into GL for one character.
        t.feed(b"\x1b*A");
        p(&mut t, '#' as u32);
        t.feed(b"\x1bN");
        p(&mut t, 0x0301);
        assert_eq!(
            t.core.screen.charset.single_shift, None,
            "cluster={cluster}"
        );
        p(&mut t, '#' as u32);
        assert_eq!(xy(&t).0, 2);
        assert_eq!(cp(&t, 1, 0), '#' as u32, "cluster={cluster}");
    }
}

// Ghostty: Terminal.zig "Terminal: VS16 moving a character to the next line keeps it unmapped".
#[test]
fn vs16_moving_a_character_to_the_next_line_keeps_it_unmapped() {
    let mut t = term(3, 5);
    graphemes_on(&mut t);
    t.feed(b"\x1b[2C");
    p(&mut t, '#' as u32);
    t.feed(b"\x1b(A");
    p(&mut t, 0xFE0F);
    assert_eq!(cp(&t, 0, 1), '#' as u32);
    assert_eq!(wide(&t, 0, 1), Wide::Wide);
}

// Ghostty: Terminal.zig "Terminal: print wide codepoint in a charset prints it unmapped".
#[test]
fn print_wide_codepoint_in_a_charset_prints_it_unmapped() {
    let mut t = term(10, 2);
    t.feed(b"\x1b(0");
    p(&mut t, '`' as u32);
    p(&mut t, 0x1F600);
    p(&mut t, 'a' as u32);
    assert_eq!(xy(&t).0, 4);
    assert_eq!(cp(&t, 1, 0), 0x1F600);
    assert_eq!(wide(&t, 1, 0), Wide::Wide);
    assert_eq!(plain(&t), "◆😀▒");
}

// Ghostty: Terminal.zig "Terminal: disabled wraparound with wide char and one space".
#[test]
fn disabled_wraparound_with_wide_char_and_one_space() {
    let mut t = term(5, 5);
    wraparound(&mut t, false);
    ps(&mut t, "AAAA");
    clear_dirty(&mut t);
    p(&mut t, 0x1F6A8);
    assert_eq!(xy(&t), (4, 0));
    assert_eq!(plain(&t), "AAAA");
    assert_eq!(cp(&t, 4, 0), 0);
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
    assert!(!dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: disabled wraparound with wide char and no space".
#[test]
fn disabled_wraparound_with_wide_char_and_no_space() {
    let mut t = term(5, 5);
    wraparound(&mut t, false);
    ps(&mut t, "AAAAA");
    clear_dirty(&mut t);
    p(&mut t, 0x1F6A8);
    assert_eq!(xy(&t), (4, 0));
    assert_eq!(plain(&t), "AAAAA");
    assert_eq!(cp(&t, 4, 0), 'A' as u32);
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
    assert!(!dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: disabled wraparound with wide grapheme and half space".
#[test]
fn disabled_wraparound_with_wide_grapheme_and_half_space() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    wraparound(&mut t, false);
    ps(&mut t, "AAAA");
    p(&mut t, 0x2764);
    clear_dirty(&mut t);
    p(&mut t, 0xFE0F);
    assert_eq!(xy(&t), (4, 0));
    assert_eq!(plain(&t), "AAAA❤");
    assert_eq!(cp(&t, 4, 0), 0x2764);
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
    assert!(!dirty(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: print wide after pending wrap from outside right margin".
#[test]
fn print_wide_after_pending_wrap_from_outside_right_margin() {
    let mut t = term(5, 3);
    lr(&mut t, 1, 2);
    pos(&mut t, 1, 4);
    p(&mut t, ' ' as u32);
    p(&mut t, ' ' as u32);
    assert_eq!(xy(&t).0, 4);
    assert!(pending(&t));
    p(&mut t, 0x1F1E6);
    assert_eq!(xy(&t), (1, 1));
    assert!(pending(&t));
    p(&mut t, 'X' as u32);
    assert_eq!(xy(&t), (1, 2));
    // Ghostty's text keeps the two printed spaces on row 0 ("     ");
    // kimbo-vt's dump text trims trailing spaces.
    assert_eq!(plain(&t), "\n\u{1F1E6}\nX");
}

// Ghostty: Terminal.zig "Terminal: print wide wrapping from outside right margin lands on margin".
#[test]
fn print_wide_wrapping_from_outside_right_margin_lands_on_margin() {
    let mut t = term(5, 3);
    lr(&mut t, 1, 2);
    pos(&mut t, 1, 5);
    p(&mut t, 0x1F1E6);
    assert_eq!(xy(&t), (1, 1));
    assert!(pending(&t));
    assert_eq!(wide(&t, 4, 0), Wide::SpacerHead);
    assert!(wrapped(&t, 0));
}

// Ghostty: Terminal.zig "Terminal: print grapheme widened at outside right margin wraps onto margin".
#[test]
fn print_grapheme_widened_at_outside_right_margin_wraps_onto_margin() {
    let mut t = term(5, 3);
    graphemes_on(&mut t);
    lr(&mut t, 1, 2);
    pos(&mut t, 1, 5);
    p(&mut t, 0x261D);
    assert!(pending(&t));
    p(&mut t, 0xFE0F);
    assert_eq!(xy(&t), (1, 1));
    assert!(pending(&t));
    assert_eq!(cp(&t, 0, 1), 0x261D);
    assert_eq!(wide(&t, 0, 1), Wide::Wide);
}

// Ghostty: Terminal.zig "Terminal: print wide char at right margin does not create spacer head".
#[test]
fn print_wide_char_at_right_margin_does_not_create_spacer_head() {
    let mut t = term(10, 10);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 5);
    clear_dirty(&mut t);
    p(&mut t, 0x1F600);
    assert_eq!(xy(&t), (4, 1));
    assert!(dirty(&t, 0));
    assert!(dirty(&t, 1));
    assert_eq!(cp(&t, 4, 0), 0);
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
    assert!(!wrapped(&t, 0));
    assert_eq!(cp(&t, 2, 1), 0x1F600);
    assert_eq!(wide(&t, 2, 1), Wide::Wide);
    assert_eq!(wide(&t, 3, 1), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: insertLines multi-codepoint graphemes".
#[test]
fn insert_lines_multi_codepoint_graphemes() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    ps(&mut t, "ABC\n");
    for c in [0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467] {
        p(&mut t, c);
    }
    ps(&mut t, "\nGHI");
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[L");
    assert_eq!(plain(&t), "ABC\n\n👨‍👩‍👧\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseChars wide character".
#[test]
fn erase_chars_wide_character() {
    let mut t = term(5, 5);
    p(&mut t, '橋' as u32);
    ps(&mut t, "BC");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[1X");
    p(&mut t, 'X' as u32);
    assert_eq!(plain(&t), "X BC");
}

// Ghostty: Terminal.zig "Terminal: eraseChars wide char boundary conditions".
#[test]
fn erase_chars_wide_char_boundary_conditions() {
    let mut t = term(8, 1);
    ps(&mut t, "😀a😀b😀");
    assert_eq!(plain(&t), "😀a😀b😀");
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[3X");
    assert_eq!(plain(&t), "     b😀");
}

// Ghostty: Terminal.zig "Terminal: eraseChars wide char splits proper cell boundaries".
#[test]
fn erase_chars_wide_char_splits_proper_cell_boundaries() {
    let mut t = term(30, 1);
    ps(&mut t, "x食べて下さい");
    assert_eq!(plain(&t), "x食べて下さい");
    pos(&mut t, 1, 6);
    t.feed(b"\x1b[4X");
    assert_eq!(plain(&t), "x食べ    さい");
}

// Ghostty: Terminal.zig "Terminal: eraseChars wide char wrap boundary conditions".
#[test]
fn erase_chars_wide_char_wrap_boundary_conditions() {
    let mut t = term(8, 3);
    ps(&mut t, ".......😀abcde😀......");
    assert_eq!(plain(&t), ".......\n😀abcde\n😀......");
    assert_eq!(unwrapped(&t), ".......😀abcde😀......");
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[3X");
    assert_eq!(plain(&t), ".......\n    cde\n😀......");
    assert_eq!(unwrapped(&t), ".......     cde\n😀......");
}

// Ghostty: Terminal.zig "Terminal: eraseChars clearing wrapped wide char marks spacer head row dirty".
#[test]
fn erase_chars_clearing_wrapped_wide_char_marks_spacer_head_row_dirty() {
    let mut t = term(5, 3);
    ps(&mut t, "ABCD字");
    assert_eq!(wide(&t, 4, 0), Wide::SpacerHead);
    assert!(wrapped(&t, 0));
    pos(&mut t, 2, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1X");
    assert!(dirty(&t, 0));
    assert!(dirty(&t, 1));
    assert!(!dirty(&t, 2));
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
}

fn family(t: &mut Terminal) {
    for c in [0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467] {
        p(t, c);
    }
}

// Ghostty: Terminal.zig "Terminal: insertBlanks split multi-cell character".
#[test]
fn insert_blanks_split_multi_cell_character() {
    let mut t = term(5, 10);
    ps(&mut t, "123");
    p(&mut t, '橋' as u32);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1@");
    assert!(dirty(&t, 0));
    assert_eq!(plain(&t), " 123");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks deleting graphemes".
#[test]
fn insert_blanks_deleting_graphemes() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    ps(&mut t, "ABC");
    family(&mut t);
    assert_eq!(graphemes_in_use(&t), 1);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[4@");
    assert!(dirty(&t, 0));
    assert_eq!(plain(&t), "    A");
    assert_eq!(graphemes_in_use(&t), 0);
}

// Ghostty: Terminal.zig "Terminal: insertBlanks shift graphemes".
#[test]
fn insert_blanks_shift_graphemes() {
    let mut t = term(5, 5);
    graphemes_on(&mut t);
    ps(&mut t, "A");
    family(&mut t);
    assert_eq!(graphemes_in_use(&t), 1);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1@");
    assert!(dirty(&t, 0));
    assert_eq!(plain(&t), " A👨‍👩‍👧");
    assert_eq!(graphemes_in_use(&t), 1);
}

// Ghostty: Terminal.zig "Terminal: insertBlanks split multi-cell character from tail".
#[test]
fn insert_blanks_split_multi_cell_character_from_tail() {
    let mut t = term(5, 10);
    ps(&mut t, "橋123");
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[1@");
    assert_eq!(plain(&t), "   12");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks wide char straddling right margin".
#[test]
fn insert_blanks_wide_char_straddling_right_margin() {
    let mut t = term(10, 5);
    pos(&mut t, 1, 1);
    ps(&mut t, "ABCD");
    p(&mut t, '橋' as u32);
    lr(&mut t, 1, 5);
    pos(&mut t, 1, 3);
    t.feed(b"\x1b[1@");
    assert_eq!(plain(&t), "AB CD");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks wide char spacer_tail orphaned beyond right margin".
#[test]
fn insert_blanks_wide_char_spacer_tail_orphaned_beyond_right_margin() {
    let mut t = term(10, 5);
    for _ in 0..5 {
        p(&mut t, 0x4E2D);
    }
    lr(&mut t, 1, 9);
    p(&mut t, 'a' as u32);
    t.feed(b"\x1b[8@");
    assert_eq!(plain(&t), "a");
}

// Ghostty: Terminal.zig "Terminal: insert mode with wide characters".
#[test]
fn insert_mode_with_wide_characters() {
    let mut t = term(5, 2);
    ps(&mut t, "hello");
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[4h");
    p(&mut t, 0x1F600);
    assert_eq!(plain(&t), "h😀el");
}

// Ghostty: Terminal.zig "Terminal: insert mode with wide characters at end".
#[test]
fn insert_mode_with_wide_characters_at_end() {
    let mut t = term(5, 2);
    ps(&mut t, "well");
    t.feed(b"\x1b[4h");
    p(&mut t, 0x1F600);
    assert_eq!(plain(&t), "well\n😀");
}

// Ghostty: Terminal.zig "Terminal: insert mode pushing off wide character".
#[test]
fn insert_mode_pushing_off_wide_character() {
    let mut t = term(5, 2);
    ps(&mut t, "123");
    p(&mut t, 0x1F600);
    t.feed(b"\x1b[4h");
    pos(&mut t, 1, 1);
    p(&mut t, 'X' as u32);
    assert_eq!(plain(&t), "X123");
}

// Ghostty: Terminal.zig "Terminal: deleteChars split wide character from spacer tail".
#[test]
fn delete_chars_split_wide_character_from_spacer_tail() {
    let mut t = term(6, 10);
    ps(&mut t, "A橋123");
    pos(&mut t, 1, 3);
    t.feed(b"\x1b[1P");
    assert_eq!(plain(&t), "A 123");
}

// Ghostty: Terminal.zig "Terminal: deleteChars split wide character from wide".
#[test]
fn delete_chars_split_wide_character_from_wide() {
    let mut t = term(6, 10);
    ps(&mut t, "橋123");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[1P");
    assert_eq!(cp(&t, 0, 0), 0);
    assert_eq!(wide(&t, 0, 0), Wide::Narrow);
    assert_eq!(cp(&t, 1, 0), '1' as u32);
    assert_eq!(wide(&t, 1, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: deleteChars split wide character from end".
#[test]
fn delete_chars_split_wide_character_from_end() {
    let mut t = term(6, 10);
    ps(&mut t, "A橋123");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[1P");
    assert_eq!(cp(&t, 0, 0), 0x6A4B);
    assert_eq!(wide(&t, 0, 0), Wide::Wide);
    assert_eq!(cp(&t, 1, 0), 0);
    assert_eq!(wide(&t, 1, 0), Wide::SpacerTail);
}

// Ghostty: Terminal.zig "Terminal: deleteChars with a spacer head at the end".
#[test]
fn delete_chars_with_a_spacer_head_at_the_end() {
    let mut t = term(5, 10);
    ps(&mut t, "0123橋123");
    assert_eq!(wide(&t, 4, 0), Wide::SpacerHead);
    assert!(wrapped(&t, 0));
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[1P");
    assert_eq!(cp(&t, 3, 0), 0);
    assert_eq!(wide(&t, 3, 0), Wide::Narrow);
}

// Ghostty: Terminal.zig "Terminal: deleteChars split wide character tail".
#[test]
fn delete_chars_split_wide_character_tail() {
    let mut t = term(5, 5);
    pos(&mut t, 1, 4);
    p(&mut t, 0x6A4B);
    t.feed(b"\r\x1b[4P");
    p(&mut t, '0' as u32);
    assert_eq!(plain(&t), "0");
}

// Ghostty: Terminal.zig "Terminal: deleteChars wide char boundary conditions".
#[test]
fn delete_chars_wide_char_boundary_conditions() {
    let mut t = term(8, 1);
    ps(&mut t, "😀a😀b😀");
    assert_eq!(plain(&t), "😀a😀b😀");
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[3P");
    assert_eq!(plain(&t), "  b😀");
}

// Ghostty: Terminal.zig "Terminal: deleteChars wide char wrap boundary conditions".
#[test]
fn delete_chars_wide_char_wrap_boundary_conditions() {
    let mut t = term(8, 3);
    ps(&mut t, ".......😀abcde😀......");
    assert_eq!(plain(&t), ".......\n😀abcde\n😀......");
    assert_eq!(unwrapped(&t), ".......😀abcde😀......");
    pos(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[3P");
    assert!(dirty(&t, 0));
    assert!(dirty(&t, 1));
    assert!(!dirty(&t, 2));
    assert_eq!(plain(&t), ".......\n cde\n😀......");
    assert_eq!(unwrapped(&t), ".......  cde\n😀......");
}

// Ghostty: Terminal.zig "Terminal: deleteChars wide char across right margin".
#[test]
fn delete_chars_wide_char_across_right_margin() {
    let mut t = term(8, 3);
    ps(&mut t, "123456橋");
    lr(&mut t, 2, 7);
    assert_eq!(plain(&t), "123456橋");
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[1P");
    assert_eq!(plain(&t), "13456");
}

const SPACER_HEAD_TEXT: &str = "AAAAABBBB\u{1F600}CCC";

// Ghostty: Terminal.zig "Terminal: deleteLines wide character spacer head".
#[test]
fn delete_lines_wide_character_spacer_head() {
    let mut t = term(5, 3);
    ps(&mut t, SPACER_HEAD_TEXT);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[M");
    assert_eq!(plain(&t), "BBBB\n\u{1F600}CCC");
    assert_eq!(unwrapped(&t), "BBBB\u{1F600}CCC");
}

// Ghostty: Terminal.zig "Terminal: deleteLines wide character spacer head left scroll margin".
#[test]
fn delete_lines_wide_character_spacer_head_left_scroll_margin() {
    let mut t = term(5, 3);
    ps(&mut t, SPACER_HEAD_TEXT);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 3);
    t.feed(b"\x1b[M");
    assert_eq!(plain(&t), "AABB\nBBCCC\n\u{1F600}");
    assert_eq!(unwrapped(&t), "AABB BBCCC\u{1F600}");
}

// Ghostty: Terminal.zig "Terminal: deleteLines wide character spacer head right scroll margin".
#[test]
fn delete_lines_wide_character_spacer_head_right_scroll_margin() {
    let mut t = term(5, 3);
    ps(&mut t, SPACER_HEAD_TEXT);
    lr(&mut t, 1, 4);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[M");
    assert_eq!(plain(&t), "BBBBA\n\u{1F600}CC\n    C");
    assert_eq!(unwrapped(&t), "BBBBA\u{1F600}CC     C");
}

// Ghostty: Terminal.zig "Terminal: deleteLines wide character spacer head left and right scroll margin".
#[test]
fn delete_lines_wide_character_spacer_head_left_and_right_scroll_margin() {
    let mut t = term(5, 3);
    ps(&mut t, SPACER_HEAD_TEXT);
    lr(&mut t, 3, 4);
    pos(&mut t, 1, 3);
    t.feed(b"\x1b[M");
    assert_eq!(plain(&t), "AABBA\nBBCC\n\u{1F600}  C");
    assert_eq!(unwrapped(&t), "AABBABBCC\u{1F600}  C");
}

// Ghostty: Terminal.zig "Terminal: deleteLines wide character spacer head left (< 2) and right scroll margin".
#[test]
fn delete_lines_wide_character_spacer_head_left_lt_2_and_right_scroll_margin() {
    let mut t = term(5, 3);
    ps(&mut t, SPACER_HEAD_TEXT);
    lr(&mut t, 2, 4);
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[M");
    assert_eq!(plain(&t), "ABBBA\nB CC\n    C");
    assert_eq!(unwrapped(&t), "ABBBAB CC     C");
}

// Ghostty: Terminal.zig "Terminal: deleteLines wide characters split by left/right scroll region boundaries".
#[test]
fn delete_lines_wide_characters_split_by_left_right_scroll_region_boundaries() {
    let mut t = term(5, 2);
    ps(&mut t, "AAAAA\n\u{1F600}B\u{1F600}");
    lr(&mut t, 2, 4);
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[M");
    assert_eq!(plain(&t), "A B A");
}

// Ghostty: Terminal.zig "Terminal: deleteLines wide char at right margin with full clear".
// Ghostty checks only that its page integrity holds; here the wide
// character's tail must not be left behind.
#[test]
fn delete_lines_wide_char_at_right_margin_with_full_clear() {
    let mut t = term(80, 24);
    pos(&mut t, 10, 39);
    p(&mut t, 0x4E2D);
    lr(&mut t, 5, 39);
    t.feed(b"\x1b[24S");
    assert_eq!(wide(&t, 38, 9), Wide::Narrow);
    assert_eq!(wide(&t, 39, 9), Wide::Narrow);
    assert_eq!(cp(&t, 38, 9), 0);
}

// Ghostty: Terminal.zig "Terminal: DECALN resets graphemes with protected mode".
#[test]
fn decaln_resets_graphemes_with_protected_mode() {
    let mut t = term(3, 3);
    t.feed(b"\x1bV");
    graphemes_on(&mut t);
    family(&mut t);
    t.feed(b"\x1b#8");
    assert_eq!(xy(&t), (0, 0));
    assert!(t.core.screen.cursor.protected);
    for y in 0..3 {
        assert!(dirty(&t, y));
    }
    assert_eq!(plain(&t), "EEE\nEEE\nEEE");
    assert_eq!(graphemes_in_use(&t), 0);
}

// Ghostty: Terminal.zig "Terminal: eraseLine right wide character".
#[test]
fn erase_line_right_wide_character() {
    let mut t = term(10, 5);
    ps(&mut t, "AB");
    p(&mut t, '橋' as u32);
    ps(&mut t, "DE");
    pos(&mut t, 1, 4);
    clear_dirty(&mut t);
    t.feed(b"\x1b[K");
    assert!(dirty(&t, 0));
    assert_eq!(plain(&t), "AB");
}

// Ghostty: Terminal.zig "Terminal: eraseLine left wide character".
#[test]
fn erase_line_left_wide_character() {
    let mut t = term(10, 5);
    ps(&mut t, "AB");
    p(&mut t, '橋' as u32);
    ps(&mut t, "DE");
    pos(&mut t, 1, 3);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1K");
    assert!(dirty(&t, 0));
    assert_eq!(plain(&t), "    DE");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay complete then wide char at right edge".
// Ghostty checks its page integrity after each step; here the spacer
// head left by the wrap must be gone after the clear.
#[test]
fn erase_display_complete_then_wide_char_at_right_edge() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[2J");
    pos(&mut t, 1, 5);
    p(&mut t, 0x6F22);
    assert_eq!(wide(&t, 4, 0), Wide::SpacerHead);
    t.feed(b"\x1b[2J");
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
    pos(&mut t, 1, 5);
    p(&mut t, 0x263A);
    p(&mut t, 0xFE0F);
    t.feed(b"\x1b[2J");
    assert_eq!(wide(&t, 4, 0), Wide::Narrow);
    assert_eq!(plain(&t), "");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay below split multi-cell".
#[test]
fn erase_display_below_split_multi_cell() {
    let mut t = term(5, 5);
    ps(&mut t, "AB橋C\nDE橋F\nGH橋I");
    pos(&mut t, 2, 4);
    t.feed(b"\x1b[J");
    assert_eq!(plain(&t), "AB橋C\nDE");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay above split multi-cell".
#[test]
fn erase_display_above_split_multi_cell() {
    let mut t = term(5, 5);
    ps(&mut t, "AB橋C\nDE橋F\nGH橋I");
    pos(&mut t, 2, 3);
    t.feed(b"\x1b[1J");
    assert_eq!(plain(&t), "\n    F\nGH橋I");
}

/// Two terminals are in the same state: cursor (with pending wrap), the
/// last printed character, every active cell (codepoints, width role,
/// protection, and through the dump style and hyperlink) and row wraps.
pub(super) fn assert_same_state(a: &Terminal, b: &Terminal) {
    assert_eq!(xy(a), xy(b), "cursor");
    assert_eq!(pending(a), pending(b), "pending wrap");
    assert_eq!(a.core.previous_char, b.core.previous_char, "previous char");
    let (da, db) = (a.dump(), b.dump());
    assert!(da == db, "{}", da.diff(&db).join("\n"));
    for y in 0..a.core.rows() {
        for x in 0..a.core.cols() {
            let (ca, cb) = (active(a, y).cell(x), active(b, y).cell(x));
            assert_eq!(ca.wide(), cb.wide(), "wide at {x},{y}");
            assert_eq!(ca.protected(), cb.protected(), "protected at {x},{y}");
            assert_eq!(cps(a, x, y), cps(b, x, y), "codepoints at {x},{y}");
            assert_eq!(
                active(a, y).hyperlink(x),
                active(b, y).hyperlink(x),
                "hyperlink at {x},{y}"
            );
        }
    }
}

/// Ghostty's `testPrintSliceSame`: print `cps` one at a time with the
/// full rules into one terminal and as one batch into another.
fn print_slice_same(cols: u16, cluster: bool, right_margin: Option<u16>, col: u16, cps: &[u32]) {
    let chars: Vec<char> = cps.iter().map(|&c| char::from_u32(c).unwrap()).collect();
    let mut t1 = term(cols, 3);
    let mut t2 = term(cols, 3);
    for t in [&mut t1, &mut t2] {
        if cluster {
            graphemes_on(t);
        }
        if let Some(right) = right_margin {
            lr(t, 1, right);
        }
        pos(t, 1, col);
    }
    for &c in &chars {
        t1.core.print_slow(c);
    }
    t2.core.print_chars(&chars);
    assert_same_state(&t1, &t2);
}

// Ghostty: Terminal.zig "Terminal: printSlice wide, space, wide at the right edge".
#[test]
fn print_slice_wide_space_wide_at_the_right_edge() {
    let cps = [0x4E00, ' ' as u32, 0x4E8C, ' ' as u32, 0x4E09];
    for right in [None, Some(5)] {
        for gc in [false, true] {
            for col in 1..7 {
                print_slice_same(7, gc, right, col, &cps);
            }
        }
    }
}

// Ghostty: Terminal.zig "Terminal: printSlice width transition at a pending wrap".
#[test]
fn print_slice_width_transition_at_a_pending_wrap() {
    for right in [None, Some(4)] {
        for gc in [false, true] {
            let a = [
                'a' as u32, 'b' as u32, 'c' as u32, 'd' as u32, 0x4E00, ' ' as u32, 0x4E8C,
            ];
            print_slice_same(4, gc, right, 1, &a);
            print_slice_same(4, gc, right, 1, &[0x4E00, 0x4E8C, 'a' as u32, 0x4E09]);
        }
    }
    let mut t = term(4, 2);
    graphemes_on(&mut t);
    t.core.print_chars(&['a', 'b', 'c', 'd', '\u{4E00}']);
    assert_eq!(plain(&t), "abcd\n\u{4E00}");
    assert_eq!(xy(&t).0, 2);
}

// Ghostty: Terminal.zig "Terminal: printSlice width transition without a grapheme break".
#[test]
fn print_slice_width_transition_without_a_grapheme_break() {
    let inputs: [&[u32]; 4] = [
        &['a' as u32, 0x261D, 0x1F3FB, 'b' as u32],
        &[' ' as u32, 0x4E00, 0x0903, 'b' as u32],
        &['a' as u32, 0x0600, 0x4E00, 'b' as u32],
        &['a' as u32, 0x1F1E6, 0x1F1E7, 'b' as u32],
    ];
    for cps in inputs {
        for gc in [false, true] {
            for col in 1..4 {
                print_slice_same(5, gc, None, col, cps);
            }
        }
    }
}

// Ghostty: Terminal.zig "Terminal: printSlice grapheme cluster inside a run".
#[test]
fn print_slice_grapheme_cluster_inside_a_run() {
    let inputs: [&[u32]; 3] = [
        &[0x4E00, 0x4E8C, 0x1F1E6, 0x1F1E7, 0x4E09],
        &[0x4E00, 0x1F44D, 0x1F3FB, 0x4E8C],
        &['a' as u32, 0x0430, 0x0431, 0x0903, 'b' as u32],
    ];
    for cps in inputs {
        for gc in [false, true] {
            print_slice_same(12, gc, None, 1, cps);
        }
    }
}

// Ghostty: Terminal.zig "Terminal: printSlice styled mixed width onto a new page mid-slice".
// Dropped: the check that the batch crossed onto a new page object (pages
// here are fixed rows and recycled, not grown by bytes); the rows printed
// across the page boundary are compared instead.
#[test]
fn print_slice_styled_mixed_width_onto_a_new_page_mid_slice() {
    let cols = 200u16;
    let cps: Vec<char> = (0..usize::from(cols) * 4 + 7)
        .map(|i| {
            if i % 3 == 2 {
                ' '
            } else {
                char::from_u32(0x4E00 + (i % 512) as u32).unwrap()
            }
        })
        .collect();
    let setup = |t: &mut Terminal| {
        for sgr in ["3", "2", "4"] {
            t.feed(format!("\x1b[{sgr}my\x1b[0m").as_bytes());
        }
        t.feed(b"\x1b[1m\x1b[3;1H");
        // Down to the last row of the first page.
        for _ in 0..crate::storage::page::ROWS_PER_PAGE - 4 {
            t.feed(b"\n");
        }
    };
    let mut t1 = term(cols, 3);
    let mut t2 = term(cols, 3);
    setup(&mut t1);
    setup(&mut t2);
    for &c in &cps {
        t1.core.print_slow(c);
    }
    t2.core.print_chars(&cps);
    assert_same_state(&t1, &t2);
    let (d1, d2) = (t1.dump(), t2.dump());
    assert_eq!(d1.scrollback, d2.scrollback);
    assert!(d2.active.iter().flat_map(|r| &r.cells).any(|c| c
        .style
        .flags
        .contains(crate::storage::cell::StyleFlags::BOLD)));
}

/// A small xorshift generator for the fuzz tests.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// In `lo..=hi`.
    fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + (self.next() % (hi - lo + 1) as u64) as usize
    }
}

const PRINT_SLICE_ALPHABET: [u32; 39] = [
    'a' as u32,
    'b' as u32,
    'Z' as u32,
    '0' as u32,
    ' ' as u32,
    0x10,
    0x1F,
    0x7F,
    'é' as u32,
    0xFF,
    0x301,
    0x4E00,
    0x4E01,
    0x1F600,
    0x200D,
    0xFE0F,
    'x' as u32,
    'y' as u32,
    0x1F9D1,
    0x0308,
    0xAD,
    0x3042,
    0xAC00,
    'q' as u32,
    'r' as u32,
    's' as u32,
    't' as u32,
    'u' as u32,
    'v' as u32,
    'w' as u32,
    '1' as u32,
    '2' as u32,
    0x1F1E6,
    0x1F1E7,
    0x1100,
    0x1161,
    0x11A8,
    0x200C,
    0x0430,
];

const PRINT_SLICE_CJK_ALPHABET: [u32; 32] = [
    0x4E00, 0x4E8C, 0x4E09, 0x56DB, 0x6F22, 0x5B57, 0x3042, 0x30A2, 0xAC00, 0xFF21, 0x3001, 0x4E00,
    0x6587, 0x8A9E, 0x20, 0x20, 0x20, 0x20, '1' as u32, '2' as u32, '.' as u32, ',' as u32, 0x0430,
    0x301, 0x1F1E6, 0x1F1E7, 0xFE0F, 0x1F600, 0x261D, 0x1F3FB, 0x0903, 0x0600,
];

/// Ghostty's `testPrintSliceDifferential`: random operations on two
/// terminals, printing one codepoint at a time into the first and in
/// random batches into the second; they must stay identical.
fn print_slice_differential(seed: u64, alphabet: &[u32], ops: usize, cols: u16, rows: u16) {
    let mut rng = Rng(seed);
    let mut t1 = term(cols, rows);
    let mut t2 = term(cols, rows);
    let both = |t1: &mut Terminal, t2: &mut Terminal, bytes: &[u8]| {
        t1.feed(bytes);
        t2.feed(bytes);
    };
    for op in 0..ops {
        match rng.range(0, 21) {
            0..=9 => {
                let n = rng.range(1, 64);
                let cps: Vec<char> = (0..n)
                    .map(|_| char::from_u32(alphabet[rng.range(0, alphabet.len() - 1)]).unwrap())
                    .collect();
                for &c in &cps {
                    t1.core.print_slow(c);
                }
                let mut i = 0;
                while i < n {
                    let chunk = rng.range(1, n - i);
                    t2.core.print_chars(&cps[i..i + chunk]);
                    i += chunk;
                }
            }
            10 => both(&mut t1, &mut t2, b"\r\n"),
            11 => {
                let (r, c) = (
                    rng.range(1, usize::from(rows)),
                    rng.range(1, usize::from(cols)),
                );
                both(&mut t1, &mut t2, format!("\x1b[{r};{c}H").as_bytes());
            }
            12 => {
                let sgr = match rng.range(0, 3) {
                    0 => "0".to_string(),
                    1 => "1".to_string(),
                    2 => format!(
                        "38;2;{};{};{}",
                        rng.range(0, 255),
                        rng.range(0, 255),
                        rng.range(0, 255)
                    ),
                    _ => "31".to_string(),
                };
                both(&mut t1, &mut t2, format!("\x1b[{sgr}m").as_bytes());
            }
            13 => {
                let v = if rng.range(0, 1) == 1 { "h" } else { "l" };
                both(&mut t1, &mut t2, format!("\x1b[4{v}").as_bytes());
            }
            14 => {
                let v = if rng.range(0, 1) == 1 { "h" } else { "l" };
                both(&mut t1, &mut t2, format!("\x1b[?7{v}").as_bytes());
            }
            15 => {
                let v = if rng.range(0, 1) == 1 { "h" } else { "l" };
                both(&mut t1, &mut t2, format!("\x1b[?2027{v}").as_bytes());
            }
            16 => {
                let left = rng.range(1, (usize::from(cols) / 2).max(1));
                let right = if rng.range(0, 1) == 1 {
                    left + 1
                } else {
                    rng.range(usize::from(cols) / 2, usize::from(cols))
                };
                both(
                    &mut t1,
                    &mut t2,
                    format!("\x1b[?69h\x1b[{left};{right}s").as_bytes(),
                );
            }
            17 => both(&mut t1, &mut t2, b"\x1b[s"),
            18 => {
                // A few links, some with explicit ids, so that slices
                // overwrite cells linked to the same or another link.
                let uris = [
                    "http://example.com",
                    "http://example.com/a",
                    "http://example.org/a/much/longer/path?with=a&query",
                ];
                let uri = uris[rng.range(0, uris.len() - 1)];
                let id = if rng.range(0, 1) == 1 { "id=x" } else { "" };
                both(
                    &mut t1,
                    &mut t2,
                    format!("\x1b]8;{id};{uri}\x07").as_bytes(),
                );
            }
            19 => both(&mut t1, &mut t2, b"\x1b]8;;\x07"),
            20 => {
                let set = ["B", "0", "A"][rng.range(0, 2)];
                both(&mut t1, &mut t2, format!("\x1b({set}").as_bytes());
            }
            _ => {
                let (left, right) = (t1.core.region.left + 1, t1.core.region.right + 1);
                let row = rng.range(1, usize::from(rows));
                let col = if right < cols && (left == 1 || rng.range(0, 1) == 1) {
                    rng.range(usize::from(right) + 1, usize::from(cols))
                } else if left > 1 {
                    rng.range(1, usize::from(left) - 1)
                } else {
                    rng.range(1, usize::from(cols))
                };
                both(&mut t1, &mut t2, format!("\x1b[{row};{col}H").as_bytes());
            }
        }
        assert_eq!(xy(&t1), xy(&t2), "op {op}");
        assert_eq!(pending(&t1), pending(&t2), "op {op}");
    }
    assert_same_state(&t1, &t2);
}

// Ghostty: Terminal.zig "Terminal: printSlice differential fuzz vs print".
#[test]
fn print_slice_differential_fuzz_vs_print() {
    print_slice_differential(0xC0FFEE, &PRINT_SLICE_ALPHABET, 250, 80, 24);
    print_slice_differential(0xC0FFEF, &PRINT_SLICE_ALPHABET, 250, 10, 4);
    print_slice_differential(0xC0FFF0, &PRINT_SLICE_ALPHABET, 250, 5, 2);
    print_slice_differential(0xC0FFF1, &PRINT_SLICE_ALPHABET, 200, 2, 2);
    // More seeds than Ghostty runs: the batch path has its own row logic.
    for seed in 1..200 {
        print_slice_differential(seed, &PRINT_SLICE_ALPHABET, 120, 7, 3);
    }
}

// Ghostty: Terminal.zig "Terminal: printSlice differential fuzz vs print, CJK with spaces".
#[test]
fn print_slice_differential_fuzz_vs_print_cjk_with_spaces() {
    print_slice_differential(0xC1C1, &PRINT_SLICE_CJK_ALPHABET, 250, 80, 24);
    print_slice_differential(0xC1C2, &PRINT_SLICE_CJK_ALPHABET, 250, 11, 4);
    print_slice_differential(0xC1C3, &PRINT_SLICE_CJK_ALPHABET, 250, 5, 2);
    print_slice_differential(0xC1C4, &PRINT_SLICE_CJK_ALPHABET, 200, 3, 2);
    for seed in 1..200 {
        print_slice_differential(seed, &PRINT_SLICE_CJK_ALPHABET, 120, 6, 3);
    }
}

// Ghostty: Terminal.zig "Terminal: input glitch text".
// Dropped: the page growing its grapheme capacity (kimbo-vt interns
// clusters in a growable table). What stays: the "Zalgo" text, printed
// until it has filled the screen many times over, keeps every cell within
// the codepoint cap and the terminal consistent. The same text goes
// through the differential tests (tools/vt-reference).
#[test]
fn input_glitch_text() {
    let glitch = include_str!("../../tests/data/glitch.txt");
    let mut t = term(30, 30);
    for _ in 0..50 {
        ps(&mut t, glitch);
    }
    for y in 0..30 {
        for x in 0..30 {
            assert!(cps(&t, x, y).len() <= GRAPHEME_MAX_LEN + 1);
        }
    }
    assert!((0..30).any(|y| (0..30).any(|x| has_grapheme(&t, x, y))));
}

// Ghostty: Terminal.zig "Terminal: insertLines and deleteLines clear a spacer head with its wrap".
#[test]
fn insert_lines_and_delete_lines_clear_a_spacer_head_with_its_wrap() {
    for op in [&b"\x1b[L"[..], b"\x1b[M"] {
        let mut t = term(5, 4);
        ps(&mut t, "AAAA\u{1F600}B");
        assert!(wrapped(&t, 0));
        assert_eq!(wide(&t, 4, 0), Wide::SpacerHead);
        pos(&mut t, 2, 1);
        t.feed(op);
        assert!(!wrapped(&t, 0));
        assert_eq!(wide(&t, 4, 0), Wide::Narrow);
    }
}

// Ghostty: Terminal.zig "Terminal: grapheme transfer when widening wraps to a page without grapheme capacity".
// Dropped: the compacted page with no grapheme capacity (kimbo-vt pages
// intern clusters in a growable table). What stays: a cluster that widens
// at the right edge of the last row of a later page moves whole to the
// next row.
#[test]
fn grapheme_transfer_when_widening_wraps_to_a_new_row() {
    let rows = 24;
    let cols = 80;
    let mut t = term(cols, rows);
    graphemes_on(&mut t);
    for _ in 0..crate::storage::page::ROWS_PER_PAGE + usize::from(rows) {
        t.feed(b"\n");
    }
    pos(&mut t, rows - 1, cols);
    p(&mut t, 0x2764);
    p(&mut t, 0x200D);
    p(&mut t, 0x1F44D);
    assert_eq!(wide(&t, 0, rows - 1), Wide::Wide);
    assert_eq!(cps(&t, 0, rows - 1), [0x2764, 0x200D, 0x1F44D]);
    assert_eq!(wide(&t, cols - 1, rows - 2), Wide::SpacerHead);
}

fn continues(t: &Terminal, y: u16) -> bool {
    active(t, y).wrap_continuation()
}

/// `wrap_continuation` is set where Ghostty's `printWrap` sets it (a wrap
/// off the screen's edge, not at a right margin) and cleared where its
/// `cursorResetWrap` clears it. The differential cases compare the flag on
/// every row; this checks the sites directly.
#[test]
fn wrap_continuation_follows_ghosttys_sites() {
    let mut t = term(5, 4);
    ps(&mut t, "abcdefg");
    assert!(wrapped(&t, 0) && continues(&t, 1));
    // EL 2 on the wrapped row: the next row stops continuing it.
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[2K");
    assert!(!wrapped(&t, 0) && !continues(&t, 1));

    // A wrap at a right margin marks neither row.
    let mut t = term(5, 4);
    lr(&mut t, 1, 3);
    pos(&mut t, 1, 1);
    ps(&mut t, "abcd");
    assert!(!wrapped(&t, 0) && !continues(&t, 1));
}

/// The Task 9 review's reproducer: a region scroll moves a row that does
/// not continue a wrap under the still-wrapped row 0, so ECH at its start
/// leaves row 0's spacer head alone (Ghostty's `splitCellBoundary` reads
/// the moved row's own flag).
#[test]
fn region_scroll_keeps_the_moved_rows_wrap_continuation() {
    let mut t = term(5, 4);
    t.feed("\x1b[2;4r\x1b[1;1Habcd\u{4E2D}\r\n\u{4E2D}x\x1b[4;1H\n".as_bytes());
    assert!(wrapped(&t, 0));
    assert!(!continues(&t, 1));
    assert_eq!(wide(&t, 0, 1), Wide::Wide);
    t.feed(b"\x1b[2;1H\x1b[41m\x1b[X");
    assert_eq!(wide(&t, 4, 0), Wide::SpacerHead);
}

/// Ghostty's `testPrintSliceLinked`: after the same `setup` bytes, print
/// `cps` one at a time into one terminal and as one batch into another;
/// cursors, cells and links must match.
fn print_slice_linked(cols: u16, rows: u16, setup: &[u8], cps: &[u32]) {
    let chars: Vec<char> = cps.iter().map(|&c| char::from_u32(c).unwrap()).collect();
    let mut t1 = term(cols, rows);
    let mut t2 = term(cols, rows);
    t1.feed(setup);
    t2.feed(setup);
    for &c in &chars {
        t1.core.print_slow(c);
    }
    t2.core.print_chars(&chars);
    assert_same_state(&t1, &t2);
    t1.assert_consistent();
    t2.assert_consistent();
}

const LINKED_NARROW: [u32; 15] = [
    'h' as u32, 'e' as u32, 'l' as u32, 'l' as u32, 'o' as u32, ' ' as u32, 'w' as u32, 'o' as u32,
    'r' as u32, 'l' as u32, 'd' as u32, '!' as u32, 'a' as u32, 'b' as u32, 'c' as u32,
];
const LINKED_WIDE: [u32; 8] = [
    0x4E00, 0x4E8C, 0x4E09, 0x56DB, 0x6F22, 0x5B57, 0x3042, 0x30A2,
];
const LINKED_MIXED: [u32; 12] = [
    0x4E00, ' ' as u32, 0x4E8C, '1' as u32, '2' as u32, 0x4E09, ' ' as u32, 0x56DB, 'a' as u32,
    0x6F22, 0x5B57, ' ' as u32,
];

// Ghostty: Terminal.zig "Terminal: printSlice with hyperlink matches print".
#[test]
fn print_slice_with_hyperlink_matches_print() {
    let link: &[u8] = b"\x1b]8;;http://example.com\x07";
    let styled_link: &[u8] = b"\x1b[1m\x1b]8;id=id;http://example.com\x07";
    for setup in [link, styled_link] {
        for cps in [&LINKED_NARROW[..], &LINKED_WIDE, &LINKED_MIXED] {
            print_slice_linked(7, 3, setup, cps);
            print_slice_linked(80, 3, setup, cps);
        }
    }
}

// Ghostty: Terminal.zig "Terminal: printSlice over linked cells matches print".
#[test]
fn print_slice_over_linked_cells_matches_print() {
    // Twelve linked 'o's and a wide character, then the cursor to column 3.
    let linked = format!(
        "\x1b]8;;http://example.com\x07{}\u{4e00}\x1b[1;3H",
        "o".repeat(12)
    );
    let other = format!("{linked}\x1b]8;;http://example.org\x07");
    let none = format!("{linked}\x1b]8;;\x07");
    let narrow: Vec<u32> = "abcdefghijklmnopq".chars().map(u32::from).collect();
    let mixed = [
        'a' as u32, 0x4E8C, 'b' as u32, 0x4E09, 0x56DB, ' ' as u32, 'c' as u32, 0x6F22, 'd' as u32,
        'e' as u32, 'f' as u32, 'g' as u32,
    ];
    for setup in [&linked, &other, &none] {
        for cps in [&narrow[..], &mixed] {
            print_slice_linked(15, 3, setup.as_bytes(), cps);
        }
    }
}
