// Ported from Ghostty (MIT), src/terminal/stream.zig at vt-1.0.2.

//! Ghostty's `stream.zig` dispatch tests for modes, resets, erase,
//! cursor style, shift escape, insert and delete, index, save and restore,
//! and tab stops, ported to what the terminal does with each sequence.
//!
//! Ghostty's tests feed a sequence to a stream with a recording handler and
//! check which action (and value) it dispatched, or that it dispatched
//! nothing. kimbo-vt has no handler seam: each port feeds the same bytes to
//! a terminal and checks the effect of that action on the grid, the cursor
//! or the modes, and, where Ghostty expects no action, that nothing
//! changed.

mod common;

use common::*;
use kimbo_vt::{CursorStyle, Mode, Terminal};

/// Column the cursor lands on after a CR and `n` tabs.
fn tab_column(t: &mut Terminal, n: usize) -> u16 {
    t.feed(b"\r");
    for _ in 0..n {
        t.feed(b"\t");
    }
    t.cursor().x
}

// Ghostty: stream.zig "stream: dec set mode (SM) and reset mode (RM)".
#[test]
fn stream_dec_set_mode_and_reset_mode() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[?6h");
    assert!(t.modes().get(Mode::Origin));
    t.feed(b"\x1b[?6l");
    assert!(!t.modes().get(Mode::Origin));
    // An intermediate makes it another sequence: no mode is set.
    t.feed(b"\x1b[6 h");
    assert!(!t.modes().get(Mode::Origin));
}

// Ghostty: stream.zig "stream: ansi set mode (SM) and reset mode (RM)".
#[test]
fn stream_ansi_set_mode_and_reset_mode() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[4h");
    assert!(t.modes().get(Mode::Insert));
    t.feed(b"\x1b[4l");
    assert!(!t.modes().get(Mode::Insert));
    // `>` makes it another sequence: insert mode stays off.
    t.feed(b"\x1b[>5h\x1b[>4h");
    assert!(!t.modes().get(Mode::Insert));
}

// Ghostty: stream.zig "stream: ansi set mode (SM) and reset mode (RM) with unknown value".
#[test]
fn stream_ansi_set_mode_with_unknown_value() {
    // ANSI mode 6 does not exist (6 is the DEC origin mode): neither form
    // sets or resets anything.
    let ansi = [
        Mode::DisableKeyboard,
        Mode::Insert,
        Mode::SendReceiveMode,
        Mode::Linefeed,
    ];
    let mut t = term(10, 5);
    let before: Vec<bool> = ansi.iter().map(|&m| t.modes().get(m)).collect();
    t.feed(b"\x1b[6h");
    let after: Vec<bool> = ansi.iter().map(|&m| t.modes().get(m)).collect();
    assert_eq!(after, before);
    assert!(!t.modes().get(Mode::Origin));
    t.feed(b"\x1b[?6h\x1b[6l");
    assert!(t.modes().get(Mode::Origin), "ANSI 6 l does not reset DEC 6");
}

// Ghostty: stream.zig "stream: DECSTR dispatch".
#[test]
fn stream_decstr_dispatch() {
    // DECSTR (soft reset) turns insert mode off; only `CSI ! p` is DECSTR.
    for (input, resets) in [
        (&b"\x1b[!p"[..], true),
        (b"\x1b[1!p", false),
        (b"\x1b[?!p", false),
        (b"\x1b[$p", false),
    ] {
        let mut t = term(10, 5);
        t.feed(b"\x1b[4h");
        t.feed(input);
        assert_eq!(
            !t.modes().get(Mode::Insert),
            resets,
            "{}",
            input.escape_ascii()
        );
    }
}

// Ghostty: stream.zig "stream: restore mode".
#[test]
fn stream_restore_mode() {
    // `CSI ? 42 r` is XTRESTORE, not DECSTBM: no margins are set, so the
    // cursor does not go home as a margin change would send it.
    let mut t = term(10, 5);
    pos(&mut t, 3, 4);
    for &b in b"\x1b[?42r" {
        t.feed(&[b]);
    }
    assert_eq!(cursor(&t), (3, 2));
    // A real margin change does move it home.
    t.feed(b"\x1b[2;4r");
    assert_eq!(cursor(&t), (0, 0));
}

// Ghostty: stream.zig "stream: DECSCA".
#[test]
fn stream_decsca() {
    // Characters written under `CSI 1 " q` survive a selective erase
    // (DECSED); `CSI " q`, `CSI 0 " q` and `CSI 2 " q` turn protection off.
    for (on, survives) in [
        (&b"\x1b[\"q"[..], false),
        (b"\x1b[0\"q", false),
        (b"\x1b[2\"q", false),
        (b"\x1b[1\"q", true),
    ] {
        let mut t = term(10, 5);
        t.feed(b"\x1b[1\"q");
        t.feed(on);
        t.feed(b"AB\x1b[?2J");
        let want = if survives { "AB" } else { "" };
        assert_eq!(plain(&t), want, "{}", on.escape_ascii());
    }
}

// Ghostty: stream.zig "stream: DECED, DECSED".
#[test]
fn stream_deced_decsed() {
    // Each form erases its part of the display; with `?` (DECSED) a
    // protected cell (DECSCA) is kept, without it (ED) it is erased.
    let fill = |t: &mut Terminal| {
        t.feed(b"\x1b[H\x1b[2J\x1b[1\"qP\x1b[0\"q");
        t.feed(b"bc\r\nabc\r\nabc\x1b[2;2H");
    };
    for (input, want) in [
        (&b"\x1b[?J"[..], "Pbc\na\nP"),
        (b"\x1b[?0J", "Pbc\na\nP"),
        (b"\x1b[?1J", "P\n  c\nPbc"),
        (b"\x1b[?2J", "P\n\nP"),
        (b"\x1b[J", "Pbc\na"),
        (b"\x1b[0J", "Pbc\na"),
        (b"\x1b[1J", "\n  c\nabc"),
        (b"\x1b[2J", ""),
    ] {
        let mut t = term(5, 3);
        fill(&mut t);
        // The third row starts with a protected P in the DECSED cases:
        // rewrite it protected, like the first.
        if input.starts_with(b"\x1b[?") {
            t.feed(b"\x1b[3;1H\x1b[1\"qP\x1b[0\"q\x1b[2;2H");
        }
        t.feed(input);
        assert_eq!(plain(&t), want, "{}", input.escape_ascii());
    }
    // ED 3 and DECSED 3 erase the scrollback, protected or not.
    for input in [&b"\x1b[?3J"[..], b"\x1b[3J"] {
        let mut t = term(5, 3);
        t.feed(b"\x1b[1\"q");
        t.feed(b"1\r\n2\r\n3\r\n4\r\n5");
        assert_eq!(t.dump().scrollback.len(), 2);
        t.feed(input);
        assert_eq!(t.dump().scrollback.len(), 0, "{}", input.escape_ascii());
        assert_eq!(plain(&t), "3\n4\n5");
    }
    // `CSI > 0 J` is another sequence: nothing is erased.
    let mut t = term(5, 3);
    t.feed(b"abc\x1b[1;1H\x1b[>0J");
    assert_eq!(plain(&t), "abc");
}

// Ghostty: stream.zig "stream: DECEL, DECSEL".
#[test]
fn stream_decel_decsel() {
    // Each form erases its part of the line from the cursor on `c`; with
    // `?` (DECSEL) the protected `P` stays.
    for (input, want) in [
        (&b"\x1b[?K"[..], "aP"),
        (b"\x1b[?0K", "aP"),
        (b"\x1b[?1K", " P de"),
        (b"\x1b[?2K", " P"),
        (b"\x1b[K", "aP"),
        (b"\x1b[0K", "aP"),
        (b"\x1b[1K", "   de"),
        (b"\x1b[2K", ""),
    ] {
        let mut t = term(5, 3);
        t.feed(b"a\x1b[1\"qP\x1b[0\"qcde\x1b[1;3H");
        t.feed(input);
        assert_eq!(plain(&t), want, "{}", input.escape_ascii());
    }
    // `CSI < 1 K` is another sequence: nothing is erased.
    let mut t = term(5, 3);
    t.feed(b"abcde\x1b[1;1H\x1b[<1K");
    assert_eq!(plain(&t), "abcde");
}

// Ghostty: stream.zig "stream: DECSCUSR".
#[test]
fn stream_decscusr() {
    let mut t = term(10, 5);
    let style = |t: &Terminal| (t.cursor().style, t.modes().get(Mode::CursorBlinking));
    t.feed(b"\x1b[6 q");
    assert_eq!(style(&t), (CursorStyle::Bar, false));
    // No parameter: the default style.
    t.feed(b"\x1b[ q");
    assert_eq!(style(&t), (CursorStyle::Block, false));
    t.feed(b"\x1b[1 q");
    assert_eq!(style(&t), (CursorStyle::Block, true));
    // `?` makes it another sequence: the style stays.
    t.feed(b"\x1b[?0 q");
    assert_eq!(style(&t), (CursorStyle::Block, true));
}

// Ghostty: stream.zig "stream: DECSCUSR without space".
#[test]
fn stream_decscusr_without_space() {
    // Without the space these are not DECSCUSR: the style does not change.
    let mut t = term(10, 5);
    t.feed(b"\x1b[6 q");
    t.feed(b"\x1b[q");
    assert_eq!(t.cursor().style, CursorStyle::Bar);
    t.feed(b"\x1b[1q");
    assert_eq!(t.cursor().style, CursorStyle::Bar);
}

// Ghostty: stream.zig "stream: XTSHIFTESCAPE".
#[test]
fn stream_xtshiftescape() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[>2s");
    assert_eq!(t.mouse_shift_capture(), None);
    t.feed(b"\x1b[>s");
    assert_eq!(t.mouse_shift_capture(), Some(false));
    t.feed(b"\x1b[>0s");
    assert_eq!(t.mouse_shift_capture(), Some(false));
    t.feed(b"\x1b[>1s");
    assert_eq!(t.mouse_shift_capture(), Some(true));
    // Another sequence: the setting stays.
    t.feed(b"\x1b[1 s");
    assert_eq!(t.mouse_shift_capture(), Some(true));
}

// Ghostty: stream.zig "stream: insert characters".
#[test]
fn stream_insert_characters() {
    let mut t = term(10, 5);
    t.feed(b"abc\x1b[1;1H\x1b[2@");
    assert_eq!(plain(&t), "  abc");
    // `?` makes it another sequence: nothing is inserted.
    t.feed(b"\x1b[?2@");
    assert_eq!(plain(&t), "  abc");
}

// Ghostty: stream.zig "stream: insert characters explicit zero clamps to 1".
#[test]
fn stream_insert_characters_explicit_zero_clamps_to_1() {
    let mut t = term(10, 5);
    t.feed(b"abc\x1b[1;1H\x1b[0@");
    assert_eq!(plain(&t), " abc");
}

// Ghostty: stream.zig "stream: DECIC and DECDC".
#[test]
fn stream_decic_and_decdc() {
    let mut t = term(10, 2);
    t.feed(b"abcdef\r\nabcdef\x1b[1;2H");
    // DECIC with no parameter inserts one column, with 3 three.
    t.feed(b"\x1b['}");
    assert_eq!(plain(&t), "a bcdef\na bcdef");
    t.feed(b"\x1b[3'}");
    assert_eq!(plain(&t), "a    bcdef\na    bcdef");
    // DECDC with 0 deletes one column, with 5 five.
    t.feed(b"\x1b[0'~");
    assert_eq!(plain(&t), "a   bcdef\na   bcdef");
    t.feed(b"\x1b[5'~");
    assert_eq!(plain(&t), "adef\nadef");

    // Without the intermediate these are other sequences, with no column
    // insert or delete.
    let mut t = term(10, 2);
    t.feed(b"abcdef\x1b[1;2H\x1b[3}\x1b[3~");
    assert_eq!(plain(&t), "abcdef");
}

// Ghostty: stream.zig "stream: DECBI and DECFI".
#[test]
fn stream_decbi_and_decfi() {
    // DECBI (ESC 6) moves the cursor left once, DECFI (ESC 9) right twice.
    let mut t = term(10, 2);
    pos(&mut t, 1, 5);
    t.feed(b"\x1b6");
    assert_eq!(cursor(&t), (3, 0));
    t.feed(b"\x1b9\x1b9");
    assert_eq!(cursor(&t), (5, 0));
}

// Ghostty: stream.zig "stream: SCOSC".
#[test]
fn stream_scosc() {
    // With left and right margin mode off, `CSI s` saves the cursor (it is
    // not DECSLRM): a later restore comes back to it.
    let mut t = term(10, 5);
    pos(&mut t, 2, 3);
    t.feed(b"\x1b[s");
    pos(&mut t, 5, 9);
    t.feed(b"\x1b8");
    assert_eq!(cursor(&t), (2, 1));
}

// Ghostty: stream.zig "stream: SCORC".
#[test]
fn stream_scorc() {
    // `CSI u` restores the cursor.
    let mut t = term(10, 5);
    pos(&mut t, 2, 3);
    t.feed(b"\x1b7");
    pos(&mut t, 5, 9);
    t.feed(b"\x1b[u");
    assert_eq!(cursor(&t), (2, 1));
}

// Ghostty: stream.zig "stream CSI W clear tab stops".
#[test]
fn stream_csi_w_clear_tab_stops() {
    let mut t = term(30, 2);
    // `CSI 2 W` clears the stop at column 8: the first tab goes to 16.
    pos(&mut t, 1, 9);
    t.feed(b"\x1b[2W");
    assert_eq!(tab_column(&mut t, 1), 16);
    // `CSI 5 W` clears every stop: a tab goes to the right edge.
    t.feed(b"\x1b[5W");
    assert_eq!(tab_column(&mut t, 1), 29);
}

// Ghostty: stream.zig "stream CSI W tab set".
#[test]
fn stream_csi_w_tab_set() {
    let mut t = term(30, 2);
    t.feed(b"\x1b[3g");
    // `CSI W` and `CSI 0 W` set a stop under the cursor.
    pos(&mut t, 1, 4);
    t.feed(b"\x1b[W");
    pos(&mut t, 1, 7);
    t.feed(b"\x1b[0W");
    assert_eq!(tab_column(&mut t, 1), 3);
    assert_eq!(tab_column(&mut t, 2), 6);
    // `CSI > W` and `CSI 99 W` set nothing.
    pos(&mut t, 1, 11);
    t.feed(b"\x1b[>W\x1b[99W");
    assert_eq!(tab_column(&mut t, 3), 29);
}

// Ghostty: stream.zig "stream CSI ? W reset tab stops".
#[test]
fn stream_csi_question_w_reset_tab_stops() {
    let mut t = term(30, 2);
    t.feed(b"\x1b[3g");
    // `CSI ? 2 W` and `CSI ? 1;2;3 W` do nothing; `CSI ? 5 W` restores
    // the stops every eight columns.
    t.feed(b"\x1b[?2W");
    assert_eq!(tab_column(&mut t, 1), 29);
    t.feed(b"\x1b[?1;2;3W");
    assert_eq!(tab_column(&mut t, 1), 29);
    t.feed(b"\x1b[?5W");
    assert_eq!(tab_column(&mut t, 1), 8);
    assert_eq!(tab_column(&mut t, 2), 16);
}

// Ghostty: stream.zig "stream: tab clear with no param clears the current stop".
#[test]
fn stream_tab_clear_with_no_param_clears_the_current_stop() {
    let mut t = term(40, 2);
    pos(&mut t, 1, 9);
    t.feed(b"\x1b[g");
    assert_eq!(tab_column(&mut t, 1), 16);
    pos(&mut t, 1, 17);
    t.feed(b"\x1b[0g");
    assert_eq!(tab_column(&mut t, 1), 24);
    t.feed(b"\x1b[3g");
    assert_eq!(tab_column(&mut t, 1), 39);
}

// Ghostty: stream.zig "stream: tab clear with overflowing param".
#[test]
fn stream_tab_clear_with_overflowing_param() {
    // A parameter that saturates is no tab clear (and no panic): the stops
    // stay, and the SGR after it still applies.
    let mut t = term(40, 2);
    t.feed(b"\x1b[388888888888888888888888888888888888g\x1b[0m");
    assert_eq!(tab_column(&mut t, 1), 8);
    assert_eq!(tab_column(&mut t, 2), 16);
}
