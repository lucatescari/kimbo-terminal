// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Ghostty's tests for cursor movement against margins, index, reverse
//! index, scroll margins (DECSTBM, DECSLRM), cursor save and restore,
//! protected mode, DECALN and REP, driven through the byte stream.
//!
//! The tests for erasing live in `ghostty_terminal_edit_erase.rs`, the ones
//! for inserting and deleting in `ghostty_terminal_edit_insert_delete.rs`
//! and the ones for scrolling in `ghostty_terminal_edit_scroll.rs`.
//!
//! Ghostty sets margins by writing `scrolling_region` fields directly in
//! some tests; those use DECLRMM and DECSLRM here, which also homes the
//! cursor, so the cursor is placed explicitly afterwards. Ghostty's
//! `isDirty` maps to `take_damage` as in `ghostty_terminal_basic.rs`.

mod common;

use common::*;
use kimbo_vt::Damage;

// Ghostty: Terminal.zig "Terminal: carriage return left of left margin moves to zero".
#[test]
fn carriage_return_left_of_left_margin_moves_to_zero() {
    let mut t = term(5, 80);
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 2);
    assert_eq!(cursor(&t), (1, 0));
    t.feed(b"\r");
    assert_eq!(cursor(&t), (0, 0));
}

// Ghostty: Terminal.zig "Terminal: carriage return right of left margin moves to left margin".
#[test]
fn carriage_return_right_of_left_margin_moves_to_left_margin() {
    let mut t = term(5, 80);
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 4);
    assert_eq!(cursor(&t), (3, 0));
    t.feed(b"\r");
    assert_eq!(cursor(&t), (2, 0));
}

// Ghostty: Terminal.zig "Terminal: horizontal tabs with right margin".
#[test]
fn horizontal_tabs_with_right_margin() {
    let mut t = term(20, 5);
    lr_on(&mut t);
    lr(&mut t, 3, 6);
    pos(&mut t, 1, 1);
    t.feed(b"X\tA");
    assert_eq!(plain(&t), "X    A");
}

// Ghostty: Terminal.zig "Terminal: index outside of scrolling region".
#[test]
fn index_outside_of_scrolling_region() {
    let mut t = term(2, 5);
    assert_eq!(cursor(&t), (0, 0));
    tb(&mut t, 2, 5);
    // DECSTBM homes the cursor to row 0, above the region.
    t.feed(b"\x1bD");
    assert_eq!(cursor(&t), (0, 1));
}

// Ghostty: Terminal.zig "Terminal: index from the bottom outside of scroll region".
#[test]
fn index_from_the_bottom_outside_of_scroll_region() {
    let mut t = term(2, 5);
    tb(&mut t, 1, 2);
    pos(&mut t, 5, 1);
    t.feed(b"A");
    clear_dirty(&mut t);
    t.feed(b"\x1bDB");
    assert!(is_dirty(&t.take_damage(), 4));
    assert_eq!(plain(&t), "\n\n\n\nAB");
}

// Ghostty: Terminal.zig "Terminal: index inside scroll region".
#[test]
fn index_inside_scroll_region() {
    let mut t = term(5, 5);
    tb(&mut t, 1, 3);
    t.feed(b"A");
    clear_dirty(&mut t);
    t.feed(b"\x1bDX");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert_eq!(plain(&t), "A\n X");
}

// Ghostty: Terminal.zig "Terminal: index bottom of scroll region with background SGR".
#[test]
fn index_bottom_of_scroll_region_with_background_sgr() {
    let mut t = term(5, 5);
    tb(&mut t, 1, 3);
    pos(&mut t, 4, 1);
    t.feed(b"B");
    pos(&mut t, 3, 1);
    t.feed(b"A");
    t.feed(RED_BG);
    t.feed(b"\x1bD");
    assert_eq!(plain(&t), "\nA\n\nB");
    assert_red_blank(&t, 2, 0..5);
}

// Ghostty: Terminal.zig "Terminal: index bottom of primary screen with scroll region".
#[test]
fn index_bottom_of_primary_screen_with_scroll_region() {
    let mut t = term(5, 5);
    tb(&mut t, 1, 3);
    pos(&mut t, 3, 1);
    t.feed(b"A");
    pos(&mut t, 5, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1bD\x1bD\x1bDX");
    let d = t.take_damage();
    // Only the bottom row changed; the rows above are untouched.
    for y in 0..4 {
        assert!(!is_dirty(&d, y), "row {y} stays clean");
    }
    assert!(is_dirty(&d, 4));
    assert_eq!(plain(&t), "\n\nA\n\nX");
}

// Ghostty: Terminal.zig "Terminal: index outside left/right margin".
#[test]
fn index_outside_left_right_margin() {
    let mut t = term(10, 5);
    tb(&mut t, 1, 3);
    lr_on(&mut t);
    lr(&mut t, 4, 6);
    pos(&mut t, 3, 3);
    t.feed(b"A");
    pos(&mut t, 3, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1bDX");
    assert!(is_dirty(&t.take_damage(), 2));
    // The cursor is left of the left margin on the bottom margin row, so
    // IND does not scroll and does not move.
    assert_eq!(plain(&t), "\n\nX A");
}

// Ghostty: Terminal.zig "Terminal: index inside left/right margin".
#[test]
fn index_inside_left_right_margin() {
    let mut t = term(10, 5);
    print_string(&mut t, "AAAAAA\nAAAAAA\nAAAAAA");
    lr_on(&mut t);
    tb(&mut t, 1, 3);
    lr(&mut t, 1, 3);
    pos(&mut t, 3, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1bD");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert_eq!(cursor(&t), (0, 2));
    assert_eq!(plain(&t), "AAAAAA\nAAAAAA\n   AAA");
}

// Ghostty: Terminal.zig "Terminal: index bottom of scroll region creates scrollback".
#[test]
fn index_bottom_of_scroll_region_creates_scrollback() {
    let mut t = term(5, 5);
    tb(&mut t, 1, 3);
    print_string(&mut t, "1\n2\n3");
    pos(&mut t, 4, 1);
    t.feed(b"X");
    pos(&mut t, 3, 1);
    t.feed(b"\x1bDY");
    assert_eq!(plain(&t), "2\n3\nY\nX");
    assert_eq!(screen_text(&t), "1\n2\n3\nY\nX");
}

// Ghostty: Terminal.zig "Terminal: index bottom of scroll region no scrollback".
#[test]
fn index_bottom_of_scroll_region_no_scrollback() {
    let mut t = term_no_scrollback(5, 5);
    tb(&mut t, 1, 3);
    pos(&mut t, 4, 1);
    t.feed(b"B");
    pos(&mut t, 3, 1);
    t.feed(b"A");
    clear_dirty(&mut t);
    t.feed(b"\x1bDX");
    assert_eq!(plain(&t), "\nA\n X\nB");
}

// Ghostty: Terminal.zig "Terminal: index bottom of scroll region blank line preserves SGR".
#[test]
fn index_bottom_of_scroll_region_blank_line_preserves_sgr() {
    let mut t = term(5, 5);
    tb(&mut t, 1, 3);
    print_string(&mut t, "1\n2\n3");
    pos(&mut t, 4, 1);
    t.feed(b"X");
    pos(&mut t, 3, 1);
    t.feed(RED_BG);
    t.feed(b"\x1bD");
    assert_eq!(plain(&t), "2\n3\n\nX");
    assert_eq!(screen_text(&t), "1\n2\n3\n\nX");
    assert_red_blank(&t, 2, 0..5);
}

// Ghostty: Terminal.zig "Terminal: index bottom of scroll region with top margin and background SGR".
#[test]
fn index_bottom_of_scroll_region_with_top_margin_and_background_sgr() {
    let mut t = term(5, 5);
    print_string(&mut t, "1\n2\n3\n4\n5");
    tb(&mut t, 2, 4);
    pos(&mut t, 4, 1);
    t.feed(RED_BG);
    t.feed(b"\x1bD");
    // The region (rows 2 to 4) scrolled up and rows outside are unchanged.
    assert_eq!(plain(&t), "1\n3\n4\n\n5");
    // The cursor is on the new blank row, which has the pen's background.
    assert_eq!(cursor(&t).1, 3);
    assert_red_blank(&t, 3, 0..5);
    // The region does not start at the top, so nothing went to scrollback.
    assert!(t.dump().scrollback.is_empty());
}

// Ghostty: Terminal.zig "Terminal: cursorUp below top scroll margin".
#[test]
fn cursor_up_below_top_scroll_margin() {
    let mut t = term(5, 5);
    tb(&mut t, 2, 4);
    pos(&mut t, 3, 1);
    t.feed(b"A\x1b[5AX");
    assert_eq!(plain(&t), "\n X\nA");
}

// Ghostty: Terminal.zig "Terminal: cursorUp above top scroll margin".
#[test]
fn cursor_up_above_top_scroll_margin() {
    let mut t = term(5, 5);
    tb(&mut t, 3, 5);
    pos(&mut t, 3, 1);
    t.feed(b"A");
    pos(&mut t, 2, 1);
    t.feed(b"\x1b[10AX");
    assert_eq!(plain(&t), "X\n\nA");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft stops at left margin".
#[test]
fn cursor_left_stops_at_left_margin() {
    let mut t = term(5, 5);
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 4);
    t.feed(b"\x1b[100DX");
    assert_eq!(plain(&t), "  X");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft left of left margin".
#[test]
fn cursor_left_left_of_left_margin() {
    let mut t = term(5, 5);
    lr_on(&mut t);
    lr(&mut t, 4, 5);
    pos(&mut t, 1, 3);
    t.feed(b"\x1b[100DX");
    assert_eq!(plain(&t), "X");
}

// Ghostty: Terminal.zig "Terminal: backspace at left margin".
#[test]
fn backspace_at_left_margin() {
    let mut t = term(5, 5);
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 3);
    t.feed(b"\x08X");
    assert_eq!(plain(&t), "  X");
}

// Ghostty: Terminal.zig "Terminal: cursorDown above bottom scroll margin".
#[test]
fn cursor_down_above_bottom_scroll_margin() {
    let mut t = term(5, 5);
    tb(&mut t, 1, 3);
    t.feed(b"A\x1b[10BX");
    assert_eq!(plain(&t), "A\n\n X");
}

// Ghostty: Terminal.zig "Terminal: cursorDown below bottom scroll margin".
#[test]
fn cursor_down_below_bottom_scroll_margin() {
    let mut t = term(5, 5);
    tb(&mut t, 1, 3);
    t.feed(b"A");
    pos(&mut t, 4, 1);
    t.feed(b"\x1b[10BX");
    assert_eq!(plain(&t), "A\n\n\n\nX");
}

// Ghostty: Terminal.zig "Terminal: cursorRight left of right margin".
#[test]
fn cursor_right_left_of_right_margin() {
    let mut t = term(5, 5);
    lr_on(&mut t);
    lr(&mut t, 1, 3);
    t.feed(b"\x1b[100CX");
    assert_eq!(plain(&t), "  X");
}

// Ghostty: Terminal.zig "Terminal: cursorRight right of right margin".
#[test]
fn cursor_right_right_of_right_margin() {
    let mut t = term(5, 5);
    lr_on(&mut t);
    lr(&mut t, 1, 3);
    pos(&mut t, 1, 4);
    t.feed(b"\x1b[100CX");
    assert_eq!(plain(&t), "    X");
}

// Ghostty: Terminal.zig "Terminal: setCursorPos saturates overflowing origin offsets".
#[test]
fn set_cursor_pos_saturates_overflowing_origin_offsets() {
    let mut t = term(10, 10);
    tb(&mut t, 3, 8);
    lr_on(&mut t);
    lr(&mut t, 4, 9);
    origin_on(&mut t);
    // The largest value a parameter holds, plus the origin offsets.
    pos(&mut t, 65535, 65535);
    assert_eq!(cursor(&t), (8, 7));
}

// Ghostty: Terminal.zig "Terminal: setCursorRow and setCursorCol in origin mode".
#[test]
fn set_cursor_row_and_set_cursor_col_in_origin_mode() {
    let mut t = term(10, 10);
    tb(&mut t, 3, 8);
    lr_on(&mut t);
    lr(&mut t, 4, 9);
    origin_on(&mut t);
    pos(&mut t, 2, 2);
    // Only the requested coordinate changes, relative to the margins.
    t.feed(b"\x1b[1G");
    assert_eq!(cursor(&t), (3, 3));
    t.feed(b"\x1b[1d");
    assert_eq!(cursor(&t), (3, 2));
}

// Ghostty: Terminal.zig "Terminal: cursorRowRelative and cursorColRelative in origin mode".
#[test]
fn cursor_row_relative_and_cursor_col_relative_in_origin_mode() {
    let mut t = term(10, 10);
    tb(&mut t, 3, 8);
    lr_on(&mut t);
    lr(&mut t, 4, 9);
    origin_on(&mut t);
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[2a");
    assert_eq!(cursor(&t), (6, 3));
    t.feed(b"\x1b[2e");
    assert_eq!(cursor(&t), (6, 5));
    // Large moves stop at the edges of the scrolling region.
    t.feed(b"\x1b[100a\x1b[100e");
    assert_eq!(cursor(&t), (8, 7));
}

// Ghostty: Terminal.zig "Terminal: cursorRowRelative and cursorColRelative stop at screen edge".
#[test]
fn cursor_row_relative_and_cursor_col_relative_stop_at_screen_edge() {
    let mut t = term(10, 10);
    pos(&mut t, 3, 4);
    t.feed(b"\x1b[2a\x1b[1e");
    assert_eq!(cursor(&t), (5, 3));
    t.feed(b"\x1b[65535a\x1b[65535e");
    assert_eq!(cursor(&t), (9, 9));
}

// Ghostty: Terminal.zig "Terminal: setTopAndBottomMargin simple".
#[test]
fn set_top_and_bottom_margin_simple() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    tb(&mut t, 0, 0);
    clear_dirty(&mut t);
    t.feed(b"\x1b[T");
    let d = t.take_damage();
    // The rows that moved are dirty.
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "\nABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: setTopAndBottomMargin top only".
#[test]
fn set_top_and_bottom_margin_top_only() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    tb(&mut t, 2, 0);
    clear_dirty(&mut t);
    t.feed(b"\x1b[T");
    let d = t.take_damage();
    // Row 0 is dirty in Ghostty because the cursor moves from this row.
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "ABC\n\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: setTopAndBottomMargin top and bottom".
#[test]
fn set_top_and_bottom_margin_top_and_bottom() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    tb(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[T");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(!is_dirty(&d, 2));
    assert_eq!(plain(&t), "\nABC\nGHI");
}

// Ghostty: Terminal.zig "Terminal: setTopAndBottomMargin top equal to bottom".
#[test]
fn set_top_and_bottom_margin_top_equal_to_bottom() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    // Top equal to bottom is ignored, so the whole screen scrolls.
    tb(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[T");
    let d = t.take_damage();
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "\nABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: setLeftAndRightMargin simple".
#[test]
fn set_left_and_right_margin_simple() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    lr_on(&mut t);
    lr(&mut t, 0, 0);
    clear_dirty(&mut t);
    t.feed(b"\x1b[X");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(!is_dirty(&d, 1));
    assert_eq!(plain(&t), " BC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: setLeftAndRightMargin left only".
#[test]
fn set_left_and_right_margin_left_only() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    lr_on(&mut t);
    lr(&mut t, 2, 0);
    // The right margin defaults to the last column: the margins are
    // observable through where insert lines moves cells.
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "A\nDBC\nGEF\n HI");
}

// Ghostty: Terminal.zig "Terminal: setLeftAndRightMargin left and right".
#[test]
fn set_left_and_right_margin_left_and_right() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    lr_on(&mut t);
    lr(&mut t, 1, 2);
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "  C\nABF\nDEI\nGH");
}

// Ghostty: Terminal.zig "Terminal: setLeftAndRightMargin left equal right".
#[test]
fn set_left_and_right_margin_left_equal_right() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    lr_on(&mut t);
    // Left equal to right is ignored, so the margins stay at the edges and
    // insert lines moves whole rows.
    lr(&mut t, 2, 2);
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "\nABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: setLeftAndRightMargin mode 69 unset".
#[test]
fn set_left_and_right_margin_mode_69_unset() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    // DECLRMM is off, so DECSLRM does nothing.
    lr(&mut t, 1, 2);
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "\nABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex".
#[test]
fn reverse_index() {
    let mut t = term(2, 5);
    t.feed(b"A\r\nB\r\nC\x1bMD\r\n\r\n");
    assert_eq!(plain(&t), "A\nBD\nC");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex from the top".
#[test]
fn reverse_index_from_the_top() {
    let mut t = term(2, 5);
    t.feed(b"A\r\nB\r\n\r\n");
    pos(&mut t, 1, 1);
    t.feed(b"\x1bMD\r\n");
    pos(&mut t, 1, 1);
    t.feed(b"\x1bME\r\n");
    assert_eq!(plain(&t), "E\nD\nA\nB");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex top of scrolling region".
#[test]
fn reverse_index_top_of_scrolling_region() {
    let mut t = term(2, 10);
    pos(&mut t, 2, 1);
    t.feed(b"A\r\nB\r\nC\r\nD\r\n");
    tb(&mut t, 2, 5);
    pos(&mut t, 2, 1);
    t.feed(b"\x1bMX");
    assert_eq!(plain(&t), "\nX\nA\nB\nC");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex top of screen".
#[test]
fn reverse_index_top_of_screen() {
    let mut t = term(5, 5);
    t.feed(b"A");
    pos(&mut t, 2, 1);
    t.feed(b"B");
    pos(&mut t, 3, 1);
    t.feed(b"C");
    pos(&mut t, 1, 1);
    t.feed(b"\x1bMX");
    assert_eq!(plain(&t), "X\nA\nB\nC");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex not top of screen".
#[test]
fn reverse_index_not_top_of_screen() {
    let mut t = term(5, 5);
    t.feed(b"A");
    pos(&mut t, 2, 1);
    t.feed(b"B");
    pos(&mut t, 3, 1);
    t.feed(b"C");
    pos(&mut t, 2, 1);
    t.feed(b"\x1bMX");
    assert_eq!(plain(&t), "X\nB\nC");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex top/bottom margins".
#[test]
fn reverse_index_top_bottom_margins() {
    let mut t = term(5, 5);
    t.feed(b"A");
    pos(&mut t, 2, 1);
    t.feed(b"B");
    pos(&mut t, 3, 1);
    t.feed(b"C");
    tb(&mut t, 2, 3);
    pos(&mut t, 2, 1);
    t.feed(b"\x1bM");
    assert_eq!(plain(&t), "A\n\nB");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex outside top/bottom margins".
#[test]
fn reverse_index_outside_top_bottom_margins() {
    let mut t = term(5, 5);
    t.feed(b"A");
    pos(&mut t, 2, 1);
    t.feed(b"B");
    pos(&mut t, 3, 1);
    t.feed(b"C");
    tb(&mut t, 2, 3);
    pos(&mut t, 1, 1);
    t.feed(b"\x1bM");
    assert_eq!(plain(&t), "A\nB\nC");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex left/right margins".
#[test]
fn reverse_index_left_right_margins() {
    let mut t = term(5, 5);
    t.feed(b"ABC");
    pos(&mut t, 2, 1);
    t.feed(b"DEF");
    pos(&mut t, 3, 1);
    t.feed(b"GHI");
    lr_on(&mut t);
    lr(&mut t, 2, 3);
    pos(&mut t, 1, 2);
    t.feed(b"\x1bM");
    assert_eq!(plain(&t), "A\nDBC\nGEF\n HI");
}

// Ghostty: Terminal.zig "Terminal: reverseIndex outside left/right margins".
#[test]
fn reverse_index_outside_left_right_margins() {
    let mut t = term(5, 5);
    t.feed(b"ABC");
    pos(&mut t, 2, 1);
    t.feed(b"DEF");
    pos(&mut t, 3, 1);
    t.feed(b"GHI");
    lr_on(&mut t);
    lr(&mut t, 2, 3);
    pos(&mut t, 1, 1);
    t.feed(b"\x1bM");
    assert_eq!(plain(&t), "ABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: DECALN".
#[test]
fn decaln() {
    let mut t = term(2, 2);
    t.feed(b"A\r\nB");
    clear_dirty(&mut t);
    t.feed(b"\x1b#8");
    assert_eq!(cursor(&t), (0, 0));
    let d = t.take_damage();
    for y in 0..2 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "EE\nEE");
}

// Ghostty: Terminal.zig "Terminal: decaln reset margins".
#[test]
fn decaln_reset_margins() {
    let mut t = term(3, 3);
    origin_on(&mut t);
    tb(&mut t, 2, 3);
    t.feed(b"\x1b#8\x1b[T");
    assert_eq!(plain(&t), "\nEEE\nEEE");
}

// Ghostty: Terminal.zig "Terminal: decaln preserves color".
#[test]
fn decaln_preserves_color() {
    let mut t = term(3, 3);
    t.feed(RED_BG);
    origin_on(&mut t);
    tb(&mut t, 2, 3);
    t.feed(b"\x1b#8\x1b[T");
    assert_eq!(plain(&t), "\nEEE\nEEE");
    // The scrolled-in row keeps the pen's background.
    assert_red_blank(&t, 0, 0..3);
}

// Ghostty: Terminal.zig "Terminal: saveCursor position".
#[test]
fn save_cursor_position() {
    let mut t = term(10, 5);
    pos(&mut t, 1, 5);
    t.feed(b"A\x1b7");
    pos(&mut t, 1, 1);
    t.feed(b"B\x1b8X");
    assert_eq!(plain(&t), "B   AX");
}

// Ghostty: Terminal.zig "Terminal: saveCursor pending wrap state".
#[test]
fn save_cursor_pending_wrap_state() {
    let mut t = term(5, 5);
    pos(&mut t, 1, 5);
    t.feed(b"A\x1b7");
    pos(&mut t, 1, 1);
    t.feed(b"B\x1b8X");
    assert_eq!(plain(&t), "B   A\nX");
}

// Ghostty: Terminal.zig "Terminal: saveCursor origin mode".
#[test]
fn save_cursor_origin_mode() {
    let mut t = term(10, 5);
    origin_on(&mut t);
    t.feed(b"\x1b7");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    tb(&mut t, 2, 4);
    t.feed(b"\x1b8X");
    // Origin mode was on when saved and the saved position is the screen's
    // top left, which DECRC restores as an absolute position.
    assert_eq!(plain(&t), "X");
    // The restored origin mode is on: row 1 now means the region's top row.
    pos(&mut t, 1, 1);
    assert_eq!(cursor(&t), (2, 1));
}

// Ghostty: Terminal.zig "Terminal: saveCursor resize".
#[test]
fn save_cursor_resize() {
    let mut t = term(10, 5);
    pos(&mut t, 1, 10);
    t.feed(b"\x1b7");
    t.resize(5, 5);
    t.feed(b"\x1b8X");
    assert_eq!(plain(&t), "    X");
}

// Ghostty: Terminal.zig "Terminal: saveCursor protected pen".
#[test]
fn save_cursor_protected_pen() {
    let mut t = term(10, 5);
    // ESC V (SPA) turns protection on for what is printed next.
    t.feed(b"\x1bV");
    pos(&mut t, 1, 10);
    t.feed(b"\x1b7");
    // ESC W (EPA) turns it off.
    t.feed(b"\x1bW");
    pos(&mut t, 1, 1);
    t.feed(b"a");
    // The restore brings the protected pen back.
    t.feed(b"\x1b8b");
    // A selective erase of the whole screen keeps only the protected cell.
    t.feed(b"\x1b[?2J");
    assert_eq!(plain(&t), "         b");
}

// Ghostty: Terminal.zig "Terminal: setProtectedMode".
#[test]
fn set_protected_mode() {
    let mut t = term(10, 3);
    // Off at the start: A is not protected.
    t.feed(b"A");
    // ISO (ESC V), DEC (CSI 1 " q) and off again (ESC W, CSI 0 " q, CSI 2 " q).
    t.feed(b"\x1bVB\x1bWC");
    t.feed(b"\x1b[1\"qD\x1b[0\"qE");
    t.feed(b"\x1b[1\"qF\x1b[2\"qG");
    assert_eq!(plain(&t), "ABCDEFG");
    // DECSEL leaves the protected cells (B, D, F).
    t.feed(b"\x1b[?2K");
    assert_eq!(plain(&t), " B D F");
}

// Ghostty: Terminal.zig "Terminal: printRepeat simple".
#[test]
fn print_repeat_simple() {
    let mut t = term(5, 5);
    t.feed(b"A");
    clear_dirty(&mut t);
    t.feed(b"\x1b[b");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "AA");
}

// Ghostty: Terminal.zig "Terminal: printRepeat wrap".
#[test]
fn print_repeat_wrap() {
    let mut t = term(5, 5);
    t.feed(b"    A");
    clear_dirty(&mut t);
    t.feed(b"\x1b[b");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "    A\nA");
}

// Ghostty: Terminal.zig "Terminal: printRepeat no previous character".
#[test]
fn print_repeat_no_previous_character() {
    let mut t = term(5, 5);
    clear_dirty(&mut t);
    t.feed(b"\x1b[b");
    assert_eq!(t.take_damage(), Damage::Rows(vec![]));
    assert_eq!(plain(&t), "");
}

// Ghostty: Terminal.zig "Terminal: print right margin wrap".
#[test]
fn print_right_margin_wrap() {
    let mut t = term(10, 5);
    t.feed(b"123456789");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 5);
    t.feed(b"XY");
    assert_eq!(plain(&t), "1234X6789\n  Y");
    // The text stopped at a margin, not at the edge of the screen, so the
    // row does not continue onto the next.
    assert!(!t.dump().active[0].soft_wrapped);
}

// Ghostty: Terminal.zig "Terminal: print right margin wrap dirty tracking".
#[test]
fn print_right_margin_wrap_dirty_tracking() {
    let mut t = term(10, 5);
    t.feed(b"123456789");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 5);
    // Writing X on the first line marks only that line dirty.
    clear_dirty(&mut t);
    t.feed(b"X");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(!is_dirty(&d, 1));
    // Writing Y wraps. It marks both rows dirty because the cursor moved.
    t.feed(b"Y");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert_eq!(plain(&t), "1234X6789\n  Y");
}

// Ghostty: Terminal.zig "Terminal: print right margin outside".
#[test]
fn print_right_margin_outside() {
    let mut t = term(10, 5);
    t.feed(b"123456789");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 6);
    clear_dirty(&mut t);
    t.feed(b"XY");
    assert_eq!(plain(&t), "12345XY89");
    assert!(is_dirty(&t.take_damage(), 0));
}

// Ghostty: Terminal.zig "Terminal: print right margin outside wrap".
#[test]
fn print_right_margin_outside_wrap() {
    let mut t = term(10, 5);
    t.feed(b"123456789");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 10);
    t.feed(b"XY");
    assert_eq!(plain(&t), "123456789X\n  Y");
}
