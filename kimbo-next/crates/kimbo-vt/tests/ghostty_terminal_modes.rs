// Ported from Ghostty (MIT), src/terminal/Terminal.zig, modes.zig and
// charsets.zig at vt-1.0.2.

//! Ghostty's tests for modes, the alternate screen, tab stops, character
//! sets, reverse wrap, insert mode, DECCOLM, soft reset and cursor save and
//! restore, driven through the byte stream, plus tests of kimbo-vt's own
//! for what Ghostty leaves unchecked (per-screen cursor state, no
//! scrollback on the alternate screen, DECSCUSR, RIS, XTSAVE).
//!
//! Where Ghostty sets a mode with `modes.set`, these use the sequence that
//! sets it (`CSI ? 6 h` for origin mode); the sequence has the side effects
//! the terminal handler gives it (origin mode homes the cursor), so the
//! cursor is placed explicitly afterwards. The tests that look at state
//! the public API does not show (pending wrap, margins, charset slots) are
//! in `src/terminal/mode_tests.rs`. The tests of `ModeState`, `Tabstops` and
//! `charsets.zig` need their crate-private types and live in the modules
//! themselves (`modes.rs`, `tabstops.rs`, `charsets.rs`).

mod common;

use common::*;
use kimbo_vt::storage::cell::{Color, StyleFlags};
use kimbo_vt::{mode_from_int, CursorStyle, Mode, Terminal};

const RED_FG: &[u8] = b"\x1b[38;2;255;0;127m";
const GREEN_FG: &[u8] = b"\x1b[38;2;0;255;0m";

fn cell_fg(t: &Terminal, x: usize, y: usize) -> Color {
    t.dump().active[y].cells[x].style.fg
}

fn alt(t: &Terminal) -> bool {
    t.dump().alt_screen
}

// Ghostty: modes.zig "modeFromInt" and "modeFromInt matches entries
// exhaustively". The list of known modes is written out here, apart from
// the table the implementation uses.
#[test]
fn mode_from_int_matches_the_known_modes_exhaustively() {
    // (number, ansi, mode), from modes.zig `entries`.
    let known: &[(u16, bool, Mode)] = &[
        (2, true, Mode::DisableKeyboard),
        (4, true, Mode::Insert),
        (12, true, Mode::SendReceiveMode),
        (20, true, Mode::Linefeed),
        (1, false, Mode::CursorKeys),
        (3, false, Mode::Column132),
        (4, false, Mode::SlowScroll),
        (5, false, Mode::ReverseColors),
        (6, false, Mode::Origin),
        (7, false, Mode::Wraparound),
        (8, false, Mode::Autorepeat),
        (9, false, Mode::MouseEventX10),
        (12, false, Mode::CursorBlinking),
        (25, false, Mode::CursorVisible),
        (40, false, Mode::EnableMode3),
        (45, false, Mode::ReverseWrap),
        (47, false, Mode::AltScreenLegacy),
        (66, false, Mode::KeypadKeys),
        (67, false, Mode::BackarrowKeyMode),
        (69, false, Mode::EnableLeftAndRightMargin),
        (1000, false, Mode::MouseEventNormal),
        (1002, false, Mode::MouseEventButton),
        (1003, false, Mode::MouseEventAny),
        (1004, false, Mode::FocusEvent),
        (1005, false, Mode::MouseFormatUtf8),
        (1006, false, Mode::MouseFormatSgr),
        (1007, false, Mode::MouseAlternateScroll),
        (1015, false, Mode::MouseFormatUrxvt),
        (1016, false, Mode::MouseFormatSgrPixels),
        (1035, false, Mode::IgnoreKeypadWithNumlock),
        (1036, false, Mode::AltEscPrefix),
        (1039, false, Mode::AltSendsEscape),
        (1045, false, Mode::ReverseWrapExtended),
        (1047, false, Mode::AltScreen),
        (1048, false, Mode::SaveCursor),
        (1049, false, Mode::AltScreenSaveCursorClearEnter),
        (2004, false, Mode::BracketedPaste),
        (2026, false, Mode::SynchronizedOutput),
        (2027, false, Mode::GraphemeCluster),
        (2031, false, Mode::ReportColorScheme),
        (2033, false, Mode::ReportVisibility),
        (2048, false, Mode::InBandSizeReports),
        (5522, false, Mode::KittyPasteEvents),
    ];
    for ansi in [false, true] {
        for v in 0..=u16::MAX {
            let expected = known
                .iter()
                .find(|(n, a, _)| *n == v && *a == ansi)
                .map(|(_, _, m)| *m);
            assert_eq!(mode_from_int(v, ansi), expected, "mode {v} ansi {ansi}");
        }
    }
    for (n, ansi, mode) in known {
        assert_eq!((mode.value(), mode.is_ansi()), (*n, *ansi), "{mode:?}");
    }
    // The two spellings of one number are two modes.
    assert_eq!(mode_from_int(4, true), Some(Mode::Insert));
    assert_eq!(mode_from_int(9, true), None);
    assert_eq!(mode_from_int(9, false), Some(Mode::MouseEventX10));
    assert_eq!(mode_from_int(14, true), None);
    // Numbers too large for Ghostty's 15-bit tag are not mistaken for an
    // ANSI mode.
    assert_eq!(mode_from_int(4 | 0x8000, false), None);
    assert_eq!(mode_from_int(u16::MAX, true), None);
}

// SM and RM number ANSI and DEC private modes separately.
#[test]
fn ansi_and_dec_private_modes_are_numbered_separately() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[4h");
    assert!(t.modes().get(Mode::Insert));
    assert!(!t.modes().get(Mode::SlowScroll));
    t.feed(b"\x1b[4l\x1b[?4h");
    assert!(!t.modes().get(Mode::Insert));
    assert!(t.modes().get(Mode::SlowScroll));
    // Several modes in one sequence.
    t.feed(b"\x1b[?1;2004;1004h");
    assert!(t.modes().get(Mode::CursorKeys));
    assert!(t.modes().get(Mode::BracketedPaste));
    assert!(t.modes().get(Mode::FocusEvent));
    t.feed(b"\x1b[?1;1004l");
    assert!(!t.modes().get(Mode::CursorKeys));
    assert!(!t.modes().get(Mode::FocusEvent));
    assert!(t.modes().get(Mode::BracketedPaste));
    // Unknown numbers are skipped without stopping the rest.
    t.feed(b"\x1b[?9999;1h");
    assert!(t.modes().get(Mode::CursorKeys));
}

// Every mode a program can set is stored and read back.
#[test]
fn every_mode_can_be_set_and_reset() {
    // The modes with effects beyond their bit are tested on their own.
    let effects = [
        Mode::Origin,
        Mode::Column132,
        Mode::AltScreenLegacy,
        Mode::AltScreen,
        Mode::SaveCursor,
        Mode::AltScreenSaveCursorClearEnter,
        Mode::EnableLeftAndRightMargin,
    ];
    for value in 0..=u16::MAX {
        for ansi in [false, true] {
            let Some(mode) = mode_from_int(value, ansi) else {
                continue;
            };
            if effects.contains(&mode) {
                continue;
            }
            let mut t = term(10, 3);
            let q = if ansi { "" } else { "?" };
            let default = t.modes().get(mode);
            t.feed(format!("\x1b[{q}{value}h").as_bytes());
            assert!(t.modes().get(mode), "{mode:?} set");
            t.feed(format!("\x1b[{q}{value}l").as_bytes());
            assert!(!t.modes().get(mode), "{mode:?} reset");
            assert!(
                mode.default_value() == default,
                "{mode:?} starts at its default"
            );
        }
    }
}

// Ghostty: modes.zig `ModeState` save and restore, through XTSAVE and
// XTRESTORE.
#[test]
fn xtsave_and_xtrestore() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[?1h");
    t.feed(b"\x1b[?1s");
    t.feed(b"\x1b[?1l");
    assert!(!t.modes().get(Mode::CursorKeys));
    t.feed(b"\x1b[?1r");
    assert!(t.modes().get(Mode::CursorKeys));
    // Without a save, restore gives the default.
    t.feed(b"\x1b[?2004h\x1b[?2004r");
    assert!(!t.modes().get(Mode::BracketedPaste));
    t.feed(b"\x1b[?7l\x1b[?7r");
    assert!(t.modes().get(Mode::Wraparound), "autowrap defaults on");
    // Saving again overwrites; restoring twice keeps giving the same value.
    t.feed(b"\x1b[?1000h\x1b[?1000s\x1b[?1000l\x1b[?1000s\x1b[?1000h");
    t.feed(b"\x1b[?1000r");
    assert!(!t.modes().get(Mode::MouseEventNormal));
    t.feed(b"\x1b[?1000h\x1b[?1000r");
    assert!(!t.modes().get(Mode::MouseEventNormal));
    // ANSI modes are not saved by XTSAVE.
    t.feed(b"\x1b[4h\x1b[?4s");
    assert!(t.modes().get(Mode::Insert));
}

// A restored mode does what setting it does.
#[test]
fn xtrestore_applies_the_mode() {
    let mut t = term(5, 3);
    t.feed(b"abc\x1b[?1049s");
    t.feed(b"\x1b[?1049h");
    assert!(alt(&t));
    t.feed(b"\x1b[?1049r");
    assert!(!alt(&t), "restored to the saved reset state");
    assert_eq!(plain(&t), "abc");
}

// Ghostty: Terminal.zig "Terminal: linefeed mode automatic carriage return".
#[test]
fn linefeed_mode_automatic_carriage_return() {
    let mut t = term(10, 10);
    t.feed(b"\x1b[20h");
    t.feed(b"123456");
    t.feed(b"\n");
    t.feed(b"X");
    assert_eq!(plain(&t), "123456\nX");
}

// Ghostty: Terminal.zig "Terminal: carriage return origin mode moves to left margin".
#[test]
fn carriage_return_origin_mode_moves_to_left_margin() {
    let mut t = term(5, 80);
    // Origin mode on with the cursor at column 0 and the left margin at 2:
    // save the cursor in origin mode, move the margin, restore.
    origin_on(&mut t);
    t.feed(b"\x1b7");
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    t.feed(b"\x1b8");
    assert_eq!(cursor(&t), (0, 0));
    t.feed(b"\r");
    assert_eq!(cursor(&t), (2, 0));
}

// Ghostty: Terminal.zig "Terminal: horizontal tabs back".
#[test]
fn horizontal_tabs_back() {
    let mut t = term(20, 5);
    // Edge of screen.
    pos(&mut t, 1, 20);
    t.feed(b"\x1b[Z");
    assert_eq!(cursor(&t).0, 16);
    t.feed(b"\x1b[Z");
    assert_eq!(cursor(&t).0, 8);
    t.feed(b"\x1b[Z");
    assert_eq!(cursor(&t).0, 0);
    t.feed(b"\x1b[Z");
    assert_eq!(cursor(&t).0, 0);
}

// Ghostty: Terminal.zig "Terminal: horizontal tabs back starting on tabstop".
#[test]
fn horizontal_tabs_back_starting_on_tabstop() {
    let mut t = term(20, 5);
    pos(&mut t, 1, 9);
    t.feed(b"X");
    pos(&mut t, 1, 9);
    t.feed(b"\x1b[Z");
    t.feed(b"A");
    assert_eq!(plain(&t), "A       X");
}

// Ghostty: Terminal.zig "Terminal: horizontal tabs with left margin in origin mode".
#[test]
fn horizontal_tabs_with_left_margin_in_origin_mode() {
    let mut t = term(20, 5);
    lr_on(&mut t);
    lr(&mut t, 3, 6);
    origin_on(&mut t);
    pos(&mut t, 1, 2);
    t.feed(b"X");
    t.feed(b"\x1b[Z");
    t.feed(b"A");
    assert_eq!(plain(&t), "  AX");
}

// Ghostty: Terminal.zig "Terminal: horizontal tab back with cursor before left margin".
#[test]
fn horizontal_tab_back_with_cursor_before_left_margin() {
    let mut t = term(20, 5);
    origin_on(&mut t);
    t.feed(b"\x1b7");
    lr_on(&mut t);
    lr(&mut t, 5, 0);
    t.feed(b"\x1b8");
    t.feed(b"\x1b[Z");
    t.feed(b"X");
    assert_eq!(plain(&t), "X");
}

// Ghostty: Terminal.zig "Terminal: cursorPos relative to origin".
#[test]
fn cursor_pos_relative_to_origin() {
    let mut t = term(5, 5);
    tb(&mut t, 3, 4);
    origin_on(&mut t);
    pos(&mut t, 1, 1);
    t.feed(b"X");
    assert_eq!(plain(&t), "\n\nX");
}

// Ghostty: Terminal.zig "Terminal: cursorPos relative to origin with left/right".
#[test]
fn cursor_pos_relative_to_origin_with_left_right() {
    let mut t = term(5, 5);
    tb(&mut t, 3, 4);
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    origin_on(&mut t);
    pos(&mut t, 1, 1);
    t.feed(b"X");
    assert_eq!(plain(&t), "\n\n  X");
}

// Ghostty: Terminal.zig "Terminal: cursorPos limits with full scroll region".
#[test]
fn cursor_pos_limits_with_full_scroll_region() {
    let mut t = term(5, 5);
    tb(&mut t, 3, 4);
    lr_on(&mut t);
    lr(&mut t, 3, 5);
    origin_on(&mut t);
    pos(&mut t, 500, 500);
    t.feed(b"X");
    assert_eq!(plain(&t), "\n\n\n    X");
}

// Ghostty: Terminal.zig "Terminal: index bottom of alt screen full region".
#[test]
fn index_bottom_of_alt_screen_full_region() {
    let mut t = term(5, 3);
    t.feed(b"\x1b[?1049h");
    print_string(&mut t, "A\nB\nC");
    t.feed(b"\x1bD");
    t.feed(b"\r");
    t.feed(b"D");

    // Content scrolled up and the scrolled-out row is discarded, NOT moved
    // into scrollback (the alt screen has none).
    assert_eq!(plain(&t), "B\nC\nD");
    assert_eq!(screen_text(&t), "B\nC\nD");

    // Primary screen is untouched.
    t.feed(b"\x1b[?1049l");
    assert_eq!(plain(&t), "");
}

// Ghostty: Terminal.zig "Terminal: index bottom of alt screen top region".
#[test]
fn index_bottom_of_alt_screen_top_region() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?1049h");
    print_string(&mut t, "1\n2\n3\n4\n5");

    // Region at the top of the screen, excluding the last row. On the alt
    // screen this must NOT create scrollback.
    tb(&mut t, 1, 4);
    pos(&mut t, 4, 1);
    t.feed(b"\x1bD");
    t.feed(b"X");
    assert_eq!(plain(&t), "2\n3\n4\nX\n5");
    assert_eq!(screen_text(&t), "2\n3\n4\nX\n5");
    assert!(t.dump().scrollback.is_empty());
}

// Ghostty: Terminal.zig "Terminal: cursorLeft reverse wrap with no soft wrap".
#[test]
fn cursor_left_reverse_wrap_with_no_soft_wrap() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?45h");
    t.feed(b"ABCDE");
    t.feed(b"\r\n");
    t.feed(b"1");
    t.feed(b"\x1b[2D");
    t.feed(b"X");
    assert_eq!(plain(&t), "ABCDE\nX");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft reverse wrap before left margin".
#[test]
fn cursor_left_reverse_wrap_before_left_margin() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?45h");
    tb(&mut t, 3, 0);
    t.feed(b"\x1b[D");
    t.feed(b"X");
    assert_eq!(plain(&t), "\n\nX");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft extended reverse wrap".
#[test]
fn cursor_left_extended_reverse_wrap() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?1045h");
    t.feed(b"ABCDE");
    t.feed(b"\r\n");
    t.feed(b"1");
    t.feed(b"\x1b[2D");
    t.feed(b"X");
    assert_eq!(plain(&t), "ABCDX\n1");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft extended reverse wrap bottom wraparound".
#[test]
fn cursor_left_extended_reverse_wrap_bottom_wraparound() {
    let mut t = term(5, 3);
    t.feed(b"\x1b[?7h\x1b[?1045h");
    t.feed(b"ABCDE");
    t.feed(b"\r\n");
    t.feed(b"1");
    t.feed(format!("\x1b[{}D", 1 + 5 + 1).as_bytes());
    t.feed(b"X");
    assert_eq!(plain(&t), "ABCDE\n1\n    X");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft extended reverse wrap is priority if both set".
#[test]
fn cursor_left_extended_reverse_wrap_is_priority_if_both_set() {
    let mut t = term(5, 3);
    t.feed(b"\x1b[?7h\x1b[?45h\x1b[?1045h");
    t.feed(b"ABCDE");
    t.feed(b"\r\n");
    t.feed(b"1");
    t.feed(format!("\x1b[{}D", 1 + 5 + 1).as_bytes());
    t.feed(b"X");
    assert_eq!(plain(&t), "ABCDE\n1\n    X");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft extended reverse wrap above top scroll region".
#[test]
fn cursor_left_extended_reverse_wrap_above_top_scroll_region() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?1045h");
    tb(&mut t, 3, 0);
    pos(&mut t, 2, 1);
    t.feed(b"\x1b[1000D");
    assert_eq!(cursor(&t), (0, 0));
}

// Ghostty: Terminal.zig "Terminal: cursorLeft reverse wrap on first row".
#[test]
fn cursor_left_reverse_wrap_on_first_row() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?45h");
    tb(&mut t, 3, 0);
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[1000D");
    assert_eq!(cursor(&t), (0, 0));
}

// Reverse wrap needs autowrap: with it off, CUB stops at the left edge.
#[test]
fn reverse_wrap_needs_wraparound() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?45h\x1b[?1045h\x1b[?7l");
    t.feed(b"ABCDE\r\n1");
    t.feed(b"\x1b[3D");
    assert_eq!(cursor(&t), (0, 1));
}

// Ghostty: Terminal.zig "Terminal: tabClear single".
#[test]
fn tab_clear_single() {
    let mut t = term(30, 5);
    clear_dirty(&mut t);
    t.feed(b"\t");
    t.feed(b"\x1b[g");
    assert!(!is_dirty(&t.take_damage(), 0));
    pos(&mut t, 1, 1);
    t.feed(b"\t");
    assert_eq!(cursor(&t).0, 16);
}

// Ghostty: Terminal.zig "Terminal: tabClear all".
#[test]
fn tab_clear_all() {
    let mut t = term(30, 5);
    clear_dirty(&mut t);
    t.feed(b"\x1b[3g");
    assert!(!is_dirty(&t.take_damage(), 0));
    pos(&mut t, 1, 1);
    t.feed(b"\t");
    assert_eq!(cursor(&t).0, 29);
}

// Tab stop controls other than the ones Ghostty tests by name: HTS, the
// TBC forms, CTC, CHT and CBT.
#[test]
fn tab_stop_sequences() {
    let mut t = term(40, 3);
    // HTS at column 3.
    pos(&mut t, 1, 4);
    t.feed(b"\x1bH");
    pos(&mut t, 1, 1);
    t.feed(b"\t");
    assert_eq!(cursor(&t).0, 3);
    t.feed(b"\t");
    assert_eq!(cursor(&t).0, 8);
    // CHT: forward by count, a count of 0 moves nowhere, a huge count stops
    // at the right edge.
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[2I");
    assert_eq!(cursor(&t).0, 8);
    t.feed(b"\x1b[0I");
    assert_eq!(cursor(&t).0, 8);
    t.feed(b"\x1b[999I");
    assert_eq!(cursor(&t).0, 39);
    // CBT: back by count and to the left edge.
    t.feed(b"\x1b[2Z");
    assert_eq!(cursor(&t).0, 24);
    t.feed(b"\x1b[999Z");
    assert_eq!(cursor(&t).0, 0);
    // TBC 0 and CTC 2 clear the stop under the cursor; TBC 1 and others do
    // nothing.
    pos(&mut t, 1, 9);
    t.feed(b"\x1b[1g");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[2I");
    assert_eq!(cursor(&t).0, 8, "TBC 1 leaves the stops alone");
    pos(&mut t, 1, 9);
    t.feed(b"\x1b[0g");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[2I");
    assert_eq!(cursor(&t).0, 3 + 13, "the stop at 8 went; 3 stays, 16 next");
    pos(&mut t, 1, 17);
    t.feed(b"\x1b[2W");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[3I");
    assert_eq!(cursor(&t).0, 32);
    // CTC 0 sets, CTC 5 clears all, `CSI ? 5 W` restores the default stops.
    pos(&mut t, 1, 6);
    t.feed(b"\x1b[W");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[I");
    assert_eq!(cursor(&t).0, 3);
    t.feed(b"\x1b[I");
    assert_eq!(cursor(&t).0, 5);
    t.feed(b"\x1b[5W");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[I");
    assert_eq!(cursor(&t).0, 39, "no stops left");
    t.feed(b"\x1b[?5W");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[I");
    assert_eq!(cursor(&t).0, 8);
    // An unknown TBC or CTC parameter is ignored.
    t.feed(b"\x1b[7g\x1b[9W");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[I");
    assert_eq!(cursor(&t).0, 8);
}

// Resizing to another width puts the default stops back; the same width
// keeps them.
#[test]
fn resize_resets_tab_stops_when_the_width_changes() {
    let mut t = term(20, 3);
    t.feed(b"\x1b[3g");
    pos(&mut t, 1, 4);
    t.feed(b"\x1bH");
    t.resize(20, 5);
    pos(&mut t, 1, 1);
    t.feed(b"\t");
    assert_eq!(cursor(&t).0, 3, "same width: the custom stop stays");
    t.resize(30, 5);
    pos(&mut t, 1, 1);
    t.feed(b"\t");
    assert_eq!(cursor(&t).0, 8);
    t.feed(b"\t\t");
    assert_eq!(cursor(&t).0, 24);
}

// Ghostty: Terminal.zig "Terminal: print charset".
#[test]
fn print_charset() {
    let mut t = term(80, 80);
    clear_dirty(&mut t);
    // G1 should have no effect.
    t.feed(b"\x1b)0\x1b*0\x1b+0");
    // No dirty to configure charset.
    assert!(!is_dirty(&t.take_damage(), 0));

    // Basic grid writing. G0 starts as UTF-8, which has no designation
    // sequence; the second print is the one that follows `configure(G0,
    // utf8)` in Ghostty.
    t.feed(b"`");
    t.feed(b"`");
    t.feed(b"\x1b(B");
    t.feed(b"`");
    t.feed(b"\x1b(0");
    t.feed(b"`");
    assert_eq!(plain(&t), "```\u{25C6}");
    assert!(is_dirty(&t.take_damage(), 0));
}

// Ghostty: Terminal.zig "Terminal: print charset outside of ASCII".
#[test]
fn print_charset_outside_of_ascii() {
    let mut t = term(80, 80);
    clear_dirty(&mut t);
    t.feed(b"\x1b)0\x1b*0\x1b+0");
    assert!(!is_dirty(&t.take_damage(), 0));

    t.feed(b"\x1b(0");
    t.feed("`\u{1F600}".as_bytes());
    assert_eq!(plain(&t), "\u{25C6}\u{1F600}");
    assert!(is_dirty(&t.take_damage(), 0));
}

// Ghostty: Terminal.zig "Terminal: print wide codepoint in a charset prints it unmapped".
#[test]
fn print_wide_codepoint_in_a_charset_prints_it_unmapped() {
    let mut t = term(10, 2);
    t.feed(b"\x1b(0");
    t.feed("`\u{1F600}a".as_bytes());
    let d = t.dump();
    assert_eq!(d.cursor.x, 4);
    assert_eq!(d.active[0].cells[1].text, "\u{1F600}");
    assert_eq!(d.active[0].cells[1].width, 2);
    assert_eq!(plain(&t), "\u{25C6}\u{1F600}\u{2592}");
}

// Ghostty: Terminal.zig "Terminal: print invoke charset".
#[test]
fn print_invoke_charset() {
    let mut t = term(80, 80);
    t.feed(b"\x1b)0");
    t.feed(b"`");

    // Invoking the charset does not mark anything dirty on its own.
    clear_dirty(&mut t);
    t.feed(b"\x0e");
    assert!(!is_dirty(&t.take_damage(), 0));
    t.feed(b"`");
    assert!(is_dirty(&t.take_damage(), 0));
    t.feed(b"`");
    t.feed(b"\x0f");
    t.feed(b"`");
    assert_eq!(plain(&t), "`\u{25C6}\u{25C6}`");
}

// Ghostty: Terminal.zig "Terminal: print invoke charset single".
// Dropped: Ghostty single-shifts G1, which no byte sequence can express;
// G2 via SS2 is used instead.
#[test]
fn print_invoke_charset_single() {
    let mut t = term(80, 80);
    t.feed(b"\x1b)0");
    t.feed(b"`");
    // SS2 and SS3 shift the next character only; G1 has no single shift
    // sequence, so use SS2 with G2 designated the same way.
    t.feed(b"\x1b*0\x1bN");
    t.feed(b"`");
    t.feed(b"`");
    assert_eq!(plain(&t), "`\u{25C6}`");
}

// SS3, LS2 and LS3 invoke the other slots.
#[test]
fn charset_slots_g2_and_g3() {
    let mut t = term(20, 3);
    t.feed(b"\x1b+0\x1bO`q`");
    assert_eq!(plain(&t), "\u{25C6}q`");
    let mut t = term(20, 3);
    t.feed(b"\x1b*0\x1bn`q\x0f`");
    assert_eq!(plain(&t), "\u{25C6}\u{2500}`");
    let mut t = term(20, 3);
    t.feed(b"\x1b+0\x1bo`q\x0f`");
    assert_eq!(plain(&t), "\u{25C6}\u{2500}`");
}

// British and ASCII designations.
#[test]
fn british_charset_prints_pound() {
    let mut t = term(10, 2);
    t.feed(b"\x1b(A#a");
    assert_eq!(plain(&t), "\u{a3}a");
    t.feed(b"\x1b(B#");
    assert_eq!(plain(&t), "\u{a3}a#");
}

// REP repeats the character as printed (before mapping) through the
// current charset.
#[test]
fn rep_uses_the_current_charset() {
    let mut t = term(10, 2);
    t.feed(b"\x1b(0q\x1b[2b");
    assert_eq!(plain(&t), "\u{2500}\u{2500}\u{2500}");
    t.feed(b"\x1b(B\x1b[2b");
    assert_eq!(plain(&t), "\u{2500}\u{2500}\u{2500}qq");
}

// A designation sequence with an unknown final or slot is ignored.
#[test]
fn unknown_designations_are_ignored() {
    let mut t = term(10, 2);
    t.feed(b"\x1b(Z`\x1b-0`\x1bB`");
    assert_eq!(plain(&t), "```");
}

// Ghostty: Terminal.zig "Terminal: insert mode with space".
#[test]
fn insert_mode_with_space() {
    let mut t = term(10, 2);
    t.feed(b"hello");
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[4h");
    t.feed(b"X");
    assert_eq!(plain(&t), "hXello");
}

// Ghostty: Terminal.zig "Terminal: insert mode doesn't wrap pushed characters".
#[test]
fn insert_mode_doesnt_wrap_pushed_characters() {
    let mut t = term(5, 2);
    t.feed(b"hello");
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[4h");
    t.feed(b"X");
    assert_eq!(plain(&t), "hXell");
}

// Ghostty: Terminal.zig "Terminal: insert mode does nothing at the end of the line".
#[test]
fn insert_mode_does_nothing_at_the_end_of_the_line() {
    let mut t = term(5, 2);
    t.feed(b"hello");
    t.feed(b"\x1b[4h");
    t.feed(b"X");
    assert_eq!(plain(&t), "hello\nX");
}

// Insert mode applies to every character of a run, and survives leaving
// and re-entering it.
#[test]
fn insert_mode_with_a_run_and_toggling() {
    let mut t = term(10, 2);
    t.feed(b"abcdef");
    pos(&mut t, 1, 2);
    t.feed(b"\x1b[4hXYZ");
    assert_eq!(plain(&t), "aXYZbcdef");
    t.feed(b"\x1b[4lQ");
    assert_eq!(plain(&t), "aXYZQcdef");
}

// Autowrap off: the cursor stays on the last column and the next
// characters overwrite it.
#[test]
fn wraparound_off_overwrites_the_last_column() {
    let mut t = term(5, 2);
    t.feed(b"\x1b[?7l");
    t.feed(b"abcdefg");
    assert_eq!(plain(&t), "abcdg");
    assert_eq!(cursor(&t), (4, 0));
    // The last column was written, so a wrap is pending when autowrap
    // comes back on.
    t.feed(b"\x1b[?7hxy");
    assert_eq!(plain(&t), "abcdg\nxy");
}

// Ghostty: Terminal.zig "Terminal: DECCOLM without DEC mode 40".
#[test]
fn deccolm_without_dec_mode_40() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?3h");
    let d = t.dump();
    assert_eq!((d.cols, d.rows), (5, 5));
    assert!(!t.modes().get(Mode::Column132));
}

// Ghostty: Terminal.zig "Terminal: DECCOLM unset".
#[test]
fn deccolm_unset() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?40h");
    t.feed(b"\x1b[?3l");
    let d = t.dump();
    assert_eq!((d.cols, d.rows), (80, 5));
}

// DECCOLM set goes to 132 columns, clears the screen and homes the cursor.
#[test]
fn deccolm_set_clears_and_homes() {
    let mut t = term(10, 4);
    t.feed(b"abc\r\ndef\x1b[?40h\x1b[?3h");
    let d = t.dump();
    assert_eq!((d.cols, d.rows), (132, 4));
    assert!(t.modes().get(Mode::Column132));
    assert_eq!(plain(&t), "");
    assert_eq!(cursor(&t), (0, 0));
}

// Ghostty: Terminal.zig "Terminal: DECCOLM preserves SGR bg".
#[test]
fn deccolm_preserves_sgr_bg() {
    let mut t = term(5, 5);
    t.feed(RED_BG);
    t.feed(b"\x1b[?40h\x1b[?3l");
    assert_red_blank(&t, 0, 0..1);
}

// Ghostty: Terminal.zig "Terminal: mode 47 alt screen plain".
#[test]
fn mode_47_alt_screen_plain() {
    let mut t = term(5, 5);
    t.feed(b"1A");

    t.feed(b"\x1b[?47h");
    assert!(alt(&t));
    assert_eq!(plain(&t), "");

    // Off center, because the cursor is copied over from the primary screen.
    t.feed(b"2B");
    assert_eq!(plain(&t), "  2B");

    t.feed(b"\x1b[?47l");
    assert!(!alt(&t));
    assert_eq!(plain(&t), "1A");

    // The alternate screen kept its content.
    t.feed(b"\x1b[?47h");
    assert!(alt(&t));
    assert_eq!(plain(&t), "  2B");
}

// Ghostty: Terminal.zig "Terminal: mode 47 copies cursor both directions".
// Dropped: the page style table count and the style's reference count have
// no counterpart; the cells show the pen instead.
#[test]
fn mode_47_copies_cursor_both_directions() {
    copies_cursor_both_directions(b"\x1b[?47h", b"\x1b[?47l");
}

// Ghostty: Terminal.zig "Terminal: mode 1047 alt screen plain".
#[test]
fn mode_1047_alt_screen_plain() {
    let mut t = term(5, 5);
    t.feed(b"1A");

    t.feed(b"\x1b[?1047h");
    assert!(alt(&t));
    assert_eq!(plain(&t), "");

    t.feed(b"2B");
    assert_eq!(plain(&t), "  2B");

    t.feed(b"\x1b[?1047l");
    assert!(!alt(&t));
    assert_eq!(plain(&t), "1A");

    // The screen was cleared on the way out.
    t.feed(b"\x1b[?1047h");
    assert!(alt(&t));
    assert_eq!(plain(&t), "");
}

// Ghostty: Terminal.zig "Terminal: mode 1047 copies cursor both directions".
// Dropped: see mode 47.
#[test]
fn mode_1047_copies_cursor_both_directions() {
    copies_cursor_both_directions(b"\x1b[?1047h", b"\x1b[?1047l");
}

fn copies_cursor_both_directions(enter: &[u8], leave: &[u8]) {
    let mut t = term(5, 5);
    // Color the cursor.
    t.feed(RED_FG);

    t.feed(enter);
    assert!(alt(&t));
    // The pen came along: the next cell takes its colour.
    t.feed(b"a");
    assert_eq!(cell_fg(&t, 0, 0), Color::Rgb(255, 0, 127));

    // A new pen on the alternate screen.
    t.feed(GREEN_FG);

    t.feed(leave);
    assert!(!alt(&t));
    // The cursor, pen included, was copied back, and sits after the "a".
    assert_eq!(cursor(&t), (1, 0));
    t.feed(b"b");
    assert_eq!(cell_fg(&t, 1, 0), Color::Rgb(0, 255, 0));
}

// Ghostty: Terminal.zig "Terminal: mode 1049 alt screen plain".
#[test]
fn mode_1049_alt_screen_plain() {
    let mut t = term(5, 5);
    t.feed(b"1A");

    t.feed(b"\x1b[?1049h");
    assert!(alt(&t));
    assert_eq!(plain(&t), "");

    t.feed(b"2B");
    assert_eq!(plain(&t), "  2B");

    t.feed(b"\x1b[?1049l");
    assert!(!alt(&t));
    assert_eq!(plain(&t), "1A");

    // The cursor was restored.
    t.feed(b"C");
    assert_eq!(plain(&t), "1AC");

    // Entering again clears the alternate screen.
    t.feed(b"\x1b[?1049h");
    assert!(alt(&t));
    assert_eq!(plain(&t), "");
}

// Mode 1049 saves the cursor again on entering from the alternate screen,
// and clears with the pen it has there.
#[test]
fn mode_1049_while_already_on_the_alternate_screen() {
    let mut t = term(5, 3);
    t.feed(b"\x1b[?1049h");
    pos(&mut t, 2, 3);
    t.feed(b"zz");
    t.feed(b"\x1b[?1049h");
    assert!(alt(&t));
    assert_eq!(plain(&t), "", "cleared again");
    // The save happened on the alternate screen, so DECRC there restores it.
    pos(&mut t, 1, 1);
    t.feed(b"\x1b8");
    assert_eq!(cursor(&t), (4, 1));
}

// Mode 1048 is DECSC and DECRC.
#[test]
fn mode_1048_saves_and_restores_the_cursor() {
    let mut t = term(10, 5);
    pos(&mut t, 3, 4);
    t.feed(b"\x1b[?1048h");
    pos(&mut t, 1, 1);
    t.feed(b"\x1b[?1048l");
    assert_eq!(cursor(&t), (3, 2));
}

// Entering and leaving the alternate screen switches `alt_screen` and keeps
// the primary grid.
#[test]
fn alt_screen_flag_and_primary_grid() {
    let mut t = term(8, 3);
    t.feed(b"abc");
    for (enter, leave) in [("47", "47"), ("1047", "1047"), ("1049", "1049")] {
        let before = t.dump();
        t.feed(format!("\x1b[?{enter}h").as_bytes());
        assert!(alt(&t));
        t.feed(b"\x1b[2J\x1b[Hxyz\r\nxyz\r\nxyz\r\nxyz\r\nxyz");
        t.feed(format!("\x1b[?{leave}l").as_bytes());
        assert!(!alt(&t));
        let mut after = t.dump();
        // 47 and 1047 copy the alternate cursor back; the grid is what stays.
        if enter != "1049" {
            after.cursor = before.cursor;
        }
        assert_eq!(after, before, "mode {enter}");
    }
}

// Leaving a screen that is already the active one does nothing.
#[test]
fn switching_to_the_active_screen_is_a_no_op() {
    let mut t = term(8, 3);
    t.feed(b"abc\x1b[?47l\x1b[?1047l");
    assert!(!alt(&t));
    assert_eq!(plain(&t), "abc");
    t.feed(b"\x1b[?47hxy\x1b[?47h");
    assert!(alt(&t));
    assert_eq!(plain(&t), "   xy");
}

// Task 7 spec: output on the alternate screen never reaches scrollback, and
// leaving restores the primary grid exactly.
#[test]
fn alt_screen_has_no_scrollback() {
    let mut t = term(6, 4);
    // Give the primary screen some scrollback.
    for i in 0..9 {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
    t.feed(b"prompt$ ");
    let before = t.dump();
    assert!(!before.scrollback.is_empty());

    t.feed(b"\x1b[?1049h");
    assert!(alt(&t));
    // Plenty of output: the screen scrolls many times, with and without a
    // region and with SU and IND.
    for i in 0..30 {
        t.feed(format!("alt {i}\r\n").as_bytes());
    }
    t.feed(b"\x1b[2;3r\x1b[3;1H");
    for _ in 0..5 {
        t.feed(b"\n");
    }
    t.feed(b"\x1b[r\x1b[4;1H");
    for _ in 0..5 {
        t.feed(b"\x1bD");
    }
    t.feed(b"\x1b[5S\x1b[2J\x1b[3J\x1b[22J");
    t.feed(b"more\r\nmore\r\nmore\r\nmore\r\nmore\r\n");
    let d = t.dump();
    assert!(d.alt_screen);
    assert!(d.scrollback.is_empty(), "alternate screen scrollback");

    t.feed(b"\x1b[?1049l");
    assert_eq!(t.dump(), before, "the primary screen is exactly as it was");
}

// Task 7 carried item: the saved cursor belongs to the screen.
#[test]
fn primary_and_alternate_keep_separate_saved_cursors() {
    let mut t = term(10, 5);
    // DECSC on the primary screen: cursor at (2, 1), bold pen.
    pos(&mut t, 2, 3);
    t.feed(b"\x1b[1m\x1b7\x1b[0m");
    // Switch (47: no save of its own) and DECRC there: the alternate screen
    // has nothing saved, so it restores the defaults.
    t.feed(b"\x1b[?47h");
    assert_eq!(cursor(&t), (2, 1), "47 copies the cursor");
    t.feed(b"\x1b8");
    assert_eq!(cursor(&t), (0, 0));
    t.feed(b"a");
    assert!(!t.dump().active[0].cells[0]
        .style
        .flags
        .contains(StyleFlags::BOLD));
    // Save a different cursor on the alternate screen.
    pos(&mut t, 4, 5);
    t.feed(b"\x1b7");
    // Back on the primary screen DECRC restores the primary's own.
    t.feed(b"\x1b[?47l");
    t.feed(b"\x1b8");
    assert_eq!(cursor(&t), (2, 1));
    t.feed(b"b");
    assert!(t.dump().active[1].cells[2]
        .style
        .flags
        .contains(StyleFlags::BOLD));
    // And the alternate screen still has its own.
    t.feed(b"\x1b[?47h\x1b8");
    assert_eq!(cursor(&t), (4, 3));
}

// Protection mode is per screen too.
#[test]
fn protected_mode_belongs_to_the_screen() {
    let mut t = term(5, 2);
    // ISO protection on the primary screen.
    t.feed(b"\x1bVAB\x1bW");
    t.feed(b"\x1b[?47h");
    // The alternate screen never saw SPA: ED erases everything it holds.
    t.feed(b"xy\x1b[H\x1b[2J");
    assert_eq!(plain(&t), "");
    t.feed(b"\x1b[?47l");
    // Back on the primary, the ISO mode is still the last one set.
    t.feed(b"\x1b[H\x1b[2J");
    assert_eq!(plain(&t), "AB");
}

// Resizing resizes both screens.
#[test]
fn resize_applies_to_both_screens() {
    let mut t = term(6, 3);
    t.feed(b"abc\x1b[?1049h");
    t.feed(b"alt");
    t.resize(8, 5);
    let d = t.dump();
    assert_eq!((d.cols, d.rows), (8, 5));
    assert!(d.alt_screen);
    assert!(d.scrollback.is_empty());
    assert_eq!(plain(&t), "   alt");
    t.feed(b"\x1b[?1049l");
    let d = t.dump();
    assert_eq!((d.cols, d.rows), (8, 5));
    assert_eq!(d.active.len(), 5);
    assert_eq!(plain(&t), "abc");
}

// Shrinking the alternate screen drops rows; it has nowhere to keep them.
#[test]
fn shrinking_the_alternate_screen_keeps_no_scrollback() {
    let mut t = term(4, 5);
    t.feed(b"\x1b[?1049h1\r\n2\r\n3\r\n4\r\n5");
    t.resize(4, 2);
    let d = t.dump();
    assert!(d.scrollback.is_empty());
    assert_eq!(plain(&t), "4\n5");
}

// DECSCUSR: every Ps, the default, and an invalid one.
#[test]
fn decscusr_sets_shape_and_blink() {
    let mut t = term(10, 3);
    let c = t.cursor();
    assert_eq!(
        (c.style, c.blinking, c.visible),
        (CursorStyle::Block, false, true)
    );
    for (ps, style, blinking) in [
        ("1", CursorStyle::Block, true),
        ("2", CursorStyle::Block, false),
        ("3", CursorStyle::Underline, true),
        ("4", CursorStyle::Underline, false),
        ("5", CursorStyle::Bar, true),
        ("6", CursorStyle::Bar, false),
        ("0", CursorStyle::Block, false),
    ] {
        t.feed(b"\x1b[5 q");
        t.feed(format!("\x1b[{ps} q").as_bytes());
        let c = t.cursor();
        assert_eq!((c.style, c.blinking), (style, blinking), "Ps {ps}");
    }
    // No parameter is the default.
    t.feed(b"\x1b[5 q\x1b[ q");
    let c = t.cursor();
    assert_eq!((c.style, c.blinking), (CursorStyle::Block, false));
    // An invalid value or too many parameters change nothing.
    t.feed(b"\x1b[5 q\x1b[7 q\x1b[1;2 q");
    let c = t.cursor();
    assert_eq!((c.style, c.blinking), (CursorStyle::Bar, true));
    // Without the space it is DECSCA, not DECSCUSR.
    t.feed(b"\x1b[2q");
    let c = t.cursor();
    assert_eq!((c.style, c.blinking), (CursorStyle::Bar, true));
}

// The blink is mode 12, and visibility mode 25.
#[test]
fn cursor_blink_and_visibility_are_modes() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[?12h");
    assert!(t.cursor().blinking);
    t.feed(b"\x1b[2 q");
    assert!(!t.modes().get(Mode::CursorBlinking));
    t.feed(b"\x1b[?25l");
    assert!(!t.cursor().visible);
    t.feed(b"\x1b[?25h");
    assert!(t.cursor().visible);
}

// The cursor shape belongs to the screen and is copied with the cursor.
#[test]
fn cursor_shape_follows_the_cursor_between_screens() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[5 q");
    t.feed(b"\x1b[?1049h");
    assert_eq!(t.cursor().style, CursorStyle::Bar, "copied on entering");
    t.feed(b"\x1b[3 q");
    t.feed(b"\x1b[?1049l");
    assert_eq!(
        t.cursor().style,
        CursorStyle::Bar,
        "1049 restores the primary cursor on leaving"
    );
}

// ESC = and ESC > are application keypad mode.
#[test]
fn keypad_mode_sequences() {
    let mut t = term(10, 3);
    t.feed(b"\x1b=");
    assert!(t.modes().get(Mode::KeypadKeys));
    t.feed(b"\x1b>");
    assert!(!t.modes().get(Mode::KeypadKeys));
}

// Ghostty: Terminal.zig "Terminal: softReset modes".
#[test]
fn soft_reset_modes() {
    let mut t = term(10, 10);
    t.feed(b"\x1b[4h"); // insert
    t.feed(b"\x1b[?6h"); // origin
    t.feed(b"\x1b[?7l"); // wraparound
    t.feed(b"\x1b[?45h"); // reverse wrap
    t.feed(b"\x1b[?25l"); // cursor visible
    t.feed(b"\x1b[?1h"); // cursor keys
    t.feed(b"\x1b="); // keypad keys
    t.feed(b"\x1b[?2004h"); // bracketed paste
    t.feed(b"\x1b[!p");

    assert!(!t.modes().get(Mode::Insert));
    assert!(!t.modes().get(Mode::Origin));
    assert!(t.modes().get(Mode::Wraparound));
    assert!(!t.modes().get(Mode::ReverseWrap));
    assert!(t.modes().get(Mode::CursorVisible));
    assert!(!t.modes().get(Mode::CursorKeys));
    assert!(!t.modes().get(Mode::KeypadKeys));

    // Modes DECSTR doesn't cover are left alone.
    assert!(t.modes().get(Mode::BracketedPaste));
}

// Ghostty: Terminal.zig "Terminal: softReset keeps the cursor and screen".
#[test]
fn soft_reset_keeps_the_cursor_and_screen() {
    let mut t = term(10, 10);
    t.feed(b"hello");
    pos(&mut t, 6, 5);
    t.feed(b"\x1b[!p");

    assert_eq!(cursor(&t), (4, 5));
    assert_eq!(plain(&t), "hello");
}

// Ghostty: Terminal.zig "Terminal: softReset ends ISO protection for erase".
#[test]
fn soft_reset_ends_iso_protection_for_erase() {
    let mut t = term(10, 10);
    t.feed(b"\x1bV");
    t.feed(b"A");
    t.feed(b"\x1bW");
    t.feed(b"\x1b[!p");
    t.feed(b"\x1b[2J");
    assert_eq!(plain(&t), "");
}

// DECSTR takes no parameters.
#[test]
fn soft_reset_with_parameters_is_ignored() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[4h\x1b[1!p");
    assert!(t.modes().get(Mode::Insert));
}

// Soft reset puts the cursor style back to the default.
#[test]
fn soft_reset_resets_the_cursor_style() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[5 q\x1b[!p");
    let c = t.cursor();
    assert_eq!((c.style, c.blinking), (CursorStyle::Block, false));
}

// Ghostty: Terminal.zig "Terminal: fullReset origin mode" (the cursor part;
// the test sets origin mode without homing, which only a direct mode write
// can do and so is in src/terminal/mode_tests.rs).
#[test]
fn full_reset_homes_the_cursor_and_clears_modes() {
    let mut t = term(10, 10);
    t.feed(b"\x1b[?6h\x1b[?1h\x1b[?2004h\x1b[?25l");
    pos(&mut t, 3, 5);
    t.feed(b"\x1bc");
    assert_eq!(cursor(&t), (0, 0));
    assert!(!t.modes().get(Mode::Origin));
    assert!(!t.modes().get(Mode::CursorKeys));
    assert!(!t.modes().get(Mode::BracketedPaste));
    assert!(t.cursor().visible);
}

// RIS: content, scrollback, the alternate screen, tab stops, the cursor
// style, margins and the pen all go.
#[test]
fn full_reset_resets_everything() {
    let mut t = term(10, 3);
    for i in 0..6 {
        t.feed(format!("row {i}\r\n").as_bytes());
    }
    t.feed(b"\x1b[3g\x1b[?1049h");
    t.feed(b"alt");
    t.feed(b"\x1b[5 q\x1b[2;3r\x1b[1;31m\x1b(0\x1b7");
    t.feed(b"\x1bc");
    let d = t.dump();
    assert!(!d.alt_screen);
    assert!(d.scrollback.is_empty());
    assert_eq!(plain(&t), "");
    assert_eq!(cursor(&t), (0, 0));
    let c = t.cursor();
    assert_eq!((c.style, c.blinking), (CursorStyle::Block, false));
    // Default tab stops are back.
    t.feed(b"\t");
    assert_eq!(cursor(&t).0, 8);
    // The pen, charset, margins and saved cursor are gone.
    t.feed(b"`\x1b8");
    assert_eq!(plain(&t), "        `");
    assert_eq!(
        t.dump().active[0].cells[8].style,
        kimbo_vt::storage::cell::Style::default()
    );
    assert_eq!(cursor(&t), (0, 0), "nothing saved: DECRC homes");
    t.feed(b"\x1b[3;1H");
    t.feed(b"\n\n\n");
    assert_eq!(
        t.dump().scrollback.len(),
        3,
        "no margins: every line feed scrolled the screen into scrollback"
    );
    // The alternate screen was dropped: entering it again starts blank.
    t.feed(b"\x1b[?47h");
    assert_eq!(plain(&t), "");
}

// Ghostty: Terminal.zig "Terminal: fullReset with a non-empty pen".
#[test]
fn full_reset_with_a_non_empty_pen() {
    let mut t = term(80, 80);
    t.feed(b"\x1b[38;2;255;0;127m\x1b[48;2;255;0;127m");
    // Ghostty sets the cursor's semantic content to input directly.
    t.feed(b"\x1b]133;B\x07");
    assert_eq!(
        t.cursor_semantic_content(),
        kimbo_vt::storage::cell::SemanticContent::Input
    );
    t.feed(b"\x1bc");
    assert_eq!(
        t.cursor_semantic_content(),
        kimbo_vt::storage::cell::SemanticContent::Output
    );
    t.feed(b"x");
    assert_eq!(
        t.dump().active[0].cells[0].style,
        kimbo_vt::storage::cell::Style::default()
    );
}

// Ghostty: Terminal.zig "Terminal: fullReset with a non-empty saved cursor".
#[test]
fn full_reset_with_a_non_empty_saved_cursor() {
    let mut t = term(80, 80);
    t.feed(b"\x1b[38;2;255;0;127m\x1b[48;2;255;0;127m");
    t.feed(b"\x1b7");
    t.feed(b"\x1bc");
    t.feed(b"x");
    assert_eq!(
        t.dump().active[0].cells[0].style,
        kimbo_vt::storage::cell::Style::default()
    );
    t.feed(b"\x1b8y");
    assert_eq!(
        t.dump().active[0].cells[0].style,
        kimbo_vt::storage::cell::Style::default()
    );
}

// DECSC and DECRC save and restore the charsets (see also
// src/terminal/mode_tests.rs for the slot state itself).
#[test]
fn decsc_saves_the_charset() {
    let mut t = term(10, 2);
    t.feed(b"\x1b(0\x1b7");
    t.feed(b"\x1b(B`");
    assert_eq!(plain(&t), "`");
    // DECRC goes back to column 0 and to G0 being DEC special graphics.
    t.feed(b"\x1b8`");
    assert_eq!(plain(&t), "\u{25C6}");
}

// A pending single shift is part of the saved state.
#[test]
fn decsc_saves_a_pending_single_shift() {
    let mut t = term(10, 2);
    t.feed(b"\x1b*0\x1bN\x1b7");
    t.feed(b"``");
    assert_eq!(plain(&t), "\u{25C6}`");
    t.feed(b"\x1b8`");
    // Restored to the shift being pending: the character at the restored
    // cursor is mapped again.
    assert_eq!(plain(&t), "\u{25C6}`");
}

// The charsets come along when the screens switch.
#[test]
fn charsets_come_along_to_the_other_screen() {
    let mut t = term(10, 2);
    t.feed(b"\x1b(0\x1b[?47h`");
    assert_eq!(plain(&t), "\u{25C6}");
    t.feed(b"\x1b(B\x1b[?47l`");
    assert_eq!(plain(&t), " `", "ASCII came back with the cursor");
}

// Ghostty: Terminal.zig "Terminal: alt screen scroll up recycled row has
// default metadata" is in src/terminal/mode_tests.rs: it marks a row.
