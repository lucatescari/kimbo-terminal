// Ported from Ghostty (MIT), src/terminal/page.zig and
// src/terminal/PageList.zig at vt-1.0.2.

//! Tests for copying, moving and erasing rows and cells: what the engine's
//! insert, delete and scroll operations are built from.
//!
//! Ghostty's tests build pages with `cloneFrom`, `clonePartialRowFrom` and
//! `moveCells`, and page lists with `eraseRow`, `eraseRowBounded` and
//! `eraseActive`. They are ported at the level of what a reader of the grid
//! sees: the cells, their styles, graphemes and hyperlinks, the row marks,
//! the dirty flags and the intern tables. The viewport, capacity growth
//! and `verifyIntegrity` have no counterpart here yet. A test that drops
//! such an assertion says so in a `// Dropped:` comment and is marked
//! `(partial: ...)` in `PORTED.md`; every assertion that can be expressed
//! today is kept exactly.
//!
//! Ghostty's tracked pins are expressed with [`RowId`]s, the identity the
//! app holds on to: a pin on a row that moves is the row's id, found where
//! the row went (and the pin's column, where it had one, still holds the
//! same cell); a pin on a row that was erased is an id that no longer
//! resolves (`find_row` gives `None`). Ghostty parks such a pin on a
//! nearby cell or marks it garbage; a `RowId` of erased content resolves to
//! nothing instead, so it can never name the wrong row.
//!
//! A page here holds [`ROWS_PER_PAGE`] rows, where Ghostty's holds as many
//! as fit in 512 KiB. Tests that need the active area to straddle two pages
//! scroll until it does, whatever the page size is.

use super::cell::{Cell, CellContent, Color, Style, StyleFlags, StyleId, Wide};
use super::page::{Hyperlink, HyperlinkId, Page, ROWS_PER_PAGE};
use super::page_list::PageList;
use super::row::{PromptKind, RowId};

fn page(cols: u16, rows: usize) -> Page {
    let mut page = Page::new(cols);
    for y in 0..rows {
        assert!(page.push_row(RowId(y as u64)));
    }
    page
}

fn plain() -> Style {
    Style::default()
}

fn bold() -> Style {
    Style {
        flags: StyleFlags::BOLD,
        ..Style::default()
    }
}

fn link(i: usize) -> Hyperlink {
    Hyperlink {
        id: HyperlinkId::Explicit(format!("id-{i}")),
        uri: format!("http://example.com/{i}"),
    }
}

/// The character at `(x, row)`, or `'\0'` for an empty cell.
fn ch(page: &Page, row: usize, x: u16) -> char {
    match page.row(row).cell(x).content() {
        CellContent::Char(c) => c,
        CellContent::Empty => '\0',
        CellContent::Grapheme(g) => page.row(row).grapheme(g)[0],
    }
}

/// Ghostty's `Page.cloneFrom(src, y0, y1)`: copies rows `y0..y1` of `src`
/// to rows `0..` of `dst`, cut at the narrower width.
fn clone_from(dst: &mut Page, src: &Page, y0: usize, y1: usize) {
    for (to, from) in (y0..y1).enumerate() {
        dst.clone_row_from(to, src, from);
    }
}

fn letter(i: usize) -> char {
    char::from_u32(0x41 + i as u32).unwrap()
}

// Ghostty: page.zig "Page cloneFrom".
#[test]
fn page_clone_from() {
    let mut src = page(10, 10);
    for y in 0..10 {
        src.row_mut(y)
            .set_char(1, letter(y), Wide::Narrow, &plain());
    }
    let mut dst = page(10, 10);
    clone_from(&mut dst, &src, 0, 10);
    for y in 0..10 {
        assert_eq!(ch(&dst, y, 1), letter(y));
    }
    // Writing the original again does not change the clone.
    for y in 0..10 {
        src.row_mut(y).set_char(1, 'z', Wide::Narrow, &plain());
    }
    for y in 0..10 {
        assert_eq!(ch(&dst, y, 1), letter(y));
        assert_eq!(ch(&src, y, 1), 'z');
    }
}

// Ghostty: page.zig "Page cloneFrom shrink columns".
#[test]
fn page_clone_from_shrink_columns() {
    let mut src = page(10, 10);
    for y in 0..10 {
        src.row_mut(y)
            .set_char(1, letter(y), Wide::Narrow, &plain());
        src.row_mut(y).set_char(8, 'x', Wide::Narrow, &plain());
    }
    let mut dst = page(5, 10);
    clone_from(&mut dst, &src, 0, 10);
    assert_eq!(dst.cols(), 5);
    for y in 0..10 {
        assert_eq!(ch(&dst, y, 1), letter(y));
        assert_eq!(dst.row(y).cells().len(), 5, "the cut columns are gone");
    }
}

// Ghostty: page.zig "Page cloneFrom partial".
#[test]
fn page_clone_from_partial() {
    let mut src = page(10, 10);
    for y in 0..10 {
        src.row_mut(y)
            .set_char(1, letter(y), Wide::Narrow, &plain());
    }
    let mut dst = page(10, 10);
    clone_from(&mut dst, &src, 0, 5);
    for y in 0..5 {
        assert_eq!(ch(&dst, y, 1), letter(y));
    }
    for y in 5..10 {
        assert_eq!(ch(&dst, y, 1), '\0', "row {y} was not cloned");
    }
}

// Ghostty: page.zig "Page cloneFrom graphemes".
#[test]
fn page_clone_from_graphemes() {
    // Dropped: the row grapheme hint flag, which has no counterpart, see Task 17
    let mut src = page(10, 10);
    for y in 0..10 {
        src.row_mut(y)
            .set_grapheme(1, &[letter(y), '\u{301}'], Wide::Narrow, &plain());
    }
    let mut dst = page(10, 10);
    clone_from(&mut dst, &src, 0, 10);
    let check = |page: &Page| {
        for y in 0..10 {
            let CellContent::Grapheme(g) = page.row(y).cell(1).content() else {
                panic!("row {y}: expected a grapheme");
            };
            assert_eq!(page.row(y).grapheme(g), &[letter(y), '\u{301}']);
        }
    };
    check(&dst);
    // Clearing the original frees its graphemes and leaves the clone alone.
    for y in 0..10 {
        src.row_mut(y).erase(1..2, &plain());
    }
    assert_eq!(src.interned().graphemes, 0);
    check(&dst);
    assert_eq!(dst.interned().graphemes, 10);
}

// Ghostty: page.zig "Page cloneFrom frees dst graphemes".
#[test]
fn page_clone_from_frees_dst_graphemes() {
    // Dropped: the row grapheme hint flag, which has no counterpart, see Task 17
    let mut src = page(10, 10);
    for y in 0..10 {
        src.row_mut(y)
            .set_char(1, letter(y), Wide::Narrow, &plain());
    }
    let mut dst = page(10, 10);
    for y in 0..10 {
        dst.row_mut(y)
            .set_grapheme(1, &[letter(y), '\u{301}'], Wide::Narrow, &plain());
    }
    assert_eq!(dst.interned().graphemes, 10);
    // The source has no graphemes, so cloning replaces the destination's.
    clone_from(&mut dst, &src, 0, 10);
    for y in 0..10 {
        assert_eq!(dst.row(y).cell(1).content(), CellContent::Char(letter(y)));
    }
    assert_eq!(dst.interned().graphemes, 0);
}

fn numbered_row(page: &mut Page, row: usize) {
    for x in 0..10u16 {
        page.row_mut(row)
            .set_char(x, letter(usize::from(x)), Wide::Narrow, &plain());
    }
}

// Ghostty: page.zig "Page cloneRowFrom partial".
#[test]
fn page_clone_row_from_partial() {
    let mut src = page(10, 10);
    numbered_row(&mut src, 0);
    let mut dst = page(10, 10);
    dst.clone_partial_row_from(0, &src, 0, 2, 8);
    for x in 0..10u16 {
        let expected = if (2..8).contains(&x) {
            letter(usize::from(x))
        } else {
            '\0'
        };
        assert_eq!(ch(&dst, 0, x), expected, "column {x}");
    }
}

// Ghostty: page.zig "Page cloneRowFrom partial grapheme in non-copied source region".
#[test]
fn page_clone_row_from_partial_grapheme_in_non_copied_source_region() {
    // Dropped: the row grapheme hint flag, which has no counterpart, see Task 17
    let mut src = page(10, 10);
    numbered_row(&mut src, 0);
    for x in [0, 9] {
        src.row_mut(0).set_grapheme(
            x,
            &[letter(usize::from(x)), '\u{301}'],
            Wide::Narrow,
            &plain(),
        );
    }
    assert_eq!(src.interned().graphemes, 2);
    let mut dst = page(10, 10);
    dst.clone_partial_row_from(0, &src, 0, 2, 8);
    for x in 0..10u16 {
        let expected = if (2..8).contains(&x) {
            letter(usize::from(x))
        } else {
            '\0'
        };
        assert_eq!(ch(&dst, 0, x), expected, "column {x}");
        assert!(!matches!(
            dst.row(0).cell(x).content(),
            CellContent::Grapheme(_)
        ));
    }
    assert_eq!(dst.interned().graphemes, 0);
}

// Ghostty: page.zig "Page cloneRowFrom partial grapheme in non-copied dest region".
#[test]
fn page_clone_row_from_partial_grapheme_in_non_copied_dest_region() {
    // Dropped: the row grapheme hint flag, which has no counterpart, see Task 17
    let mut src = page(10, 10);
    numbered_row(&mut src, 0);
    assert_eq!(src.interned().graphemes, 0);
    let mut dst = page(10, 10);
    for x in 0..10u16 {
        dst.row_mut(0).set_char(x, '\u{bb}', Wide::Narrow, &plain());
    }
    // Two different clusters, so each takes its own table entry.
    dst.row_mut(0)
        .set_grapheme(0, &['\u{bb}', '\u{301}'], Wide::Narrow, &plain());
    dst.row_mut(0)
        .set_grapheme(9, &['\u{bb}', '\u{302}'], Wide::Narrow, &plain());
    dst.clone_partial_row_from(0, &src, 0, 2, 8);
    for x in 0..10u16 {
        let expected = if (2..8).contains(&x) {
            letter(usize::from(x))
        } else {
            '\u{bb}'
        };
        assert_eq!(ch(&dst, 0, x), expected, "column {x}");
    }
    // The graphemes outside the copied range are still there.
    for (x, mark) in [(0, '\u{301}'), (9, '\u{302}')] {
        let CellContent::Grapheme(g) = dst.row(0).cell(x).content() else {
            panic!("column {x}: expected a grapheme");
        };
        assert_eq!(dst.row(0).grapheme(g), &['\u{bb}', mark]);
    }
    assert_eq!(dst.interned().graphemes, 2);
}

// Ghostty: page.zig "Page cloneRowFrom partial hyperlink in same page copy".
#[test]
fn page_clone_row_from_partial_hyperlink_in_same_page_copy() {
    // Dropped: the row hyperlink hint flag and the per cell hyperlink map count, see Task 17
    let mut page = page(10, 10);
    numbered_row(&mut page, 0);
    page.row_mut(0).set_hyperlink(7, Some(&link(0)));
    assert_eq!(page.interned().hyperlinks, 1);
    // Clone into another row of the same page.
    let cells = page.export_cells(0, 2, 6);
    page.import_cells(1, 2, &cells);
    for x in 0..10u16 {
        let expected = if (2..8).contains(&x) {
            letter(usize::from(x))
        } else {
            '\0'
        };
        assert_eq!(ch(&page, 1, x), expected, "column {x}");
    }
    assert_eq!(page.row(1).hyperlink(7), Some(&link(0)));
    assert!(page.row(1).cell(7).has_hyperlink());
    // The original keeps its link; both cells share one table entry.
    assert_eq!(page.row(0).hyperlink(7), Some(&link(0)));
    assert_eq!(page.interned().hyperlinks, 1);
    // Dropping one cell's link leaves the other's.
    page.row_mut(1).erase(7..8, &plain());
    assert_eq!(page.row(0).hyperlink(7), Some(&link(0)));
    assert_eq!(page.interned().hyperlinks, 1);
    page.row_mut(0).erase(7..8, &plain());
    assert_eq!(page.interned().hyperlinks, 0);
}

// Ghostty: page.zig "Page cloneRowFrom partial hyperlink in same page omit".
#[test]
fn page_clone_row_from_partial_hyperlink_in_same_page_omit() {
    // Dropped: the row hyperlink hint flag and the per cell hyperlink map count, see Task 17
    let mut page = page(10, 10);
    numbered_row(&mut page, 0);
    page.row_mut(0).set_hyperlink(7, Some(&link(0)));
    // The range stops before the linked cell.
    let cells = page.export_cells(0, 2, 4);
    page.import_cells(1, 2, &cells);
    for x in 0..10u16 {
        let expected = if (2..6).contains(&x) {
            letter(usize::from(x))
        } else {
            '\0'
        };
        assert_eq!(ch(&page, 1, x), expected, "column {x}");
    }
    assert_eq!(page.row(1).hyperlink(7), None);
    assert!(!page.row(1).cell(7).has_hyperlink());
    assert_eq!(page.interned().hyperlinks, 1);
}

// Ghostty: page.zig "Page moveCells text-only".
#[test]
fn page_move_cells_text_only() {
    let mut page = page(10, 10);
    numbered_row(&mut page, 0);
    page.move_cells(0, 0, 1, 0, 10);
    for x in 0..10u16 {
        assert_eq!(ch(&page, 1, x), letter(usize::from(x)), "moved, column {x}");
        assert_eq!(ch(&page, 0, x), '\0', "vacated, column {x}");
    }
}

// Ghostty: page.zig "Page moveCells styled".
#[test]
fn page_move_cells_styled() {
    // Dropped: the row styled hint flags and verifyIntegrity, see Task 17
    let mut page = page(10, 10);
    for x in 0..10u16 {
        page.row_mut(0)
            .set_char(x, letter(usize::from(x)), Wide::Narrow, &bold());
    }
    let id = page.row(0).cell(0).style_id();
    assert_ne!(id, StyleId::DEFAULT);
    let original_refs = page.style_ref_count(id);
    assert_eq!(original_refs, 10);
    // Move the middle of the row, like a scroll within left and right
    // margins does.
    page.move_cells(0, 2, 1, 2, 6);
    // The references moved with the cells: none were added or dropped.
    assert_eq!(page.style_ref_count(id), original_refs);
    for x in 0..10u16 {
        let moved = (2..8).contains(&x);
        let (keep_row, empty_row) = if moved { (1, 0) } else { (0, 1) };
        let keep = page.row(keep_row).cell(x);
        let empty = page.row(empty_row).cell(x);
        assert_eq!(keep.content(), CellContent::Char(letter(usize::from(x))));
        assert_eq!(keep.style_id(), id);
        assert_eq!(empty.content(), CellContent::Empty);
        assert_eq!(empty.style_id(), StyleId::DEFAULT);
    }
    assert_eq!(page.interned().styles, 1);
}

// Ghostty: page.zig "Page moveCells graphemes".
#[test]
fn page_move_cells_graphemes() {
    let mut page = page(10, 10);
    for x in 0..10u16 {
        let c = letter(usize::from(x));
        page.row_mut(0)
            .set_grapheme(x, &[c, '\u{301}'], Wide::Narrow, &plain());
    }
    let original = page.interned().graphemes;
    assert!(original > 0);
    page.move_cells(0, 0, 1, 0, 10);
    assert_eq!(page.interned().graphemes, original);
    for x in 0..10u16 {
        let c = letter(usize::from(x));
        let CellContent::Grapheme(g) = page.row(1).cell(x).content() else {
            panic!("column {x}: expected a grapheme");
        };
        assert_eq!(page.row(1).grapheme(g), &[c, '\u{301}']);
        assert_eq!(page.row(0).cell(x).content(), CellContent::Empty);
    }
}

// The same moves with links, protection and an overlapping shift in one
// row (what ICH and DCH do), which Ghostty covers through its terminal
// tests.
#[test]
fn page_move_cells_overlapping_keeps_links_and_protection() {
    let mut page = page(10, 2);
    numbered_row(&mut page, 0);
    page.row_mut(0).set_hyperlink(3, Some(&link(3)));
    page.row_mut(0).set_protected(4, true);
    // Shift columns 2..8 right by two.
    page.move_cells(0, 2, 0, 4, 6);
    assert_eq!(ch(&page, 0, 4), 'C');
    assert_eq!(page.row(0).hyperlink(5), Some(&link(3)));
    assert_eq!(page.row(0).hyperlink(3), None, "the link moved, not copied");
    assert!(page.row(0).cell(6).protected());
    assert!(!page.row(0).cell(4).protected());
    assert_eq!(page.interned().hyperlinks, 1);
    // The cells it shifted out are dropped, those vacated are empty.
    assert_eq!(ch(&page, 0, 2), '\0');
    assert_eq!(ch(&page, 0, 3), '\0');
    assert_eq!(ch(&page, 0, 9), 'H');
}

/// A list with `rows` active rows whose active area straddles two pages:
/// `last` rows are on the second page.
fn straddling(cols: u16, rows: u16, last: usize) -> PageList {
    let mut list = PageList::new(cols, rows, 10_000);
    let total = ROWS_PER_PAGE + last;
    for _ in 0..total - usize::from(rows) {
        list.scroll_up(1);
    }
    assert_eq!(list.page_count(), 2);
    list
}

fn put(list: &mut PageList, y: u16, c: char) {
    list.active_row_mut(y)
        .set_char(0, c, Wide::Narrow, &Style::default());
}

/// The first character of each active row, `'.'` for an empty cell.
fn column(list: &PageList) -> String {
    (0..list.rows())
        .map(|y| {
            match list
                .row(list.scrollback_rows() + usize::from(y))
                .cell(0)
                .content()
            {
                CellContent::Char(c) => c,
                _ => '.',
            }
        })
        .collect()
}

fn dirty(list: &PageList, y: u16) -> bool {
    list.row(list.scrollback_rows() + usize::from(y))
        .meta()
        .dirty
}

fn clear_dirty(list: &mut PageList) {
    for y in 0..list.rows() {
        list.active_row_mut(y).clear_dirty();
    }
}

/// The id of active row `y` (where Ghostty tracks a pin).
fn active_id(list: &PageList, y: u16) -> RowId {
    list.row(list.scrollback_rows() + usize::from(y)).id()
}

/// The active row `id` is on now, if it is still there.
fn active_y(list: &PageList, id: RowId) -> Option<u16> {
    let y = list.find_row(id)?;
    y.checked_sub(list.scrollback_rows()).map(|y| y as u16)
}

fn mark_rows(list: &mut PageList) {
    for y in 0..list.rows() {
        put(
            list,
            y,
            char::from_u32(u32::from(b'0') + u32::from(y)).unwrap(),
        );
    }
}

// Ghostty: PageList.zig "PageList scroll clear".
#[test]
fn page_list_scroll_clear() {
    let mut list = PageList::new(80, 24, 10_000);
    put(&mut list, 0, 'A');
    put(&mut list, 1, 'A');
    assert_eq!(list.scroll_clear(), 2);
    // The two rows with text are history now; the screen is blank.
    assert_eq!(list.scrollback_rows(), 2);
    assert_eq!(list.row(0).cell(0).content(), CellContent::Char('A'));
    assert_eq!(list.row(1).cell(0).content(), CellContent::Char('A'));
    assert_eq!(column(&list), ".".repeat(24));
}

// Ghostty: PageList.zig "PageList erase".
#[test]
fn page_list_erase() {
    let mut list = PageList::new(80, 24, 100_000);
    assert_eq!(list.page_count(), 1);
    put(&mut list, 5, 'K');
    // Grow so history takes up at least five pages.
    for _ in 0..ROWS_PER_PAGE * 5 {
        list.scroll_up(1);
    }
    assert_eq!(list.page_count(), 6);
    assert!(list.total_rows() > usize::from(list.rows()));
    put(&mut list, 7, 'M');
    // Erase the whole history: only the active area is left, and the pages
    // that held history are gone.
    list.erase_history();
    assert_eq!(list.total_rows(), usize::from(list.rows()));
    assert_eq!(list.scrollback_rows(), 0);
    // One page: the first page is the last page.
    assert_eq!(list.page_count(), 1);
    assert_eq!(column(&list).chars().nth(7), Some('M'));
}

// Ghostty: PageList.zig "PageList erase row with tracked pin resets to top-left".
#[test]
fn page_list_erase_row_with_tracked_pin_resets_to_top_left() {
    // Dropped: the pin parked at (x 0, y 0) of the first page; a RowId of
    // an erased row resolves to nothing instead (Ghostty's `garbage` is
    // kept below).
    let mut list = PageList::new(80, 24, 100_000);
    for _ in 0..ROWS_PER_PAGE * 5 {
        list.scroll_up(1);
    }
    assert!(list.total_rows() > usize::from(list.rows()));
    // A pin on the first row of history.
    let pin = list.row(0).id();
    list.erase_history();
    assert_eq!(list.total_rows(), usize::from(list.rows()));
    assert_eq!(list.find_row(pin), None, "its row was erased: garbage");
}

// Ghostty: PageList.zig "PageList eraseHistory marks pins in erased rows as garbage".
#[test]
fn page_list_erase_history_marks_pins_in_erased_rows_as_garbage() {
    let mut list = PageList::new(80, 24, 100_000);
    list.scroll_up(10);
    assert_eq!(list.total_rows(), 34);
    let history = list.row(5).id();
    let active = active_id(&list, 2);
    list.erase_history();
    assert_eq!(list.total_rows(), 24);
    assert_eq!(list.find_row(history), None, "garbage");
    // The active row moved up with the screen: row 2 of the whole list.
    assert_eq!(list.find_row(active), Some(2));
}

// Ghostty: PageList.zig "PageList erase row with tracked pin shifts".
#[test]
fn page_list_erase_row_with_tracked_pin_shifts() {
    let mut list = PageList::new(80, 24, 10_000);
    // The pin is at (x 2, y 4): mark that cell so it can be found again.
    list.active_row_mut(4)
        .set_char(2, 'p', Wide::Narrow, &Style::default());
    let pin = active_id(&list, 4);
    list.erase_active(3);
    assert_eq!(list.total_rows(), 24);
    assert_eq!(active_y(&list, pin), Some(0));
    assert_eq!(list.row(0).cell(2).content(), CellContent::Char('p'));
}

// Ghostty: PageList.zig "PageList erase row with tracked pin is erased".
#[test]
fn page_list_erase_row_with_tracked_pin_is_erased() {
    // Dropped: the pin parked at (x 0, y 0) of the first page, the test's
    // only pin assertion. A RowId of an erased row resolves to nothing
    // instead, a different behaviour from Ghostty's parked (valid) pin.
    let mut list = PageList::new(80, 24, 10_000);
    let pin = active_id(&list, 2);
    list.erase_active(3);
    assert_eq!(list.total_rows(), 24);
    assert_eq!(list.find_row(pin), None, "its row was erased");
}

// Ghostty: PageList.zig "PageList erase active regrows automatically".
#[test]
fn page_list_erase_active_regrows_automatically() {
    let mut list = PageList::new(80, 24, 10_000);
    assert_eq!(list.total_rows(), 24);
    put(&mut list, 10, 'X');
    put(&mut list, 11, 'Y');
    list.erase_active(10);
    assert_eq!(list.total_rows(), 24);
    // Rows 0 to 10 were erased and the rest moved up.
    assert_eq!(column(&list), format!("Y{}", ".".repeat(23)));
}

// Ghostty: PageList.zig "PageList erase a one-row active".
#[test]
fn page_list_erase_a_one_row_active() {
    let mut list = PageList::new(10, 1, 10_000);
    assert_eq!(list.page_count(), 1);
    put(&mut list, 0, 'A');
    list.erase_active(0);
    assert_eq!(list.page_count(), 1);
    assert_eq!(list.total_rows(), 1);
    assert_eq!(list.row(0).cell(0).content(), CellContent::Empty);
}

// Ghostty: PageList.zig "PageList eraseRowBounded less than full row".
#[test]
fn page_list_erase_row_bounded_less_than_full_row() {
    // Dropped: p_top on the erased row parked at (x 0, y 4); a RowId of an
    // erased row resolves to nothing instead.
    let mut list = PageList::new(80, 10, 10_000);
    mark_rows(&mut list);
    clear_dirty(&mut list);
    // Pins on active rows 5 (the erased row), 8 and 9.
    let [p_top, p_bot, p_out] = [5, 8, 9].map(|y| active_id(&list, y));
    list.erase_row_bounded(5, 3);
    assert_eq!(list.page_count(), 1);
    assert_eq!(list.total_rows(), 10);
    // Rows 6, 7 and 8 moved up; the blank row is where row 8 was; row 9
    // is past the limit.
    assert_eq!(column(&list), "01234678.9");
    for y in 5..8 {
        assert!(dirty(&list, y), "row {y}");
    }
    for y in [0, 4, 9] {
        assert!(!dirty(&list, y), "row {y} was not touched");
    }
    assert_eq!(active_y(&list, p_top), None, "its row was erased");
    assert_eq!(active_y(&list, p_bot), Some(7));
    assert_eq!(active_y(&list, p_out), Some(9));
}

// Ghostty: PageList.zig "PageList eraseRowBounded with pin at top".
#[test]
fn page_list_erase_row_bounded_with_pin_at_top() {
    // Dropped: the pin on the erased row parked at (x 0, y 0); a RowId of
    // an erased row resolves to nothing instead.
    let mut list = PageList::new(80, 10, 10_000);
    mark_rows(&mut list);
    clear_dirty(&mut list);
    // Ghostty's pin is at (x 5, y 0), on the row that is erased; the row below
    // it moves up to the top.
    let p_top = active_id(&list, 0);
    let below = active_id(&list, 1);
    list.erase_row_bounded(0, 3);
    assert_eq!(list.total_rows(), 10);
    for y in 0..3 {
        assert!(dirty(&list, y), "row {y}");
    }
    assert_eq!(active_y(&list, p_top), None, "its row was erased");
    assert_eq!(active_y(&list, below), Some(0));
    assert_eq!(column(&list), "123.456789");
}

// Ghostty: PageList.zig "PageList eraseRowBounded full rows single page".
#[test]
fn page_list_erase_row_bounded_full_rows_single_page() {
    let mut list = PageList::new(80, 10, 10_000);
    mark_rows(&mut list);
    clear_dirty(&mut list);
    let [p_in, p_out] = [7, 9].map(|y| active_id(&list, y));
    // A limit past the bottom is cut there.
    list.erase_row_bounded(5, 10);
    assert_eq!(list.page_count(), 1);
    assert_eq!(list.total_rows(), 10);
    assert_eq!(column(&list), "012346789.");
    for y in 5..10 {
        assert!(dirty(&list, y), "row {y}");
    }
    assert!(!dirty(&list, 4));
    assert_eq!(active_y(&list, p_in), Some(6));
    assert_eq!(active_y(&list, p_out), Some(8));
}

// Ghostty: PageList.zig "PageList eraseRowBounded full rows two pages".
#[test]
fn page_list_erase_row_bounded_full_rows_two_pages() {
    // Dropped: p_first on the erased row parked at the first page's row
    // count minus 2; a RowId of an erased row resolves to nothing instead.
    let mut list = straddling(80, 10, 5);
    assert_eq!(list.page_count(), 2);
    assert_eq!(list.row(list.total_rows() - 1).page.row_count(), 5);
    mark_rows(&mut list);
    clear_dirty(&mut list);
    // Pins on the last two rows of the first page (active 3 and 4) and on
    // rows 3 and 4 of the second page (active 8 and 9).
    let [p_first, p_first_out, p_in, p_out] = [4, 3, 8, 9].map(|y| active_id(&list, y));
    let first_page = |list: &PageList, id| {
        let y = list.find_row(id).unwrap();
        std::ptr::eq(list.row(y).page, list.row(0).page)
    };
    assert!(first_page(&list, p_first) && first_page(&list, p_first_out));
    assert!(!first_page(&list, p_in) && !first_page(&list, p_out));
    // Rows 0 to 4 are on the first page and 5 to 9 on the second: the
    // erase moves rows across the boundary.
    list.erase_row_bounded(4, 4);
    assert_eq!(list.page_count(), 2);
    assert_eq!(column(&list), "01235678.9");
    for y in 4..9 {
        assert!(dirty(&list, y), "row {y}");
    }
    for y in [3, 9] {
        assert!(!dirty(&list, y), "row {y} was not touched");
    }
    // The erased row's pin has no row any more; the row above it stays,
    // the rows within the limit move up one (across the page boundary)
    // and the row past it stays.
    assert_eq!(active_y(&list, p_first), None, "its row was erased");
    assert_eq!(active_y(&list, p_first_out), Some(3));
    assert_eq!(active_y(&list, p_in), Some(7));
    assert_eq!(active_y(&list, p_out), Some(9));
    // Which page each one is on after the erase: the first page's pin
    // stays there, the second page's stay on the last page.
    assert!(first_page(&list, p_first_out));
    assert!(!first_page(&list, p_in) && !first_page(&list, p_out));
}

/// The straddling list the hyperlink tests share: row y holds `'0' + y`,
/// and the top row of the second page (active row 5) holds ten cells with
/// different links.
fn dense_links() -> PageList {
    let mut list = straddling(80, 10, 5);
    mark_rows(&mut list);
    let mut row = list.active_row_mut(5);
    for x in 0..10u16 {
        row.set_char(x, letter(usize::from(x)), Wide::Narrow, &plain());
        row.set_hyperlink(x, Some(&link(usize::from(x))));
    }
    list
}

fn assert_dense_row_at(list: &PageList, y: u16) {
    let row = list.row(list.scrollback_rows() + usize::from(y));
    for x in 0..10u16 {
        assert_eq!(
            row.cell(x).content(),
            CellContent::Char(letter(usize::from(x)))
        );
        assert!(row.cell(x).has_hyperlink(), "column {x}");
        assert_eq!(row.hyperlink(x), Some(&link(usize::from(x))), "column {x}");
    }
}

// Ghostty: PageList.zig "PageList eraseRow hyperlink-dense row crosses page boundary".
#[test]
fn page_list_erase_row_hyperlink_dense_row_crosses_page_boundary() {
    // Dropped: capacity growth of the first page, not applicable because
    // the tables grow; the intent is checked by the intern counts before
    // and after the move.
    let mut list = dense_links();
    // Before the move the first page holds no links at all and the row to
    // move needs ten: the destination has to grow its table.
    assert_eq!(list.row(0).interned().hyperlinks, 0);
    assert_eq!(list.row(list.total_rows() - 1).interned().hyperlinks, 10);
    // Ghostty's pin is at (x 3, y 1), in the part of the first page that
    // shifts.
    let pinned_row = active_id(&list, 1);
    let pinned_cell = list.row(list.scrollback_rows() + 1).cell(3);
    list.erase_row(0);
    assert_eq!(active_y(&list, pinned_row), Some(0));
    let y = list.find_row(pinned_row).unwrap();
    assert!(
        std::ptr::eq(list.row(y).page, list.row(0).page),
        "first page"
    );
    assert_eq!(
        list.row(y).cell(3),
        pinned_cell,
        "the pinned cell came along"
    );
    // Every row moved up one; the dense row crossed the page boundary to
    // row 4 and the last row is blank.
    assert_eq!(column(&list), "1234A6789.");
    assert_dense_row_at(&list, 4);
    // The second page gave up its links: nothing is left behind in its
    // tables.
    let second = list.row(list.total_rows() - 1);
    assert_eq!(second.interned().hyperlinks, 0);
    // And the first page took all ten.
    assert_eq!(list.row(0).interned().hyperlinks, 10);
}

// Ghostty: PageList.zig "PageList eraseRowBounded hyperlink-dense row crosses page boundary".
#[test]
fn page_list_erase_row_bounded_hyperlink_dense_row_crosses_page_boundary() {
    // Dropped: capacity growth of the last page, not applicable because the
    // tables grow; the intent is checked by the intern counts before and
    // after the move.
    let mut list = dense_links();
    // Before the move the first page holds no links at all and the row to
    // move needs ten: the destination has to grow its table.
    assert_eq!(list.row(0).interned().hyperlinks, 0);
    assert_eq!(list.row(list.total_rows() - 1).interned().hyperlinks, 10);

    // Five rows are left on the first page, so a limit of six crosses it.
    list.erase_row_bounded(0, 6);
    // Rows within the limit moved up; row 6 is the new blank row and the
    // rows past the limit are unchanged.
    assert_eq!(column(&list), "1234A6.789");
    assert_dense_row_at(&list, 4);
    assert_eq!(list.row(0).interned().hyperlinks, 10);
}

// Ghostty: PageList.zig "PageList scrollClear skips blank rows and stops at a spacer".
#[test]
fn page_list_scroll_clear_skips_blank_rows_and_stops_at_a_spacer() {
    // Dropped: row blank and styled hint bits and verifyIntegrity, see Task 17
    let mut list = PageList::new(10, 6, 10_000);
    // From the top: text, a wide spacer head with no text, a styled cell
    // with no text, and three empty rows.
    list.active_row_mut(0)
        .set_char(0, 'A', Wide::Narrow, &bold());
    let bold_id = list.row(list.scrollback_rows()).cell(0).style_id();
    assert_ne!(bold_id, StyleId::DEFAULT);
    {
        let mut row = list.active_row_mut(1);
        let at = row.row;
        row.page
            .set_raw_cell(at, 9, Cell::blank_wide(StyleId::DEFAULT, Wide::SpacerHead));
        row.set_soft_wrapped(true);
    }
    {
        // A styled cell with no text: its style is not a background, so
        // the row still counts as blank.
        let row = list.active_row_mut(2);
        let at = row.row;
        row.page
            .set_raw_cell(at, 3, Cell::blank_wide(bold_id, Wide::Narrow));
    }
    // Every row below the spacer is empty, so the text and the spacer row
    // scroll into history.
    let before = list.total_rows();
    assert_eq!(list.scroll_clear(), 2);
    assert_eq!(list.total_rows() - before, 2);
}

// The other half of the rule: a background colour is not empty, and a
// styled blank without one is.
#[test]
fn page_list_scroll_clear_counts_backgrounds_but_not_styles() {
    let red = Style {
        bg: Color::Rgb(255, 0, 0),
        ..Style::default()
    };
    let mut list = PageList::new(10, 6, 10_000);
    list.active_row_mut(2).erase(3..4, &bold());
    assert_eq!(list.scroll_clear(), 0, "a style without text or background");
    list.active_row_mut(3).erase(3..4, &red);
    assert_eq!(list.scroll_clear(), 4, "a background reaches row 3");
}

// Ghostty: PageList.zig "PageList eraseRow recycled row has default metadata".
#[test]
fn page_list_erase_row_recycled_row_has_default_metadata() {
    let mut list = PageList::new(5, 3, 10_000);
    // The top row is part of a soft-wrapped, prompt-marked line. Erasing it
    // makes a new blank bottom row, which must keep none of that.
    {
        let mut row = list.active_row_mut(0);
        row.set_soft_wrapped(true);
        row.set_wrap_continuation(true);
        row.set_prompt(PromptKind::Prompt);
    }
    let old_ids: Vec<RowId> = (0..3).map(|y| list.row(y).id()).collect();
    list.erase_row(0);
    let bottom = list.row(2);
    assert!(!bottom.soft_wrapped());
    assert!(!bottom.wrap_continuation());
    assert_eq!(bottom.meta().prompt, PromptKind::None);
    assert!(
        !old_ids.contains(&bottom.id()),
        "a new row has a new identity"
    );
    // The rows that moved up kept theirs.
    assert_eq!(list.row(0).id(), old_ids[1]);
    assert_eq!(list.row(1).id(), old_ids[2]);
}

// Ghostty: PageList.zig "PageList eraseRowBounded recycled row has default metadata".
#[test]
fn page_list_erase_row_bounded_recycled_row_has_default_metadata() {
    // A limit smaller than the rows below takes the bounded path; a larger
    // one is cut at the bottom.
    for limit in [1u16, 10] {
        let mut list = PageList::new(5, 3, 10_000);
        {
            let mut row = list.active_row_mut(0);
            row.set_soft_wrapped(true);
            row.set_wrap_continuation(true);
            row.set_prompt(PromptKind::Prompt);
        }
        list.erase_row_bounded(0, limit);
        let recycled = limit.min(2);
        let row = list.row(usize::from(recycled));
        assert!(!row.soft_wrapped(), "limit {limit}");
        assert!(!row.wrap_continuation(), "limit {limit}");
        assert_eq!(row.meta().prompt, PromptKind::None, "limit {limit}");
    }
}

// Ghostty: PageList.zig "PageList eraseActive regrown rows have default metadata".
#[test]
fn page_list_erase_active_regrown_rows_have_default_metadata() {
    let mut list = PageList::new(5, 3, 10_000);
    // Mark the rows that will be erased.
    for y in 0..2 {
        let mut row = list.active_row_mut(y);
        row.set_soft_wrapped(true);
        row.set_prompt(PromptKind::Prompt);
    }
    list.erase_active(1);
    for y in 0..3 {
        let row = list.row(y);
        assert!(!row.soft_wrapped(), "row {y}");
        assert_eq!(row.meta().prompt, PromptKind::None, "row {y}");
    }
}

// Ghostty: PageList.zig "PageList reset". Dropped: the viewport, which is
// the app's (plan 2). The top left of the active area being the first row
// is that there is no scrollback.
#[test]
fn page_list_reset() {
    let mut list = PageList::new(80, 24, 100);
    list.reset();
    assert_eq!(list.total_rows(), 24);
    assert_eq!(list.scrollback_rows(), 0);
    assert_eq!(list.rows(), 24);
    assert_eq!(active_y(&list, list.row(0).id()), Some(0));
}

// Ghostty: PageList.zig "PageList reset moves tracked pins and marks them as garbage".
// Dropped: the viewport pin, which is the app's (plan 2).
#[test]
fn page_list_reset_moves_tracked_pins_and_marks_them_as_garbage() {
    let mut list = PageList::new(80, 24, 100);
    let pin = active_id(&list, 12);
    list.reset();
    assert_eq!(list.find_row(pin), None, "garbage: names no row");
    let ids: Vec<RowId> = (0..list.total_rows()).map(|y| list.row(y).id()).collect();
    assert!(!ids.contains(&pin), "and no new row has its id");
}

// Ghostty: PageList.zig "PageList reset across two pages". Dropped: the
// viewport, as above.
#[test]
fn page_list_reset_across_two_pages() {
    // More rows than one page holds.
    let rows = (ROWS_PER_PAGE * 2 + 10) as u16;
    let mut list = PageList::new(50, rows, 100);
    assert!(list.page_count() > 1);
    list.reset();
    assert_eq!(list.total_rows(), usize::from(rows));
    assert_eq!(list.scrollback_rows(), 0);
    assert!(list.page_count() > 1);
}

// Ghostty: PageList.zig "PageList clears history". Dropped: the viewport,
// as above.
#[test]
fn page_list_clears_history() {
    let mut list = PageList::new(80, 24, 1000);
    list.scroll_up(30);
    assert_eq!(list.scrollback_rows(), 30);
    list.row(0);
    list.reset();
    assert_eq!(list.total_rows(), 24);
    assert_eq!(list.scrollback_rows(), 0);
    assert_eq!(active_y(&list, list.row(0).id()), Some(0));
    // Every cell is blank again.
    for y in 0..24 {
        assert!(list.row(y).cells().iter().all(|c| *c == Cell::default()));
    }
}

/// Ghostty's cases for combining two rows' prompt marks: `(dst, src,
/// expected)`. A prompt start wins over a continuation, which wins over
/// no mark.
const PROMPT_COMBINE_CASES: [(PromptKind, PromptKind, PromptKind); 9] = {
    use PromptKind::{None as N, Prompt as P, PromptContinuation as C};
    [
        (N, N, N),
        (N, P, P),
        (N, C, C),
        (P, N, P),
        (P, P, P),
        (P, C, P),
        (C, N, C),
        (C, P, P),
        (C, C, C),
    ]
};

// Ghostty: page.zig "Page cloneRowFrom partial combines semantic prompt".
#[test]
fn page_clone_partial_row_combines_semantic_prompt() {
    let n = PROMPT_COMBINE_CASES.len();
    let mut src = page(10, n);
    let mut dst = page(10, n);
    for (y, (d, s, expected)) in PROMPT_COMBINE_CASES.into_iter().enumerate() {
        dst.meta_mut(y).prompt = d;
        src.meta_mut(y).prompt = s;
        dst.clone_partial_row_from(y, &src, y, 2, 8);
        assert_eq!(dst.meta(y).prompt, expected, "dst {d:?} src {s:?}");
    }
}

// Ghostty: page.zig "Page moveCells combines semantic prompt".
#[test]
fn page_move_cells_combines_semantic_prompt() {
    let n = PROMPT_COMBINE_CASES.len();
    let mut page = page(10, n * 2);
    for (i, (d, s, expected)) in PROMPT_COMBINE_CASES.into_iter().enumerate() {
        let (src, dst) = (i * 2, i * 2 + 1);
        page.meta_mut(src).prompt = s;
        page.meta_mut(dst).prompt = d;
        page.move_cells(src, 2, dst, 2, 6);
        assert_eq!(page.meta(dst).prompt, expected, "dst {d:?} src {s:?}");
        // A full row move takes the source's mark.
        page.meta_mut(src).prompt = s;
        page.meta_mut(dst).prompt = d;
        page.move_cells(src, 0, dst, 0, 10);
        assert_eq!(page.meta(dst).prompt, s, "full row, dst {d:?} src {s:?}");
    }
}
