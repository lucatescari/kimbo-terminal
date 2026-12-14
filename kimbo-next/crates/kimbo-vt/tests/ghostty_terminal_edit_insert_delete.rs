// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Ghostty's tests for IL, DL, ICH, DCH, DECIC, DECDC, DECBI and DECFI,
//! driven through the byte stream.
//!
//! `insertLines(n)` is `CSI n L`, `deleteLines(n)` is `CSI n M`,
//! `insertBlanks(n)` is `CSI n @`, `deleteChars(n)` is `CSI n P`,
//! `insertColumns(n)` is `CSI n ' }`, `deleteColumns(n)` is `CSI n ' ~`,
//! `backIndex` is `ESC 6` and `forwardIndex` is `ESC 9`.
//!
//! Ghostty sets margins by writing `scrolling_region` fields directly in
//! some tests, which does not move the cursor. DECSLRM homes the cursor, so
//! where a test needs the cursor (and its pending wrap) to stay put, it
//! saves the cursor with DECSC before the margins and restores it with
//! DECRC after them.

mod common;

use common::*;
use kimbo_vt::storage::page::ROWS_PER_PAGE;
use kimbo_vt::Terminal;

/// Row `y` of the active area: its text and whether it soft-wraps.
fn row(t: &Terminal, y: usize) -> (String, bool) {
    let d = t.dump();
    (d.active[y].text(), d.active[y].soft_wrapped)
}

/// Fill the screen the way the page-boundary tests do: `ROWS_PER_PAGE - 3`
/// line feeds, so the active area (5 rows) straddles two pages, then five
/// rows of text.
fn straddle_two_pages() -> Terminal {
    let mut t = term(10, 5);
    for _ in 0..ROWS_PER_PAGE - 3 {
        t.feed(b"\n");
    }
    t.feed(b"1AAAA\r\n2BBBB\r\n3CCCC\r\n4DDDD\r\n5EEEE");
    t
}

// Ghostty: Terminal.zig "Terminal: insertLines simple".
#[test]
fn insert_lines_simple() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    pos(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    assert!(!is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert!(is_dirty(&d, 3));
    assert_eq!(plain(&t), "ABC\n\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: insertLines colors with bg color".
#[test]
fn insert_lines_colors_with_bg_color() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    pos(&mut t, 2, 2);
    t.feed(RED_BG);
    t.feed(b"\x1b[L");
    assert_eq!(plain(&t), "ABC\n\nDEF\nGHI");
    assert_red_blank(&t, 1, 0..5);
}

// Ghostty: Terminal.zig "Terminal: insertLines outside of scroll region".
#[test]
fn insert_lines_outside_of_scroll_region() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    tb(&mut t, 3, 4);
    pos(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    for y in 0..3 {
        assert!(!is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "ABC\nDEF\nGHI");
}

// Ghostty: Terminal.zig "Terminal: insertLines top/bottom scroll region".
#[test]
fn insert_lines_top_bottom_scroll_region() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI\n123");
    tb(&mut t, 1, 3);
    pos(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    assert!(!is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert!(!is_dirty(&d, 3));
    assert_eq!(plain(&t), "ABC\n\nDEF\n123");
}

// Ghostty: Terminal.zig "Terminal: insertLines across page boundary marks all shifted rows dirty".
#[test]
fn insert_lines_across_page_boundary_marks_all_shifted_rows_dirty() {
    let mut t = straddle_two_pages();
    // The active area covers two pages: rows 0 to 2 on the first, 3 and 4
    // on the second (the engine keeps 64 rows per page).
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    for y in 0..5 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "\n1AAAA\n2BBBB\n3CCCC\n4DDDD");
}

// Ghostty: Terminal.zig "Terminal: insertLines (legacy test)".
#[test]
fn insert_lines_legacy_test() {
    let mut t = term(2, 5);
    t.feed(b"A\r\nB\r\nC\r\nD\r\nE");
    pos(&mut t, 2, 1);
    t.feed(b"\x1b[2L");
    assert_eq!(plain(&t), "A\n\n\nB\nC");
}

// Ghostty: Terminal.zig "Terminal: insertLines zero".
#[test]
fn insert_lines_zero() {
    let mut t = term(2, 5);
    t.feed(b"A\r\nB");
    pos(&mut t, 1, 1);
    // CSI 0 L inserts nothing.
    t.feed(b"\x1b[0L");
    assert_eq!(plain(&t), "A\nB");
}

// Ghostty: Terminal.zig "Terminal: insertLines with scroll region".
#[test]
fn insert_lines_with_scroll_region() {
    let mut t = term(2, 6);
    t.feed(b"A\r\nB\r\nC\r\nD\r\nE");
    tb(&mut t, 1, 2);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(!is_dirty(&d, 2));
    t.feed(b"X");
    assert_eq!(plain(&t), "X\nA\nC\nD\nE");
}

// Ghostty: Terminal.zig "Terminal: insertLines more than remaining".
#[test]
fn insert_lines_more_than_remaining() {
    let mut t = term(2, 5);
    t.feed(b"A\r\nB\r\nC\r\nD\r\nE");
    pos(&mut t, 2, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[20L");
    let d = t.take_damage();
    assert!(!is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert_eq!(plain(&t), "A");
}

// Ghostty: Terminal.zig "Terminal: insertLines resets pending wrap".
#[test]
fn insert_lines_resets_pending_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[LB");
    assert_eq!(plain(&t), "B\nABCDE");
}

// Ghostty: Terminal.zig "Terminal: insertLines resets wrap".
#[test]
fn insert_lines_resets_wrap() {
    let mut t = term(3, 3);
    t.feed(b"1\r\nABCDEF");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[LX");
    assert_eq!(plain(&t), "X\n1\nABC");
    assert!(!row(&t, 2).1, "the row whose continuation was pushed out");
}

// Ghostty: Terminal.zig "Terminal: insertLines left/right scroll region".
#[test]
fn insert_lines_left_right_scroll_region() {
    let mut t = term(10, 10);
    print_string(&mut t, "ABC123\nDEF456\nGHI789");
    lr_on(&mut t);
    lr(&mut t, 2, 4);
    pos(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[L");
    let d = t.take_damage();
    assert!(!is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert!(is_dirty(&d, 3));
    assert_eq!(plain(&t), "ABC123\nD   56\nGEF489\n HI7");
}

// Ghostty: Terminal.zig "Terminal: insertLines preserves wrap of rows shifted together".
#[test]
fn insert_lines_preserves_wrap_of_rows_shifted_together() {
    let mut t = term(3, 4);
    t.feed(b"ABCDE");
    tb(&mut t, 1, 3);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[L");
    // The unwrapped text is "\nABCDE": the wrapped pair moved down as one.
    assert_eq!(row(&t, 0), (String::new(), false));
    assert_eq!(row(&t, 1), ("ABC".to_string(), true));
    assert_eq!(row(&t, 2), ("DE".to_string(), false));
}

/// The soft-wrap state of the 8 rows as in Ghostty's table: `w` wraps into
/// the next row, `c` continues the previous row, `b` is both and `.` is
/// neither.
fn wrap_states(t: &Terminal) -> String {
    let d = t.dump();
    (0..d.active.len())
        .map(|y| {
            let wraps = d.active[y].soft_wrapped;
            let continues = d.active[y].wrap_continuation;
            match (wraps, continues) {
                (true, true) => 'b',
                (true, false) => 'w',
                (false, true) => 'c',
                (false, false) => '.',
            }
        })
        .collect()
}

// Ghostty: Terminal.zig "Terminal: insertLines and deleteLines soft wrap state".
#[test]
fn insert_lines_and_delete_lines_soft_wrap_state() {
    // Four lines of 13 characters at 10 columns. Rows 1, 3, 5, and 7 wrap,
    // and rows 2, 4, 6, and 8 continue them.
    let fill = "\x1b[H\
        aaaaaaaaaaAAA\r\n\
        bbbbbbbbbbBBB\r\n\
        ccccccccccCCC\r\n\
        ddddddddddDDD";
    let cases: &[(&str, &str)] = &[
        ("", "wcwcwcwc"),
        // Rows that move together keep their state. A row stops wrapping
        // when its continuation is pushed out of the region.
        ("\x1b[3;1H\x1b[L", "wc.wcwc."),
        ("\x1b[3;1H\x1b[3L", "wc...wc."),
        ("\x1b[3;1H\x1b[99L", "wc......"),
        ("\x1b[3;1H\x1b[2M", "wcwcwc.."),
        ("\x1b[3;1H\x1b[99M", "wc......"),
        // Inserting between the two rows of a pair splits it.
        ("\x1b[2;1H\x1b[L", "...wcwc."),
        ("\x1b[3;6r\x1b[4;1H\x1b[L", "wc....wc"),
        // Deleting one row of a pair leaves the other on its own.
        ("\x1b[3;1H\x1b[M", "wc.wcwc."),
        ("\x1b[2;1H\x1b[M", ".wcwcwc."),
        ("\x1b[4;1H\x1b[2M", "wc..wc.."),
        ("\x1b[3;6r\x1b[4;1H\x1b[M", "wc.wc.wc"),
        // A region with a pair on each side of both edges. The pairs inside
        // it move whole.
        ("\x1b[3;6r\x1b[3;1H\x1b[L", "wc.wc.wc"),
        ("\x1b[3;6r\x1b[3;1H\x1b[M", "wc.wc.wc"),
        // A region whose top and bottom edges each split a pair. The rows
        // outside it lose the row they wrapped into or continued.
        ("\x1b[2;5r\x1b[2;1H\x1b[L", "...wc.wc"),
        ("\x1b[2;5r\x1b[2;1H\x1b[M", ".wc...wc"),
        // SU, SD, and RI go through the same code.
        ("\x1b[2;5r\x1b[S", ".wc...wc"),
        ("\x1b[2;5r\x1b[T", "...wc.wc"),
        ("\x1b[2;5r\x1b[2;1H\x1bM", "...wc.wc"),
        // Left and right margins move cells, not rows, so every row keeps
        // its state. This is what xterm does.
        ("\x1b[?69h\x1b[3;8s\x1b[3;3H\x1b[L", "wcwcwcwc"),
        ("\x1b[?69h\x1b[3;8s\x1b[3;3H\x1b[M", "wcwcwcwc"),
    ];
    for (ops, expected) in cases {
        let mut t = term(10, 8);
        t.feed(fill.as_bytes());
        t.feed(ops.as_bytes());
        assert_eq!(wrap_states(&t), *expected, "after {ops:?}");
    }
}

// Ghostty: Terminal.zig "Terminal: insertLines and deleteLines keep soft wraps across a page boundary".
#[test]
fn insert_lines_and_delete_lines_keep_soft_wraps_across_a_page_boundary() {
    // Insert a line above three wrapped pairs, then delete it again. The
    // second pair has one row on each page, so both directions copy a row
    // and its state to another page.
    let mut t = term(5, 7);
    for _ in 0..ROWS_PER_PAGE - 3 {
        t.feed(b"\n");
    }
    t.feed(b"aaaaaAA\r\nbbbbbBB\r\ncccccCC");
    pos(&mut t, 2, 1);
    t.feed(b"\x1b[L");
    let d = t.dump();
    let texts: Vec<String> = d.active.iter().map(|r| r.text()).collect();
    assert_eq!(texts, ["", "", "aaaaa", "AA", "bbbbb", "BB", "ccccc"]);
    let wraps: Vec<bool> = d.active.iter().map(|r| r.soft_wrapped).collect();
    assert_eq!(wraps, [false, false, true, false, true, false, false]);
    let continues: Vec<bool> = d.active.iter().map(|r| r.wrap_continuation).collect();
    assert_eq!(continues, [false, false, false, true, false, true, false]);

    t.feed(b"\x1b[M");
    let d = t.dump();
    let texts: Vec<String> = d.active.iter().map(|r| r.text()).collect();
    assert_eq!(texts, ["", "aaaaa", "AA", "bbbbb", "BB", "ccccc", ""]);
    let wraps: Vec<bool> = d.active.iter().map(|r| r.soft_wrapped).collect();
    assert_eq!(wraps, [false, true, false, true, false, false, false]);
    let continues: Vec<bool> = d.active.iter().map(|r| r.wrap_continuation).collect();
    assert_eq!(continues, [false, false, true, false, true, false, false]);
}

// Ghostty: Terminal.zig "Terminal: deleteLines simple".
#[test]
fn delete_lines_simple() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    pos(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[M");
    let d = t.take_damage();
    assert!(!is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert!(is_dirty(&d, 3));
    assert_eq!(plain(&t), "ABC\nGHI");
}

// Ghostty: Terminal.zig "Terminal: deleteLines colors with bg color".
#[test]
fn delete_lines_colors_with_bg_color() {
    let mut t = term(5, 5);
    print_string(&mut t, "ABC\nDEF\nGHI");
    pos(&mut t, 2, 2);
    t.feed(RED_BG);
    t.feed(b"\x1b[M");
    assert_eq!(plain(&t), "ABC\nGHI");
    assert_red_blank(&t, 4, 0..5);
}

// Ghostty: Terminal.zig "Terminal: deleteLines across page boundary marks all shifted rows dirty".
#[test]
fn delete_lines_across_page_boundary_marks_all_shifted_rows_dirty() {
    let mut t = straddle_two_pages();
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[M");
    let d = t.take_damage();
    for y in 0..5 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "2BBBB\n3CCCC\n4DDDD\n5EEEE");
}

// Ghostty: Terminal.zig "Terminal: deleteLines (legacy)".
#[test]
fn delete_lines_legacy() {
    let mut t = term(80, 80);
    t.feed(b"A\r\nB\r\nC\r\nD");
    t.feed(b"\x1b[2A\x1b[M");
    t.feed(b"E\r\n");
    assert_eq!(cursor(&t), (0, 2));
    assert_eq!(plain(&t), "A\nE\nD");
}

// Ghostty: Terminal.zig "Terminal: deleteLines with scroll region".
#[test]
fn delete_lines_with_scroll_region() {
    let mut t = term(80, 80);
    t.feed(b"A\r\nB\r\nC\r\nD");
    tb(&mut t, 1, 3);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[M");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert!(!is_dirty(&d, 3));
    t.feed(b"E\r\n");
    assert_eq!(plain(&t), "E\nC\n\nD");
}

// Ghostty: Terminal.zig "Terminal: deleteLines with scroll region, large count".
#[test]
fn delete_lines_with_scroll_region_large_count() {
    let mut t = term(80, 80);
    t.feed(b"A\r\nB\r\nC\r\nD");
    tb(&mut t, 1, 3);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[5M");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert!(is_dirty(&d, 2));
    assert!(!is_dirty(&d, 3));
    t.feed(b"E\r\n");
    assert_eq!(plain(&t), "E\n\n\nD");
}

// Ghostty: Terminal.zig "Terminal: deleteLines with scroll region, cursor outside of region".
#[test]
fn delete_lines_with_scroll_region_cursor_outside_of_region() {
    let mut t = term(80, 80);
    t.feed(b"A\r\nB\r\nC\r\nD");
    tb(&mut t, 1, 3);
    pos(&mut t, 4, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[M");
    let d = t.take_damage();
    for y in 0..4 {
        assert!(!is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "A\nB\nC\nD");
}

// Ghostty: Terminal.zig "Terminal: deleteLines resets pending wrap".
#[test]
fn delete_lines_resets_pending_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[MB");
    assert_eq!(plain(&t), "B");
}

// Ghostty: Terminal.zig "Terminal: deleteLines resets wrap".
#[test]
fn delete_lines_resets_wrap() {
    let mut t = term(3, 3);
    t.feed(b"1\r\nABCDEF");
    tb(&mut t, 1, 2);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[MX");
    assert_eq!(plain(&t), "XBC\n\nDEF");
    for y in 0..3 {
        assert!(!row(&t, y).1, "row {y} wraps");
    }
}

// Ghostty: Terminal.zig "Terminal: deleteLines left/right scroll region".
#[test]
fn delete_lines_left_right_scroll_region() {
    let mut t = term(10, 10);
    print_string(&mut t, "ABC123\nDEF456\nGHI789");
    lr_on(&mut t);
    lr(&mut t, 2, 4);
    pos(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[M");
    let d = t.take_damage();
    assert!(!is_dirty(&d, 0));
    for y in 1..3 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "ABC123\nDHI756\nG   89");
}

// Ghostty: Terminal.zig "Terminal: deleteLines left/right scroll region from top".
#[test]
fn delete_lines_left_right_scroll_region_from_top() {
    let mut t = term(10, 10);
    print_string(&mut t, "ABC123\nDEF456\nGHI789");
    lr_on(&mut t);
    lr(&mut t, 2, 4);
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[M");
    let d = t.take_damage();
    for y in 0..3 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "AEF423\nDHI756\nG   89");
}

// Ghostty: Terminal.zig "Terminal: deleteLines left/right scroll region high count".
#[test]
fn delete_lines_left_right_scroll_region_high_count() {
    let mut t = term(10, 10);
    print_string(&mut t, "ABC123\nDEF456\nGHI789");
    lr_on(&mut t);
    lr(&mut t, 2, 4);
    pos(&mut t, 2, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[100M");
    let d = t.take_damage();
    assert!(!is_dirty(&d, 0));
    for y in 1..3 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    assert_eq!(plain(&t), "ABC123\nD   56\nG   89");
}

// Ghostty: Terminal.zig "Terminal: deleteLines zero".
#[test]
fn delete_lines_zero() {
    let mut t = term(2, 5);
    t.feed(b"A\r\nB");
    pos(&mut t, 1, 1);
    // CSI 0 M deletes nothing.
    t.feed(b"\x1b[0M");
    assert_eq!(plain(&t), "A\nB");
}

// Ghostty: Terminal.zig "Terminal: deleteLines preserves wrap of rows shifted together".
#[test]
fn delete_lines_preserves_wrap_of_rows_shifted_together() {
    let mut t = term(3, 4);
    t.feed(b"1\r\nABCDE");
    tb(&mut t, 1, 3);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[M");
    // The unwrapped text is "ABCDE": the wrapped pair moved up as one.
    assert_eq!(row(&t, 0), ("ABC".to_string(), true));
    assert_eq!(row(&t, 1), ("DE".to_string(), false));
    assert_eq!(row(&t, 2), (String::new(), false));
}

// Ghostty: Terminal.zig "Terminal: insertBlanks".
#[test]
fn insert_blanks() {
    let mut t = term(5, 2);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2@");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(!is_dirty(&d, 1));
    assert_eq!(plain(&t), "  ABC");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks pushes off end".
#[test]
fn insert_blanks_pushes_off_end() {
    let mut t = term(3, 2);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2@");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "  A");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks more than size".
#[test]
fn insert_blanks_more_than_size() {
    let mut t = term(3, 2);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[5@");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks no scroll region, fits".
#[test]
fn insert_blanks_no_scroll_region_fits() {
    let mut t = term(10, 10);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2@");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "  ABC");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks preserves background sgr".
#[test]
fn insert_blanks_preserves_background_sgr() {
    let mut t = term(10, 10);
    t.feed(b"ABC");
    pos(&mut t, 1, 1);
    t.feed(RED_BG);
    t.feed(b"\x1b[2@");
    assert_eq!(plain(&t), "  ABC");
    assert_red_blank(&t, 0, 0..2);
}

// Ghostty: Terminal.zig "Terminal: insertBlanks shift off screen".
#[test]
fn insert_blanks_shift_off_screen() {
    let mut t = term(5, 10);
    t.feed(b"  ABC");
    pos(&mut t, 1, 3);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2@");
    assert!(is_dirty(&t.take_damage(), 0));
    t.feed(b"X");
    assert_eq!(plain(&t), "  X A");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks inside left/right scroll region".
#[test]
fn insert_blanks_inside_left_right_scroll_region() {
    let mut t = term(10, 10);
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 3);
    t.feed(b"ABC");
    pos(&mut t, 1, 3);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2@");
    assert!(is_dirty(&t.take_damage(), 0));
    t.feed(b"X");
    assert_eq!(plain(&t), "  X A");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks outside left/right scroll region".
#[test]
fn insert_blanks_outside_left_right_scroll_region() {
    let mut t = term(6, 10);
    pos(&mut t, 1, 4);
    t.feed(b"ABC");
    // Ghostty writes the margins without moving the cursor: save the
    // cursor, set them and restore it, pending wrap included.
    t.feed(b"\x1b7");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    t.feed(b"\x1b8");
    clear_dirty(&mut t);
    t.feed(b"\x1b[2@");
    assert!(!is_dirty(&t.take_damage(), 0));
    // The pending wrap was reset even though the cursor is outside the
    // margins, so X overwrites the last column.
    t.feed(b"X");
    assert_eq!(plain(&t), "   ABX");
}

// Ghostty: Terminal.zig "Terminal: insertBlanks left/right scroll region large count".
#[test]
fn insert_blanks_left_right_scroll_region_large_count() {
    let mut t = term(10, 10);
    origin_on(&mut t);
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1b[140@");
    assert!(is_dirty(&t.take_damage(), 0));
    t.feed(b"X");
    assert_eq!(plain(&t), "  X");
}

// Ghostty: Terminal.zig "Terminal: deleteChars".
#[test]
fn delete_chars() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE");
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2P");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "ADE");
}

// Ghostty: Terminal.zig "Terminal: deleteChars zero count".
#[test]
fn delete_chars_zero_count() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE");
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    // CSI 0 P deletes nothing, as `deleteChars(0)` does.
    t.feed(b"\x1b[0P");
    assert!(!is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "ABCDE");
}

// Ghostty: Terminal.zig "Terminal: deleteChars more than half".
#[test]
fn delete_chars_more_than_half() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE");
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[3P");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "AE");
}

// Ghostty: Terminal.zig "Terminal: deleteChars more than line width".
#[test]
fn delete_chars_more_than_line_width() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE");
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[10P");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "A");
}

// Ghostty: Terminal.zig "Terminal: deleteChars should shift left".
#[test]
fn delete_chars_should_shift_left() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE");
    pos(&mut t, 1, 2);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1P");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "ACDE");
}

// Ghostty: Terminal.zig "Terminal: deleteChars resets pending wrap".
#[test]
fn delete_chars_resets_pending_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1PX");
    assert_eq!(plain(&t), "ABCDX");
}

// Ghostty: Terminal.zig "Terminal: deleteChars resets wrap".
#[test]
fn delete_chars_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE123");
    assert!(row(&t, 0).1);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[1P");
    assert!(!row(&t, 0).1);
    t.feed(b"X");
    assert_eq!(plain(&t), "XCDE\n123");
}

// Ghostty: Terminal.zig "Terminal: deleteChars simple operation".
#[test]
fn delete_chars_simple_operation() {
    let mut t = term(10, 10);
    t.feed(b"ABC123");
    pos(&mut t, 1, 3);
    clear_dirty(&mut t);
    t.feed(b"\x1b[2P");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "AB23");
}

// Ghostty: Terminal.zig "Terminal: deleteChars preserves background sgr".
#[test]
fn delete_chars_preserves_background_sgr() {
    let mut t = term(10, 10);
    t.feed(b"ABC123");
    pos(&mut t, 1, 3);
    t.feed(RED_BG);
    t.feed(b"\x1b[2P");
    assert_eq!(plain(&t), "AB23");
    assert_red_blank(&t, 0, 8..10);
}

// Ghostty: Terminal.zig "Terminal: deleteChars outside scroll region".
#[test]
fn delete_chars_outside_scroll_region() {
    let mut t = term(6, 10);
    t.feed(b"ABC123");
    // Margins without moving the cursor (see the module docs).
    t.feed(b"\x1b7");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    t.feed(b"\x1b8");
    clear_dirty(&mut t);
    t.feed(b"\x1b[2P");
    assert!(!is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "ABC123");
    // The cursor is outside the margins, so DCH did nothing and left the
    // pending wrap alone: the next character wraps, to the left margin.
    t.feed(b"X");
    assert_eq!(plain(&t), "ABC123\n  X");
}

// Ghostty: Terminal.zig "Terminal: deleteChars inside scroll region".
#[test]
fn delete_chars_inside_scroll_region() {
    let mut t = term(6, 10);
    t.feed(b"ABC123");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 4);
    clear_dirty(&mut t);
    t.feed(b"\x1b[1P");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(plain(&t), "ABC2 3");
}

// Ghostty: Terminal.zig "Terminal: insertColumns".
#[test]
fn insert_columns() {
    let mut t = term(8, 3);
    print_string(&mut t, "abcdefg\nABCDEFG\nzyxwvut");
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[2'}");
    assert_eq!(cursor(&t), (1, 1));
    assert_eq!(plain(&t), "a  bcdef\nA  BCDEF\nz  yxwvu");
}

// Ghostty: Terminal.zig "Terminal: insertColumns with margins".
#[test]
fn insert_columns_with_margins() {
    let mut t = term(8, 4);
    print_string(&mut t, "abcdefg\nABCDEFG\nzyxwvut\nZYXWVUT");
    lr_on(&mut t);
    lr(&mut t, 2, 5);
    tb(&mut t, 2, 3);
    pos(&mut t, 2, 3);
    t.feed(b"\x1b[1'}");
    assert_eq!(plain(&t), "abcdefg\nAB CDFG\nzy xwut\nZYXWVUT");
}

// Ghostty: Terminal.zig "Terminal: insertColumns outside scrolling region".
#[test]
fn insert_columns_outside_scrolling_region() {
    let mut t = term(8, 4);
    print_string(&mut t, "abcdefg\nABCDEFG");
    lr_on(&mut t);
    lr(&mut t, 2, 5);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[10'}");
    tb(&mut t, 3, 4);
    pos(&mut t, 1, 3);
    t.feed(b"\x1b[10'}");
    assert_eq!(plain(&t), "abcdefg\nABCDEFG");
}

// Ghostty: Terminal.zig "Terminal: deleteColumns".
#[test]
fn delete_columns() {
    let mut t = term(8, 3);
    print_string(&mut t, "abcdefg\nABCDEFG\nzyxwvut");
    pos(&mut t, 2, 2);
    t.feed(b"\x1b[2'~");
    assert_eq!(cursor(&t), (1, 1));
    assert_eq!(plain(&t), "adefg\nADEFG\nzwvut");
}

// Ghostty: Terminal.zig "Terminal: deleteColumns with margins".
#[test]
fn delete_columns_with_margins() {
    let mut t = term(8, 4);
    print_string(&mut t, "abcdefg\nABCDEFG\nzyxwvut\nZYXWVUT");
    lr_on(&mut t);
    lr(&mut t, 2, 5);
    tb(&mut t, 2, 3);
    pos(&mut t, 2, 3);
    t.feed(b"\x1b[99'~");
    assert_eq!(plain(&t), "abcdefg\nAB   FG\nzy   ut\nZYXWVUT");
}

// Ghostty: Terminal.zig "Terminal: backIndex moves cursor left".
#[test]
fn back_index_moves_cursor_left() {
    let mut t = term(8, 3);
    pos(&mut t, 2, 5);
    t.feed(b"\x1b6");
    assert_eq!(cursor(&t), (3, 1));
    // Left of the left margin it still moves, but stops at the screen edge.
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 2);
    t.feed(b"\x1b6");
    assert_eq!(cursor(&t).0, 0);
    t.feed(b"\x1b6");
    assert_eq!(cursor(&t).0, 0);
}

// Ghostty: Terminal.zig "Terminal: backIndex scrolls at left margin".
#[test]
fn back_index_scrolls_at_left_margin() {
    let mut t = term(8, 5);
    print_string(&mut t, " abcde\n fghij\n klmno\n pqrst\n uvwxy");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    tb(&mut t, 2, 4);
    pos(&mut t, 3, 3);
    t.feed(b"\x1b6");
    assert_eq!(cursor(&t), (2, 2));
    assert_eq!(plain(&t), " abcde\n f ghj\n k lmo\n p qrt\n uvwxy");
}

// Ghostty: Terminal.zig "Terminal: forwardIndex moves cursor right".
#[test]
fn forward_index_moves_cursor_right() {
    let mut t = term(8, 3);
    pos(&mut t, 2, 5);
    t.feed(b"\x1b9");
    assert_eq!(cursor(&t), (5, 1));
    // Right of the right margin it still moves, but stops at the screen edge.
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    pos(&mut t, 1, 7);
    t.feed(b"\x1b9");
    assert_eq!(cursor(&t).0, 7);
    t.feed(b"\x1b9");
    assert_eq!(cursor(&t).0, 7);
}

// Ghostty: Terminal.zig "Terminal: forwardIndex scrolls at right margin".
#[test]
fn forward_index_scrolls_at_right_margin() {
    let mut t = term(8, 5);
    print_string(&mut t, " abcde\n fghij\n klmno\n pqrst\n uvwxy");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    tb(&mut t, 2, 4);
    pos(&mut t, 3, 5);
    t.feed(b"\x1b9");
    assert_eq!(cursor(&t), (4, 2));
    assert_eq!(plain(&t), " abcde\n fhi j\n kmn o\n prs t\n uvwxy");
}

// Ghostty: Terminal.zig "Terminal: forwardIndex scrolls whole screen at right edge".
#[test]
fn forward_index_scrolls_whole_screen_at_right_edge() {
    let mut t = term(4, 2);
    t.feed(b"abcd");
    t.feed(b"\x1b9");
    // The pending wrap is gone and the cursor stays on the last column.
    assert_eq!(cursor(&t).0, 3);
    assert_eq!(plain(&t), "bcd");
    t.feed(b"X");
    assert_eq!(plain(&t), "bcdX");
}
