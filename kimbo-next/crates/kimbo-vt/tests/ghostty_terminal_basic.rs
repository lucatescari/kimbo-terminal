// Ported from Ghostty (MIT), src/terminal/Terminal.zig and src/terminal/stream.zig at vt-1.0.2.

//! Ghostty's tests for printing, the C0 controls, cursor movement, erasing
//! and basic SGR, driven through the byte stream.
//!
//! Ghostty's tests call `Terminal` methods directly; these feed the escape
//! sequence for each call (`t.setCursorPos(r, c)` is `CSI r;c H`,
//! `t.index()` is `ESC D`, and so on) and assert on the grid.
//!
//! Ghostty's `isDirty` maps to `take_damage`: a row is damaged when its
//! content changed or the cursor moved onto or off it. Ghostty tests that
//! check `pending_wrap` directly check its effect here instead: with a
//! pending wrap the next character goes to the next row, without one it
//! overwrites the last column.

use kimbo_vt::storage::cell::{Color, StyleFlags};
use kimbo_vt::{Config, Damage, GraphemeWidthMethod, Terminal};

/// Ghostty's library defaults: mode 2027 off (see `tests/common`).
fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(
        cols,
        rows,
        Config {
            grapheme_width_method: GraphemeWidthMethod::Legacy,
            ..Config::default()
        },
    )
}

fn plain(t: &Terminal) -> String {
    t.dump().plain_text()
}

fn cursor(t: &Terminal) -> (u16, u16) {
    let c = t.cursor();
    (c.x, c.y)
}

/// Rows damaged since the last call (after clearing everything once).
fn damaged(t: &mut Terminal) -> Vec<u16> {
    match t.take_damage() {
        Damage::Rows(rows) => rows,
        Damage::Full => panic!("expected row damage, got Full"),
    }
}

const RED_BG: &[u8] = b"\x1b[48;2;255;0;0m";

/// Asserts that cells `xs` of active row `y` are blank with a red background.
fn assert_red_blank(t: &Terminal, y: usize, xs: std::ops::Range<usize>) {
    let d = t.dump();
    for x in xs {
        let cell = &d.active[y].cells[x];
        assert_eq!(cell.text, "", "row {y} col {x}");
        assert_eq!(cell.style.bg, Color::Rgb(0xFF, 0, 0), "row {y} col {x}");
        assert_eq!(cell.style.fg, Color::Default, "only the background is kept");
    }
}

// Ghostty: Terminal.zig "Terminal: input with no control characters".
#[test]
fn input_with_no_control_characters() {
    let mut t = term(40, 40);
    t.take_damage();
    t.feed(b"hello");
    assert_eq!(cursor(&t), (5, 0));
    assert_eq!(plain(&t), "hello");
    assert_eq!(damaged(&mut t), [0], "only the first row is dirty");
}

// Ghostty: Terminal.zig "Terminal: input with basic wraparound".
#[test]
fn input_with_basic_wraparound() {
    let mut t = term(5, 40);
    t.feed(b"helloworldabc12");
    assert_eq!(cursor(&t), (4, 2));
    assert_eq!(plain(&t), "hello\nworld\nabc12");
    // Pending wrap: the next character starts row 3.
    t.feed(b"X");
    assert_eq!(cursor(&t), (1, 3));
}

// Ghostty: Terminal.zig "Terminal: input with basic wraparound dirty".
#[test]
fn input_with_basic_wraparound_dirty() {
    let mut t = term(5, 40);
    t.take_damage();
    t.feed(b"hello");
    assert_eq!(damaged(&mut t), [0]);
    t.feed(b"w");
    assert_eq!(damaged(&mut t), [0, 1]);
}

// Ghostty: Terminal.zig "Terminal: input that forces scroll".
#[test]
fn input_that_forces_scroll() {
    let mut t = term(1, 5);
    t.feed(b"abcdef");
    assert_eq!(cursor(&t), (0, 4));
    assert_eq!(plain(&t), "b\nc\nd\ne\nf");
}

// Ghostty: Terminal.zig "Terminal: input unique style per cell".
#[test]
fn input_unique_style_per_cell() {
    let mut t = term(30, 30);
    for y in 0..30u8 {
        for x in 0..30u8 {
            // Ghostty passes 0-based values to the 1-based setCursorPos.
            t.feed(format!("\x1b[{y};{x}H\x1b[48;2;{x};{y};0mx").as_bytes());
        }
    }
    // The assertion in Ghostty is that this does not crash; check the
    // styles landed too. setCursorPos(y, x) puts the cell at (x-1, y-1),
    // with 0 meaning 1.
    let d = t.dump();
    let bg = |x: usize, y: usize| d.active[y].cells[x].style.bg;
    assert_eq!(bg(4, 6), Color::Rgb(5, 7, 0));
    assert_eq!(bg(28, 28), Color::Rgb(29, 29, 0));
}

// Ghostty: Terminal.zig "Terminal: print single very long line".
#[test]
fn print_single_very_long_line() {
    let mut t = term(5, 5);
    // Issue 1400 crashed here; the assertion is that this does not crash.
    t.feed(&[b'x'; 1000]);
    assert_eq!(plain(&t), "xxxxx\nxxxxx\nxxxxx\nxxxxx\nxxxxx");
}

// Ghostty: Terminal.zig "Terminal: soft wrap".
#[test]
fn soft_wrap() {
    let mut t = term(3, 80);
    t.feed(b"hello");
    assert_eq!(cursor(&t), (2, 1));
    assert_eq!(plain(&t), "hel\nlo");
    let d = t.dump();
    assert!(d.active[0].soft_wrapped);
    assert!(!d.active[1].soft_wrapped);
}

// Ghostty: Terminal.zig "Terminal: linefeed and carriage return".
#[test]
fn linefeed_and_carriage_return() {
    let mut t = term(80, 80);
    t.feed(b"hello");
    t.take_damage();
    t.feed(b"\r");
    // CR changes nothing on screen.
    assert_eq!(damaged(&mut t), Vec::<u16>::new());
    t.feed(b"\n");
    // The cursor moved from row 0 to row 1.
    assert_eq!(damaged(&mut t), [0, 1]);
    t.feed(b"world");
    assert_eq!(cursor(&t), (5, 1));
    assert_eq!(plain(&t), "hello\nworld");
}

// Ghostty: Terminal.zig "Terminal: linefeed unsets pending wrap".
#[test]
fn linefeed_unsets_pending_wrap() {
    let mut t = term(5, 80);
    t.feed(b"hello");
    t.take_damage();
    t.feed(b"\n");
    assert_eq!(damaged(&mut t), [0, 1]);
    // No pending wrap: X overwrites the last column of row 1.
    t.feed(b"X");
    assert_eq!(plain(&t), "hello\n    X");
    assert_eq!(cursor(&t), (4, 1));
}

// Ghostty: Terminal.zig "Terminal: carriage return unsets pending wrap".
#[test]
fn carriage_return_unsets_pending_wrap() {
    let mut t = term(5, 80);
    t.feed(b"hello\rX");
    assert_eq!(plain(&t), "Xello");
    assert_eq!(cursor(&t), (1, 0));
}

// Ghostty: Terminal.zig "Terminal: backspace".
#[test]
fn backspace() {
    let mut t = term(80, 80);
    t.feed(b"hello\x08y");
    assert_eq!(cursor(&t), (5, 0));
    assert_eq!(plain(&t), "helly");
}

// Ghostty: Terminal.zig "Terminal: horizontal tabs".
#[test]
fn horizontal_tabs() {
    let mut t = term(20, 5);
    t.feed(b"1\t");
    assert_eq!(t.cursor().x, 8);
    t.feed(b"\t");
    assert_eq!(t.cursor().x, 16);
    // At the end.
    t.feed(b"\t");
    assert_eq!(t.cursor().x, 19);
    t.feed(b"\t");
    assert_eq!(t.cursor().x, 19);
}

// Ghostty: Terminal.zig "Terminal: horizontal tabs starting on tabstop".
#[test]
fn horizontal_tabs_starting_on_tabstop() {
    let mut t = term(20, 5);
    t.feed(b"\x1b[1;9HX\x1b[1;9H\tA");
    assert_eq!(plain(&t), "        X       A");
}

// Ghostty: Terminal.zig "Terminal: cursorPos resets wrap".
#[test]
fn cursor_pos_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1;1HX");
    assert_eq!(plain(&t), "XBCDE");
}

// Ghostty: Terminal.zig "Terminal: cursorPos off the screen".
#[test]
fn cursor_pos_off_the_screen() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[500;500HX");
    assert_eq!(plain(&t), "\n\n\n\n    X");
}

// Ghostty: Terminal.zig "Terminal: index".
#[test]
fn index() {
    let mut t = term(2, 5);
    t.take_damage();
    t.feed(b"\x1bDA");
    assert_eq!(damaged(&mut t), [0, 1]);
    assert_eq!(plain(&t), "\nA");
}

// Ghostty: Terminal.zig "Terminal: index from the bottom".
#[test]
fn index_from_the_bottom() {
    let mut t = term(2, 5);
    // Print A, then step back over the cursor advance.
    t.feed(b"\x1b[5;1HA\x1b[D");
    t.take_damage();
    t.feed(b"\x1bDB");
    // Every row moved up: rows 3 and 4 are part of the full redraw.
    assert_eq!(t.take_damage(), Damage::Full);
    assert_eq!(plain(&t), "\n\n\nA\nB");
}

// Ghostty: Terminal.zig "Terminal: index no scroll region, top of screen".
#[test]
fn index_no_scroll_region_top_of_screen() {
    let mut t = term(5, 5);
    t.feed(b"A");
    t.take_damage();
    t.feed(b"\x1bDX");
    assert_eq!(damaged(&mut t), [0, 1]);
    assert_eq!(plain(&t), "A\n X");
}

// Ghostty: Terminal.zig "Terminal: index bottom of primary screen".
#[test]
fn index_bottom_of_primary_screen() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[5;1HA");
    t.take_damage();
    t.feed(b"\x1bDX");
    assert_eq!(t.take_damage(), Damage::Full);
    assert_eq!(plain(&t), "\n\n\nA\n X");
}

// Ghostty: Terminal.zig "Terminal: index bottom of primary screen background sgr".
#[test]
fn index_bottom_of_primary_screen_background_sgr() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[5;1HA");
    t.feed(RED_BG);
    t.feed(b"\x1bD");
    assert_eq!(plain(&t), "\n\n\nA");
    assert_red_blank(&t, 4, 0..5);
}

// Ghostty: Terminal.zig "Terminal: cursorUp basic".
#[test]
fn cursor_up_basic() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[3;1HA\x1b[10AX");
    assert_eq!(plain(&t), " X\n\nA");
}

// Ghostty: Terminal.zig "Terminal: cursorUp resets wrap".
#[test]
fn cursor_up_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1AX");
    assert_eq!(plain(&t), "ABCDX");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft no wrap".
#[test]
fn cursor_left_no_wrap() {
    let mut t = term(10, 5);
    t.feed(b"A\r\nB\x1b[10D");
    assert_eq!(plain(&t), "A\nB");
    assert_eq!(cursor(&t), (0, 1));
}

// Ghostty: Terminal.zig "Terminal: cursorLeft unsets pending wrap state".
#[test]
fn cursor_left_unsets_pending_wrap_state() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1DX");
    assert_eq!(plain(&t), "ABCXE");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft unsets pending wrap state with longer jump".
#[test]
fn cursor_left_unsets_pending_wrap_state_with_longer_jump() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[3DX");
    assert_eq!(plain(&t), "AXCDE");
}

// Ghostty: Terminal.zig "Terminal: cursorDown basic".
#[test]
fn cursor_down_basic() {
    let mut t = term(5, 5);
    t.feed(b"A\x1b[10BX");
    assert_eq!(plain(&t), "A\n\n\n\n X");
}

// Ghostty: Terminal.zig "Terminal: cursorDown resets wrap".
#[test]
fn cursor_down_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1BX");
    assert_eq!(plain(&t), "ABCDE\n    X");
}

// Ghostty: Terminal.zig "Terminal: cursorRight resets wrap".
#[test]
fn cursor_right_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1CX");
    assert_eq!(plain(&t), "ABCDX");
}

// Ghostty: Terminal.zig "Terminal: cursorRight to the edge of screen".
#[test]
fn cursor_right_to_the_edge_of_screen() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[100CX");
    assert_eq!(plain(&t), "    X");
}

// Ghostty: Terminal.zig "Terminal: default style is empty".
#[test]
fn default_style_is_empty() {
    let mut t = term(5, 5);
    t.feed(b"A");
    let cell = &t.dump().active[0].cells[0];
    assert_eq!(cell.text, "A");
    assert!(cell.style.is_default());
}

// Ghostty: Terminal.zig "Terminal: bold style". Ghostty also checks that the
// cursor holds a reference on the style; kimbo-vt's cursor holds the style
// by value, so only the cell is checked (refcounts are covered by the
// storage tests).
#[test]
fn bold_style() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[1mA");
    let cell = &t.dump().active[0].cells[0];
    assert_eq!(cell.text, "A");
    assert_eq!(cell.style.flags, StyleFlags::BOLD);
}

// Ghostty: Terminal.zig "Terminal: eraseLine simple erase right".
#[test]
fn erase_line_simple_erase_right() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1;3H");
    t.take_damage();
    t.feed(b"\x1b[K");
    assert_eq!(damaged(&mut t), [0]);
    assert_eq!(plain(&t), "AB");
}

// Ghostty: Terminal.zig "Terminal: eraseLine resets pending wrap".
#[test]
fn erase_line_resets_pending_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[KB");
    assert_eq!(plain(&t), "ABCDB");
}

// Ghostty: Terminal.zig "Terminal: eraseLine resets wrap".
#[test]
fn erase_line_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE123");
    assert!(t.dump().active[0].soft_wrapped);
    t.feed(b"\x1b[1;1H\x1b[K");
    assert!(!t.dump().active[0].soft_wrapped);
    t.feed(b"X");
    assert_eq!(plain(&t), "X\n123");
}

// Ghostty: Terminal.zig "Terminal: eraseLine right preserves background sgr".
#[test]
fn erase_line_right_preserves_background_sgr() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1;2H");
    t.feed(RED_BG);
    t.feed(b"\x1b[K");
    assert_eq!(plain(&t), "A");
    assert_red_blank(&t, 0, 1..5);
}

// Ghostty: Terminal.zig "Terminal: eraseLine simple erase left".
#[test]
fn erase_line_simple_erase_left() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1;3H");
    t.take_damage();
    t.feed(b"\x1b[1K");
    assert_eq!(damaged(&mut t), [0]);
    assert_eq!(plain(&t), "   DE");
}

// Ghostty: Terminal.zig "Terminal: eraseLine left resets wrap".
#[test]
fn erase_line_left_resets_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE");
    t.take_damage();
    t.feed(b"\x1b[1K");
    assert_eq!(damaged(&mut t), [0]);
    // The pending wrap is gone: B lands on the last column of row 0.
    t.feed(b"B");
    assert_eq!(plain(&t), "    B");
}

// Ghostty: Terminal.zig "Terminal: eraseLine left preserves background sgr".
#[test]
fn erase_line_left_preserves_background_sgr() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1;2H");
    t.feed(RED_BG);
    t.feed(b"\x1b[1K");
    assert_eq!(plain(&t), "  CDE");
    assert_red_blank(&t, 0, 0..2);
}

// Ghostty: Terminal.zig "Terminal: eraseLine complete preserves background sgr".
#[test]
fn erase_line_complete_preserves_background_sgr() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE\x1b[1;2H");
    t.feed(RED_BG);
    t.feed(b"\x1b[2K");
    assert_eq!(plain(&t), "");
    assert_red_blank(&t, 0, 0..5);
}

fn abc_def_ghi(t: &mut Terminal) {
    t.feed(b"ABC\r\nDEF\r\nGHI\x1b[2;2H");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay simple erase below".
#[test]
fn erase_display_simple_erase_below() {
    let mut t = term(5, 5);
    abc_def_ghi(&mut t);
    t.take_damage();
    t.feed(b"\x1b[J");
    let rows = damaged(&mut t);
    assert!(!rows.contains(&0));
    assert!(rows.contains(&1) && rows.contains(&2));
    assert_eq!(plain(&t), "ABC\nD");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay erase below preserves SGR bg".
#[test]
fn erase_display_erase_below_preserves_sgr_bg() {
    let mut t = term(5, 5);
    abc_def_ghi(&mut t);
    t.feed(RED_BG);
    t.feed(b"\x1b[J");
    assert_eq!(plain(&t), "ABC\nD");
    assert_red_blank(&t, 1, 1..5);
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay simple erase above".
#[test]
fn erase_display_simple_erase_above() {
    let mut t = term(5, 5);
    abc_def_ghi(&mut t);
    t.take_damage();
    t.feed(b"\x1b[1J");
    let rows = damaged(&mut t);
    assert!(rows.contains(&0) && rows.contains(&1));
    assert!(!rows.contains(&2));
    assert_eq!(plain(&t), "\n  F\nGHI");
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay erase above preserves SGR bg".
#[test]
fn erase_display_erase_above_preserves_sgr_bg() {
    let mut t = term(5, 5);
    abc_def_ghi(&mut t);
    t.feed(RED_BG);
    t.feed(b"\x1b[1J");
    assert_eq!(plain(&t), "\n  F\nGHI");
    assert_red_blank(&t, 1, 0..2);
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay complete preserves cursor".
// Ghostty checks that the cursor's style survives the erase; here the next
// character must still be bold.
#[test]
fn erase_display_complete_preserves_cursor() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[1mAAAA\x1b[2JB");
    let d = t.dump();
    assert_eq!(plain(&t), "    B");
    assert_eq!(d.active[0].cells[4].style.flags, StyleFlags::BOLD);
}

// Ghostty: Terminal.zig "Terminal: printSlice wraps and scrolls".
#[test]
fn print_slice_wraps_and_scrolls() {
    let mut t = term(5, 2);
    t.feed(b"abcdefghijkl");
    assert_eq!(plain(&t), "fghij\nkl");
    assert_eq!(t.cursor().x, 2);
    // No pending wrap: the next character lands at column 2.
    t.feed(b"m");
    assert_eq!(plain(&t), "fghij\nklm");
}

// Ghostty: Terminal.zig "Terminal: printSlice pending wrap state".
#[test]
fn print_slice_pending_wrap_state() {
    let mut t = term(5, 2);
    t.feed(b"abcde");
    assert_eq!(t.cursor().x, 4);
    assert_eq!(plain(&t), "abcde");
    t.feed(b"f");
    assert_eq!(plain(&t), "abcde\nf");
}

// Ghostty: stream.zig "stream: print".
#[test]
fn stream_print() {
    let mut t = term(5, 2);
    t.feed(b"x");
    assert_eq!(t.dump().active[0].cells[0].text, "x");
}

// Ghostty: stream.zig "simd: print invalid utf-8".
#[test]
fn simd_print_invalid_utf_8() {
    let mut t = term(5, 2);
    t.feed(&[0xFF]);
    assert_eq!(t.dump().active[0].cells[0].text, "\u{FFFD}");
}

// Ghostty: stream.zig "simd: complete incomplete utf-8".
#[test]
fn simd_complete_incomplete_utf_8() {
    let mut t = term(5, 2);
    t.feed(&[0xE0]);
    assert_eq!(plain(&t), "");
    t.feed(&[0xA0]);
    assert_eq!(plain(&t), "");
    t.feed(&[0x80]);
    assert_eq!(t.dump().active[0].cells[0].text, "\u{800}");
}

// Ghostty: stream.zig "stream: ground state C0 controls are executed, not printed".
// At grid level: no cell ever holds a C0 code point, whichever way the
// input is chunked, and the text around the control is printed.
#[test]
fn stream_ground_state_c0_controls_are_executed_not_printed() {
    for c in 0u8..0x20 {
        if c == 0x1B {
            continue;
        }
        let mut long = vec![b'A'; 65];
        long[32] = c;
        let inputs: [Vec<u8>; 2] = [vec![b'A', b'B', c, b'C', b'D'], long];
        for input in &inputs {
            for chunk in [1, input.len()] {
                let mut t = term(80, 5);
                for part in input.chunks(chunk) {
                    t.feed(part);
                }
                let d = t.dump();
                let cells: Vec<&str> = d
                    .active
                    .iter()
                    .flat_map(|r| &r.cells)
                    .map(|c| c.text.as_str())
                    .filter(|s| !s.is_empty())
                    .collect();
                assert!(
                    cells.iter().all(|s| s.chars().all(|ch| ch >= ' ')),
                    "control 0x{c:02x} printed"
                );
                assert!(!cells.is_empty(), "control 0x{c:02x}: text printed");
            }
        }
    }
}

// Ghostty: stream.zig "stream: ground state UTF-8-decoded C1 controls are ignored".
#[test]
fn stream_ground_state_utf_8_decoded_c1_controls_are_ignored() {
    for c in 0x80u8..0xA0 {
        let enc = [0xC2, c];
        let mut long = vec![b'A'; 66];
        long[32..34].copy_from_slice(&enc);
        let cases: [(Vec<u8>, String); 2] = [
            ([b"AB".as_slice(), &enc, b"CD"].concat(), "ABCD".to_string()),
            (long, "A".repeat(64)),
        ];
        for (input, expected) in &cases {
            for chunk in [1, input.len()] {
                let mut t = term(80, 5);
                for part in input.chunks(chunk) {
                    t.feed(part);
                }
                // Dropped, not printed and not acted on (U+009B is no CSI).
                assert_eq!(&plain(&t), expected, "C1 0x{c:02x}");
            }
        }
    }
    // U+00A0 (NBSP), just past the C1 range, still prints.
    let mut t = term(5, 2);
    t.feed(&[0xC2, 0xA0]);
    assert_eq!(t.dump().active[0].cells[0].text, "\u{A0}");
    // A continuation byte in the C1 range: "Ü" is 0xC3 0x9C.
    let mut t = term(5, 2);
    t.feed("Ü".as_bytes());
    assert_eq!(plain(&t), "Ü");
    // A raw C1 byte is ill-formed UTF-8: a replacement character.
    let mut t = term(5, 2);
    t.feed(&[0x9B]);
    assert_eq!(plain(&t), "\u{FFFD}");
}

// Ghostty: stream.zig "stream: cursor right (CUF)".
#[test]
fn stream_cursor_right_cuf() {
    let mut t = term(20, 2);
    t.feed(b"\x1b[C");
    assert_eq!(t.cursor().x, 1);
    t.feed(b"\x1b[5C");
    assert_eq!(t.cursor().x, 6);
    // Two parameters, or a private marker: ignored.
    t.feed(b"\x1b[5;4C");
    assert_eq!(t.cursor().x, 6);
    t.feed(b"\x1b[?3C");
    assert_eq!(t.cursor().x, 6);
}

// Ghostty: stream.zig "stream: too many csi params".
#[test]
fn stream_too_many_csi_params() {
    let mut t = term(20, 2);
    t.feed(b"\x1b[1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1C");
    assert_eq!(t.cursor().x, 0);
}

// Ghostty: stream.zig "stream: csi param too long".
#[test]
fn stream_csi_param_too_long() {
    let mut t = term(20, 2);
    let mut seq = b"\x1b[".to_vec();
    seq.extend_from_slice(&[b'1'; 255]);
    seq.push(b'C');
    // Ghostty asserts only that this does not crash. The parameter
    // saturates, so the cursor goes to the right edge.
    t.feed(&seq);
    assert_eq!(t.cursor().x, 19);
}

// Ghostty: stream.zig "stream: printable ASCII with C0 controls matches per-byte path".
#[test]
fn stream_printable_ascii_with_c0_controls_matches_per_byte_path() {
    let mut input: Vec<u8> = (0..4096 * 2 + 64)
        .map(|i| 0x20 + (i % 0x60) as u8)
        .collect();
    let len = input.len();
    let c0s: [(usize, &[u8]); 15] = [
        (0, b"\x07"),
        (1, b"\x08"),
        (15, b"\t"),
        (16, b"\r\n"),
        (31, b"\n"),
        (33, b"\r"),
        (63, b"\x07"),
        (64, b"\x08"),
        (100, b"\r\x1b[m"),
        (200, b"\n\xc3\xa9"),
        (4094, b"\r\n"),
        (4096, b"\t"),
        (4097, b"\n"),
        (4096 * 2 - 1, b"\r"),
        (len - 1, b"\n"),
    ];
    for (at, bytes) in c0s {
        input[at..at + bytes.len()].copy_from_slice(bytes);
    }

    let mut reference = term(80, 24);
    for b in &input {
        reference.feed(std::slice::from_ref(b));
    }
    let expected = reference.dump();
    assert!(!expected.plain_text().is_empty(), "the input printed text");

    let mut splits = vec![len];
    for (at, _) in c0s {
        for d in 0..3 {
            splits.push(len.min((at + d).saturating_sub(1)));
        }
    }
    for split in splits {
        let mut t = term(80, 24);
        t.feed(&input[..split]);
        t.feed(&input[split..]);
        let got = t.dump();
        assert!(
            got == expected,
            "split at {split}:\n{}",
            got.diff(&expected).join("\n")
        );
    }
}
