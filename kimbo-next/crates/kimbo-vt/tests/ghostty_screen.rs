// Ported from Ghostty (MIT), src/terminal/Screen.zig and src/terminal/Terminal.zig at vt-1.0.2.

//! Ghostty's `Screen.zig` tests for writing, styles, clearing, scrolling
//! and erase, and the `Terminal.zig` scrollback-limit tests, driven through
//! the byte stream.
//!
//! Ghostty's tests call `Screen` methods; each port feeds the sequence the
//! terminal sends that method for: `testWriteString` is printing with `\n`
//! as CR LF, `setAttribute` is SGR, `clearRows(.active)` is ED 2 (`CSI ?
//! 2 J` when protected), `eraseHistory` is ED 3, `scrollClear` is ED 22,
//! `cursorDownScroll` is LF on the bottom row, `cursorScrollRegionUp` is LF
//! at the bottom of a DECSTBM region that does not start at the top (or
//! has no scrollback to feed), and `cursorScrollAbove` is LF at the bottom
//! of a region that starts at the top. `max_scrollback_bytes = 0` is a
//! terminal with no scrollback; any other byte budget keeps at least a
//! page of history in Ghostty, so those ports keep the default 10_000
//! lines.
//!
//! Ghostty's assertions on its style table (`page.styles.count()`) and on
//! page nodes are about its memory layout and are dropped (each such test
//! is marked partial in PORTED.md); the cell contents and styles they
//! protect are asserted instead.

mod common;

use common::*;
use kimbo_vt::osc::Redraw;
use kimbo_vt::storage::cell::{Color, StyleFlags};
use kimbo_vt::storage::page::ROWS_PER_PAGE;
use kimbo_vt::storage::row::PromptKind;
use kimbo_vt::{Config, GraphemeWidthMethod, Terminal};

fn term_with_scrollback(cols: u16, rows: u16, lines: usize) -> Terminal {
    Terminal::new(
        cols,
        rows,
        Config {
            scrollback_lines: lines,
            grapheme_width_method: GraphemeWidthMethod::Legacy,
            shell_redraws_prompt: Redraw::True,
            ..Config::default()
        },
    )
}

/// The active area as text, empty rows kept up to the last one with text
/// (Ghostty's `.active` / `.viewport` dump at the bottom).
fn active_text(t: &Terminal) -> String {
    plain(t)
}

/// Style of the active cell at `x`, `y`.
fn style_at(t: &Terminal, x: usize, y: usize) -> kimbo_vt::storage::cell::Style {
    t.dump().active[y].cells[x].style
}

// Ghostty: Screen.zig "Screen forwards optional scrollback limits".
#[test]
fn screen_forwards_optional_scrollback_limits() {
    // The line limit given at creation is the one kept (kimbo-vt limits by
    // lines only, so there is no byte limit to forward).
    let mut t = term_with_scrollback(80, 24, 123);
    for i in 0..400 {
        t.feed(format!("{i}\r\n").as_bytes());
    }
    let d = t.dump();
    assert_eq!(d.scrollback.len(), 123);
    assert_eq!(d.scrollback[0].text(), "254");
}

// Ghostty: Terminal.zig "Terminal forwards optional scrollback limits".
#[test]
fn terminal_forwards_optional_scrollback_limits() {
    let mut t = term_with_scrollback(80, 24, 123);
    for _ in 0..400 {
        t.feed(b"x\r\n");
    }
    assert_eq!(t.dump().scrollback.len(), 123);
}

// Ghostty: Screen.zig "Screen read and write".
#[test]
fn screen_read_and_write() {
    let mut t = term(80, 24);
    assert!(t.dump().active[0].cells[0].style.is_default());
    print_string(&mut t, "hello, world");
    assert_eq!(screen_text(&t), "hello, world");
}

// Ghostty: Screen.zig "Screen read and write newline".
#[test]
fn screen_read_and_write_newline() {
    let mut t = term(80, 24);
    print_string(&mut t, "hello\nworld");
    assert_eq!(screen_text(&t), "hello\nworld");
}

// Ghostty: Screen.zig "Screen read and write scrollback".
#[test]
fn screen_read_and_write_scrollback() {
    let mut t = term(80, 2);
    print_string(&mut t, "hello\nworld\ntest");
    assert_eq!(screen_text(&t), "hello\nworld\ntest");
    assert_eq!(active_text(&t), "world\ntest");
}

// Ghostty: Screen.zig "Screen read and write no scrollback small".
#[test]
fn screen_read_and_write_no_scrollback_small() {
    let mut t = term_no_scrollback(80, 2);
    print_string(&mut t, "hello\nworld\ntest");
    assert_eq!(screen_text(&t), "world\ntest");
    assert_eq!(active_text(&t), "world\ntest");
}

// Ghostty: Screen.zig "Screen read and write no scrollback large".
#[test]
fn screen_read_and_write_no_scrollback_large() {
    let mut t = term_no_scrollback(80, 2);
    for i in 0..1_000 {
        print_string(&mut t, &format!("{i}\n"));
    }
    print_string(&mut t, "1000");
    assert_eq!(screen_text(&t), "999\n1000");
}

// Ghostty: Screen.zig "Screen style basics".
#[test]
fn screen_style_basics() {
    // Bold, then italic: the pen has both, and the cells written with it.
    let mut t = term(80, 24);
    t.feed(b"\x1b[1m");
    t.feed(b"\x1b[3mA");
    let s = style_at(&t, 0, 0);
    assert!(s.flags.contains(StyleFlags::ITALIC));
    assert!(s.flags.contains(StyleFlags::BOLD));
}

// Ghostty: Screen.zig "Screen setAttributes applies several attributes with one style".
#[test]
fn screen_set_attributes_applies_several_attributes_with_one_style() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[1;3;38;5;100mA");
    let a = style_at(&t, 0, 0);
    assert_eq!(a.flags, StyleFlags::BOLD | StyleFlags::ITALIC);
    assert_eq!(a.fg, Color::Palette(100));
    // A sequence that ends at the same style gives the same style.
    t.feed(b"\x1b[0;1;3;38;5;100mB");
    assert_eq!(style_at(&t, 1, 0), a);
    // One that ends at the default style writes default cells.
    t.feed(b"\x1b[1;0mC");
    assert!(style_at(&t, 2, 0).is_default());
    // An empty sequence (CSI m) is a reset.
    t.feed(b"\x1b[1m\x1b[mD");
    assert!(style_at(&t, 3, 0).is_default());
}

// Ghostty: Screen.zig "Screen style reset to default".
#[test]
fn screen_style_reset_to_default() {
    // SGR 22 takes bold off again: the pen is the default style.
    let mut t = term(80, 24);
    t.feed(b"\x1b[1mA\x1b[22mB");
    assert!(style_at(&t, 0, 0).flags.contains(StyleFlags::BOLD));
    assert!(style_at(&t, 1, 0).is_default());
}

// Ghostty: Screen.zig "Screen style reset with unset".
#[test]
fn screen_style_reset_with_unset() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[1mA\x1b[0mB");
    assert!(style_at(&t, 0, 0).flags.contains(StyleFlags::BOLD));
    assert!(style_at(&t, 1, 0).is_default());
}

// Ghostty: Screen.zig "Screen clearRows active one line".
#[test]
fn screen_clear_rows_active_one_line() {
    let mut t = term(80, 24);
    print_string(&mut t, "hello, world");
    clear_dirty(&mut t);
    t.feed(b"\x1b[2J");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(screen_text(&t), "");
}

// Ghostty: Screen.zig "Screen clearRows active multi line".
#[test]
fn screen_clear_rows_active_multi_line() {
    let mut t = term(80, 24);
    print_string(&mut t, "hello\nworld");
    clear_dirty(&mut t);
    t.feed(b"\x1b[2J");
    let d = t.take_damage();
    assert!(is_dirty(&d, 0));
    assert!(is_dirty(&d, 1));
    assert_eq!(screen_text(&t), "");
}

// Ghostty: Screen.zig "Screen clearRows active styled line".
#[test]
fn screen_clear_rows_active_styled_line() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[1mhello world\x1b[0m");
    t.feed(b"\x1b[2J");
    assert_eq!(screen_text(&t), "");
    // The cleared cells keep no trace of the bold style.
    let d = t.dump();
    assert!(d.active[0].cells.iter().all(|c| c.style.is_default()));
}

// Ghostty: Screen.zig "Screen clearRows protected".
#[test]
fn screen_clear_rows_protected() {
    let mut t = term(80, 24);
    let p = b"\x1b[1\"qPROTECTED\x1b[0\"q";
    t.feed(b"UNPROTECTED");
    t.feed(p);
    t.feed(b"UNPROTECTED\r\n");
    t.feed(p);
    t.feed(b"UNPROTECTED");
    t.feed(p);
    t.feed(b"\x1b[?2J");
    assert_eq!(
        screen_text(&t),
        "           PROTECTED\nPROTECTED           PROTECTED"
    );
}

// Ghostty: Screen.zig "Screen eraseRows history".
#[test]
fn screen_erase_rows_history() {
    let mut t = term(5, 5);
    print_string(&mut t, "1\n2\n3\n4\n5\n6");
    assert_eq!(active_text(&t), "2\n3\n4\n5\n6");
    assert_eq!(screen_text(&t), "1\n2\n3\n4\n5\n6");
    t.feed(b"\x1b[3J");
    assert_eq!(active_text(&t), "2\n3\n4\n5\n6");
    assert_eq!(screen_text(&t), "2\n3\n4\n5\n6");
}

// Ghostty: Screen.zig "Screen eraseRows history with more lines".
#[test]
fn screen_erase_rows_history_with_more_lines() {
    let mut t = term(5, 5);
    print_string(&mut t, "A\nB\nC\n1\n2\n3\n4\n5\n6");
    assert_eq!(active_text(&t), "2\n3\n4\n5\n6");
    assert_eq!(screen_text(&t), "A\nB\nC\n1\n2\n3\n4\n5\n6");
    t.feed(b"\x1b[3J");
    assert_eq!(active_text(&t), "2\n3\n4\n5\n6");
    assert_eq!(screen_text(&t), "2\n3\n4\n5\n6");
}

// Ghostty: Screen.zig "Screen: scrolling".
#[test]
fn screen_scrolling() {
    let mut t = term_no_scrollback(10, 3);
    t.feed(b"\x1b[48;2;155;0;0m");
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL");
    clear_dirty(&mut t);
    t.feed(b"\n");
    assert_eq!(active_text(&t), "2EFGH\n3IJKL");
    // The new row is filled with the pen's background.
    assert_eq!(style_at(&t, 0, 2).bg, Color::Rgb(155, 0, 0));
    // Everything is dirty because there is no scrollback.
    let d = t.take_damage();
    for y in 0..3 {
        assert!(is_dirty(&d, y), "row {y}");
    }
}

// Ghostty: Screen.zig "Screen: scrolling with a single-row screen no scrollback".
#[test]
fn screen_scrolling_with_a_single_row_screen_no_scrollback() {
    let mut t = term_no_scrollback(10, 1);
    print_string(&mut t, "1ABCD");
    clear_dirty(&mut t);
    t.feed(b"\n");
    assert_eq!(active_text(&t), "");
    assert!(is_dirty(&t.take_damage(), 0));
}

// Ghostty: Screen.zig "Screen: scrolling with a single-row screen with scrollback".
#[test]
fn screen_scrolling_with_a_single_row_screen_with_scrollback() {
    // Dropped: the viewport scroll back to the row (the viewport lives in
    // the app); the row is checked in the scrollback instead.
    let mut t = term(10, 1);
    print_string(&mut t, "1ABCD");
    clear_dirty(&mut t);
    t.feed(b"\n");
    assert_eq!(active_text(&t), "");
    assert!(is_dirty(&t.take_damage(), 0));
    assert_eq!(screen_text(&t), "1ABCD");
}

/// `cursorScrollRegionUp(n)` with the cursor at `x`, `y`: scroll the
/// region of rows `y - n` to `y` up by one, the cursor left where it was.
fn scroll_region_up(t: &mut Terminal, x: u16, y: u16, n: u16) {
    tb(t, y - n + 1, y + 1);
    pos(t, y + 1, x + 1);
    t.feed(b"\x1bD");
}

// Ghostty: Screen.zig "Screen: cursorScrollRegionUp simple".
#[test]
fn screen_cursor_scroll_region_up_simple() {
    let mut t = term_no_scrollback(5, 5);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL\n4MNOP\n5QRST");
    scroll_region_up(&mut t, 1, 2, 2);
    // The cursor stays in place, on the new blank row.
    assert_eq!(cursor(&t), (1, 2));
    // Rows in the region scrolled, rows below did not, and nothing went
    // into scrollback.
    assert_eq!(screen_text(&t), "2EFGH\n3IJKL\n\n4MNOP\n5QRST");
}

/// A 10x5 terminal whose active area spans two of kimbo-vt's 64-row
/// pages: `1A` to `3C` are the last rows of the first page, `4D` and `5E`
/// the first rows of the second (as in Ghostty's test, at its own page
/// size).
fn spanning_pages() -> Terminal {
    let mut t = term(10, 5);
    // Four newlines reach the bottom row, 61 more scroll: rows 0 to 65,
    // the active area rows 61 to 65, page two starting at row 64.
    for _ in 0..4 + 61 {
        t.feed(b"\r\n");
    }
    t.feed(b"\x1b[H");
    print_string(&mut t, "1A\n2B\n3C\n4D\n5E");
    assert_eq!(t.dump().scrollback.len(), 61);
    assert_eq!(active_text(&t), "1A\n2B\n3C\n4D\n5E");
    t
}

// Ghostty: Screen.zig "Screen: cursorScrollRegionUp region spans pages".
#[test]
fn screen_cursor_scroll_region_up_region_spans_pages() {
    let mut t = spanning_pages();
    pos(&mut t, 4, 1);
    t.feed(b"\x1b[1m");
    scroll_region_up(&mut t, 0, 3, 2);
    assert_eq!(cursor(&t), (0, 3));
    assert_eq!(active_text(&t), "1A\n3C\n4D\n\n5E");
    // The pen still writes its style after the scroll.
    t.feed(b"X");
    assert!(style_at(&t, 0, 3).flags.contains(StyleFlags::BOLD));
    t.assert_consistent();
}

// Ghostty: Screen.zig "Screen: cursorScrollRegionUp region spans pages with background SGR".
#[test]
fn screen_cursor_scroll_region_up_region_spans_pages_with_background_sgr() {
    let mut t = spanning_pages();
    pos(&mut t, 4, 1);
    t.feed(RED_BG);
    scroll_region_up(&mut t, 0, 3, 2);
    assert_eq!(active_text(&t), "1A\n3C\n4D\n\n5E");
    // The new blank row is filled with the background colour.
    assert_red_blank(&t, 3, 0..10);
}

// Ghostty: Screen.zig "Screen: cursorScrollRegionUp with styled erased row".
#[test]
fn screen_cursor_scroll_region_up_with_styled_erased_row() {
    let mut t = term_no_scrollback(5, 3);
    t.feed(b"\x1b[1m");
    print_string(&mut t, "1ABCD");
    t.feed(b"\x1b[0m");
    print_string(&mut t, "\n2EFGH\n3IJKL");
    scroll_region_up(&mut t, 0, 2, 2);
    assert_eq!(screen_text(&t), "2EFGH\n3IJKL");
    // No cell keeps the bold style of the erased row.
    let d = t.dump();
    assert!(d.active.iter().all(|r| r
        .cells
        .iter()
        .all(|c| !c.style.flags.contains(StyleFlags::BOLD))));
    t.assert_consistent();
}

// Ghostty: Screen.zig "Screen: scroll and clear full screen".
#[test]
fn screen_scroll_and_clear_full_screen() {
    let mut t = term(10, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL");
    assert_eq!(active_text(&t), "1ABCD\n2EFGH\n3IJKL");
    t.feed(b"\x1b[22J");
    assert_eq!(active_text(&t), "");
    assert_eq!(screen_text(&t), "1ABCD\n2EFGH\n3IJKL");
}

// Ghostty: Screen.zig "Screen: scroll and clear partial screen".
#[test]
fn screen_scroll_and_clear_partial_screen() {
    let mut t = term(10, 3);
    print_string(&mut t, "1ABCD\n2EFGH");
    assert_eq!(active_text(&t), "1ABCD\n2EFGH");
    t.feed(b"\x1b[22J");
    assert_eq!(active_text(&t), "");
    assert_eq!(screen_text(&t), "1ABCD\n2EFGH");
}

// Ghostty: Screen.zig "Screen: scroll and clear empty screen".
#[test]
fn screen_scroll_and_clear_empty_screen() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[22J");
    assert_eq!(active_text(&t), "");
    assert_eq!(screen_text(&t), "");
}

// Ghostty: Screen.zig "Screen: scroll and clear ignore blank lines".
#[test]
fn screen_scroll_and_clear_ignore_blank_lines() {
    let mut t = term(10, 3);
    print_string(&mut t, "1ABCD\n2EFGH");
    t.feed(b"\x1b[22J");
    assert_eq!(active_text(&t), "");
    pos(&mut t, 1, 1);
    print_string(&mut t, "3ABCD\n");
    assert_eq!(active_text(&t), "3ABCD");
    t.feed(b"\x1b[22J");
    assert_eq!(active_text(&t), "");
    pos(&mut t, 1, 1);
    print_string(&mut t, "X");
    assert_eq!(screen_text(&t), "1ABCD\n2EFGH\n3ABCD\nX");
}

// Ghostty: Screen.zig "Screen: scroll above same page".
#[test]
fn screen_scroll_above_same_page() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[48;2;155;0;0m");
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL");
    // `cursorScrollAbove` with the cursor on row 1: a region from the top
    // to the cursor row, scrolled into history.
    tb(&mut t, 1, 2);
    pos(&mut t, 2, 1);
    clear_dirty(&mut t);
    t.feed(b"\x1bD");
    assert_eq!(active_text(&t), "2EFGH\n\n3IJKL");
    assert_eq!(screen_text(&t), "1ABCD\n2EFGH\n\n3IJKL");
    assert_eq!(style_at(&t, 0, 1).bg, Color::Rgb(155, 0, 0));
    let d = t.take_damage();
    for y in 0..3 {
        assert!(is_dirty(&d, y), "row {y}");
    }
}

/// A `rows`-row screen whose active top row is absolute row `top` (rows
/// above it are history, nothing evicted when `scrollback` is at least
/// `top`), with `text` printed from the top under a background of
/// rgb(155, 0, 0). Ghostty's tests put the rows at the end of its first
/// page; kimbo-vt's pages hold `ROWS_PER_PAGE` rows, so `top` is counted
/// from that boundary.
fn at_page_end(rows: u16, top: usize, scrollback: usize, text: &str) -> Terminal {
    let mut t = term_with_scrollback(10, rows, scrollback);
    for _ in 0..usize::from(rows) - 1 + top {
        t.feed(b"\r\n");
    }
    t.feed(b"\x1b[H\x1b[48;2;155;0;0m");
    print_string(&mut t, text);
    assert_eq!(t.dump().scrollback.len(), top.min(scrollback));
    t
}

/// `cursorScrollAbove` with the cursor on active row 1 (a region from the
/// top to the cursor row, scrolled), then Ghostty's checks: the screen,
/// the new row's background and every row dirty.
fn scroll_above_row_1(t: &mut Terminal, expected: &str) {
    tb(t, 1, 2);
    pos(t, 2, 1);
    clear_dirty(t);
    t.feed(b"\x1bD");
    assert_eq!(active_text(t), expected);
    for x in 0..10 {
        assert_eq!(style_at(t, x, 1).bg, Color::Rgb(155, 0, 0), "column {x}");
    }
    let d = t.take_damage();
    for y in 0..t.dump().active.len() as u16 {
        assert!(is_dirty(&d, y), "row {y}");
    }
    t.assert_consistent();
}

// Ghostty: Screen.zig "Screen: scroll above same page but cursor on previous page".
#[test]
fn screen_scroll_above_same_page_but_cursor_on_previous_page() {
    // Dropped: the page node validity assertions (layout-specific).
    // Rows 1A to 3C end page one, 4D and 5E start page two.
    let mut t = at_page_end(5, ROWS_PER_PAGE - 3, 10_000, "1A\n2B\n3C\n4D\n5E");
    scroll_above_row_1(&mut t, "2B\n\n3C\n4D\n5E");
    assert_eq!(screen_text(&t).lines().filter(|l| *l == "1A").count(), 1);
}

// Ghostty: Screen.zig "Screen: scroll above same page but cursor on previous page last row".
#[test]
fn screen_scroll_above_same_page_but_cursor_on_previous_page_last_row() {
    // Dropped: the per-page integrity assertions (layout-specific);
    // `assert_consistent` checks every page's references instead.
    let mut t = at_page_end(5, ROWS_PER_PAGE - 2, 10_000, "1A\n2B\n3C\n4D\n5E");
    scroll_above_row_1(&mut t, "2B\n\n3C\n4D\n5E");
    // Ghostty then resets the background, which moves the pen's style
    // reference between pages.
    t.feed(b"\x1b[49mX");
    assert_eq!(style_at(&t, 0, 1).bg, Color::Default);
    t.assert_consistent();
}

// Ghostty: Screen.zig "Screen: scroll above creates new page".
#[test]
fn screen_scroll_above_creates_new_page() {
    // Dropped: the page node validity assertion (layout-specific).
    // The three rows end page one; the scroll adds the first row of page
    // two.
    let mut t = at_page_end(3, ROWS_PER_PAGE - 3, 10_000, "1ABCD\n2EFGH\n3IJKL");
    scroll_above_row_1(&mut t, "2EFGH\n\n3IJKL");
}

// Ghostty: Screen.zig "Screen: scroll above with cursor on non-final row".
#[test]
fn screen_scroll_above_with_cursor_on_non_final_row() {
    // Rows 1AB to 3DE end page one, 4FG starts page two.
    let mut t = at_page_end(4, ROWS_PER_PAGE - 3, 10_000, "1AB\n2BC\n3DE\n4FG");
    scroll_above_row_1(&mut t, "2BC\n\n3DE\n4FG");
}

// Ghostty: Screen.zig "Screen: scroll above no scrollback bottom of page".
#[test]
fn screen_scroll_above_no_scrollback_bottom_of_page() {
    let mut t = at_page_end(3, ROWS_PER_PAGE - 3, 0, "1ABCD\n2EFGH\n3IJKL");
    scroll_above_row_1(&mut t, "2EFGH\n\n3IJKL");
    assert_eq!(t.dump().scrollback.len(), 0);
}

// Ghostty: Screen.zig "Screen: clear history with no history".
#[test]
fn screen_clear_history_with_no_history() {
    let mut t = term(10, 3);
    print_string(&mut t, "4ABCD\n5EFGH\n6IJKL");
    t.feed(b"\x1b[3J");
    assert_eq!(active_text(&t), "4ABCD\n5EFGH\n6IJKL");
    assert_eq!(screen_text(&t), "4ABCD\n5EFGH\n6IJKL");
}

// Ghostty: Screen.zig "Screen: clear history".
#[test]
fn screen_clear_history() {
    // Dropped: the viewport scroll to the top before the erase (the
    // viewport lives in the app).
    let mut t = term(10, 3);
    print_string(&mut t, "1ABCD\n2EFGH\n3IJKL\n4ABCD\n5EFGH\n6IJKL");
    assert_eq!(t.dump().scrollback.len(), 3);
    t.feed(b"\x1b[3J");
    assert_eq!(active_text(&t), "4ABCD\n5EFGH\n6IJKL");
    assert_eq!(screen_text(&t), "4ABCD\n5EFGH\n6IJKL");
}

/// Row 0 of `t` made a prompt start that soft-wraps, so a recycled row
/// has metadata to lose: `1ABCD` wraps into `2EFGH` and so on. The prompt
/// ends with command output (OSC 133 C), so a new row is not a prompt
/// continuation for that reason alone.
fn wrapped_prompt(t: &mut Terminal, text: &str) {
    t.feed(b"\x1b]133;A\x07");
    t.feed(text.as_bytes());
    t.feed(b"\x1b]133;C\x07");
    let d = t.dump();
    assert_eq!(d.active[0].prompt, PromptKind::Prompt);
    assert!(d.active[0].soft_wrapped);
}

fn assert_default_metadata(t: &Terminal, y: usize) {
    let d = t.dump();
    let row = &d.active[y];
    assert!(!row.soft_wrapped, "row {y} soft-wrapped");
    assert!(!row.wrap_continuation, "row {y} wrap continuation");
    assert_eq!(row.prompt, PromptKind::None, "row {y} prompt");
}

// Ghostty: Screen.zig "Screen: cursorScrollRegionUp recycled row has default metadata".
#[test]
fn screen_cursor_scroll_region_up_recycled_row_has_default_metadata() {
    let mut t = term_no_scrollback(5, 5);
    wrapped_prompt(&mut t, "1ABCD2EFGH3IJKL4MNOP5QRS");
    scroll_region_up(&mut t, 1, 2, 2);
    assert_default_metadata(&t, 2);
    assert_eq!(screen_text(&t), "2EFGH\n3IJKL\n\n4MNOP\n5QRS");
}

// Ghostty: Screen.zig "Screen: cursorDownScroll no scrollback recycled row has default metadata".
#[test]
fn screen_cursor_down_scroll_no_scrollback_recycled_row_has_default_metadata() {
    let mut t = term_no_scrollback(5, 3);
    wrapped_prompt(&mut t, "1ABCD2EFGH3IJK");
    pos(&mut t, 3, 1);
    t.feed(b"\n");
    assert_default_metadata(&t, 2);
}

// Ghostty: Screen.zig "Screen: cursorDownScroll single row no scrollback resets metadata".
#[test]
fn screen_cursor_down_scroll_single_row_no_scrollback_resets_metadata() {
    // A single row cannot both start a prompt and soft-wrap (the wrap
    // scrolls it away), so the prompt mark is the metadata here.
    let mut t = term_no_scrollback(5, 1);
    t.feed(b"\x1b]133;A\x071ABCD\x1b]133;C\x07");
    assert_eq!(t.dump().active[0].prompt, PromptKind::Prompt);
    t.feed(b"\n");
    assert_default_metadata(&t, 0);
}

// Ghostty: Terminal.zig "Terminal: linefeed on single row screen prunes cursor page".
#[test]
fn terminal_linefeed_on_single_row_screen_prunes_cursor_page() {
    // With one row and no scrollback, wrapped bold and linked text reflowed
    // wider, then linefeeds: the pen's style and link still apply to what
    // is printed next.
    let mut t = term_no_scrollback(3, 1);
    t.feed(b"\x1b[1m\x1b]8;;http://example.com\x1b\\");
    for _ in 0..103 {
        t.feed(b"a");
    }
    t.resize(80, 1);
    let x = t.cursor().x;
    for _ in 0..70 {
        t.feed(b"\n");
    }
    let d = t.dump();
    assert!(d.scrollback.is_empty());
    assert_eq!(t.cursor().x, x);
    t.feed(b"b");
    let cell = &t.dump().active[0].cells[usize::from(x)];
    assert_eq!(cell.text, "b");
    assert!(cell.style.flags.contains(StyleFlags::BOLD));
    assert_eq!(cell.hyperlink.as_deref(), Some("http://example.com"));
    t.assert_consistent();
}
