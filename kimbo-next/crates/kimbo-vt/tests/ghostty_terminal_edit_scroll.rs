// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Ghostty's tests for SU and SD (`scrollUp` is `CSI n S`, `scrollDown` is
//! `CSI n T`) and for what scrolling does to scrollback, driven through the
//! byte stream.
//!
//! Where Ghostty checks that the viewport moved, these check that the rows
//! went into the scrollback.

mod common;

use common::*;

// Ghostty: Terminal.zig "Terminal: scrollUp simple".
#[test]
fn scroll_up_simple() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    pos(&mut t, 2, 2);
    let before = cursor(&t);
    t.feed(b"\x1b[S");
    assert_eq!(cursor(&t), before);
    // The whole screen scrolled: the top row went into scrollback.
    assert_eq!(t.dump().scrollback.len(), 1);
    assert_eq!(plain(&t), "DEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: scrollUp top/bottom scroll region".
#[test]
fn scroll_up_top_bottom_scroll_region() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    tb(&mut t, 2, 3);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[S");
    let d = t.take_damage();
    // Row 0 is dirty in Ghostty because the cursor moves from this row.
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert_eq!(plain(&t), "ABC\nGHI");
    // The region does not reach the top, so nothing went to scrollback.
    assert!(t.dump().scrollback.is_empty());
}

// Ghostty: Terminal.zig "Terminal: scrollUp left/right scroll region".
#[test]
fn scroll_up_left_right_scroll_region() {
    let mut t = term(10, 10);
    print_string(&mut t, "ABC123\nDEF456\nGHI789");
    lr_on(&mut t);
    lr(&mut t, 2, 4);
    pos(&mut t, 2, 2);
    let before = cursor(&t);
    clear_dirty(&mut t);
    t.feed(b"\x1b[S");
    assert_eq!(cursor(&t), before);
    let d = t.take_damage();
    for y in 0..3 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "AEF423\nDHI756\nG   89");
    // Left and right margins keep rows out of scrollback.
    assert!(t.dump().scrollback.is_empty());
}

// Ghostty: Terminal.zig "Terminal: scrollUp preserves pending wrap".
#[test]
fn scroll_up_preserves_pending_wrap() {
    let mut t = term(5, 5);
    pos(&mut t, 1, 5);
    t.feed(b"A");
    pos(&mut t, 2, 5);
    t.feed(b"B");
    pos(&mut t, 3, 5);
    t.feed(b"C\x1b[SX");
    assert_eq!(plain(&t), "    B\n    C\n\nX");
}

// Ghostty: Terminal.zig "Terminal: scrollUp full top/bottom region".
#[test]
fn scroll_up_full_top_bottom_region() {
    let mut t = term(5, 5);
    t.feed(b"top");
    pos(&mut t, 5, 1);
    t.feed(b"ABCDE");
    tb(&mut t, 2, 5);
    clear_dirty(&mut t);
    t.feed(b"\x1b[4S");
    let d = t.take_damage();
    // Row 0 is dirty in Ghostty because the cursor moves from this row.
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert_eq!(plain(&t), "top");
}

// Ghostty: Terminal.zig "Terminal: scrollUp full top/bottomleft/right scroll region".
#[test]
fn scroll_up_full_top_bottom_left_right_scroll_region() {
    let mut t = term(5, 5);
    t.feed(b"top");
    pos(&mut t, 5, 1);
    t.feed(b"ABCDE");
    lr_on(&mut t);
    tb(&mut t, 2, 5);
    lr(&mut t, 2, 4);
    clear_dirty(&mut t);
    t.feed(b"\x1b[4S");
    let d = t.take_damage();
    // Row 0 is dirty in Ghostty because the cursor moves from this row.
    for y in 0..5 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "top\n\n\n\nA   E");
}

// Ghostty: Terminal.zig "Terminal: scrollUp creates scrollback in primary screen".
#[test]
fn scroll_up_creates_scrollback_in_primary_screen() {
    let mut t = term(5, 5);
    t.feed(b"AAAAA\r\nBBBBB\r\nCCCCC\r\nDDDDD\r\nEEEEE");
    clear_dirty(&mut t);
    // One step pushes "AAAAA" into scrollback.
    t.feed(b"\x1b[S");
    // The cursor row (the new empty row) is dirty.
    assert!(is_dirty(&t.take_damage(), 4));
    assert_eq!(plain(&t), "BBBBB\nCCCCC\nDDDDD\nEEEEE");
    assert_eq!(screen_text(&t), "AAAAA\nBBBBB\nCCCCC\nDDDDD\nEEEEE");
}

// Ghostty: Terminal.zig "Terminal: scrollUp with max_scrollback_bytes zero".
#[test]
fn scroll_up_with_max_scrollback_bytes_zero() {
    let mut t = term_no_scrollback(5, 5);
    t.feed(b"AAAAA\r\nBBBBB\r\nCCCCC");
    t.feed(b"\x1b[S");
    assert_eq!(plain(&t), "BBBBB\nCCCCC");
    // Nothing is kept, so scrolling to the top shows the same rows.
    assert_eq!(screen_text(&t), "BBBBB\nCCCCC");
}

// Ghostty: Terminal.zig "Terminal: scrollUp with max_scrollback_bytes zero and top margin".
#[test]
fn scroll_up_with_max_scrollback_bytes_zero_and_top_margin() {
    let mut t = term_no_scrollback(5, 5);
    t.feed(b"AAAAA\r\nBBBBB\r\nCCCCC\r\nDDDDD");
    tb(&mut t, 2, 5);
    t.feed(b"\x1b[S");
    // First row preserved, rest scrolled.
    assert_eq!(plain(&t), "AAAAA\nCCCCC\nDDDDD");
}

// Ghostty: Terminal.zig "Terminal: scrollUp with max_scrollback_bytes zero and left/right margin".
#[test]
fn scroll_up_with_max_scrollback_bytes_zero_and_left_right_margin() {
    let mut t = term_no_scrollback(10, 5);
    t.feed(b"AAAAABBBBB\r\nCCCCCDDDDD\r\nEEEEEFFFFF");
    lr_on(&mut t);
    lr(&mut t, 2, 6);
    t.feed(b"\x1b[S");
    // Columns 1 to 5 scroll; column 0 and columns 6 and up are preserved.
    assert_eq!(plain(&t), "ACCCCDBBBB\nCEEEEFDDDD\nE     FFFF");
}

// Ghostty: Terminal.zig "Terminal: scrollUp top region no scrollback".
#[test]
fn scroll_up_top_region_no_scrollback() {
    let mut t = term_no_scrollback(5, 5);
    print_string(&mut t, "A\nB\nC\nD\nE");
    tb(&mut t, 1, 3);
    t.feed(b"\x1b[S");
    // The region scrolled and the scrolled-out row is discarded.
    assert_eq!(plain(&t), "B\nC\n\nD\nE");
    assert_eq!(screen_text(&t), "B\nC\n\nD\nE");
}

// Ghostty: Terminal.zig "Terminal: scrollDown simple".
#[test]
fn scroll_down_simple() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    pos(&mut t, 2, 2);
    let before = cursor(&t);
    clear_dirty(&mut t);
    t.feed(b"\x1b[T");
    assert_eq!(cursor(&t), before);
    let d = t.take_damage();
    for y in 0..5 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "\nABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: scrollDown outside of scroll region".
#[test]
fn scroll_down_outside_of_scroll_region() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    tb(&mut t, 3, 4);
    pos(&mut t, 2, 2);
    let before = cursor(&t);
    clear_dirty(&mut t);
    t.feed(b"\x1b[T");
    assert_eq!(cursor(&t), before);
    let d = t.take_damage();
    assert!(!is_dirty(&d, 0));
    // Row 1 is dirty in Ghostty because the cursor moves from this row.
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert!(is_dirty(&d, 3));
    assert_eq!(plain(&t), "ABC\nDEF\n\nGHI");
}

// Ghostty: Terminal.zig "Terminal: scrollDown left/right scroll region".
#[test]
fn scroll_down_left_right_scroll_region() {
    let mut t = term(10, 10);
    print_string(&mut t, "ABC123\nDEF456\nGHI789");
    lr_on(&mut t);
    lr(&mut t, 2, 4);
    pos(&mut t, 2, 2);
    let before = cursor(&t);
    clear_dirty(&mut t);
    t.feed(b"\x1b[T");
    assert_eq!(cursor(&t), before);
    let d = t.take_damage();
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "A   23\nDBC156\nGEF489\n HI7");
}

// Ghostty: Terminal.zig "Terminal: scrollDown outside of left/right scroll region".
#[test]
fn scroll_down_outside_of_left_right_scroll_region() {
    let mut t = term(10, 10);
    print_string(&mut t, "ABC123\nDEF456\nGHI789");
    lr_on(&mut t);
    lr(&mut t, 2, 4);
    pos(&mut t, 1, 1);
    let before = cursor(&t);
    clear_dirty(&mut t);
    t.feed(b"\x1b[T");
    assert_eq!(cursor(&t), before);
    let d = t.take_damage();
    for y in 0..4 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "A   23\nDBC156\nGEF489\n HI7");
}

// Ghostty: Terminal.zig "Terminal: scrollDown preserves pending wrap".
#[test]
fn scroll_down_preserves_pending_wrap() {
    let mut t = term(5, 10);
    pos(&mut t, 1, 5);
    t.feed(b"A");
    pos(&mut t, 2, 5);
    t.feed(b"B");
    pos(&mut t, 3, 5);
    t.feed(b"C\x1b[TX");
    assert_eq!(plain(&t), "\n    A\n    B\nX   C");
}
