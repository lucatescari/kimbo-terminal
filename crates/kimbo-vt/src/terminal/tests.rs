// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Tests that look inside the terminal: style reference counts and the two
//! print paths.

use super::*;
use crate::storage::cell::{CellContent, Color, Style, StyleId};

fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(cols, rows, Config::default())
}

fn styles_in_use(t: &Terminal) -> usize {
    // Every test screen here fits in one page.
    t.core.screen.pages.row(0).interned().styles
}

// Ghostty: Terminal.zig "Terminal: garbage collect overwritten".
#[test]
fn garbage_collect_overwritten() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[1mA\x1b[1;1H\x1b[0mB");
    let row = t.core.screen.pages.row(0);
    assert_eq!(row.cell(0).content(), CellContent::Char('B'));
    assert_eq!(row.cell(0).style_id(), StyleId::DEFAULT);
    assert_eq!(styles_in_use(&t), 0, "the bold style was freed");
}

// Ghostty: Terminal.zig "Terminal: do not garbage collect old styles in use".
#[test]
fn do_not_garbage_collect_old_styles_in_use() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[1mA\x1b[0mB");
    let row = t.core.screen.pages.row(0);
    assert_eq!(row.cell(1).content(), CellContent::Char('B'));
    assert_eq!(row.cell(1).style_id(), StyleId::DEFAULT);
    assert_eq!(styles_in_use(&t), 1, "A still uses the bold style");
}

/// Feed `setup`, then print `text` once through the ASCII run path and once
/// one character at a time; the two terminals must be identical.
fn assert_run_matches_chars(cols: u16, rows: u16, setup: &[u8], text: &[u8]) {
    let mut run = term(cols, rows);
    let mut chars = term(cols, rows);
    run.feed(setup);
    chars.feed(setup);
    run.core.print_ascii(text);
    for &b in text {
        chars.core.print_slow(char::from(b));
    }
    assert_eq!(run.cursor(), chars.cursor());
    assert_eq!(
        run.core.screen.cursor.pending_wrap,
        chars.core.screen.cursor.pending_wrap
    );
    super::unicode_tests::assert_same_state(&run, &chars);
}

// Ghostty: Terminal.zig "Terminal: printSliceAscii matches printSlice".
#[test]
fn print_ascii_run_matches_per_character_print() {
    let text: Vec<u8> = (0..37).map(|i| 0x20 + (i * 7 % 0x5F) as u8).collect();
    assert_run_matches_chars(10, 4, b"", &text);
    assert_run_matches_chars(
        10,
        4,
        "\x1b[1mabc\u{4E00}defgh\x1b[0m\x1b[1;2H".as_bytes(),
        &text,
    );
    assert_run_matches_chars(10, 4, b"0123456789", &text);
    // Styled pen, a run that ends exactly at the margin, and one column.
    assert_run_matches_chars(10, 4, b"\x1b[1;48;5;3m\x1b[2;5H", b"abcdef");
    assert_run_matches_chars(1, 3, b"", b"abcdefg");
}

/// Feed `setup`, then print `text` once through the char run path and once
/// one character at a time; the two terminals must be identical.
fn assert_char_run_matches_chars(cols: u16, rows: u16, setup: &[u8], text: &str) {
    let chars: Vec<char> = text.chars().collect();
    let mut run = term(cols, rows);
    let mut each = term(cols, rows);
    run.feed(setup);
    each.feed(setup);
    run.core.print_chars(&chars);
    for &c in &chars {
        each.core.print_slow(c);
    }
    assert_eq!(run.cursor(), each.cursor());
    assert_eq!(
        run.core.screen.cursor.pending_wrap,
        each.core.screen.cursor.pending_wrap
    );
    super::unicode_tests::assert_same_state(&run, &each);
}

#[test]
fn print_char_run_matches_per_character_print() {
    let text: String = "日本語éüñαβγ😀🦀€→".chars().cycle().take(37).collect();
    assert_char_run_matches_chars(10, 4, b"", &text);
    assert_char_run_matches_chars(10, 4, b"0123456789", &text);
    // Over styled and linked cells, with a styled pen.
    assert_char_run_matches_chars(10, 4, b"\x1b[31mabc\x1b[1;1H\x1b[1;48;5;3m", "éüñ");
    assert_char_run_matches_chars(10, 4, b"\x1b[1;48;5;3m\x1b[2;5H", "éüñαβγ");
    assert_char_run_matches_chars(1, 3, b"", "éüñαβγ😀");
}

#[test]
fn del_goes_through_the_same_print_path() {
    // The parser hands DEL to `print`, outside the ASCII run; Ghostty
    // prints it inside the run. Both must give the same cells.
    let mut run = term(3, 3);
    let mut chars = term(3, 3);
    run.core.print_ascii(b"ab\x7fcd");
    chars.feed(b"ab\x7fcd");
    assert_eq!(run.dump(), chars.dump());
    assert_eq!(run.dump().plain_text(), "ab\u{7f}\ncd");
}

#[test]
fn scrolled_in_row_takes_the_pen_background_only() {
    let mut t = term(3, 2);
    t.feed(b"\x1b[1;4;48;5;2m\n\n");
    let row = t
        .core
        .screen
        .pages
        .row(t.core.screen.pages.total_rows() - 1);
    let expected = Style {
        bg: Color::Palette(2),
        ..Style::default()
    };
    for x in 0..3 {
        assert_eq!(*row.style(row.cell(x).style_id()), expected);
    }
}

// Ghostty: Terminal.zig "Terminal: insertLines handles style refs".
#[test]
fn insert_lines_handles_style_refs() {
    let mut t = term(5, 3);
    t.feed(b"ABC\r\nDEF\r\n");
    // The line that will be pushed out has a refcounted style.
    t.feed(b"\x1b[1mGHI\x1b[0m");
    assert_eq!(styles_in_use(&t), 1);
    t.feed(b"\x1b[2;2H\x1b[L");
    assert_eq!(t.dump().plain_text(), "ABC\n\nDEF");
    assert_eq!(styles_in_use(&t), 0, "the bold style went with its row");
}

// Ghostty: Terminal.zig "Terminal: eraseChars handles refcounted styles".
#[test]
fn erase_chars_handles_refcounted_styles() {
    let mut t = term(10, 10);
    t.feed(b"\x1b[1mAB\x1b[0mC");
    assert_eq!(styles_in_use(&t), 1);
    t.feed(b"\x1b[1;1H\x1b[2X");
    assert_eq!(styles_in_use(&t), 0);
}

// The same bookkeeping for the other operations that drop or move styled
// cells and rows.
#[test]
fn editing_keeps_style_references_exact() {
    let mut t = term(8, 6);
    t.feed(b"\x1b[1mbold\x1b[0m\r\n\x1b[4mline\x1b[0m\r\n\x1b[3mtwo\x1b[0m");
    assert_eq!(styles_in_use(&t), 3);
    let count_refs = |t: &Terminal| -> u32 {
        // Scrollback counts too: it is on the same page as the screen.
        let pages = &t.core.screen.pages;
        (0..pages.total_rows())
            .flat_map(|y| pages.row(y).cells().to_vec())
            .filter(|c| c.style_id() != StyleId::DEFAULT)
            .count() as u32
    };
    let total = |t: &Terminal| -> u32 {
        let row = t.core.screen.pages.row(0);
        (1..=u16::try_from(styles_in_use(t) + 8).unwrap())
            .map(|id| row.style_ref_count(StyleId(id)))
            .sum()
    };
    assert_eq!(total(&t), count_refs(&t));
    for op in [
        &b"\x1b[2;1H\x1b[M"[..],
        b"\x1b[1;3H\x1b[2@",
        b"\x1b[1;2H\x1b[2P",
        b"\x1b[3;1H\x1b[L",
        b"\x1b[S",
        b"\x1b[T",
        b"\x1b[?69h\x1b[2;5s\x1b[1;2H\x1b[L",
        b"\x1b[?69h\x1b[2;5s\x1b[2'}",
        b"\x1b[2;4r\x1b[4;1H\x1bD",
        b"\x1b[41m\x1b[2J",
    ] {
        t.feed(op);
        assert_eq!(total(&t), count_refs(&t), "after {op:?}");
    }
}

// Ghostty: Terminal.zig "Terminal: insertBlanks zero". The CSI form takes a
// zero as one, so this goes to the operation directly.
#[test]
fn insert_blanks_zero() {
    let mut t = term(5, 2);
    t.feed(b"ABC\x1b[1;1H");
    t.core.insert_blanks(0);
    assert_eq!(t.dump().plain_text(), "ABC");
}

/// Print twelve characters in a 5x5 screen: a soft-wrapped line across rows
/// 0 to 2, with a prompt mark on row 1.
fn wrapped_line_with_prompt() -> Terminal {
    let mut t = term(5, 5);
    t.feed(b"AAAAAAAAAAAA");
    t.core
        .screen
        .pages
        .active_row_mut(1)
        .set_prompt(crate::storage::row::PromptKind::Prompt);
    t
}

/// Rows `ys` of the active area have no soft wrap, continue none and have
/// no prompt mark.
fn assert_default_metadata(t: &Terminal, ys: std::ops::Range<usize>) {
    let first = t.core.screen.pages.scrollback_rows();
    for y in ys {
        let row = t.core.screen.pages.row(first + y);
        assert!(!row.soft_wrapped(), "row {y} still wraps");
        assert!(!row.wrap_continuation(), "row {y} still continues a wrap");
        assert_eq!(
            row.meta().prompt,
            crate::storage::row::PromptKind::None,
            "row {y} still has a prompt mark"
        );
    }
}

// Ghostty: Terminal.zig "Terminal: insertLines count over region blanks row metadata".
#[test]
fn insert_lines_count_over_region_blanks_row_metadata() {
    let mut t = wrapped_line_with_prompt();
    // More lines than remain in the region: every row from the cursor to
    // the bottom is blanked in place.
    t.feed(b"\x1b[2;1H\x1b[10L");
    assert_default_metadata(&t, 1..5);
}

// Ghostty: Terminal.zig "Terminal: deleteLines count over region blanks row metadata".
#[test]
fn delete_lines_count_over_region_blanks_row_metadata() {
    let mut t = wrapped_line_with_prompt();
    t.feed(b"\x1b[2;1H\x1b[10M");
    assert_default_metadata(&t, 1..5);
}

// Ghostty: Terminal.zig "Terminal: deleteLines blank row does not retain semantic prompt".
#[test]
fn delete_lines_blank_row_does_not_retain_semantic_prompt() {
    let mut t = term(5, 3);
    // Mark row 0 as a prompt row, then delete it. The blank row that
    // appears at the region bottom must not read as a prompt.
    t.feed(b"$");
    t.core
        .screen
        .pages
        .active_row_mut(0)
        .set_prompt(crate::storage::row::PromptKind::Prompt);
    t.feed(b"\x1b[1;1H\x1b[M");
    assert_default_metadata(&t, 2..3);
}

// Ghostty: Terminal.zig "Terminal: scroll region linefeed recycled row has default metadata".
#[test]
fn scroll_region_linefeed_recycled_row_has_default_metadata() {
    let mut t = wrapped_line_with_prompt();
    // Rows 2 to 4 are the region; at its bottom a line feed discards row 1
    // and makes a new blank row.
    t.feed(b"\x1b[2;4r\x1b[4;1H\n");
    assert_default_metadata(&t, 3..4);
}

// Ghostty: Terminal.zig "Terminal: print narrow after pending wrap from outside right margin".
#[test]
fn print_narrow_after_pending_wrap_from_outside_right_margin() {
    let mut t = term(5, 3);
    t.feed(b"\x1b[?69h\x1b[1;2s\x1b[1;5H");
    t.feed(b"A");
    assert!(t.core.screen.cursor.pending_wrap);
    // The wrap goes to the left margin of the next row.
    t.feed(b"B");
    assert_eq!((t.core.screen.cursor.x, t.core.screen.cursor.y), (1, 1));
    assert!(!t.core.screen.cursor.pending_wrap);
    // Back inside the margins, the right margin applies again.
    t.feed(b"C");
    assert_eq!(t.core.screen.cursor.x, 1);
    assert!(t.core.screen.cursor.pending_wrap);
    t.feed(b"D");
    assert_eq!((t.core.screen.cursor.x, t.core.screen.cursor.y), (1, 2));
    assert_eq!(t.dump().plain_text(), "    A\nBC\nD");
}

// Ghostty: Terminal.zig "Terminal: resize preserves pixel dimensions when
// omitted". The public `resize` always passes the stored cell size (the
// embedder's), so the omitted form is the core's (DECCOLM uses it).
#[test]
fn resize_preserves_pixel_dimensions_when_omitted() {
    let mut t = term(10, 5);
    t.core.reports.width_px = 90;
    t.core.reports.height_px = 90;
    t.core.resize(20, 10, None);
    assert_eq!(t.pixel_size(), (90, 90));
    assert_eq!((t.dump().cols, t.dump().rows), (20, 10));
    // DECCOLM resizes without a cell size, so it keeps them too.
    t.feed(b"\x1b[?40h\x1b[?3h");
    assert_eq!(t.dump().cols, 132);
    assert_eq!(t.pixel_size(), (90, 90));
}

// Kimbo's own: the size accessor follows resizes and DECCOLM.
#[test]
fn size_follows_resize_and_deccolm() {
    let mut t = term(100, 24);
    assert_eq!(t.size(), (100, 24));
    t.resize(90, 30);
    assert_eq!(t.size(), (90, 30));
    t.feed(b"\x1b[?40h\x1b[?3l");
    assert_eq!(t.size(), (80, 30));
    t.feed(b"\x1b[?3h");
    assert_eq!(t.size(), (132, 30));
}

/// Clear buffer over styled, linked and wide cells spread across several
/// pages of history keeps the reference counts right; the kept row keeps
/// its style, and the erased rows are blank in the default style even with
/// a background colour set.
#[test]
fn clear_buffer_keeps_refs_consistent() {
    let mut t = Terminal::new(
        20,
        6,
        Config {
            scrollback_lines: 10_000,
            ..Config::default()
        },
    );
    for i in 0..3000 {
        t.feed(
            format!(
                "\x1b]8;;https://x/{i}\x1b\\\x1b[1;3{}mrow {i} 中\x1b]8;;\x1b\\\x1b[0m\r\n",
                i % 8
            )
            .as_bytes(),
        );
    }
    t.feed(b"\x1b[1mkept\x1b[44m");
    t.clear_buffer();
    t.assert_consistent();
    assert_eq!(t.history_len(), 0);
    assert_eq!(t.cursor().y, 0);
    let pages = &t.core.screen.pages;
    let kept = pages.row(0);
    assert_eq!(kept.cell(0).content(), CellContent::Char('k'));
    assert!(kept
        .style(kept.cell(0).style_id())
        .flags
        .contains(crate::storage::cell::StyleFlags::BOLD));
    for y in 1..6 {
        let row = pages.row(y);
        for x in 0..20 {
            assert_eq!(row.cell(x).content(), CellContent::Empty, "({x}, {y})");
            assert_eq!(row.cell(x).style_id(), StyleId::DEFAULT, "({x}, {y})");
        }
    }
    // Output after a clear still works and stays consistent.
    t.feed(b"\r\nmore\r\n");
    t.assert_consistent();
}
