// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Ghostty's tests for erasing with protected cells (DECSCA, SPA, EPA,
//! DECSEL, DECSED), ECH, and the scroll-complete form of ED (`CSI 22 J`),
//! driven through the byte stream.
//!
//! `setProtectedMode(.iso)` is `ESC V`, `.dec` is `CSI 1 " q` and `.off` is
//! `ESC W`. `eraseLine(mode, protected)` and `eraseDisplay(mode, protected)`
//! are `CSI Ps K` and `CSI Ps J`, with `?` after the `CSI` when `protected`
//! is true (DECSEL and DECSED).

mod common;

use common::*;

const ISO: &[u8] = b"\x1bV";
const DEC: &[u8] = b"\x1b[1\"q";
const OFF: &[u8] = b"\x1bW";

/// Feed `ABC`, `DEF` and `GHI` on three rows, each cell written with the
/// protection that was on when `mode` was sent.
fn three_rows(t: &mut kimbo_vt::Terminal) {
    t.feed(b"ABC\r\nDEF\r\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseLine right protected attributes respected with iso".
#[test]
fn erase_line_right_protected_attributes_respected_with_iso() {
    let mut t = term(5, 5);
    t.feed(ISO);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[0K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "ABC");
}

// Ghostty: Terminal.zig "Terminal: eraseLine right protected attributes ignored with dec most recent".
#[test]
fn erase_line_right_protected_attributes_ignored_with_dec_most_recent() {
    let mut t = term(5, 5);
    t.feed(ISO);
    t.feed(b"ABC");
    t.feed(DEC);
    t.feed(OFF);
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[0K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "A");
}

// Ghostty: Terminal.zig "Terminal: eraseLine right protected attributes ignored with dec set".
#[test]
fn erase_line_right_protected_attributes_ignored_with_dec_set() {
    let mut t = term(5, 5);
    t.feed(DEC);
    t.feed(b"ABC");
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[0K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "A");
}

// Ghostty: Terminal.zig "Terminal: eraseLine right protected requested".
#[test]
fn erase_line_right_protected_requested() {
    let mut t = term(10, 5);
    t.feed(b"12345678");
    pos(&mut t, 1, 6);
    t.feed(DEC);
    t.feed(b"X");
    pos(&mut t, 1, 4);
    clear_dirty(&mut t);
    t.feed(b"\x1b[?0K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "123  X");
}

// Ghostty: Terminal.zig "Terminal: eraseLine left protected attributes respected with iso".
#[test]
fn erase_line_left_protected_attributes_respected_with_iso() {
    let mut t = term(5, 5);
    t.feed(ISO);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "ABC");
}

// Ghostty: Terminal.zig "Terminal: eraseLine left protected attributes ignored with dec most recent".
#[test]
fn erase_line_left_protected_attributes_ignored_with_dec_most_recent() {
    let mut t = term(5, 5);
    t.feed(ISO);
    t.feed(b"ABC");
    t.feed(DEC);
    t.feed(OFF);
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "  C");
}

// Ghostty: Terminal.zig "Terminal: eraseLine left protected attributes ignored with dec set".
#[test]
fn erase_line_left_protected_attributes_ignored_with_dec_set() {
    let mut t = term(5, 5);
    t.feed(DEC);
    t.feed(b"ABC");
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "  C");
}

// Ghostty: Terminal.zig "Terminal: eraseLine left protected requested".
#[test]
fn erase_line_left_protected_requested() {
    let mut t = term(10, 5);
    t.feed(b"123456789");
    pos(&mut t, 1, 6);
    t.feed(DEC);
    t.feed(b"X");
    pos(&mut t, 1, 8);
    clear_dirty(&mut t);
    t.feed(b"\x1b[?1K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "     X  9");
}

// Ghostty: Terminal.zig "Terminal: eraseLine complete protected attributes respected with iso".
#[test]
fn erase_line_complete_protected_attributes_respected_with_iso() {
    let mut t = term(5, 5);
    t.feed(ISO);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "ABC");
}

// Ghostty: Terminal.zig "Terminal: eraseLine complete protected attributes ignored with dec most recent".
#[test]
fn erase_line_complete_protected_attributes_ignored_with_dec_most_recent() {
    let mut t = term(5, 5);
    t.feed(ISO);
    t.feed(b"ABC");
    t.feed(DEC);
    t.feed(OFF);
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "");
}

// Ghostty: Terminal.zig "Terminal: eraseLine complete protected attributes ignored with dec set".
#[test]
fn erase_line_complete_protected_attributes_ignored_with_dec_set() {
    let mut t = term(5, 5);
    t.feed(DEC);
    t.feed(b"ABC");
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "");
}

// Ghostty: Terminal.zig "Terminal: eraseLine complete protected requested".
#[test]
fn erase_line_complete_protected_requested() {
    let mut t = term(10, 5);
    t.feed(b"123456789");
    pos(&mut t, 1, 6);
    t.feed(DEC);
    t.feed(b"X");
    pos(&mut t, 1, 8);
    clear_dirty(&mut t);
    t.feed(b"\x1b[?2K");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "     X");
}

// Ghostty: Terminal.zig "Terminal: printSlice simple ascii".
#[test]
fn print_slice_simple_ascii() {
    let mut t = term(10, 3);
    t.take_damage();
    t.feed(b"hello");
    assert_eq!(cursor(&t).0, 5);
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "hello");
    // The last character printed is the one REP repeats, as
    // `previous_char` is 'o' in Ghostty.
    t.feed(b"\x1b[b");
    assert_eq!(plain(&t), "helloo");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay below protected attributes respected with iso".
#[test]
fn erase_display_below_protected_attributes_respected_with_iso() {
    let mut t = term(5, 5);
    t.feed(ISO);
    three_rows(&mut t);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[0J");
    assert_eq!(plain(&t), "ABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay below protected attributes ignored with dec most recent".
#[test]
fn erase_display_below_protected_attributes_ignored_with_dec_most_recent() {
    let mut t = term(5, 5);
    t.feed(ISO);
    three_rows(&mut t);
    t.feed(DEC);
    t.feed(OFF);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[0J");
    assert_eq!(plain(&t), "ABC\nD");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay below protected attributes ignored with dec set".
#[test]
fn erase_display_below_protected_attributes_ignored_with_dec_set() {
    let mut t = term(5, 5);
    t.feed(DEC);
    three_rows(&mut t);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[0J");
    assert_eq!(plain(&t), "ABC\nD");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay below protected attributes respected with force".
#[test]
fn erase_display_below_protected_attributes_respected_with_force() {
    let mut t = term(5, 5);
    t.feed(DEC);
    three_rows(&mut t);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[?0J");
    assert_eq!(plain(&t), "ABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay above protected attributes respected with iso".
#[test]
fn erase_display_above_protected_attributes_respected_with_iso() {
    let mut t = term(5, 5);
    t.feed(ISO);
    three_rows(&mut t);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[1J");
    assert_eq!(plain(&t), "ABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay above protected attributes ignored with dec most recent".
#[test]
fn erase_display_above_protected_attributes_ignored_with_dec_most_recent() {
    let mut t = term(5, 5);
    t.feed(ISO);
    three_rows(&mut t);
    t.feed(DEC);
    t.feed(OFF);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[1J");
    assert_eq!(plain(&t), "\n  F\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay above protected attributes ignored with dec set".
#[test]
fn erase_display_above_protected_attributes_ignored_with_dec_set() {
    let mut t = term(5, 5);
    t.feed(DEC);
    three_rows(&mut t);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[1J");
    assert_eq!(plain(&t), "\n  F\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay above protected attributes respected with force".
#[test]
fn erase_display_above_protected_attributes_respected_with_force() {
    let mut t = term(5, 5);
    t.feed(DEC);
    three_rows(&mut t);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[?1J");
    assert_eq!(plain(&t), "ABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay protected complete".
#[test]
fn erase_display_protected_complete() {
    let mut t = term(10, 5);
    t.feed(b"A\r\n123456789");
    pos(&mut t, 2, 6);
    t.feed(DEC);
    t.feed(b"X");
    pos(&mut t, 2, 4);
    clear_dirty(&mut t);
    t.feed(b"\x1b[?2J");
    let d = t.take_damage();
    for y in 0..5 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "\n     X");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay protected below".
#[test]
fn erase_display_protected_below() {
    let mut t = term(10, 5);
    t.feed(b"A\r\n123456789");
    pos(&mut t, 2, 6);
    t.feed(DEC);
    t.feed(b"X");
    pos(&mut t, 2, 4);
    t.feed(b"\x1b[?0J");
    assert_eq!(plain(&t), "A\n123  X");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay protected above".
#[test]
fn erase_display_protected_above() {
    let mut t = term(10, 3);
    t.feed(b"A\r\n123456789");
    pos(&mut t, 2, 6);
    t.feed(DEC);
    t.feed(b"X");
    pos(&mut t, 2, 8);
    t.feed(b"\x1b[?1J");
    assert_eq!(plain(&t), "\n     X  9");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay scroll complete".
#[test]
fn erase_display_scroll_complete() {
    let mut t = term(10, 5);
    t.feed(b"A\r\n");
    t.feed(b"\x1b[22J");
    assert_eq!(plain(&t), "");
    // The screen's contents went into scrollback instead of being lost.
    assert_eq!(screen_text(&t), "A");
}

// Ghostty: Terminal.zig "Terminal: eraseChars simple operation".
#[test]
fn erase_chars_simple_operation() {
    let mut t = term(5, 5);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2XX");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(!is_dirty(&d, 1));
    assert_eq!(plain(&t), "X C");
}

// Ghostty: Terminal.zig "Terminal: eraseChars minimum one".
#[test]
fn erase_chars_minimum_one() {
    let mut t = term(5, 5);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    // CSI 0 X and CSI X both erase one cell.
    t.feed(b"\x1b[0XX");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "XBC");
}

// Ghostty: Terminal.zig "Terminal: eraseChars beyond screen edge".
#[test]
fn erase_chars_beyond_screen_edge() {
    let mut t = term(5, 5);
    t.feed(b"  ABC");
    pos(&mut t, 1, 4);
    t.feed(b"\x1b[10X");
    assert_eq!(plain(&t), "  A");
}

// Ghostty: Terminal.zig "Terminal: eraseChars resets pending wrap".
#[test]
fn erase_chars_resets_pending_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1XX");
    assert_eq!(plain(&t), "ABCDX");
}

// Ghostty: Terminal.zig "Terminal: eraseChars resets wrap".
#[test]
fn erase_chars_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE123");
    assert!(t.dump().active[0].soft_wrapped);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[1X");
    assert!(!t.dump().active[0].soft_wrapped);
    t.feed(b"X");
    assert_eq!(plain(&t), "XBCDE\n123");
}

// Ghostty: Terminal.zig "Terminal: eraseChars preserves background sgr".
#[test]
fn erase_chars_preserves_background_sgr() {
    let mut t = term(10, 10);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    t.feed(RED_BG);
    t.feed(b"\x1b[2X");
    assert_eq!(plain(&t), "  C");
    assert_red_blank(&t, 0, 0..2);
}

// Ghostty: Terminal.zig "Terminal: eraseChars protected attributes respected with iso".
#[test]
fn erase_chars_protected_attributes_respected_with_iso() {
    let mut t = term(5, 5);
    t.feed(ISO);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[2X");
    assert_eq!(plain(&t), "ABC");
}

// Ghostty: Terminal.zig "Terminal: eraseChars protected attributes ignored with dec most recent".
#[test]
fn erase_chars_protected_attributes_ignored_with_dec_most_recent() {
    let mut t = term(5, 5);
    t.feed(ISO);
    t.feed(b"ABC");
    t.feed(DEC);
    t.feed(OFF);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[2X");
    assert_eq!(plain(&t), "  C");
}

// Ghostty: Terminal.zig "Terminal: eraseChars protected attributes ignored with dec set".
#[test]
fn erase_chars_protected_attributes_ignored_with_dec_set() {
    let mut t = term(5, 5);
    t.feed(DEC);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[2X");
    assert_eq!(plain(&t), "  C");
}
