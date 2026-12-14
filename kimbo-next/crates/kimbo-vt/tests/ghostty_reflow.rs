// Ported from Ghostty (MIT), src/terminal/Screen.zig and Terminal.zig at
// vt-1.0.2.

//! Ghostty's resize and reflow tests for `Screen` and `Terminal`, driven
//! through the byte stream and `Terminal::resize`, plus kimbo-vt's own
//! checks of the resize requirements Ghostty leaves unchecked (the alternate
//! screen's history, the scrollback limit, repeated and extreme sizes).
//!
//! Ghostty's `Screen.resize` takes a `reflow` flag; `Terminal::resize`
//! reflows the primary screen when wraparound (mode 7) is on, so a test with
//! `.reflow = false` turns wraparound off just before resizing. Ghostty's
//! `max_scrollback_bytes = 0` is a terminal without scrollback
//! ([`term_no_scrollback`]); any other byte limit keeps at least a page of
//! history in Ghostty, more than these tests write, so they use the default
//! scrollback. `cursorAbsolute(x, y)` with pending wrap cleared is
//! `CSI y+1;x+1 H`. The `PageList` tests are in `ghostty_reflow_pagelist.rs`.

mod common;

use common::*;
use kimbo_vt::storage::cell::Color;
use kimbo_vt::{Config, DumpCell, GraphemeWidthMethod, Mode, Terminal};

/// A terminal keeping `lines` of scrollback.
// The struct update keeps this working when `Config` gains fields.
#[allow(clippy::needless_update)]
fn term_with_scrollback(cols: u16, rows: u16, lines: usize) -> Terminal {
    Terminal::new(
        cols,
        rows,
        Config {
            scrollback_lines: lines,
            grapheme_width_method: GraphemeWidthMethod::Legacy,
            ..Config::default()
        },
    )
}

/// Active cell `(x, y)`.
fn cell(t: &Terminal, x: usize, y: usize) -> DumpCell {
    t.dump().active[y].cells[x].clone()
}

/// Cell `(x, y)` over scrollback plus active (Ghostty's `.screen` point).
fn screen_cell(t: &Terminal, x: usize, y: usize) -> DumpCell {
    let d = t.dump();
    d.scrollback
        .iter()
        .chain(d.active.iter())
        .nth(y)
        .unwrap()
        .cells[x]
        .clone()
}

/// The text of the cell under the cursor.
fn under_cursor(t: &Terminal) -> String {
    let (x, y) = cursor(t);
    cell(t, x.into(), y.into()).text
}

/// Soft-wrap marks of the rows over scrollback plus active.
fn wraps(t: &Terminal) -> Vec<(bool, bool)> {
    let d = t.dump();
    d.scrollback
        .iter()
        .chain(d.active.iter())
        .map(|r| (r.soft_wrapped, r.wrap_continuation))
        .collect()
}

/// `Screen.resize` with `.reflow = false`: wraparound off for the resize.
fn resize_no_reflow(t: &mut Terminal, cols: u16, rows: u16) {
    t.feed(b"\x1b[?7l");
    t.resize(cols, rows);
    t.feed(b"\x1b[?7h");
}

/// Writes an erase-filled background cell at the start of active rows
/// `from..rows` (Ghostty's `bg_color_rgb` cells): no text, a background.
fn fill_bg_rows(t: &mut Terminal, from: u16, rows: u16) {
    let (x, y) = cursor(t);
    for r in from..rows {
        t.feed(format!("\x1b[48;2;255;0;0m\x1b[{};1H\x1b[X\x1b[0m", r + 1).as_bytes());
    }
    pos(t, y + 1, x + 1);
}

// Ghostty: Screen.zig "Screen: resize (no reflow) more rows".
#[test]
fn no_reflow_more_rows() {
    let mut t = term_no_scrollback(10, 3);
    let s = "1ABCD\n2EFGH\n3IJKL";
    print_string(&mut t, s);
    resize_no_reflow(&mut t, 10, 10);
    assert_eq!(plain(&t), s);
}

// Ghostty: Screen.zig "Screen: resize (no reflow) less rows".
#[test]
fn no_reflow_less_rows() {
    let mut t = term_no_scrollback(10, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL");
    assert_eq!(cursor(&t), (5, 2));
    resize_no_reflow(&mut t, 10, 2);
    assert_eq!(cursor(&t), (5, 1));
    assert_eq!(plain(&t), "2EFGH\n3IJKL");
}

// Ghostty: Screen.zig "Screen: resize (no reflow) less rows trims blank
// lines".
#[test]
fn no_reflow_less_rows_trims_blank_lines() {
    let mut t = term_no_scrollback(10, 3);
    print_string(&mut t, "1ABCD");
    fill_bg_rows(&mut t, 1, 3);
    let before = cursor(&t);
    resize_no_reflow(&mut t, 6, 2);
    assert_eq!(cursor(&t), before);
    assert_eq!(plain(&t), "1ABCD");
}

// Ghostty: Screen.zig "Screen: resize (no reflow) more rows trims blank
// lines".
#[test]
fn no_reflow_more_rows_trims_blank_lines() {
    let mut t = term_no_scrollback(10, 3);
    print_string(&mut t, "1ABCD");
    fill_bg_rows(&mut t, 1, 3);
    let before = cursor(&t);
    resize_no_reflow(&mut t, 10, 7);
    assert_eq!(cursor(&t), before);
    assert_eq!(plain(&t), "1ABCD");
}

// Ghostty: Screen.zig "Screen: resize (no reflow) more cols".
#[test]
fn no_reflow_more_cols() {
    let mut t = term_no_scrollback(10, 3);
    let s = "1ABCD\n2EFGH\n3IJKL";
    print_string(&mut t, s);
    resize_no_reflow(&mut t, 20, 3);
    assert_eq!(plain(&t), s);
}

// Ghostty: Screen.zig "Screen: resize (no reflow) less cols".
#[test]
fn no_reflow_less_cols() {
    let mut t = term_no_scrollback(10, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL");
    resize_no_reflow(&mut t, 4, 3);
    assert_eq!(plain(&t), "1ABC\n2EFG\n3IJK");
}

// Ghostty: Screen.zig "Screen: resize (no reflow) more rows with scrollback
// cursor end".
#[test]
fn no_reflow_more_rows_with_scrollback_cursor_end() {
    let mut t = term(7, 3);
    let s = "1ABCD\n2EFGH\n3IJKL\n4ABCD\n5EFGH";
    print_string(&mut t, s);
    resize_no_reflow(&mut t, 7, 10);
    assert_eq!(plain(&t), s);
}

// Ghostty: Screen.zig "Screen: resize (no reflow) less rows with
// scrollback".
#[test]
fn no_reflow_less_rows_with_scrollback() {
    let mut t = term(7, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL\n4ABCD\n5EFGH");
    resize_no_reflow(&mut t, 7, 2);
    assert_eq!(plain(&t), "4ABCD\n5EFGH");
}

// Ghostty: Screen.zig "Screen: resize (no reflow) less rows with empty
// trailing" (ghostty issue 1030). `scrollClear` is `CSI 22 J`.
#[test]
fn no_reflow_less_rows_with_empty_trailing() {
    let mut t = term(5, 3);
    print_string(&mut t, "1\n2\n3\n4\n5\n6\n7\n8");
    t.feed(b"\x1b[22J");
    pos(&mut t, 1, 1);
    print_string(&mut t, "A\nB");
    let before = cursor(&t);
    resize_no_reflow(&mut t, 5, 2);
    assert_eq!(cursor(&t), before);
    assert_eq!(plain(&t), "A\nB");
}

// Ghostty: Screen.zig "Screen: resize (no reflow) more rows with soft
// wrapping".
#[test]
fn no_reflow_more_rows_with_soft_wrapping() {
    let mut t = term(2, 3);
    print_string(&mut t, "1A2B\n3C4E\n5F6G");
    let expected: Vec<bool> = (0..6).map(|y| y % 2 == 0).collect();
    let soft: Vec<bool> = wraps(&t).iter().map(|w| w.0).collect();
    assert_eq!(soft, expected);
    resize_no_reflow(&mut t, 2, 10);
    assert_eq!(plain(&t), "1A\n2B\n3C\n4E\n5F\n6G");
    let soft: Vec<bool> = wraps(&t).iter().take(6).map(|w| w.0).collect();
    assert_eq!(soft, expected);
}

// Ghostty: Screen.zig "Screen: resize more rows no scrollback".
#[test]
fn more_rows_no_scrollback() {
    let mut t = term_no_scrollback(5, 3);
    let s = "1ABCD\n2EFGH\n3IJKL";
    print_string(&mut t, s);
    let before = cursor(&t);
    t.resize(5, 10);
    assert_eq!(cursor(&t), before);
    assert_eq!(plain(&t), s);
    assert_eq!(screen_text(&t), s);
}

// Ghostty: Screen.zig "Screen: resize more rows with empty scrollback".
#[test]
fn more_rows_with_empty_scrollback() {
    let mut t = term(5, 3);
    let s = "1ABCD\n2EFGH\n3IJKL";
    print_string(&mut t, s);
    let before = cursor(&t);
    t.resize(5, 10);
    assert_eq!(cursor(&t), before);
    assert_eq!(plain(&t), s);
    assert_eq!(screen_text(&t), s);
}

// Ghostty: Screen.zig "Screen: resize more rows with populated scrollback".
#[test]
fn more_rows_with_populated_scrollback() {
    let mut t = term(5, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL\n4ABCD\n5EFGH");
    assert_eq!(plain(&t), "3IJKL\n4ABCD\n5EFGH");
    pos(&mut t, 2, 1);
    assert_eq!(under_cursor(&t), "4");
    t.resize(5, 10);
    assert_eq!(under_cursor(&t), "4");
    assert_eq!(plain(&t), "3IJKL\n4ABCD\n5EFGH");
}

// Ghostty: Screen.zig "Screen: resize (no reflow) more cols with
// scrollback scrolled up" (ghostty issue 1159), without the viewport
// scroll (the viewport is the app's).
#[test]
fn more_cols_with_scrollback() {
    let mut t = term(5, 3);
    let s = "1\n2\n3\n4\n5\n6\n7\n8";
    print_string(&mut t, s);
    assert_eq!(cursor(&t), (1, 2));
    t.resize(8, 3);
    assert_eq!(screen_text(&t), s);
    assert_eq!(cursor(&t), (1, 2));
}

// Ghostty: Screen.zig "Screen: resize (no reflow) less cols with
// scrollback scrolled up" (ghostty issue 1159), without the viewport
// scroll.
#[test]
fn less_cols_with_scrollback() {
    let mut t = term(5, 3);
    let s = "1\n2\n3\n4\n5\n6\n7\n8";
    print_string(&mut t, s);
    assert_eq!(cursor(&t), (1, 2));
    t.resize(4, 3);
    assert_eq!(screen_text(&t), s);
    assert_eq!(plain(&t), "6\n7\n8");
    assert_eq!(cursor(&t), (1, 2));
}

// Ghostty: Screen.zig "Screen resize erasing the cursor row leaves its pin
// not garbage": the cursor's row goes with the history of a screen without
// scrollback, and the cursor stays usable at the top.
#[test]
fn resize_erasing_the_cursor_row_keeps_the_cursor() {
    let mut t = term_no_scrollback(12, 6);
    pos(&mut t, 6, 1);
    t.feed(b"x");
    pos(&mut t, 1, 1);
    t.resize(12, 3);
    assert_eq!(cursor(&t), (0, 0));
    t.feed(b"Y");
    assert_eq!(plain(&t), "Y\n\nx");
}

// Ghostty: Screen.zig "Screen: resize more cols no reflow".
#[test]
fn more_cols_no_reflow() {
    let mut t = term_no_scrollback(5, 3);
    let s = "1ABCD\n2EFGH\n3IJKL";
    print_string(&mut t, s);
    let before = cursor(&t);
    t.resize(10, 3);
    // Pending wrap becomes the next insertion position.
    assert_eq!(cursor(&t), (before.0 + 1, before.1));
    assert_eq!(plain(&t), s);
    assert_eq!(screen_text(&t), s);
    t.feed(b"X");
    assert_eq!(plain(&t), "1ABCD\n2EFGH\n3IJKLX");
}

// Ghostty: Screen.zig "Screen: resize more cols perfect split" (ghostty
// issue 272).
#[test]
fn more_cols_perfect_split() {
    let mut t = term_no_scrollback(5, 3);
    print_string(&mut t, "1ABCD2EFGH3IJKL");
    t.resize(10, 3);
    assert_eq!(screen_text(&t), "1ABCD2EFGH\n3IJKL");
}

// Ghostty: Screen.zig "Screen: resize more cols with reflow that fits full
// width".
#[test]
fn more_cols_with_reflow_that_fits_full_width() {
    let mut t = term_no_scrollback(5, 3);
    let s = "1ABCD2EFGH\n3IJKL";
    print_string(&mut t, s);
    assert_eq!(plain(&t), "1ABCD\n2EFGH\n3IJKL");
    pos(&mut t, 2, 1);
    assert_eq!(under_cursor(&t), "2");
    t.resize(10, 3);
    assert_eq!(plain(&t), s);
    assert_eq!(cursor(&t), (5, 0));
}

// Ghostty: Screen.zig "Screen: resize more cols with reflow that ends in
// newline".
#[test]
fn more_cols_with_reflow_that_ends_in_newline() {
    let mut t = term_no_scrollback(6, 3);
    let s = "1ABCD2EFGH\n3IJKL";
    print_string(&mut t, s);
    assert_eq!(plain(&t), "1ABCD2\nEFGH\n3IJKL");
    pos(&mut t, 3, 1);
    assert_eq!(under_cursor(&t), "3");
    t.resize(10, 3);
    assert_eq!(plain(&t), s);
    assert_eq!(under_cursor(&t), "3");
}

// Ghostty: Screen.zig "Screen: resize more cols with reflow that forces
// more wrapping".
#[test]
fn more_cols_with_reflow_that_forces_more_wrapping() {
    let mut t = term_no_scrollback(5, 3);
    print_string(&mut t, "1ABCD2EFGH\n3IJKL");
    pos(&mut t, 2, 1);
    assert_eq!(under_cursor(&t), "2");
    assert_eq!(plain(&t), "1ABCD\n2EFGH\n3IJKL");
    t.resize(7, 3);
    assert_eq!(plain(&t), "1ABCD2E\nFGH\n3IJKL");
    assert_eq!(cursor(&t), (5, 0));
}

// Ghostty: Screen.zig "Screen: resize more cols with reflow that unwraps
// multiple times".
#[test]
fn more_cols_with_reflow_that_unwraps_multiple_times() {
    let mut t = term_no_scrollback(5, 3);
    print_string(&mut t, "1ABCD2EFGH3IJKL");
    pos(&mut t, 3, 1);
    assert_eq!(under_cursor(&t), "3");
    assert_eq!(plain(&t), "1ABCD\n2EFGH\n3IJKL");
    t.resize(15, 3);
    assert_eq!(plain(&t), "1ABCD2EFGH3IJKL");
    assert_eq!(cursor(&t), (10, 0));
}

// Ghostty: Screen.zig "Screen: resize more cols with populated scrollback".
#[test]
fn more_cols_with_populated_scrollback() {
    let mut t = term(5, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL\n4ABCD5EFGH");
    assert_eq!(plain(&t), "3IJKL\n4ABCD\n5EFGH");
    pos(&mut t, 3, 1);
    assert_eq!(under_cursor(&t), "5");
    t.resize(10, 3);
    assert_eq!(plain(&t), "2EFGH\n3IJKL\n4ABCD5EFGH");
    assert_eq!(under_cursor(&t), "5");
}

// Ghostty: Screen.zig "Screen: resize more cols with reflow".
#[test]
fn more_cols_with_reflow() {
    let mut t = term(2, 3);
    print_string(&mut t, "1ABC\n2DEF\n3ABC\n4DEF");
    pos(&mut t, 3, 1);
    assert_eq!(under_cursor(&t), "E");
    assert_eq!(plain(&t), "BC\n4D\nEF");
    t.resize(7, 3);
    assert_eq!(screen_text(&t), "1ABC\n2DEF\n3ABC\n4DEF");
    assert_eq!(cursor(&t), (2, 2));
}

// Ghostty: Screen.zig "Screen: resize more rows and cols with wrapping".
#[test]
fn more_rows_and_cols_with_wrapping() {
    let mut t = term_no_scrollback(2, 4);
    let s = "1A2B\n3C4D";
    print_string(&mut t, s);
    assert_eq!(plain(&t), "1A\n2B\n3C\n4D");
    t.resize(5, 10);
    // Reflow leaves room after the last printed cell.
    assert_eq!(cursor(&t), (4, 1));
    assert_eq!(plain(&t), s);
    assert_eq!(screen_text(&t), s);
    t.feed(b"X");
    assert_eq!(plain(&t), "1A2B\n3C4DX");
}

// Ghostty: Screen.zig "Screen: resize less rows no scrollback".
#[test]
fn less_rows_no_scrollback() {
    let mut t = term_no_scrollback(5, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL");
    pos(&mut t, 1, 1);
    let before = cursor(&t);
    t.resize(5, 1);
    assert_eq!(cursor(&t), before);
    assert_eq!(plain(&t), "3IJKL");
    assert_eq!(screen_text(&t), "3IJKL");
}

// Ghostty: Screen.zig "Screen: resize less rows moving cursor".
#[test]
fn less_rows_moving_cursor() {
    let mut t = term_no_scrollback(5, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL");
    pos(&mut t, 3, 2);
    assert_eq!(under_cursor(&t), "I");
    t.resize(5, 1);
    assert_eq!(plain(&t), "3IJKL");
    assert_eq!(screen_text(&t), "3IJKL");
    assert_eq!(cursor(&t), (1, 0));
}

// Ghostty: Screen.zig "Screen: resize less rows with empty scrollback".
#[test]
fn less_rows_with_empty_scrollback() {
    let mut t = term(5, 3);
    let s = "1ABCD\n2EFGH\n3IJKL";
    print_string(&mut t, s);
    t.resize(5, 1);
    assert_eq!(screen_text(&t), s);
    assert_eq!(plain(&t), "3IJKL");
}

// Ghostty: Screen.zig "Screen: resize less rows with populated scrollback".
#[test]
fn less_rows_with_populated_scrollback() {
    let mut t = term(5, 3);
    let s = "1ABCD\n2EFGH\n3IJKL\n4ABCD\n5EFGH";
    print_string(&mut t, s);
    assert_eq!(plain(&t), "3IJKL\n4ABCD\n5EFGH");
    t.resize(5, 1);
    assert_eq!(screen_text(&t), s);
    assert_eq!(plain(&t), "5EFGH");
}

// Ghostty: Screen.zig "Screen: resize less rows with full scrollback".
#[test]
fn less_rows_with_full_scrollback() {
    let mut t = term(5, 3);
    let s = "00000\n1ABCD\n2EFGH\n3IJKL\n4ABCD\n5EFGH";
    print_string(&mut t, s);
    assert_eq!(plain(&t), "3IJKL\n4ABCD\n5EFGH");
    assert_eq!(cursor(&t), (4, 2));
    t.resize(5, 2);
    // Same character, bottom of the screen.
    assert_eq!(cursor(&t), (4, 1));
    assert_eq!(screen_text(&t), s);
    assert_eq!(plain(&t), "4ABCD\n5EFGH");
}

// Ghostty: Screen.zig "Screen: resize less cols no reflow".
#[test]
fn less_cols_no_reflow() {
    let mut t = term_no_scrollback(5, 3);
    let s = "1AB\n2EF\n3IJ";
    print_string(&mut t, s);
    pos(&mut t, 1, 1);
    let before = cursor(&t);
    t.resize(3, 3);
    assert_eq!(cursor(&t), before);
    assert_eq!(plain(&t), s);
    assert_eq!(screen_text(&t), s);
}

// Ghostty: Screen.zig "Screen: resize less cols with reflow but row space".
#[test]
fn less_cols_with_reflow_but_row_space() {
    let mut t = term(5, 3);
    print_string(&mut t, "1ABCD");
    pos(&mut t, 1, 5);
    assert_eq!(under_cursor(&t), "D");
    t.resize(3, 3);
    assert_eq!(plain(&t), "1AB\nCD");
    assert_eq!(screen_text(&t), "1AB\nCD");
    assert_eq!(cursor(&t), (1, 1));
}

// Ghostty: Screen.zig "Screen: resize less cols with reflow with trimmed
// rows".
#[test]
fn less_cols_with_reflow_with_trimmed_rows() {
    let mut t = term_no_scrollback(5, 3);
    print_string(&mut t, "3IJKL\n4ABCD\n5EFGH");
    t.resize(3, 3);
    assert_eq!(plain(&t), "CD\n5EF\nGH");
    assert_eq!(screen_text(&t), "CD\n5EF\nGH");
}

// Ghostty: Screen.zig "Screen: resize less cols with reflow with trimmed
// rows and scrollback".
#[test]
fn less_cols_with_reflow_with_trimmed_rows_and_scrollback() {
    let mut t = term(5, 3);
    print_string(&mut t, "3IJKL\n4ABCD\n5EFGH");
    t.resize(3, 3);
    assert_eq!(plain(&t), "CD\n5EF\nGH");
    assert_eq!(screen_text(&t), "3IJ\nKL\n4AB\nCD\n5EF\nGH");
}

// Ghostty: Screen.zig "Screen: resize less cols with reflow previously
// wrapped".
#[test]
fn less_cols_with_reflow_previously_wrapped() {
    let mut t = term_no_scrollback(5, 3);
    print_string(&mut t, "3IJKL4ABCD5EFGH");
    assert_eq!(screen_text(&t), "3IJKL\n4ABCD\n5EFGH");
    t.resize(3, 3);
    assert_eq!(screen_text(&t), "ABC\nD5E\nFGH");
}

// Ghostty: Screen.zig "Screen: resize less cols with reflow and
// scrollback".
#[test]
fn less_cols_with_reflow_and_scrollback() {
    let mut t = term(5, 3);
    print_string(&mut t, "1A\n2B\n3C\n4D\n5E");
    pos(&mut t, 3, 2);
    assert_eq!(under_cursor(&t), "E");
    t.resize(3, 3);
    assert_eq!(plain(&t), "3C\n4D\n5E");
    assert_eq!(cursor(&t), (1, 2));
}

// Ghostty: Screen.zig "Screen: resize less cols with reflow previously
// wrapped and scrollback".
#[test]
fn less_cols_with_reflow_previously_wrapped_and_scrollback() {
    let mut t = term(5, 3);
    print_string(&mut t, "1ABCD2EFGH3IJKL4ABCD5EFGH");
    assert_eq!(plain(&t), "3IJKL\n4ABCD\n5EFGH");
    pos(&mut t, 3, 5);
    assert_eq!(under_cursor(&t), "H");
    t.resize(3, 3);
    assert_eq!(plain(&t), "CD5\nEFG\nH");
    assert_eq!(screen_text(&t), "1AB\nCD2\nEFG\nH3I\nJKL\n4AB\nCD5\nEFG\nH");
    assert_eq!(cursor(&t), (0, 2));
    assert_eq!(under_cursor(&t), "H");
}

// Ghostty: Screen.zig "Screen: resize less cols with scrollback keeps
// cursor row". `scrollClear` is `CSI 22 J`.
#[test]
fn less_cols_with_scrollback_keeps_cursor_row() {
    let mut t = term(5, 3);
    print_string(&mut t, "1A\n2B\n3C\n4D\n5E");
    t.feed(b"\x1b[22J");
    pos(&mut t, 1, 1);
    t.resize(3, 3);
    assert_eq!(plain(&t), "");
    assert_eq!(cursor(&t), (0, 0));
}

// Ghostty: Screen.zig "Screen: resize more rows, less cols with reflow
// with scrollback".
#[test]
fn more_rows_less_cols_with_reflow_with_scrollback() {
    let mut t = term(5, 3);
    print_string(&mut t, "1ABCD\n2EFGH3IJKL\n4MNOP");
    assert_eq!(screen_text(&t), "1ABCD\n2EFGH\n3IJKL\n4MNOP");
    assert_eq!(plain(&t), "2EFGH\n3IJKL\n4MNOP");
    t.resize(2, 10);
    assert_eq!(plain(&t), "BC\nD\n2E\nFG\nH3\nIJ\nKL\n4M\nNO\nP");
    assert_eq!(screen_text(&t), "1A\nBC\nD\n2E\nFG\nH3\nIJ\nKL\n4M\nNO\nP");
}

// Ghostty: Screen.zig "Screen: resize more rows, less cols pulls scrollback
// like separate resizes".
#[test]
fn more_rows_less_cols_pulls_scrollback_like_separate_resizes() {
    let mut t = term(5, 2);
    print_string(&mut t, "1A\n2B\n3C\n");
    assert_eq!(plain(&t), "3C");
    assert_eq!(cursor(&t).1, 1);
    t.resize(4, 4);
    assert_eq!(plain(&t), "1A\n2B\n3C");
    assert_eq!(cursor(&t).1, 3);
}

// Ghostty: Screen.zig "Screen: resize more rows then shrink again".
#[test]
fn more_rows_then_shrink_again() {
    let mut t = term(5, 3);
    let s = "1ABC";
    print_string(&mut t, s);
    for rows in [10, 3, 10] {
        t.resize(5, rows);
        assert_eq!(plain(&t), s, "{rows} rows");
        assert_eq!(screen_text(&t), s, "{rows} rows");
    }
}

// Ghostty: Screen.zig "Screen: resize less cols to eliminate wide char".
#[test]
fn less_cols_to_eliminate_wide_char() {
    let mut t = term_no_scrollback(2, 1);
    print_string(&mut t, "😀");
    assert_eq!(screen_text(&t), "😀");
    assert_eq!(screen_cell(&t, 0, 0).width, 2);
    // One column cannot hold a wide character, so it goes.
    t.resize(1, 1);
    assert_eq!(screen_text(&t), "");
    let c = screen_cell(&t, 0, 0);
    assert_eq!((c.text.as_str(), c.width), ("", 1));
}

// Ghostty: Screen.zig "Screen: resize less cols to wrap wide char".
#[test]
fn less_cols_to_wrap_wide_char() {
    let mut t = term_no_scrollback(3, 3);
    print_string(&mut t, "x😀");
    assert_eq!(screen_text(&t), "x😀");
    assert_eq!(screen_cell(&t, 1, 0).width, 2);
    assert_eq!(screen_cell(&t, 2, 0).width, 0);
    t.resize(2, 3);
    assert_eq!(screen_text(&t), "x\n😀");
    // A spacer head: no text, no width, at the end of a wrapped row.
    let c = screen_cell(&t, 1, 0);
    assert_eq!((c.text.as_str(), c.width), ("", 0));
    assert!(wraps(&t)[0].0);
}

// Ghostty: Screen.zig "Screen: resize less cols to eliminate wide char with
// row space".
#[test]
fn less_cols_to_eliminate_wide_char_with_row_space() {
    let mut t = term_no_scrollback(2, 2);
    print_string(&mut t, "😀");
    assert_eq!(screen_cell(&t, 0, 0).width, 2);
    assert_eq!(screen_cell(&t, 1, 0).width, 0);
    t.resize(1, 2);
    assert_eq!(screen_text(&t), "");
}

// Ghostty: Screen.zig "Screen: resize less cols reflows cursor after
// wrapped text".
#[test]
fn less_cols_reflows_cursor_after_wrapped_text() {
    let mut t = term_no_scrollback(50, 7);
    t.feed(&[b'a'; 30]);
    assert_eq!(cursor(&t), (30, 0));
    t.resize(25, 7);
    assert_eq!(cursor(&t), (5, 1));
}

// Ghostty: Screen.zig "Screen: resize less cols reflows cursor after empty
// cells".
#[test]
fn less_cols_reflows_cursor_after_empty_cells() {
    let mut t = term_no_scrollback(10, 3);
    t.feed(b"abc\x1b[6C");
    assert_eq!(cursor(&t), (9, 0));
    t.resize(5, 3);
    assert_eq!(cursor(&t), (4, 1));
}

// Ghostty: Screen.zig "Screen: resize more cols with wide spacer head".
#[test]
fn more_cols_with_wide_spacer_head() {
    let mut t = term_no_scrollback(3, 2);
    let s = "  😀";
    print_string(&mut t, s);
    assert_eq!(screen_text(&t), "\n😀");
    assert_eq!(screen_cell(&t, 2, 0).width, 0);
    assert_eq!(screen_cell(&t, 0, 1).width, 2);
    assert_eq!(screen_cell(&t, 1, 1).width, 0);
    // The spacer head is replaced by the emoji.
    t.resize(4, 2);
    assert_eq!(screen_text(&t), s);
    let c = screen_cell(&t, 2, 0);
    assert_eq!((c.text.as_str(), c.width), ("😀", 2));
    assert_eq!(screen_cell(&t, 3, 0).width, 0);
}

// Ghostty: Screen.zig "Screen: resize more cols with wide spacer head
// multiple lines".
#[test]
fn more_cols_with_wide_spacer_head_multiple_lines() {
    let mut t = term_no_scrollback(3, 3);
    let s = "xxxyy😀";
    print_string(&mut t, s);
    assert_eq!(screen_text(&t), "xxx\nyy\n😀");
    assert_eq!(screen_cell(&t, 2, 1).width, 0);
    assert_eq!(screen_cell(&t, 0, 2).width, 2);
    assert_eq!(screen_cell(&t, 1, 2).width, 0);
    t.resize(8, 2);
    assert_eq!(screen_text(&t), s);
    let c = screen_cell(&t, 5, 0);
    assert_eq!((c.text.as_str(), c.width), ("😀", 2));
    assert_eq!(screen_cell(&t, 6, 0).width, 0);
}

// Ghostty: Screen.zig "Screen: resize more cols requiring a wide spacer
// head".
#[test]
fn more_cols_requiring_a_wide_spacer_head() {
    let mut t = term_no_scrollback(2, 2);
    print_string(&mut t, "xx😀");
    assert_eq!(screen_text(&t), "xx\n😀");
    assert_eq!(screen_cell(&t, 0, 1).width, 2);
    assert_eq!(screen_cell(&t, 1, 1).width, 0);
    // Three columns cannot take the emoji on the first row, which now ends
    // in a spacer head.
    t.resize(3, 2);
    assert_eq!(screen_text(&t), "xx\n😀");
    let head = screen_cell(&t, 2, 0);
    assert_eq!((head.text.as_str(), head.width), ("", 0));
    assert!(wraps(&t)[0].0);
    let c = screen_cell(&t, 0, 1);
    assert_eq!((c.text.as_str(), c.width), ("😀", 2));
    assert_eq!(screen_cell(&t, 1, 1).width, 0);
}

// Ghostty: Terminal.zig "Terminal: eraseLine complete resets wrap".
#[test]
fn erase_line_complete_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE123");
    assert!(wraps(&t)[0].0);
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[2K");
    assert!(!wraps(&t)[0].0);
    t.feed(b"X");
    t.resize(10, 5);
    assert_eq!(plain(&t), "X\n123");
}

// Ghostty: Terminal.zig "Terminal: resize less cols with wide char then
// print".
#[test]
fn less_cols_with_wide_char_then_print() {
    let mut t = term(3, 3);
    t.feed("x😀".as_bytes());
    t.resize(2, 3);
    pos(&mut t, 1, 2);
    t.feed("😀".as_bytes());
}

// Ghostty: Terminal.zig "Terminal: resize less cols without reflow cutting
// wide char tail".
#[test]
fn less_cols_without_reflow_cutting_wide_char_tail() {
    let mut t = term(3, 1);
    t.feed("a一".as_bytes());
    t.feed(b"\x1b[?7l");
    t.resize(2, 1);
    let c = cell(&t, 1, 0);
    assert_eq!((c.text.as_str(), c.width), ("", 1));
    assert_eq!(c.style.bg, Color::Default);
}

// Ghostty: Terminal.zig "Terminal: resize with left and right margin set"
// (ghostty issue 723, found by fuzzing). Mode 3 is DECCOLM's
// enable; printRepeat is REP.
#[test]
fn resize_with_left_and_right_margin_set() {
    let (cols, rows) = (70, 23);
    let mut t = term(cols, rows);
    t.feed(b"\x1b[?69h0\x1b[?40h");
    t.resize(cols, rows);
    t.feed(b"\x1b[2;0s");
    t.feed(b"\x1b[1850b");
    t.feed(b"\x1b[?40l");
    t.resize(cols, rows);
}

// Ghostty: Terminal.zig "Terminal: resize with wraparound off".
#[test]
fn resize_with_wraparound_off() {
    let mut t = term(4, 2);
    t.feed(b"\x1b[?7l0123");
    t.resize(2, 2);
    assert_eq!(plain(&t), "01");
}

// Ghostty: Terminal.zig "Terminal: resize with wraparound on".
#[test]
fn resize_with_wraparound_on() {
    let mut t = term(4, 2);
    t.feed(b"\x1b[?7h0123");
    t.resize(2, 2);
    assert_eq!(plain(&t), "01\n23");
}

// Ghostty: Terminal.zig "Terminal: resize with high unique style per cell".
#[test]
fn resize_with_high_unique_style_per_cell() {
    let mut t = term(30, 30);
    for y in 0..30u16 {
        for x in 0..30u16 {
            pos(&mut t, y, x);
            t.feed(format!("\x1b[48;2;{x};{y};0mx").as_bytes());
        }
    }
    t.resize(60, 30);
    // Every cell keeps its own background.
    let d = t.dump();
    for (y, row) in d.scrollback.iter().chain(d.active.iter()).enumerate() {
        for c in row.cells.iter().filter(|c| c.text == "x") {
            assert!(matches!(c.style.bg, Color::Rgb(_, _, 0)), "row {y}");
        }
    }
}

// Ghostty: Terminal.zig "Terminal: resize with high unique style per cell
// with wrapping".
#[test]
fn resize_with_high_unique_style_per_cell_with_wrapping() {
    let mut t = term(30, 30);
    for i in 0..900u16 {
        t.feed(format!("\x1b[48;2;{};{};0mx", i >> 8, i & 0xff).as_bytes());
    }
    t.resize(60, 30);
    // 900 cells at 30 columns, the last row pending a wrap: 450 cells per
    // pair of rows at 60 columns, each with its own background, in order.
    let d = t.dump();
    let bgs: Vec<Color> = d
        .scrollback
        .iter()
        .chain(d.active.iter())
        .flat_map(|r| r.cells.iter())
        .filter(|c| c.text == "x")
        .map(|c| c.style.bg)
        .collect();
    let expected: Vec<Color> = (0..900u16)
        .map(|i| Color::Rgb((i >> 8) as u8, (i & 0xff) as u8, 0))
        .collect();
    assert_eq!(bgs, expected);
}

// Ghostty: Terminal.zig "Terminal: resize with reflow and saved cursor".
#[test]
fn resize_with_reflow_and_saved_cursor() {
    let mut t = term(2, 3);
    print_string(&mut t, "1A2B");
    pos(&mut t, 2, 2);
    assert_eq!(under_cursor(&t), "B");
    assert_eq!(plain(&t), "1A\n2B");
    t.feed(b"\x1b7");
    t.resize(5, 3);
    t.feed(b"\x1b8");
    assert_eq!(plain(&t), "1A2B");
    assert_eq!(under_cursor(&t), "B");
}

// Ghostty: Terminal.zig "Terminal: resize with reflow and saved cursor
// pending wrap".
#[test]
fn resize_with_reflow_and_saved_cursor_pending_wrap() {
    let mut t = term(2, 3);
    print_string(&mut t, "1A2B");
    assert_eq!(under_cursor(&t), "B");
    assert_eq!(plain(&t), "1A\n2B");
    t.feed(b"\x1b7");
    t.resize(5, 3);
    t.feed(b"\x1b8");
    assert_eq!(plain(&t), "1A2B");
    // The pending wrap is resolved into the next cell.
    t.feed(b"X");
    assert_eq!(plain(&t), "1A2BX");
}

// Ghostty: Terminal.zig "Terminal: saved cursor survives repeated
// widening".
#[test]
fn saved_cursor_survives_repeated_widening() {
    let mut t = term(4, 5);
    print_string(&mut t, "abc\nAAA|");
    t.feed(b"\x1b7");
    t.resize(5, 5);
    t.resize(6, 5);
    t.feed(b"\x1b8X");
    assert_eq!(plain(&t), "abc\nAAA|X");
}

// Ghostty: Terminal.zig "Terminal: resize pending wrap live and saved
// cursors". The pending wrap shows in where the next character lands.
#[test]
fn resize_pending_wrap_live_and_saved_cursors() {
    let cases = [
        // Widening leaves room after the formerly full line.
        ("ABCD", 6, "ABCDX"),
        // Narrowing can move the last character into the middle of a row.
        ("ABCD", 3, "ABC\nDX"),
        // Keep pending wrap when the last character still fills a row.
        ("ABCD", 2, "AB\nCD\nX"),
        // A height-only resize also preserves pending wrap.
        ("ABCD", 4, "ABCD\nX"),
        // Reflow can merge previously wrapped rows.
        ("ABCDEFGH", 6, "ABCDEF\nGHX"),
        // A wide character at the old right edge must not be overwritten.
        ("AB界", 6, "AB界X"),
        // A cursor without pending wrap must not advance an extra cell.
        ("ABC", 6, "ABCX"),
    ];
    for (text, cols, expected) in cases {
        for restore in [false, true] {
            let mut t = term(4, 5);
            print_string(&mut t, text);
            if restore {
                t.feed(b"\x1b7");
            }
            t.resize(cols, 6);
            if restore {
                t.feed(b"\x1b8");
            }
            t.feed(b"X");
            assert_eq!(plain(&t), expected, "{text:?} at {cols}, restore {restore}");
        }
    }
}

// kimbo-vt: the alternate screen does not reflow, keeps no history when it
// shrinks, and resizing it leaves the primary screen's scrollback alone.
#[test]
fn alternate_screen_resize_keeps_primary_scrollback() {
    let mut t = term(6, 3);
    print_string(&mut t, "line1\nline2\nline3\nline4\nline5");
    let before = screen_text(&t);
    t.feed(b"\x1b[?1049h");
    t.feed(b"abcdefghij\r\nk\r\nl");
    t.resize(4, 2);
    let d = t.dump();
    assert!(d.alt_screen);
    assert!(d.scrollback.is_empty());
    // Cut at the new edge, not rewrapped.
    assert_eq!(plain(&t), "k\nl");
    t.resize(3, 5);
    assert!(t.dump().scrollback.is_empty());
    t.resize(6, 3);
    t.feed(b"\x1b[?1049l");
    assert_eq!(screen_text(&t), before);
}

// kimbo-vt: the scrollback limit holds exactly through reflows that add
// and remove rows (by design, kimbo-vt keeps exactly N lines), and the
// newest output stays above the cursor.
#[test]
fn scrollback_limit_is_exact_after_reflow() {
    let mut t = term_with_scrollback(10, 4, 7);
    let mut width = 10;
    for (step, (cols, rows)) in [(4, 4), (20, 4), (3, 2), (40, 6), (10, 4)]
        .into_iter()
        .enumerate()
    {
        for i in 0..40 {
            print_string(&mut t, &format!("{step}{i:02}-abcdefghijk\n"));
        }
        t.resize(cols, rows);
        let d = t.dump();
        // Narrowing makes more rows than the limit keeps. Widening joins
        // the rows kept, and history evicted before cannot come back.
        if cols < width {
            assert_eq!(d.scrollback.len(), 7, "{cols}x{rows}");
        } else {
            assert!(d.scrollback.len() <= 7, "{cols}x{rows}");
        }
        width = cols;
        let all: String = d
            .scrollback
            .iter()
            .chain(d.active.iter())
            .map(|r| r.text())
            .collect();
        assert!(
            all.ends_with(&format!("{step}39-abcdefghijk")),
            "{cols}x{rows}: {all}"
        );
    }
}

// kimbo-vt: a resize clears synchronized output (mode 2026) even when the
// size does not change, as Ghostty does.
#[test]
fn resize_clears_synchronized_output() {
    let mut t = term(5, 3);
    for (cols, rows) in [(5, 3), (8, 2), (2, 9)] {
        t.feed(b"\x1b[?2026h");
        assert!(t.modes().get(Mode::SynchronizedOutput));
        t.resize(cols, rows);
        assert!(!t.modes().get(Mode::SynchronizedOutput), "{cols}x{rows}");
    }
}

// kimbo-vt: extreme and repeated sizes never panic and keep the grid the
// requested size.
#[test]
fn extreme_and_repeated_resizes_hold_together() {
    let mut t = term(80, 24);
    let mut stream = Vec::new();
    for i in 0..60 {
        stream.extend_from_slice(format!("{i} 一二三😀e\u{301} \x1b[44mbg\x1b[0m ").as_bytes());
        stream.extend_from_slice(b"wrap me please, this is long enough\r\n");
    }
    let sizes = [
        (1, 1),
        (300, 5),
        (1, 40),
        (2, 1),
        (1000, 1000),
        (13, 40),
        (1, 1),
        (80, 24),
    ];
    for primary in [true, false] {
        if !primary {
            t.feed(b"\x1b[?1049h");
        }
        for &(cols, rows) in &sizes {
            t.feed(&stream[..stream.len() / 3]);
            t.resize(cols, rows);
            let d = t.dump();
            assert_eq!((d.cols, d.rows), (cols, rows));
            assert_eq!(d.active.len(), usize::from(rows));
            assert!(d.active.iter().all(|r| r.cells.len() == usize::from(cols)));
            let (x, y) = cursor(&t);
            assert!(x < cols && y < rows);
            t.feed(b"X\x1b8Y\r\n");
        }
    }
}
