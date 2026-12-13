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
    t.core.pages.row(0).interned().styles
}

// Ghostty: Terminal.zig "Terminal: garbage collect overwritten".
#[test]
fn garbage_collect_overwritten() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[1mA\x1b[1;1H\x1b[0mB");
    let row = t.core.pages.row(0);
    assert_eq!(row.cell(0).content(), CellContent::Char('B'));
    assert_eq!(row.cell(0).style_id(), StyleId::DEFAULT);
    assert_eq!(styles_in_use(&t), 0, "the bold style was freed");
}

// Ghostty: Terminal.zig "Terminal: do not garbage collect old styles in use".
#[test]
fn do_not_garbage_collect_old_styles_in_use() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[1mA\x1b[0mB");
    let row = t.core.pages.row(0);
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
        chars.core.print(char::from(b));
    }
    assert_eq!(run.cursor(), chars.cursor());
    assert_eq!(run.core.cursor.pending_wrap, chars.core.cursor.pending_wrap);
    let (a, b) = (run.dump(), chars.dump());
    assert!(a == b, "{}", a.diff(&b).join("\n"));
}

// Ghostty: Terminal.zig "Terminal: printSliceAscii matches printSlice",
// setups 0 (blank rows) and 2 (pending wrap at the right margin). Setup 1
// prints a wide character and is ported with Unicode widths.
#[test]
fn print_ascii_run_matches_per_character_print() {
    let text: Vec<u8> = (0..37).map(|i| 0x20 + (i * 7 % 0x5F) as u8).collect();
    assert_run_matches_chars(10, 4, b"", &text);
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
        each.core.print(c);
    }
    assert_eq!(run.cursor(), each.cursor());
    assert_eq!(run.core.cursor.pending_wrap, each.core.cursor.pending_wrap);
    let (a, b) = (run.dump(), each.dump());
    assert!(a == b, "{}", a.diff(&b).join("\n"));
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
    let row = t.core.pages.row(t.core.pages.total_rows() - 1);
    let expected = Style {
        bg: Color::Palette(2),
        ..Style::default()
    };
    for x in 0..3 {
        assert_eq!(*row.style(row.cell(x).style_id()), expected);
    }
}
