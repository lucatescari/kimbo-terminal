// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Tests of modes, screens, resets and character sets that look at state
//! the public API does not show: the pending wrap, the scrolling region,
//! the charset slots, the saved cursor and the print path flag. The rest
//! are in `tests/ghostty_terminal_modes.rs`.

use super::charsets::{Charset, CharsetState, Slot};
use super::*;
use crate::storage::cell::{Style, StyleFlags};
use crate::storage::row::PromptKind;

fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(cols, rows, Config::default())
}

fn plain(t: &Terminal) -> String {
    t.dump().plain_text()
}

fn pos(t: &mut Terminal, row: u16, col: u16) {
    t.feed(format!("\x1b[{row};{col}H").as_bytes());
}

fn pending(t: &Terminal) -> bool {
    t.core.screen.cursor.pending_wrap
}

fn xy(t: &Terminal) -> (u16, u16) {
    (t.core.screen.cursor.x, t.core.screen.cursor.y)
}

fn bold(t: &Terminal) -> bool {
    t.core.screen.cursor.style.flags.contains(StyleFlags::BOLD)
}

// Ghostty: Terminal.zig "Terminal: setCursorPos (original test)".
#[test]
fn set_cursor_pos_original_test() {
    let mut t = term(80, 80);
    assert_eq!(xy(&t), (0, 0));

    // Setting it to 0 should keep it zero (1 based).
    pos(&mut t, 0, 0);
    assert_eq!(xy(&t), (0, 0));

    // Should clamp to size.
    pos(&mut t, 81, 81);
    assert_eq!(xy(&t), (79, 79));

    // Should reset pending wrap.
    pos(&mut t, 0, 80);
    t.feed(b"c");
    assert!(pending(&t));
    pos(&mut t, 0, 80);
    assert!(!pending(&t));

    // Origin mode.
    t.feed(b"\x1b[?6h");

    // No change without a scroll region.
    pos(&mut t, 81, 81);
    assert_eq!(xy(&t), (79, 79));

    // Set the scroll region.
    t.feed(b"\x1b[10;80r");
    pos(&mut t, 0, 0);
    assert_eq!(xy(&t), (0, 9));

    pos(&mut t, 1, 1);
    assert_eq!(xy(&t), (0, 9));

    pos(&mut t, 100, 0);
    assert_eq!(xy(&t), (0, 79));

    t.feed(b"\x1b[10;11r");
    pos(&mut t, 2, 0);
    assert_eq!(xy(&t), (0, 10));
}

// Ghostty: Terminal.zig "Terminal: cursorLeft reverse wrap with pending wrap state".
#[test]
fn cursor_left_reverse_wrap_with_pending_wrap_state() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?45h");
    t.feed(b"ABCDE");
    assert!(pending(&t));
    t.feed(b"\x1b[D");
    assert!(!pending(&t));
    t.feed(b"X");
    assert_eq!(plain(&t), "ABCDX");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft reverse wrap with pending wrap above top margin".
#[test]
fn cursor_left_reverse_wrap_with_pending_wrap_above_top_margin() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?45h");
    t.feed(b"\x1b[?69h\x1b[1;2s");
    t.feed(b"AB");
    t.feed(b"\x1b7");

    // Restore pending wrap at the left margin, above the top margin.
    t.feed(b"\x1b[2;5s");
    t.feed(b"\x1b[3;5r");
    t.feed(b"\x1b8");
    assert!(pending(&t));

    t.feed(b"\x1b[D");
    assert!(!pending(&t));
    assert_eq!(xy(&t), (1, 0));
    t.feed(b"X");
    assert_eq!(plain(&t), "AX");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft reverse wrap extended with pending wrap state".
#[test]
fn cursor_left_reverse_wrap_extended_with_pending_wrap_state() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?1045h");
    t.feed(b"ABCDE");
    assert!(pending(&t));
    t.feed(b"\x1b[D");
    assert!(!pending(&t));
    t.feed(b"X");
    assert_eq!(plain(&t), "ABCDX");
}

// Ghostty: Terminal.zig "Terminal: cursorLeft reverse wrap".
#[test]
fn cursor_left_reverse_wrap() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?7h\x1b[?45h");
    t.feed(b"ABCDE1");
    t.feed(b"\x1b[2D");
    t.feed(b"X");
    assert!(pending(&t));
    assert_eq!(plain(&t), "ABCDX\n1");
}

// Ghostty: Terminal.zig "Terminal: saveCursor".
#[test]
fn save_cursor() {
    let mut t = term(3, 3);
    t.feed(b"\x1b[1m");
    // GR becomes G3 (LS3R).
    t.feed(b"\x1b|");
    assert_eq!(t.core.screen.charset.gr, Slot::G3);
    t.feed(b"\x1b[?6h");
    t.feed(b"\x1b7");
    // LS2R, SGR 0 and origin off.
    t.feed(b"\x1b}");
    t.feed(b"\x1b[0m");
    t.feed(b"\x1b[?6l");
    t.feed(b"\x1b8");
    assert!(bold(&t));
    assert_eq!(t.core.screen.charset.gr, Slot::G3);
    assert!(t.modes().get(Mode::Origin));
}

// DECSC saves every part of the charset state, DECRC puts it back, and
// the print path follows.
#[test]
fn decsc_saves_all_charset_state() {
    let mut t = term(10, 3);
    t.feed(b"\x1b(0\x1b)A\x1b*B\x1b+0");
    t.feed(b"\x0e"); // GL = G1
    t.feed(b"\x1b|"); // GR = G3
    t.feed(b"\x1bN"); // single shift G2
    let saved: CharsetState = t.core.screen.charset;
    assert_eq!(saved.get(Slot::G0), Charset::DecSpecial);
    assert_eq!(saved.get(Slot::G1), Charset::British);
    assert_eq!(saved.get(Slot::G2), Charset::Ascii);
    assert_eq!(saved.get(Slot::G3), Charset::DecSpecial);
    assert_eq!((saved.gl, saved.gr), (Slot::G1, Slot::G3));
    assert_eq!(saved.single_shift, Some(Slot::G2));
    t.feed(b"\x1b7");

    // Undo all of it, then restore.
    t.feed(b"\x1b(B\x1b)B\x1b+B\x0f\x1b~");
    t.core.screen.charset.single_shift = None;
    t.core.update_print_path();
    assert_ne!(t.core.screen.charset, saved);
    t.feed(b"\x1b8");
    assert_eq!(t.core.screen.charset, saved);
    assert!(!t.core.print_plain, "the single shift is pending again");
}

// Without a save, DECRC restores the default charsets.
#[test]
fn decrc_without_a_save_restores_default_charsets() {
    let mut t = term(10, 3);
    t.feed(b"\x1b(0\x0e\x1bN");
    t.feed(b"\x1b8");
    assert_eq!(t.core.screen.charset, CharsetState::default());
    assert!(t.core.print_plain);
}

// Ghostty: Terminal.zig "Terminal: DECCOLM resets pending wrap".
#[test]
fn deccolm_resets_pending_wrap() {
    let mut t = term(5, 5);
    t.feed(b"ABCDE");
    assert!(pending(&t));

    t.feed(b"\x1b[?40h");
    t.feed(b"\x1b[?3l");
    let d = t.dump();
    assert_eq!((d.cols, d.rows), (80, 5));
    assert!(!pending(&t));
}

// Ghostty: Terminal.zig "Terminal: DECCOLM resets scroll region".
#[test]
fn deccolm_resets_scroll_region() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[?69h");
    t.feed(b"\x1b[2;3r");
    t.feed(b"\x1b[3;5s");

    t.feed(b"\x1b[?40h");
    t.feed(b"\x1b[?3l");

    assert!(t.modes().get(Mode::EnableLeftAndRightMargin));
    let r = t.core.region;
    assert_eq!((r.top, r.bottom, r.left, r.right), (0, 4, 0, 79));
}

// Ghostty: Terminal.zig "Terminal: softReset margins".
#[test]
fn soft_reset_margins() {
    let mut t = term(10, 10);
    t.feed(b"\x1b[3;4r");
    t.feed(b"\x1b[?69h");
    t.feed(b"\x1b[5;6s");
    let r = t.core.region;
    assert_eq!((r.top, r.bottom, r.left, r.right), (2, 3, 4, 5));
    t.feed(b"\x1b[!p");

    assert!(!t.modes().get(Mode::EnableLeftAndRightMargin));
    let r = t.core.region;
    assert_eq!((r.top, r.bottom, r.left, r.right), (0, 9, 0, 9));
}

// Ghostty: Terminal.zig "Terminal: softReset saved cursor".
#[test]
fn soft_reset_saved_cursor() {
    let mut t = term(10, 10);
    pos(&mut t, 6, 5);
    t.feed(b"\x1b[1m");
    t.feed(b"\x1b7");
    t.feed(b"\x1b[!p");
    t.feed(b"\x1b8");

    assert_eq!(xy(&t), (0, 0));
    assert!(!bold(&t));
}

// Ghostty: Terminal.zig "Terminal: softReset pen, protection, and charsets".
#[test]
fn soft_reset_pen_protection_and_charsets() {
    let mut t = term(10, 10);
    t.feed(b"\x1b[1m");
    t.feed(b"\x1b[1\"q");
    t.feed(b"\x1b(0");
    assert!(t.core.screen.cursor.protected);
    t.feed(b"\x1b[!p");

    assert_eq!(t.core.screen.cursor.style, Style::default());
    assert!(!t.core.screen.cursor.protected);
    assert_eq!(t.core.screen.charset.get(Slot::G0), Charset::Utf8);
    assert!(t.core.print_plain);
}

// Ghostty: Terminal.zig "Terminal: fullReset origin mode".
#[test]
fn full_reset_origin_mode() {
    let mut t = term(10, 10);
    pos(&mut t, 3, 5);
    // Origin mode set without homing the cursor, as Ghostty's test does.
    t.core.modes.set(Mode::Origin, true);
    t.feed(b"\x1bc");

    // Origin mode should be reset and the cursor should be moved.
    assert_eq!(xy(&t), (0, 0));
    assert!(!t.modes().get(Mode::Origin));
}

// A full reset drops the alternate screen's own state too: its saved
// cursor, charsets and protection do not come back.
#[test]
fn full_reset_drops_the_alternate_screen() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[?47h\x1b7\x1bV\x1b(0");
    assert!(t.core.other.is_some());
    t.feed(b"\x1bc");
    assert!(t.core.other.is_none());
    assert!(!t.core.alt_active);
    t.feed(b"\x1b[?47h");
    assert!(t.core.screen.saved_cursor.is_none());
    assert_eq!(t.core.screen.protected_mode, ProtectedMode::Off);
    assert_eq!(t.core.screen.charset, CharsetState::default());
}

// Ghostty: Terminal.zig "Terminal: alt screen scroll up recycled row has
// default metadata".
#[test]
fn alt_screen_scroll_up_recycled_row_has_default_metadata() {
    let mut t = term(5, 3);
    t.feed(b"\x1b[?1049h");

    // A soft-wrapped line across rows 0 and 1 and a prompt mark on row 0.
    t.feed(b"AAAAAAA");
    t.core
        .screen
        .pages
        .active_row_mut(0)
        .set_prompt(PromptKind::Prompt);
    assert!(t
        .core
        .screen
        .pages
        .active_row_mut(0)
        .as_ref()
        .soft_wrapped());

    // Scroll up: with no scrollback, row 0 is discarded and its storage
    // recycled as the new blank bottom row.
    t.feed(b"\x1b[S");

    let row = t
        .core
        .screen
        .pages
        .row(t.core.screen.pages.scrollback_rows() + 2);
    assert!(!row.soft_wrapped());
    assert_eq!(row.meta().prompt, PromptKind::None);
}

// The print path flag follows every change to what it depends on.
#[test]
fn print_path_flag_tracks_modes_and_charsets() {
    fn expected(t: &Terminal) -> bool {
        t.core.screen.charset.single_shift.is_none()
            && t.core
                .screen
                .charset
                .get(t.core.screen.charset.gl)
                .is_unmapped()
            && !t.modes().get(Mode::Insert)
            && t.modes().get(Mode::Wraparound)
    }
    let steps: &[&[u8]] = &[
        b"\x1b[4h",
        b"\x1b[4l",
        b"\x1b[?7l",
        b"\x1b[?7h",
        b"\x1b(0",
        b"\x0e",
        b"\x1b)0",
        b"\x0e",
        b"\x0f",
        b"\x1bN",
        b"a",
        b"\x1b*A\x1bn",
        b"\x1bo",
        b"\x1b7\x1b(B\x1b8",
        b"\x1b[?47h",
        b"\x1b[?1049h\x1b(B",
        b"\x1b[?1049l",
        b"\x1b[?7r\x1b[?7s\x1b[?7l\x1b[?7r",
        b"\x1b[4h\x1b[!p",
        b"\x1b[4h\x1b[?4r",
        b"\x1b[?7l\x1bc",
        b"\x1b(0\x1b[?1048h\x1b(B\x1b[?1048l",
        b"\x1b(0\x1b[4h",
        b"\x1bc",
    ];
    let mut t = term(10, 3);
    for step in steps {
        t.feed(step);
        assert_eq!(
            t.core.print_plain,
            expected(&t),
            "after {:?}",
            String::from_utf8_lossy(step)
        );
    }
}

// What a plain-path print and a mode-path print write is the same, for the
// modes that do not change the result: the two paths agree.
#[test]
fn the_two_print_paths_agree_when_no_mode_applies() {
    let text: Vec<char> = "plain text, long enough to wrap twice over the 7 columns"
        .chars()
        .collect();
    let mut plain_path = term(7, 4);
    let mut mode_path = term(7, 4);
    // Insert mode forces the mode path; on a fresh blank row it only shifts
    // blanks and so changes nothing visible.
    mode_path.feed(b"\x1b[4h");
    assert!(!mode_path.core.print_plain);
    for &c in &text {
        plain_path.core.print(c);
        mode_path.core.print(c);
    }
    // Insert mode pushes the wrapped text apart differently only when there
    // is text to the right; here there never is.
    assert_eq!(plain_path.dump().active, mode_path.dump().active);
    assert_eq!(xy(&plain_path), xy(&mode_path));
    assert_eq!(pending(&plain_path), pending(&mode_path));
}

fn grid_state(t: &Terminal) -> (GridDump, (u16, u16), bool, Option<char>) {
    (t.dump(), xy(t), pending(t), t.core.previous_char)
}

// Ghostty: Terminal.zig "Terminal: printSlice charset batched fill".
// Dropped: the return value of `printSliceFast` and the page integrity
// check have no counterpart.
#[test]
fn print_slice_charset_batched_fill() {
    let mut t = term(5, 2);
    t.feed(b"\x1b)0\x0e"); // G1 = DEC special, GL = G1
    t.feed(b"\x1b[?2027h");

    // Background-only cells use the general fill path.
    t.feed(b"\x1b[41m\x1b[2J");

    // Require batching when reusing cells and replacing styles.
    let cps: Vec<char> = "lqqqkmqqqj".chars().collect();
    for attr in ["0", "0", "1", "1", "0"] {
        pos(&mut t, 1, 1);
        t.feed(format!("\x1b[{attr}m").as_bytes());
        t.core.print_chars(&cps);
        assert_eq!(
            plain(&t),
            "\u{250C}\u{2500}\u{2500}\u{2500}\u{2510}\n\u{2514}\u{2500}\u{2500}\u{2500}\u{2518}"
        );
        assert_eq!(t.core.previous_char, Some('j'));
        assert!(pending(&t));
        let pen = t.core.screen.cursor.style;
        for row in t.dump().active {
            for cell in row.cells {
                assert_eq!(cell.style, pen);
            }
        }
    }
}

// Ghostty: Terminal.zig "Terminal: printSlice charset matches scalar printing".
#[test]
fn print_slice_charset_matches_scalar_printing() {
    for set in [&b"\x1b(0"[..], &b"\x1b(A"[..]] {
        for grapheme_cluster in [false, true] {
            let mut scalar = term(17, 4);
            let mut batched = term(17, 4);
            for t in [&mut scalar, &mut batched] {
                t.feed(set);
                if grapheme_cluster {
                    t.feed(b"\x1b[?2027h");
                }
            }

            let bytes: Vec<char> = (0x10u32..0x100).filter_map(char::from_u32).collect();
            assert_eq!(bytes.len(), 240);
            let mixed: Vec<char> = [
                0x100,
                b'q' as u32,
                0x301,
                b'x' as u32,
                0x4E00,
                b'#' as u32,
                0xFE0F,
                0x1F600,
                b'j' as u32,
            ]
            .iter()
            .filter_map(|&c| char::from_u32(c))
            .collect();
            for cps in [&bytes, &mixed] {
                for &c in cps {
                    scalar.core.print(c);
                }
                batched.core.print_chars(cps);

                let (a, b) = (grid_state(&scalar), grid_state(&batched));
                assert!(a == b, "{}", a.0.diff(&b.0).join("\n"));
                assert_eq!(a.1, b.1);
                assert_eq!(a.2, b.2);
                assert_eq!(a.3, b.3);
            }
        }
    }
}

// Ghostty: Terminal.zig "Terminal: printSlice charset single shift and repeat".
#[test]
fn print_slice_charset_single_shift_and_repeat() {
    let mut t = term(10, 2);
    t.feed(b"\x1b(0\x1b*A");
    t.feed(b"\x1bN");
    t.core.print_chars(&['#', 'q']);
    assert_eq!(t.core.screen.charset.single_shift, None);
    t.feed(b"\x1b[2b");

    // REP uses the original byte with the current charset.
    t.feed(b"\x1b(B");
    t.feed(b"\x1b[2b");
    assert_eq!(plain(&t), "\u{a3}\u{2500}\u{2500}\u{2500}qq");
}

// The same text through the ASCII run path under a charset equals one
// character at a time.
#[test]
fn ascii_runs_follow_the_charset() {
    let text = b"abc `qx~ {|} 123 lqk";
    for setup in [
        &b"\x1b(0"[..],
        &b"\x1b(A"[..],
        &b"\x1b(B\x1b[4h"[..],
        &b"\x1b[?7l"[..],
    ] {
        let mut run = term(7, 6);
        let mut chars = term(7, 6);
        run.feed(setup);
        chars.feed(setup);
        run.core.print_ascii(text);
        for &b in text {
            chars.core.print(char::from(b));
        }
        let (a, b) = (grid_state(&run), grid_state(&chars));
        assert!(a == b, "{}", a.0.diff(&b.0).join("\n"));
    }
}

// Entering the alternate screen creates it once and keeps it.
#[test]
fn the_alternate_screen_is_created_once_and_kept() {
    let mut t = term(5, 3);
    assert!(t.core.other.is_none());
    t.feed(b"\x1b[?47h");
    assert!(t.core.other.is_some(), "the primary, parked");
    t.feed(b"x\x1b[?47l\x1b[?47h");
    assert_eq!(plain(&t), "x");
    // The primary's scrollback limit stays with the primary.
    assert_eq!(t.core.screen.pages.rows(), 3);
}

// Task 7 carried item, state level: saved cursor and protection mode live
// on the screen, so switching swaps them.
#[test]
fn saved_cursor_and_protected_mode_are_per_screen() {
    let mut t = term(5, 3);
    t.feed(b"\x1b7\x1bV");
    assert!(t.core.screen.saved_cursor.is_some());
    assert_eq!(t.core.screen.protected_mode, ProtectedMode::Iso);
    t.feed(b"\x1b[?47h");
    assert!(t.core.screen.saved_cursor.is_none());
    assert_eq!(t.core.screen.protected_mode, ProtectedMode::Off);
    t.feed(b"\x1b[?47l");
    assert!(t.core.screen.saved_cursor.is_some());
    assert_eq!(t.core.screen.protected_mode, ProtectedMode::Iso);
}

// Ghostty: Terminal.zig "Terminal: print with wraparound disabled clears pending wrap after CBT".
#[test]
fn print_with_wraparound_disabled_clears_pending_wrap_after_cbt() {
    for wrap_on_fill in [true, false] {
        let mut t = term(6, 2);
        t.core.modes.set(Mode::Wraparound, wrap_on_fill);
        t.core.update_print_path();
        t.feed(b"abcdef");
        t.core.modes.set(Mode::Wraparound, false);
        t.core.update_print_path();
        // CBT preserves pending wrap even though the cursor leaves the margin.
        t.feed(b"\x1b[Z");
        assert!(pending(&t), "wrap_on_fill {wrap_on_fill}");
        t.core.print('x');
        assert!(!pending(&t), "wrap_on_fill {wrap_on_fill}");

        t.core.modes.set(Mode::Wraparound, true);
        t.core.update_print_path();
        t.core.print('y');
        assert_eq!(xy(&t), (2, 0), "wrap_on_fill {wrap_on_fill}");
        assert_eq!(plain(&t), "xycdef", "wrap_on_fill {wrap_on_fill}");
    }
}

// Ghostty: Terminal.zig "Terminal: resize resets synchronized output".
// A resize to the same size still ends synchronized output.
#[test]
fn resize_resets_synchronized_output() {
    let mut t = term(10, 5);
    t.core.modes.set(Mode::SynchronizedOutput, true);
    t.core.resize(10, 5, None);
    assert!(!t.modes().get(Mode::SynchronizedOutput));
}

// Kimbo: the public accessor follows every way in and out of the
// alternate screen, also a full reset.
#[test]
fn alt_screen_active_follows_the_screen() {
    let mut t = term(5, 3);
    assert!(!t.alt_screen_active());
    for (enter, leave) in [
        (&b"\x1b[?47h"[..], &b"\x1b[?47l"[..]),
        (b"\x1b[?1047h", b"\x1b[?1047l"),
        (b"\x1b[?1049h", b"\x1b[?1049l"),
        (b"\x1b[?1049h", b"\x1bc"),
    ] {
        t.feed(enter);
        assert!(t.alt_screen_active());
        t.feed(leave);
        assert!(!t.alt_screen_active());
    }
}
