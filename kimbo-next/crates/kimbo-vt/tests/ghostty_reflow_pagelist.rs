// Ported from Ghostty (MIT), src/terminal/PageList.zig at vt-1.0.2.

//! Ghostty's `PageList` resize and reflow tests, on kimbo-vt's
//! [`PageList::resize`], plus kimbo-vt's own row identity rules.
//!
//! Ghostty's tests write cells straight into a page; these use the row
//! writers. Ghostty often writes `codepoint = x` for column `x`, which makes
//! column 0 an empty cell (codepoint 0); these write letters, so the first
//! cell has text, which no assertion depends on. A Ghostty tracked pin is a
//! [`Pin`] after the cursor slot (`pins[0]`, `None` where Ghostty passes no
//! cursor); `max_size = 0` keeps at least a page of history in Ghostty, so
//! these keep a large scrollback. Page boundaries are kimbo-vt's
//! ([`ROWS_PER_PAGE`] rows), where Ghostty's depend on the page capacity.

use kimbo_vt::storage::cell::{Cell, CellContent, Color, Style, StyleFlags, Wide};
use kimbo_vt::storage::page::{Hyperlink, HyperlinkId, ROWS_PER_PAGE};
use kimbo_vt::storage::page_list::PageList;
use kimbo_vt::storage::reflow::Pin;
use kimbo_vt::storage::row::{PromptKind, RowId};

fn list(cols: u16, rows: u16) -> PageList {
    PageList::new(cols, rows, 100_000)
}

/// Row `y` of the active area as a list row number.
fn active(l: &PageList, y: u16) -> usize {
    l.scrollback_rows() + usize::from(y)
}

fn put(l: &mut PageList, y: usize, x: u16, text: &str) {
    for (i, c) in text.chars().enumerate() {
        l.row_mut(y)
            .set_char(x + i as u16, c, Wide::Narrow, &Style::default());
    }
}

fn put_styled(l: &mut PageList, y: usize, x: u16, c: char, wide: Wide, style: &Style) {
    l.row_mut(y).set_char(x, c, wide, style);
}

/// A wide character at `x` and its spacer tail.
fn put_wide(l: &mut PageList, y: usize, x: u16, c: char) {
    l.row_mut(y).set_char(x, c, Wide::Wide, &Style::default());
    spacer(l, y, x + 1, Wide::SpacerTail);
}

/// An empty cell with width role `wide` (a spacer head or tail).
fn spacer(l: &mut PageList, y: usize, x: u16, wide: Wide) {
    spacer_styled(l, y, x, wide, &Style::default());
}

fn spacer_styled(l: &mut PageList, y: usize, x: u16, wide: Wide, style: &Style) {
    let mut row = l.row_mut(y);
    row.erase(x..x + 1, style);
    row.set_wide(x, wide);
}

/// An erase-filled cell with a red background and no text.
fn put_bg(l: &mut PageList, y: usize, x: u16) {
    let red = Style {
        bg: Color::Rgb(0xff, 0, 0),
        ..Style::default()
    };
    l.row_mut(y).erase(x..x + 1, &red);
}

fn wrap(l: &mut PageList, y: usize, soft: bool, cont: bool) {
    let mut r = l.row_mut(y);
    r.set_soft_wrapped(soft);
    r.set_wrap_continuation(cont);
}

fn ch(l: &PageList, y: usize, x: u16) -> Option<char> {
    let row = l.row(y);
    match row.cell(x).content() {
        CellContent::Empty => None,
        CellContent::Char(c) => Some(c),
        CellContent::Grapheme(g) => Some(row.grapheme(g)[0]),
    }
}

fn wide(l: &PageList, y: usize, x: u16) -> Wide {
    l.row(y).cell(x).wide()
}

fn flags(l: &PageList, y: usize) -> (bool, bool) {
    let r = l.row(y);
    (r.soft_wrapped(), r.wrap_continuation())
}

fn text(l: &PageList, y: usize) -> String {
    let r = l.row(y);
    let mut s: String = (0..l.cols())
        .map(|x| match r.cell(x).content() {
            CellContent::Empty => ' ',
            CellContent::Char(c) => c,
            CellContent::Grapheme(g) => r.grapheme(g)[0],
        })
        .collect();
    s.truncate(s.trim_end().len());
    s
}

fn all_text(l: &PageList) -> Vec<String> {
    (0..l.total_rows()).map(|y| text(l, y)).collect()
}

fn assert_widths(l: &PageList, cols: usize) {
    for y in 0..l.total_rows() {
        assert_eq!(l.row(y).cells().len(), cols, "row {y}");
    }
}

/// The cursor (`pins[0]`) and tracked pins, for [`PageList::resize`].
fn pins(cursor: Option<Pin>, tracked: &[Pin]) -> Vec<Option<Pin>> {
    let mut v = vec![cursor];
    v.extend(tracked.iter().copied().map(Some));
    v
}

fn pin_at(l: &PageList, x: u16, y: u16) -> Pin {
    Pin { y: active(l, y), x }
}

/// A pin's active coordinates, `None` once it is in scrollback.
fn active_point(l: &PageList, p: Option<Pin>) -> Option<(u16, u16)> {
    let p = p.expect("pin kept");
    let top = l.scrollback_rows();
    (p.y >= top).then(|| (p.x, (p.y - top) as u16))
}

/// Fills the first page and starts a second one with `extra` rows, as
/// Ghostty's tests do by growing to the page capacity and then a bit more.
/// Returns the list row of the first page's last row.
fn fill_to_second_page(l: &mut PageList, extra: usize) -> usize {
    let first_page = ROWS_PER_PAGE - l.total_rows();
    l.scroll_up(first_page as u16);
    assert_eq!(l.page_count(), 1);
    l.scroll_up(extra as u16);
    assert_eq!(l.page_count(), 2);
    ROWS_PER_PAGE - 1
}

// Ghostty: PageList.zig "PageList resize (no reflow) more rows".
#[test]
fn no_reflow_more_rows() {
    let mut l = list(10, 3);
    let mut p = pins(None, &[pin_at(&l, 0, 2)]);
    l.resize(10, 10, false, &mut p);
    assert_eq!((l.rows(), l.total_rows()), (10, 10));
    assert_eq!(active_point(&l, p[1]), Some((0, 2)));
    assert_eq!(l.scrollback_rows(), 0);
}

// Ghostty: PageList.zig "PageList resize (no reflow) more rows with
// history".
#[test]
fn no_reflow_more_rows_with_history() {
    let mut l = list(10, 3);
    l.scroll_up(50);
    assert_eq!(l.scrollback_rows(), 50);
    let mut p = pins(None, &[pin_at(&l, 0, 2)]);
    l.resize(10, 5, false, &mut p);
    assert_eq!((l.rows(), l.total_rows()), (5, 53));
    // Without a cursor, growing pulls history down.
    assert_eq!(active_point(&l, p[1]), Some((0, 4)));
    assert_eq!(l.scrollback_rows(), 48);
}

/// Ghostty's setup for the "less rows" tests: a 10x10 list with text in
/// every row so nothing is trimmed (row `y` holds the digit `y`).
fn ten_by_ten_with_text() -> PageList {
    let mut l = list(10, 10);
    for y in 0..10 {
        put(&mut l, y, 0, &y.to_string());
    }
    l
}

// Ghostty: PageList.zig "PageList resize (no reflow) less rows".
#[test]
fn no_reflow_less_rows() {
    let mut l = ten_by_ten_with_text();
    l.resize(10, 5, false, &mut pins(None, &[]));
    assert_eq!((l.rows(), l.total_rows()), (5, 10));
    assert_eq!(l.scrollback_rows(), 5);
}

// Ghostty: PageList.zig "PageList resize (no reflow) one rows".
#[test]
fn no_reflow_one_rows() {
    let mut l = ten_by_ten_with_text();
    l.resize(10, 1, false, &mut pins(None, &[]));
    assert_eq!((l.rows(), l.total_rows()), (1, 10));
    assert_eq!(l.scrollback_rows(), 9);
}

// Ghostty: PageList.zig "PageList resize (no reflow) less rows cursor on
// bottom".
#[test]
fn no_reflow_less_rows_cursor_on_bottom() {
    let mut l = ten_by_ten_with_text();
    let mut p = pins(None, &[pin_at(&l, 0, 9)]);
    assert_eq!(ch(&l, p[1].unwrap().y, 0), Some('9'));
    l.resize(10, 5, false, &mut p);
    assert_eq!((l.rows(), l.total_rows()), (5, 10));
    assert_eq!(active_point(&l, p[1]), Some((0, 4)));
    assert_eq!(l.scrollback_rows(), 5);
}

// Ghostty: PageList.zig "PageList resize (no reflow) less rows cursor in
// scrollback".
#[test]
fn no_reflow_less_rows_cursor_in_scrollback() {
    let mut l = ten_by_ten_with_text();
    let mut p = pins(None, &[pin_at(&l, 0, 2)]);
    assert_eq!(ch(&l, p[1].unwrap().y, 0), Some('2'));
    l.resize(10, 5, false, &mut p);
    assert_eq!((l.rows(), l.total_rows()), (5, 10));
    assert_eq!(active_point(&l, p[1]), None);
    assert_eq!(p[1], Some(Pin { y: 2, x: 0 }));
    assert_eq!(l.scrollback_rows(), 5);
}

/// 'A' in the first row and background-only cells below it.
fn text_then_backgrounds(cols: u16, rows: u16) -> PageList {
    let mut l = list(cols, rows);
    put(&mut l, 0, 0, "A");
    for y in 1..usize::from(rows) {
        put_bg(&mut l, y, 0);
    }
    l
}

// Ghostty: PageList.zig "PageList resize (no reflow) less rows trims blank
// lines".
#[test]
fn no_reflow_less_rows_trims_blank_lines() {
    let mut l = text_then_backgrounds(10, 5);
    let mut p = pins(None, &[pin_at(&l, 0, 0)]);
    l.resize(10, 2, false, &mut p);
    assert_eq!((l.rows(), l.total_rows()), (2, 2));
    assert_eq!(active_point(&l, p[1]), Some((0, 0)));
    assert_eq!(l.scrollback_rows(), 0);
}

// Ghostty: PageList.zig "PageList resize (no reflow) less rows trims blank
// lines cursor in blank line".
#[test]
fn no_reflow_less_rows_trims_blank_lines_cursor_in_blank_line() {
    let mut l = text_then_backgrounds(10, 5);
    let mut p = pins(None, &[pin_at(&l, 0, 3)]);
    l.resize(10, 2, false, &mut p);
    assert_eq!((l.rows(), l.total_rows()), (2, 4));
    assert_eq!(active_point(&l, p[1]), Some((0, 1)));
}

// Ghostty: PageList.zig "PageList resize (no reflow) less rows trims blank
// lines erases pages".
#[test]
fn no_reflow_less_rows_trims_blank_lines_erases_pages() {
    let mut l = list(100, 5);
    l.resize(
        100,
        (ROWS_PER_PAGE + 10) as u16,
        false,
        &mut pins(None, &[]),
    );
    assert_eq!(l.page_count(), 2);
    put(&mut l, 0, 0, "A");
    // Every row but the first is blank, so the second page goes.
    l.resize(100, 5, false, &mut pins(None, &[]));
    assert_eq!((l.rows(), l.total_rows()), (5, 5));
    assert_eq!(l.page_count(), 1);
}

// Ghostty: PageList.zig "PageList resize (no reflow) more rows extends
// blank lines".
#[test]
fn no_reflow_more_rows_extends_blank_lines() {
    let mut l = text_then_backgrounds(10, 3);
    l.resize(10, 7, false, &mut pins(None, &[]));
    assert_eq!((l.rows(), l.total_rows()), (7, 7));
    assert_eq!(l.scrollback_rows(), 0);
}

// Ghostty: PageList.zig "PageList resize (no reflow) less cols".
#[test]
fn no_reflow_less_cols() {
    let mut l = list(10, 10);
    l.resize(5, 10, false, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (5, 10));
    assert_widths(&l, 5);
}

// Ghostty: PageList.zig "PageList resize (no reflow) less cols pin in
// trimmed cols".
#[test]
fn no_reflow_less_cols_pin_in_trimmed_cols() {
    let mut l = list(10, 10);
    let mut p = pins(None, &[pin_at(&l, 8, 2)]);
    l.resize(5, 10, false, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (5, 10));
    assert_widths(&l, 5);
    assert_eq!(active_point(&l, p[1]), Some((4, 2)));
}

// Ghostty: PageList.zig "PageList resize (no reflow) less cols clears
// graphemes".
#[test]
fn no_reflow_less_cols_clears_graphemes() {
    let mut l = list(10, 10);
    l.row_mut(0)
        .set_grapheme(9, &['A', 'A'], Wide::Narrow, &Style::default());
    assert_eq!(l.row(0).interned().graphemes, 1);
    l.resize(5, 10, false, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (5, 10));
    for y in 0..l.total_rows() {
        assert_eq!(l.row(y).interned().graphemes, 0);
    }
}

// Ghostty: PageList.zig "PageList resize (no reflow) more cols".
#[test]
fn no_reflow_more_cols() {
    let mut l = list(5, 3);
    l.resize(10, 3, false, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (10, 3));
    assert_widths(&l, 10);
}

// Ghostty: PageList.zig "PageList resize (no reflow) more cols with spacer
// head".
#[test]
fn no_reflow_more_cols_with_spacer_head() {
    let mut l = list(2, 3);
    put(&mut l, 0, 0, "x");
    spacer(&mut l, 0, 1, Wide::SpacerHead);
    wrap(&mut l, 0, true, false);
    put_wide(&mut l, 1, 0, '😀');
    l.resize(3, 3, false, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (3, 3));
    assert_eq!((ch(&l, 0, 0), wide(&l, 0, 0)), (Some('x'), Wide::Narrow));
    assert_eq!((ch(&l, 0, 1), wide(&l, 0, 1)), (None, Wide::Narrow));
    assert_eq!((ch(&l, 0, 2), wide(&l, 0, 2)), (None, Wide::Narrow));
}

// Ghostty: PageList.zig "PageList resize (no reflow) grow cols fast path
// with spacer head".
#[test]
fn no_reflow_grow_cols_fast_path_with_spacer_head() {
    let mut l = list(10, 3);
    l.resize(5, 3, false, &mut pins(None, &[]));
    put(&mut l, 0, 0, "x");
    for y in 0..2 {
        spacer(&mut l, y, 4, Wide::SpacerHead);
        wrap(&mut l, y, true, false);
    }
    l.resize(10, 3, false, &mut pins(None, &[]));
    assert_eq!(l.cols(), 10);
    for y in 0..2 {
        assert_eq!(wide(&l, y, 4), Wide::Narrow, "row {y}");
        assert!(!flags(&l, y).0, "row {y}");
    }
}

// Ghostty: PageList.zig "PageList resize (no reflow) less cols then more
// cols".
#[test]
fn no_reflow_less_cols_then_more_cols() {
    let mut l = list(5, 3);
    l.resize(2, 3, false, &mut pins(None, &[]));
    assert_eq!(l.cols(), 2);
    l.resize(5, 3, false, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (5, 3));
    assert_widths(&l, 5);
}

// Ghostty: PageList.zig "PageList resize (no reflow) less rows and cols".
#[test]
fn no_reflow_less_rows_and_cols() {
    let mut l = list(10, 10);
    l.resize(5, 7, false, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.rows()), (5, 7));
    assert_widths(&l, 5);
}

// Ghostty: PageList.zig "PageList resize less rows and cols cursor at
// bottom".
#[test]
fn less_rows_and_cols_cursor_at_bottom() {
    let mut l = list(80, 24);
    let mut p = pins(Some(pin_at(&l, 0, 23)), &[]);
    l.resize(79, 20, true, &mut p);
    assert_eq!((l.cols(), l.rows()), (79, 20));
    assert_eq!(active_point(&l, p[0]), Some((0, 19)));
}

// Ghostty: PageList.zig "PageList resize less rows and cols cursor near top
// pushed to scrollback".
#[test]
fn less_rows_and_cols_cursor_near_top_pushed_to_scrollback() {
    let mut l = list(80, 24);
    let row: String = (0..80u8).map(|x| (b'A' + x % 26) as char).collect();
    for y in 0..24 {
        put(&mut l, y, 0, &row);
    }
    let mut p = pins(Some(pin_at(&l, 0, 0)), &[]);
    l.resize(79, 20, true, &mut p);
    assert_eq!((l.cols(), l.rows()), (79, 20));
    assert_eq!(active_point(&l, p[0]), None);
    assert!(p[0].unwrap().y < l.total_rows());
}

// Ghostty: PageList.zig "PageList resize (no reflow) more rows and less
// cols".
#[test]
fn no_reflow_more_rows_and_less_cols() {
    let mut l = list(10, 10);
    l.resize(5, 20, false, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.rows(), l.total_rows()), (5, 20, 20));
    assert_widths(&l, 5);
}

// Ghostty: PageList.zig "PageList resize more rows and cols doesn't fit in
// single std page".
#[test]
fn more_rows_and_cols_does_not_fit_in_one_page() {
    let mut l = list(10, 10);
    l.resize(600, 600, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.rows(), l.total_rows()), (600, 600, 600));
}

// Ghostty: PageList.zig "PageList resize (no reflow) empty screen".
#[test]
fn no_reflow_empty_screen() {
    let mut l = list(5, 5);
    l.resize(10, 10, false, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.rows(), l.total_rows()), (10, 10, 10));
    assert_widths(&l, 10);
}

// Ghostty: PageList.zig "PageList resize (no reflow) more cols forces
// smaller cap", without the page capacity (kimbo-vt pages hold a fixed
// number of rows at any width).
#[test]
fn no_reflow_more_cols_keeps_rows_and_text() {
    let mut l = list(100, 80);
    let row = "A".repeat(100);
    for y in 0..80 {
        put(&mut l, y, 0, &row);
    }
    let rows = l.total_rows();
    l.resize(500, 80, false, &mut pins(None, &[]));
    assert_eq!(l.total_rows(), rows);
    assert_widths(&l, 500);
    for y in 0..rows {
        assert_eq!(ch(&l, y, 0), Some('A'));
    }
}

// Ghostty: PageList.zig "PageList resize (no reflow) more rows adds blank
// rows if cursor at bottom" (the cursor is one row above the bottom).
#[test]
fn no_reflow_more_rows_adds_blank_rows_with_cursor_above_bottom() {
    let mut l = list(5, 3);
    l.scroll_up(2);
    for y in 0..l.total_rows() {
        put(&mut l, y, 0, &y.to_string());
    }
    assert_eq!(l.scrollback_rows(), 2);
    let mut p = pins(Some(pin_at(&l, 0, 1)), &[]);
    assert_eq!(ch(&l, p[0].unwrap().y, 0), Some('3'));
    l.resize(5, 10, false, &mut p);
    assert_eq!((l.cols(), l.rows()), (5, 10));
    assert_eq!(active_point(&l, p[0]), Some((0, 1)));
    assert_eq!(l.total_rows(), 12);
    assert_eq!(l.scrollback_rows(), 2);
    for y in 0..3 {
        assert_eq!(
            ch(&l, active(&l, y), 0),
            char::from_digit(u32::from(y) + 2, 10)
        );
    }
}

// Ghostty: PageList.zig "PageList resize reflow from max cols to narrow".
#[test]
fn reflow_from_max_cols_to_narrow() {
    let mut l = PageList::new(u16::MAX, 1, 0);
    l.resize(2, 1, true, &mut pins(None, &[]));
    assert_eq!(l.cols(), 2);
}

// Ghostty: PageList.zig "PageList resize reflow more cols no wrapped rows".
#[test]
fn reflow_more_cols_no_wrapped_rows() {
    let mut l = list(5, 3);
    for y in 0..3 {
        put(&mut l, y, 0, "AAAAA");
    }
    l.resize(10, 3, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (10, 3));
    assert_widths(&l, 10);
    for y in 0..3 {
        assert_eq!(ch(&l, y, 0), Some('A'));
    }
}

/// Rows that wrap in pairs: even rows wrap, odd rows continue, every cell
/// `c`.
fn wrapped_pairs(l: &mut PageList, from: usize, to: usize, c: char) {
    let cols = l.cols();
    for y in from..to {
        let even = (y - from).is_multiple_of(2);
        wrap(l, y, even, !even);
        put(l, y, 0, &c.to_string().repeat(usize::from(cols)));
    }
}

// Ghostty: PageList.zig "PageList resize reflow more cols wrapped rows".
#[test]
fn reflow_more_cols_wrapped_rows() {
    let mut l = list(2, 4);
    wrapped_pairs(&mut l, 0, 4, 'A');
    l.resize(4, 4, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (4, 4));
    assert_eq!(l.scrollback_rows(), 0);
    assert!(!flags(&l, 0).0);
    assert_eq!(l.row(0).cells().len(), 4);
    assert_eq!((ch(&l, 0, 0), ch(&l, 0, 2)), (Some('A'), Some('A')));
}

// Ghostty: PageList.zig "PageList resize reflow more cols creates multiple
// pages", without the page capacities: rows past a page still reflow.
#[test]
fn reflow_more_cols_over_several_pages() {
    let mut l = list(100, 100);
    for y in 0..100 {
        wrap(&mut l, y, y % 2 == 0, y % 2 == 1);
        put(&mut l, y, 0, "A");
    }
    l.resize(200, 100, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (200, 100));
    assert!(l.page_count() > 1);
    // The fifty joined lines come first, then empty rows.
    for y in 0..50 {
        assert_eq!(text(&l, y), format!("A{}A", " ".repeat(99)), "row {y}");
    }
}

// Ghostty: PageList.zig "PageList resize reflow more cols wrap across page
// boundary".
#[test]
fn reflow_more_cols_wrap_across_page_boundary() {
    let mut l = list(2, 10);
    let last = fill_to_second_page(&mut l, 1);
    put(&mut l, last, 0, "ab");
    wrap(&mut l, last, true, false);
    put(&mut l, last + 1, 0, "ab");
    wrap(&mut l, last + 1, false, true);
    let end_rows = l.total_rows() - 1;
    l.resize(4, 10, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (4, end_rows));
    let y8 = active(&l, 8);
    assert_eq!(flags(&l, y8), (false, false));
    assert_eq!(text(&l, y8), "");
    let y9 = active(&l, 9);
    assert_eq!(flags(&l, y9), (false, false));
    assert_eq!(text(&l, y9), "abab");
}

// Ghostty: PageList.zig "PageList resize reflow more cols wrap across page
// boundary cursor in second page".
#[test]
fn reflow_more_cols_wrap_across_page_boundary_cursor_in_second_page() {
    let mut l = list(2, 10);
    let last = fill_to_second_page(&mut l, 1);
    put(&mut l, last, 0, "ab");
    wrap(&mut l, last, true, false);
    put(&mut l, last + 1, 0, "ab");
    wrap(&mut l, last + 1, false, true);
    let mut p = pins(None, &[pin_at(&l, 1, 9)]);
    assert_eq!(p[1].unwrap().y, last + 1);
    let end_rows = l.total_rows() - 1;
    l.resize(4, 10, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (4, end_rows));
    assert_eq!(active_point(&l, p[1]), Some((3, 9)));
    let y9 = active(&l, 9);
    assert!(!flags(&l, y9).0);
    assert_eq!(text(&l, y9), "abab");
}

// Ghostty: PageList.zig "PageList resize reflow less cols wrap across page
// boundary cursor in second page".
#[test]
fn reflow_less_cols_wrap_across_page_boundary_cursor_in_second_page() {
    let mut l = list(5, 10);
    let last = fill_to_second_page(&mut l, 5);
    put(&mut l, last, 0, "abcde");
    wrap(&mut l, last, true, false);
    put(&mut l, last + 1, 0, "abcde");
    wrap(&mut l, last + 1, false, true);
    let mut p = pins(Some(pin_at(&l, 2, 5)), &[]);
    assert_eq!(p[0].unwrap().y, last + 1);
    l.resize(4, 10, true, &mut p);
    assert_eq!(l.cols(), 4);
    assert_eq!(active_point(&l, p[0]), Some((3, 5)));
    let rows: Vec<(String, (bool, bool))> = (3..8)
        .map(|y| {
            let y = active(&l, y);
            (text(&l, y), flags(&l, y))
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("".to_string(), (false, false)),
            ("abcd".to_string(), (true, false)),
            ("eabc".to_string(), (true, true)),
            ("de".to_string(), (false, true)),
            ("".to_string(), (false, false)),
        ]
    );
}

/// Two-column rows "ab" over `n` rows, each wrapping into the next.
fn wrapped_line(l: &mut PageList, n: usize) {
    for y in 0..n {
        put(l, y, 0, "ab");
        wrap(l, y, y + 1 < n, y > 0);
    }
}

// Ghostty: PageList.zig "PageList resize reflow more cols cursor in wrapped
// row".
#[test]
fn reflow_more_cols_cursor_in_wrapped_row() {
    let mut l = list(2, 4);
    wrapped_line(&mut l, 2);
    let mut p = pins(None, &[pin_at(&l, 1, 1)]);
    l.resize(4, 4, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (4, 4));
    assert_eq!(active_point(&l, p[1]), Some((3, 0)));
}

// Ghostty: PageList.zig "PageList resize reflow more cols cursor in not
// wrapped row".
#[test]
fn reflow_more_cols_cursor_in_not_wrapped_row() {
    let mut l = list(2, 4);
    wrapped_line(&mut l, 2);
    let mut p = pins(None, &[pin_at(&l, 1, 0)]);
    l.resize(4, 4, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (4, 4));
    assert_eq!(active_point(&l, p[1]), Some((1, 0)));
}

// Ghostty: PageList.zig "PageList resize reflow more cols cursor in wrapped
// row that isn't unwrapped".
#[test]
fn reflow_more_cols_cursor_in_wrapped_row_that_is_not_unwrapped() {
    let mut l = list(2, 4);
    wrapped_line(&mut l, 3);
    let mut p = pins(None, &[pin_at(&l, 1, 2)]);
    l.resize(4, 4, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (4, 4));
    assert_eq!(active_point(&l, p[1]), Some((1, 1)));
}

// Ghostty: PageList.zig "PageList resize reflow more cols no reflow
// preserves semantic prompt".
#[test]
fn reflow_more_cols_preserves_semantic_prompt() {
    let mut l = list(2, 4);
    l.row_mut(1).set_prompt(PromptKind::Prompt);
    l.resize(4, 4, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (4, 4));
    assert_eq!(l.row(1).meta().prompt, PromptKind::Prompt);
}

// Ghostty: PageList.zig "PageList resize reflow exceeds hyperlink memory
// forcing capacity increase" and "PageList resize reflow hyperlink dupe
// string alloc chunk rounding", without the string memory (kimbo-vt's
// tables grow): two hyperlinks on either side of a page boundary end up on
// one row.
#[test]
fn reflow_joins_hyperlinks_across_a_page_boundary() {
    let mut l = list(2, 10);
    let last = fill_to_second_page(&mut l, 1);
    let a = Hyperlink {
        id: HyperlinkId::Implicit(0),
        uri: "a".repeat(500),
    };
    let b = Hyperlink {
        id: HyperlinkId::Explicit("i".repeat(31)),
        uri: "b".repeat(33),
    };
    put(&mut l, last, 1, "A");
    l.row_mut(last).set_hyperlink(1, Some(&a));
    wrap(&mut l, last, true, false);
    put(&mut l, last + 1, 0, "B");
    l.row_mut(last + 1).set_hyperlink(0, Some(&b));
    wrap(&mut l, last + 1, false, true);
    l.resize(3, 10, true, &mut pins(None, &[]));
    let mut found = Vec::new();
    for y in 0..l.total_rows() {
        let row = l.row(y);
        for x in 0..l.cols() {
            if let Some(link) = row.hyperlink(x) {
                found.push((ch(&l, y, x), link.clone()));
            }
        }
    }
    assert_eq!(found, [(Some('A'), a), (Some('B'), b)]);
}

// Ghostty: PageList.zig "PageList resize reflow exceeds grapheme memory
// forcing capacity increase" and "PageList resize reflow grapheme map
// capacity exceeded", without the memory sizes: graphemes from two pages
// join on one page.
#[test]
fn reflow_joins_graphemes_across_a_page_boundary() {
    let mut l = list(4, 10);
    let last = fill_to_second_page(&mut l, 40);
    let start = last - 39;
    for y in start..=last + 40 {
        let base = if y <= last { 'A' } else { 'B' };
        let mark = if y <= last { '\u{301}' } else { '\u{302}' };
        l.row_mut(y)
            .set_grapheme(0, &[base, mark], Wide::Narrow, &Style::default());
    }
    l.resize(2, 10, true, &mut pins(None, &[]));
    assert_eq!(l.cols(), 2);
    let mut seen = 0;
    for y in 0..l.total_rows() {
        let row = l.row(y);
        if let CellContent::Grapheme(g) = row.cell(0).content() {
            let cluster = row.grapheme(g);
            assert!(cluster == ['A', '\u{301}'] || cluster == ['B', '\u{302}']);
            seen += 1;
        }
    }
    assert_eq!(seen, 80);
}

// Ghostty: PageList.zig "PageList resize reflow exceeds style memory
// forcing capacity increase", without the memory sizes: many styles from
// two pages join on one row and keep their own style.
#[test]
fn reflow_joins_styles_across_a_page_boundary() {
    let mut l = list(2, 10);
    let last = fill_to_second_page(&mut l, 1);
    let style = |i: u8| Style {
        fg: Color::Rgb(i, 0, 0),
        ..Style::default()
    };
    put_styled(&mut l, last, 0, 'a', Wide::Narrow, &style(1));
    put_styled(&mut l, last, 1, 'b', Wide::Narrow, &style(2));
    wrap(&mut l, last, true, false);
    put_styled(&mut l, last + 1, 0, 'c', Wide::Narrow, &style(3));
    put_styled(&mut l, last + 1, 1, 'd', Wide::Narrow, &style(4));
    wrap(&mut l, last + 1, false, true);
    l.resize(4, 10, true, &mut pins(None, &[]));
    let y = active(&l, 9);
    assert_eq!(text(&l, y), "abcd");
    let row = l.row(y);
    for x in 0..4u8 {
        let id = row.cell(u16::from(x)).style_id();
        assert_eq!(*row.style(id), style(x + 1));
        assert_eq!(row.style_ref_count(id), 1);
    }
}

// Ghostty: PageList.zig "PageList resize reflow more cols unwrap wide
// spacer head".
#[test]
fn reflow_more_cols_unwrap_wide_spacer_head() {
    let mut l = list(2, 2);
    put(&mut l, 0, 0, "x");
    spacer(&mut l, 0, 1, Wide::SpacerHead);
    wrap(&mut l, 0, true, false);
    put_wide(&mut l, 1, 0, '😀');
    wrap(&mut l, 1, false, true);
    l.resize(4, 2, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (4, 2));
    assert_eq!((ch(&l, 0, 0), wide(&l, 0, 0)), (Some('x'), Wide::Narrow));
    assert!(!flags(&l, 0).0);
    assert_eq!((ch(&l, 0, 1), wide(&l, 0, 1)), (Some('😀'), Wide::Wide));
    assert_eq!((ch(&l, 0, 2), wide(&l, 0, 2)), (None, Wide::SpacerTail));
}

// Ghostty: PageList.zig "PageList resize reflow more cols unwrap wide
// spacer head across two rows".
#[test]
fn reflow_more_cols_unwrap_wide_spacer_head_across_two_rows() {
    let mut l = list(2, 3);
    put(&mut l, 0, 0, "xx");
    wrap(&mut l, 0, true, false);
    put(&mut l, 1, 0, "x");
    spacer(&mut l, 1, 1, Wide::SpacerHead);
    wrap(&mut l, 1, true, true);
    put_wide(&mut l, 2, 0, '😀');
    wrap(&mut l, 2, false, true);
    l.resize(4, 3, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (4, 3));
    assert!(flags(&l, 0).0);
    for x in 0..3 {
        assert_eq!((ch(&l, 0, x), wide(&l, 0, x)), (Some('x'), Wide::Narrow));
    }
    assert_eq!((ch(&l, 0, 3), wide(&l, 0, 3)), (None, Wide::SpacerHead));
    assert_eq!((ch(&l, 1, 0), wide(&l, 1, 0)), (Some('😀'), Wide::Wide));
    assert_eq!((ch(&l, 1, 1), wide(&l, 1, 1)), (None, Wide::SpacerTail));
}

// Ghostty: PageList.zig "PageList resize reflow more cols unwrap still
// requires wide spacer head".
#[test]
fn reflow_more_cols_unwrap_still_requires_wide_spacer_head() {
    let mut l = list(2, 2);
    put(&mut l, 0, 0, "xx");
    wrap(&mut l, 0, true, false);
    put_wide(&mut l, 1, 0, '😀');
    wrap(&mut l, 1, false, true);
    l.resize(3, 2, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (3, 2));
    assert!(flags(&l, 0).0);
    assert_eq!((ch(&l, 0, 0), wide(&l, 0, 0)), (Some('x'), Wide::Narrow));
    assert_eq!((ch(&l, 0, 1), wide(&l, 0, 1)), (Some('x'), Wide::Narrow));
    assert_eq!((ch(&l, 0, 2), wide(&l, 0, 2)), (None, Wide::SpacerHead));
    assert_eq!((ch(&l, 1, 0), wide(&l, 1, 0)), (Some('😀'), Wide::Wide));
    assert_eq!((ch(&l, 1, 1), wide(&l, 1, 1)), (None, Wide::SpacerTail));
}

// Ghostty: PageList.zig "PageList resize reflow less cols no reflow
// preserves semantic prompt on first line".
#[test]
fn reflow_less_cols_preserves_semantic_prompt_on_first_line() {
    let mut l = list(4, 4);
    l.row_mut(0).set_prompt(PromptKind::Prompt);
    l.resize(2, 4, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 4));
    assert_eq!(l.row(0).meta().prompt, PromptKind::Prompt);
}

// Ghostty: PageList.zig "PageList resize reflow less cols wrap preserves
// semantic prompt".
#[test]
fn reflow_less_cols_wrap_preserves_semantic_prompt() {
    let mut l = list(4, 4);
    l.row_mut(0).set_prompt(PromptKind::Prompt);
    l.resize(2, 4, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 4));
    assert_eq!(l.row(0).meta().prompt, PromptKind::Prompt);
}

// Ghostty: PageList.zig "PageList resize reflow less cols no wrapped rows".
#[test]
fn reflow_less_cols_no_wrapped_rows() {
    let mut l = list(10, 3);
    for y in 0..3 {
        put(&mut l, y, 0, "abcd");
    }
    l.resize(5, 3, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (5, 3));
    assert_widths(&l, 5);
    for y in 0..3 {
        assert_eq!(text(&l, y), "abcd");
    }
}

// Ghostty: PageList.zig "PageList resize reflow less cols wrapped rows".
#[test]
fn reflow_less_cols_wrapped_rows() {
    let mut l = list(4, 2);
    for y in 0..2 {
        put(&mut l, y, 0, "abcd");
    }
    l.resize(2, 2, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 4));
    assert_eq!(l.scrollback_rows(), 2);
    let rows: Vec<(String, bool)> = (0..4).map(|y| (text(&l, y), flags(&l, y).0)).collect();
    assert_eq!(
        rows,
        [
            ("ab".to_string(), true),
            ("cd".to_string(), false),
            ("ab".to_string(), true),
            ("cd".to_string(), false),
        ]
    );
}

// Ghostty: PageList.zig "PageList resize reflow less cols wrapped rows with
// graphemes".
#[test]
fn reflow_less_cols_wrapped_rows_with_graphemes() {
    let mut l = list(4, 2);
    for y in 0..2 {
        put(&mut l, y, 0, "abcd");
        l.row_mut(y)
            .set_grapheme(2, &['c', 'A'], Wide::Narrow, &Style::default());
    }
    l.resize(2, 2, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 4));
    assert_eq!(l.scrollback_rows(), 2);
    for y in [1, 3] {
        assert!(!flags(&l, y).0);
        let row = l.row(y);
        let CellContent::Grapheme(g) = row.cell(0).content() else {
            panic!("row {y} lost its grapheme");
        };
        assert_eq!(row.grapheme(g), ['c', 'A']);
        assert_eq!(row.interned().graphemes, 1);
    }
    for y in [0, 2] {
        assert!(flags(&l, y).0);
        assert_eq!(ch(&l, y, 0), Some('a'));
    }
}

// Ghostty: PageList.zig "PageList resize reflow less cols cursor in wrapped
// row".
#[test]
fn reflow_less_cols_cursor_in_wrapped_row() {
    let mut l = list(4, 2);
    for y in 0..2 {
        put(&mut l, y, 0, "abcd");
    }
    let mut p = pins(None, &[pin_at(&l, 2, 1)]);
    l.resize(2, 2, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (2, 4));
    assert_eq!(active_point(&l, p[1]), Some((0, 1)));
}

// Ghostty: PageList.zig "PageList resize reflow less cols wraps spacer
// head".
#[test]
fn reflow_less_cols_wraps_spacer_head() {
    let mut l = list(4, 3);
    put(&mut l, 0, 0, "xxx");
    spacer(&mut l, 0, 3, Wide::SpacerHead);
    wrap(&mut l, 0, true, false);
    put_wide(&mut l, 1, 0, '😀');
    wrap(&mut l, 1, false, true);
    l.resize(3, 3, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (3, 3));
    assert!(flags(&l, 0).0);
    for x in 0..3 {
        assert_eq!((ch(&l, 0, x), wide(&l, 0, x)), (Some('x'), Wide::Narrow));
    }
    assert_eq!((ch(&l, 1, 0), wide(&l, 1, 0)), (Some('😀'), Wide::Wide));
    assert_eq!((ch(&l, 1, 1), wide(&l, 1, 1)), (None, Wide::SpacerTail));
}

// Ghostty: PageList.zig "PageList resize reflow less cols cursor goes to
// scrollback".
#[test]
fn reflow_less_cols_cursor_goes_to_scrollback() {
    let mut l = list(4, 2);
    for y in 0..2 {
        put(&mut l, y, 0, "abcd");
    }
    let mut p = pins(None, &[pin_at(&l, 2, 0)]);
    l.resize(2, 2, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (2, 4));
    assert_eq!(active_point(&l, p[1]), None);
}

// Ghostty: PageList.zig "PageList resize reflow less cols cursor in
// unchanged row".
#[test]
fn reflow_less_cols_cursor_in_unchanged_row() {
    let mut l = list(4, 2);
    for y in 0..2 {
        put(&mut l, y, 0, "ab");
    }
    let mut p = pins(None, &[pin_at(&l, 1, 0)]);
    l.resize(2, 2, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (2, 2));
    assert_eq!(active_point(&l, p[1]), Some((1, 0)));
}

// Ghostty: PageList.zig "PageList resize reflow less cols cursor in blank
// cell" and "PageList resize reflow less cols cursor in final blank cell".
#[test]
fn reflow_less_cols_cursor_in_blank_cell() {
    for x in [2, 3] {
        let mut l = list(6, 2);
        for y in 0..2 {
            put(&mut l, y, 0, "ab");
        }
        let mut p = pins(None, &[pin_at(&l, x, 0)]);
        l.resize(4, 2, true, &mut p);
        assert_eq!((l.cols(), l.total_rows()), (4, 2));
        assert_eq!(active_point(&l, p[1]), Some((x, 0)));
    }
}

// Ghostty: PageList.zig "PageList resize reflow pin in blank cells after
// line break".
#[test]
fn reflow_pin_in_blank_cells_after_line_break() {
    let cases = [
        ("abc", false, 5, 8, (5, 1)),
        ("abcdef", true, 3, 8, (7, 0)),
        ("abcdef", true, 2, 3, (2, 2)),
    ];
    for (first, soft, pin_x, cols, expected) in cases {
        let mut l = list(6, 4);
        put(&mut l, 0, 0, first);
        wrap(&mut l, 0, soft, false);
        put(&mut l, 1, 0, "g");
        wrap(&mut l, 1, false, soft);
        let mut p = pins(None, &[pin_at(&l, pin_x, 1)]);
        l.resize(cols, 4, true, &mut p);
        assert_eq!(active_point(&l, p[1]), Some(expected), "{first} {cols}");
        let pin = p[1].unwrap();
        assert_eq!(ch(&l, pin.y, pin.x), None, "{first} {cols}");
    }
}

// Ghostty: PageList.zig "PageList resize reflow less cols cursor in wrapped
// blank cell".
#[test]
fn reflow_less_cols_cursor_in_wrapped_blank_cell() {
    let mut l = list(6, 2);
    for y in 0..2 {
        put(&mut l, y, 0, "ab");
    }
    let mut p = pins(None, &[pin_at(&l, 5, 0)]);
    l.resize(4, 2, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (4, 2));
    assert_eq!(active_point(&l, p[1]), Some((3, 0)));
}

// Ghostty: PageList.zig "PageList resize reflow less cols blank lines".
#[test]
fn reflow_less_cols_blank_lines() {
    let mut l = list(4, 3);
    put(&mut l, 0, 0, "abcd");
    l.resize(2, 3, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 3));
    assert_eq!((text(&l, 0), flags(&l, 0).0), ("ab".to_string(), true));
    assert_eq!((text(&l, 1), flags(&l, 1).0), ("cd".to_string(), false));
}

// Ghostty: PageList.zig "PageList resize reflow less cols blank lines
// between".
#[test]
fn reflow_less_cols_blank_lines_between() {
    let mut l = list(4, 3);
    put(&mut l, 0, 0, "abcd");
    put(&mut l, 2, 0, "abcd");
    l.resize(2, 3, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 5));
    let a = active(&l, 0);
    assert!(!flags(&l, a).0);
    assert_eq!(
        (text(&l, a + 1), flags(&l, a + 1).0),
        ("ab".to_string(), true)
    );
    assert_eq!(
        (text(&l, a + 2), flags(&l, a + 2).0),
        ("cd".to_string(), false)
    );
}

// Ghostty: PageList.zig "PageList resize reflow less cols blank lines
// between no scrollback".
#[test]
fn reflow_less_cols_blank_lines_between_no_scrollback() {
    let mut l = list(5, 3);
    put(&mut l, 0, 0, "A");
    put(&mut l, 2, 0, "C");
    l.resize(2, 3, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 3));
    assert_eq!((text(&l, 0), flags(&l, 0).0), ("A".to_string(), false));
    assert_eq!(text(&l, 1), "");
    assert_eq!((text(&l, 2), flags(&l, 2).0), ("C".to_string(), false));
}

// Ghostty: PageList.zig "PageList resize reflow less cols cursor not on
// last line preserves location". Ghostty passes the cursor position
// without a pin; here the cursor is a pin like any other.
#[test]
fn reflow_less_cols_cursor_not_on_last_line_preserves_location() {
    let mut l = list(5, 5);
    for y in 0..5 {
        put(&mut l, y, 0, "ab");
    }
    l.scroll_up(5);
    assert_eq!(l.total_rows(), 10);
    let mut p = pins(Some(pin_at(&l, 1, 1)), &[pin_at(&l, 0, 0)]);
    l.resize(4, 5, true, &mut p);
    assert_eq!((l.cols(), l.total_rows()), (4, 10));
    assert_eq!(active_point(&l, p[1]), Some((0, 0)));
}

// Ghostty: PageList.zig "PageList resize reflow less cols copy style".
#[test]
fn reflow_less_cols_copy_style() {
    let mut l = list(4, 2);
    let bold = Style {
        flags: StyleFlags::BOLD,
        ..Style::default()
    };
    for (x, c) in "abc".chars().enumerate() {
        put_styled(&mut l, 0, x as u16, c, Wide::Narrow, &bold);
    }
    l.resize(2, 2, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 2));
    for (y, x) in [(0, 0), (0, 1), (1, 0)] {
        let row = l.row(active(&l, y));
        let id = row.cell(x).style_id();
        assert!(row.style(id).flags.contains(StyleFlags::BOLD), "({x}, {y})");
    }
}

// Ghostty: PageList.zig "PageList resize reflow less cols to eliminate a
// wide char".
#[test]
fn reflow_less_cols_to_eliminate_a_wide_char() {
    let mut l = list(2, 1);
    put_wide(&mut l, 0, 0, '😀');
    l.resize(1, 1, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (1, 1));
    assert_eq!((ch(&l, 0, 0), wide(&l, 0, 0)), (None, Wide::Narrow));
}

// Ghostty: PageList.zig "PageList resize reflow less cols to wrap a wide
// char".
#[test]
fn reflow_less_cols_to_wrap_a_wide_char() {
    let mut l = list(3, 1);
    put(&mut l, 0, 0, "x");
    put_wide(&mut l, 0, 1, '😀');
    l.resize(2, 1, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (2, 2));
    assert_eq!((ch(&l, 0, 0), wide(&l, 0, 0)), (Some('x'), Wide::Narrow));
    assert!(flags(&l, 0).0);
    assert_eq!((ch(&l, 0, 1), wide(&l, 0, 1)), (None, Wide::SpacerHead));
    assert_eq!((ch(&l, 1, 0), wide(&l, 1, 0)), (Some('😀'), Wide::Wide));
    assert_eq!((ch(&l, 1, 1), wide(&l, 1, 1)), (None, Wide::SpacerTail));
}

/// Four wide characters, U+4E00 to U+4E03, filling an 8-column row.
fn four_wide(style: &Style) -> PageList {
    let mut l = list(8, 1);
    for i in 0..4u16 {
        let c = char::from_u32(0x4e00 + u32::from(i)).unwrap();
        put_styled(&mut l, 0, i * 2, c, Wide::Wide, style);
        spacer_styled(&mut l, 0, i * 2 + 1, Wide::SpacerTail, style);
    }
    l
}

// Ghostty: PageList.zig "PageList resize reflow less cols wide char bulk
// run".
#[test]
fn reflow_less_cols_wide_char_bulk_run() {
    let mut l = four_wide(&Style::default());
    l.resize(4, 1, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (4, 2));
    for i in 0..4u32 {
        let (y, x) = ((i / 2) as usize, ((i % 2) * 2) as u16);
        assert_eq!(ch(&l, y, x), char::from_u32(0x4e00 + i));
        assert_eq!(wide(&l, y, x), Wide::Wide);
        assert_eq!(
            (ch(&l, y, x + 1), wide(&l, y, x + 1)),
            (None, Wide::SpacerTail)
        );
    }
    assert_eq!(flags(&l, 0), (true, false));
    assert_eq!(flags(&l, 1), (false, true));
}

// Ghostty: PageList.zig "PageList resize reflow less cols wide char bulk
// run odd cols spacer head".
#[test]
fn reflow_less_cols_wide_char_bulk_run_odd_cols_spacer_head() {
    let mut l = four_wide(&Style::default());
    l.resize(5, 1, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (5, 2));
    for i in 0..4u32 {
        let (y, x) = ((i / 2) as usize, ((i % 2) * 2) as u16);
        assert_eq!(ch(&l, y, x), char::from_u32(0x4e00 + i));
        assert_eq!(wide(&l, y, x), Wide::Wide);
        assert_eq!(
            (ch(&l, y, x + 1), wide(&l, y, x + 1)),
            (None, Wide::SpacerTail)
        );
    }
    assert_eq!((ch(&l, 0, 4), wide(&l, 0, 4)), (None, Wide::SpacerHead));
    assert!(flags(&l, 0).0);
    assert_eq!(wide(&l, 1, 4), Wide::Narrow);
    assert!(flags(&l, 1).1);
}

// Ghostty: PageList.zig "PageList resize reflow less cols wide char bulk
// run mixed narrow round trip".
#[test]
fn reflow_less_cols_wide_char_bulk_run_mixed_narrow_round_trip() {
    let shape = [
        (Some('\u{4e00}'), Wide::Wide),
        (None, Wide::SpacerTail),
        (Some('x'), Wide::Narrow),
        (Some('\u{4e01}'), Wide::Wide),
        (None, Wide::SpacerTail),
        (Some('y'), Wide::Narrow),
        (Some('\u{4e02}'), Wide::Wide),
        (None, Wide::SpacerTail),
        (Some('z'), Wide::Narrow),
    ];
    let mut l = list(9, 1);
    for (x, &(c, w)) in shape.iter().enumerate() {
        match c {
            Some(c) => put_styled(&mut l, 0, x as u16, c, w, &Style::default()),
            None => spacer(&mut l, 0, x as u16, w),
        }
    }
    let cells = |l: &PageList, y: usize, n: u16| -> Vec<(Option<char>, Wide)> {
        (0..n).map(|x| (ch(l, y, x), wide(l, y, x))).collect()
    };
    l.resize(6, 1, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (6, 2));
    assert_eq!(cells(&l, 0, 6), shape[..6]);
    assert_eq!(cells(&l, 1, 3), shape[6..]);
    assert!(flags(&l, 0).0);
    assert!(flags(&l, 1).1);
    l.resize(9, 1, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (9, 1));
    assert_eq!(cells(&l, 0, 9), shape);
    assert!(!flags(&l, 0).0);
}

// Ghostty: PageList.zig "PageList resize reflow less cols wide char bulk
// run styled".
#[test]
fn reflow_less_cols_wide_char_bulk_run_styled() {
    let bold = Style {
        flags: StyleFlags::BOLD,
        ..Style::default()
    };
    let mut l = four_wide(&bold);
    l.resize(4, 1, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (4, 2));
    for y in 0..2 {
        let row = l.row(y);
        for x in 0..4 {
            let c = row.cell(x);
            assert!(row.style(c.style_id()).flags.contains(StyleFlags::BOLD));
            let w = if x % 2 == 0 {
                Wide::Wide
            } else {
                Wide::SpacerTail
            };
            assert_eq!(c.wide(), w);
        }
        // Four cells hold the style on each row's page.
        assert_eq!(row.style_ref_count(row.cell(0).style_id()), 8);
    }
}

// Ghostty: PageList.zig "PageList resize reflow less cols wide char bulk
// run degenerate spacer tail style".
#[test]
fn reflow_less_cols_wide_char_bulk_run_degenerate_spacer_tail_style() {
    let bold = Style {
        flags: StyleFlags::BOLD,
        ..Style::default()
    };
    let mut l = list(4, 1);
    put_styled(&mut l, 0, 0, '\u{4e00}', Wide::Wide, &bold);
    spacer(&mut l, 0, 1, Wide::SpacerTail);
    put(&mut l, 0, 2, "x");
    l.resize(3, 1, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (3, 1));
    let row = l.row(0);
    assert_eq!(
        (ch(&l, 0, 0), wide(&l, 0, 0)),
        (Some('\u{4e00}'), Wide::Wide)
    );
    assert!(row
        .style(row.cell(0).style_id())
        .flags
        .contains(StyleFlags::BOLD));
    assert_eq!(wide(&l, 0, 1), Wide::SpacerTail);
    assert!(row.cell(1).style_id() == row.cell(2).style_id());
    assert_eq!((ch(&l, 0, 2), wide(&l, 0, 2)), (Some('x'), Wide::Narrow));
}

// Ghostty: PageList.zig "PageList resize reflow less cols to wrap a
// multi-codepoint grapheme with a spacer head".
#[test]
fn reflow_less_cols_to_wrap_a_multi_codepoint_grapheme_with_a_spacer_head() {
    let family = [
        '\u{1f468}',
        '\u{200d}',
        '\u{1f468}',
        '\u{200d}',
        '\u{1f466}',
        '\u{200d}',
        '\u{1f466}',
    ];
    let mut l = list(4, 2);
    for x in [0, 2] {
        l.row_mut(0)
            .set_grapheme(x, &family, Wide::Wide, &Style::default());
        spacer(&mut l, 0, x + 1, Wide::SpacerTail);
    }
    l.resize(3, 2, true, &mut pins(None, &[]));
    assert_eq!((l.cols(), l.total_rows()), (3, 2));
    for y in 0..2 {
        let row = l.row(y);
        let CellContent::Grapheme(g) = row.cell(0).content() else {
            panic!("row {y} lost its grapheme");
        };
        assert_eq!(row.grapheme(g), family);
        assert_eq!(wide(&l, y, 0), Wide::Wide);
        assert_eq!((ch(&l, y, 1), wide(&l, y, 1)), (None, Wide::SpacerTail));
    }
    assert!(flags(&l, 0).0);
    assert_eq!((ch(&l, 0, 2), wide(&l, 0, 2)), (None, Wide::SpacerHead));
}

// Ghostty: PageList.zig "PageList max lines applies to resize and clone",
// for kimbo-vt's exact line limit: a resize that pushes rows into history
// evicts down to the limit, through both resize paths.
#[test]
fn max_lines_applies_to_resize() {
    for reflow in [false, true] {
        let mut l = PageList::new(80, 2, 3);
        l.scroll_up(10);
        assert_eq!(l.scrollback_rows(), 3);
        let y = active(&l, 1);
        put(&mut l, y, 0, "A");
        l.resize(
            if reflow { 81 } else { 80 },
            1,
            reflow,
            &mut pins(None, &[]),
        );
        assert_eq!(l.scrollback_rows(), 3, "reflow {reflow}");
        assert_eq!(text(&l, active(&l, 0)), "A");
    }
}

// Ghostty: PageList.zig "PageList resize trimmed rows have default state".
#[test]
fn trimmed_rows_have_default_state() {
    let mut l = list(5, 5);
    put_bg(&mut l, 4, 0);
    wrap(&mut l, 4, false, true);
    l.row_mut(4).set_prompt(PromptKind::Prompt);
    l.resize(5, 4, false, &mut pins(None, &[]));
    l.resize(5, 5, false, &mut pins(None, &[]));
    let row = l.row(4);
    assert!(!row.soft_wrapped() && !row.wrap_continuation());
    assert_eq!(row.meta().prompt, PromptKind::None);
    assert_eq!(row.cell(0), Cell::EMPTY);
}

// Ghostty: PageList.zig "PageList resize reflow less cols no reflow preserves semantic prompt".
#[test]
fn reflow_less_cols_preserves_semantic_prompt() {
    let mut l = PageList::new(4, 4, 0);
    l.row_mut(1).set_prompt(PromptKind::Prompt);
    // Ghostty writes codepoints 0 to 3; codepoint 0 is an empty cell.
    put(&mut l, 1, 1, "abc");
    l.resize(2, 4, true, &mut pins(None, &[]));
    assert_eq!(l.cols(), 2);
    assert_eq!(l.total_rows(), 4);
    let y = active(&l, 1);
    assert!(l.row(y).soft_wrapped());
    assert_eq!(l.row(y).meta().prompt, PromptKind::Prompt);
    // The rest of the split row continues the prompt. It isn't a second
    // prompt start.
    assert_eq!(
        l.row(active(&l, 2)).meta().prompt,
        PromptKind::PromptContinuation
    );
}

// Ghostty: PageList.zig "PageList resize reflow semantic prompt marks".
#[test]
fn reflow_semantic_prompt_marks() {
    // Each case writes rows `(text, mark, soft-wrapped)` at `cols`,
    // reflows to `new_cols`, and checks the marks from the top. A
    // reflowed prompt has the marks printing it at the new width would
    // give: only its first row is a prompt, the others continuations.
    use PromptKind::{None as N, Prompt as P, PromptContinuation as C};
    type Case = (
        u16,
        u16,
        &'static [(&'static str, PromptKind, bool)],
        &'static [PromptKind],
    );
    let cases: [Case; 6] = [
        // Splitting a prompt row.
        (4, 2, &[("abcd", P, false)], &[P, C]),
        // Splitting a wrapped prompt, where the continuation starts a row.
        (4, 2, &[("abcd", P, true), ("ef", C, false)], &[P, C, C]),
        // Joining a prompt with its continuation into one row.
        (2, 4, &[("ab", P, true), ("cd", C, false)], &[P, N]),
        // Joining part of a continuation.
        (3, 4, &[("abc", P, true), ("def", C, false)], &[P, C]),
        // Joining two prompts in a row, each into its own row.
        (
            2,
            4,
            &[
                ("ab", P, true),
                ("cd", C, false),
                ("ef", P, true),
                ("gh", C, false),
            ],
            &[P, P, N],
        ),
        // Splitting output doesn't add marks.
        (4, 2, &[("abcd", N, false), ("ef", P, false)], &[N, N, P]),
    ];
    for (i, (cols, new_cols, rows, marks)) in cases.into_iter().enumerate() {
        let mut l = PageList::new(cols, 4, 0);
        for (y, &(text, mark, soft)) in rows.iter().enumerate() {
            l.row_mut(y).set_prompt(mark);
            wrap(&mut l, y, soft, y > 0 && rows[y - 1].2);
            put(&mut l, y, 0, text);
        }
        l.resize(new_cols, 4, true, &mut pins(None, &[]));
        for (y, &mark) in marks.iter().enumerate() {
            assert_eq!(l.row(y).meta().prompt, mark, "case {i} row {y}");
        }
    }
}

// kimbo-vt: OSC 133 prompt marks stay with the first row of their logical
// line through reflows that split and join it, and its rows keep their
// identity (Task 14's prompt navigation finds the prompt row by id).
#[test]
fn reflow_keeps_prompt_rows_attached() {
    let mut l = list(10, 6);
    put(&mut l, 0, 0, "output");
    put(&mut l, 1, 0, "$ make all");
    l.row_mut(1).set_prompt(PromptKind::Prompt);
    put(&mut l, 2, 0, "built");
    let prompt_id = l.row(1).id();
    for cols in [3, 7, 2, 20, 10] {
        l.resize(cols, 6, true, &mut pins(None, &[]));
        let y = l.find_row(prompt_id).expect("prompt row kept");
        assert_eq!(l.row(y).meta().prompt, PromptKind::Prompt, "{cols} cols");
        // The rows of the line, full width but for the last one.
        let rows: Vec<usize> = (y..l.total_rows())
            .take_while(|&r| r == y || l.row(r).wrap_continuation())
            .collect();
        let line: String = rows
            .iter()
            .map(|&r| {
                if r == *rows.last().unwrap() {
                    text(&l, r)
                } else {
                    format!("{:1$}", text(&l, r), usize::from(cols))
                }
            })
            .collect();
        assert_eq!(line, "$ make all", "{cols} cols");
        // The prompt row starts its line.
        assert!(!l.row(y).wrap_continuation() && !l.row(y - 1).soft_wrapped());
        // As in Ghostty, the rows the prompt line wraps onto are prompt
        // continuations; the output line below keeps no mark.
        for &r in &rows[1..] {
            assert_eq!(
                l.row(r).meta().prompt,
                PromptKind::PromptContinuation,
                "{cols} cols"
            );
        }
        for r in rows[rows.len() - 1] + 1..l.total_rows() {
            assert_eq!(l.row(r).meta().prompt, PromptKind::None, "{cols} cols");
        }
    }
}

/// Every row id over the list, oldest first.
fn ids(l: &PageList) -> Vec<RowId> {
    (0..l.total_rows()).map(|y| l.row(y).id()).collect()
}

// kimbo-vt: row identity through a resize. Rows a resize does not split or
// join keep their ids; the first row of a rewrapped line keeps the line's
// first id; rows made by splitting get fresh ids; ids stay unique.
#[test]
fn row_ids_survive_resize() {
    let mut l = list(6, 6);
    put(&mut l, 0, 0, "short");
    put(&mut l, 1, 0, "abcdef");
    wrap(&mut l, 1, true, false);
    put(&mut l, 2, 0, "gh");
    wrap(&mut l, 2, false, true);
    put(&mut l, 3, 0, "end");
    let before = ids(&l);

    // Rows only, no reflow: every id kept.
    l.resize(6, 8, true, &mut pins(None, &[]));
    assert_eq!(ids(&l)[..4], before[..4]);

    // Narrowing: "short" splits; its first row keeps the id, the new row
    // is fresh. The wrapped line keeps its first id on its first row.
    l.resize(3, 8, true, &mut pins(None, &[]));
    let y = l.find_row(before[0]).unwrap();
    assert_eq!((text(&l, y), text(&l, y + 1)), ("sho".into(), "rt".into()));
    assert!(!before.contains(&l.row(y + 1).id()));
    let y = l.find_row(before[1]).unwrap();
    assert_eq!(text(&l, y), "abc");
    // "end" is not split and keeps its id.
    let y = l.find_row(before[3]).unwrap();
    assert_eq!(text(&l, y), "end");

    // Widening joins the line again: its first id is on the joined row,
    // the joined continuation's id no longer resolves.
    l.resize(10, 8, true, &mut pins(None, &[]));
    let y = l.find_row(before[1]).unwrap();
    assert_eq!(text(&l, y), "abcdefgh");
    assert_eq!(l.find_row(before[2]), None);
    assert_eq!(text(&l, l.find_row(before[0]).unwrap()), "short");

    // Ids stay unique.
    let all = ids(&l);
    let mut sorted = all.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), all.len());
}

// kimbo-vt: rows of two lists resized differently do not affect each other
// (no shared state between page lists).
#[test]
fn two_lists_resize_independently() {
    let mut a = list(4, 3);
    let mut b = list(4, 3);
    for l in [&mut a, &mut b] {
        put(l, 0, 0, "abcd");
        wrap(l, 0, true, false);
        put(l, 1, 0, "ef");
        wrap(l, 1, false, true);
    }
    let b_before = all_text(&b);
    a.resize(8, 3, true, &mut pins(None, &[]));
    assert_eq!(text(&a, 0), "abcdef");
    assert_eq!(all_text(&b), b_before);
}
