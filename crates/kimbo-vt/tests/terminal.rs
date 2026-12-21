//! Terminal behaviour beyond the ported Ghostty tests: the parser contracts
//! the stream dispatch must honour, SGR, events, resize and clamping.

use kimbo_vt::{Color, Style, StyleFlags, Underline};
use kimbo_vt::{Config, Event, Terminal};

fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(cols, rows, Config::default())
}

fn plain(t: &Terminal) -> String {
    t.dump().plain_text()
}

fn fed(cols: u16, rows: u16, bytes: &[u8]) -> Terminal {
    let mut t = term(cols, rows);
    t.feed(bytes);
    t
}

/// The style of the first cell after feeding `sgr` then `X`.
fn sgr(params: &str) -> Style {
    let t = fed(4, 1, format!("\x1b[{params}mX").as_bytes());
    t.dump().active[0].cells[0].style
}

// Parser contracts.

#[test]
fn del_prints_into_a_cell_like_any_character() {
    // Ghostty prints DEL (0x7F) as a one-column character.
    let t = fed(3, 3, b"ab\x7fcd");
    assert_eq!(plain(&t), "ab\u{7f}\ncd");
    assert!(t.dump().active[0].soft_wrapped);
}

#[test]
fn c1_controls_act_as_esc_sequences() {
    // Outside the ground state an 8-bit C1 byte is ESC + (byte - 0x40):
    // 0x84 is IND (ESC D), 0x85 is NEL (ESC E). Here they interrupt a CSI.
    let ind = fed(5, 3, b"A\x1b[\x84B");
    assert_eq!(ind.dump(), fed(5, 3, b"A\x1bDB").dump());
    assert_eq!(plain(&ind), "A\n B");
    let nel = fed(5, 3, b"A\x1b[\x85B");
    assert_eq!(plain(&nel), "A\nB");
    // In the ground state a raw C1 byte is broken UTF-8, not a control.
    assert_eq!(plain(&fed(5, 3, b"A\x84B")), "A\u{FFFD}B");
}

#[test]
fn can_and_sub_abort_sequences_without_other_effect() {
    for abort in [0x18u8, 0x1A] {
        // A cancelled CSI does not move the cursor down.
        let t = fed(5, 3, &[b"A\x1b[3".as_slice(), &[abort], b"BB"].concat());
        assert_eq!(plain(&t), "ABB", "0x{abort:02x}");
        // In the ground state they do nothing either.
        let t = fed(5, 3, &[b"A".as_slice(), &[abort], b"B"].concat());
        assert_eq!(plain(&t), "AB", "0x{abort:02x}");
    }
}

#[test]
fn control_strings_are_not_printed() {
    let cases: [&[u8]; 6] = [
        b"\x1b]0;a title\x07X",
        b"\x1b]2;a title\x1b\\X",
        // Cancelled OSC.
        b"\x1b]0;a title\x18X",
        // APC ended by ST and aborted by CAN.
        b"\x1b_Gabc\x1b\\X",
        b"\x1b_Gabc\x18X",
        // DCS.
        b"\x1bP1$qm\x1b\\X",
    ];
    for bytes in cases {
        let t = fed(10, 2, bytes);
        assert_eq!(plain(&t), "X", "{:?}", String::from_utf8_lossy(bytes));
    }
    // A DCS with too many parameters is dropped whole, payload included.
    let mut dcs = b"\x1bP".to_vec();
    for _ in 0..30 {
        dcs.extend_from_slice(b"1;");
    }
    dcs.extend_from_slice(b"1qpayload\x1b\\X");
    assert_eq!(plain(&fed(10, 2, &dcs)), "X");
}

// SGR.

#[test]
fn sgr_attributes() {
    let flags = |p: &str| sgr(p).flags;
    assert_eq!(flags("1"), StyleFlags::BOLD);
    assert_eq!(flags("3"), StyleFlags::ITALIC);
    assert_eq!(flags("7"), StyleFlags::INVERSE);
    assert_eq!(
        flags("1;2;22"),
        StyleFlags::empty(),
        "22 ends bold and faint"
    );
    assert_eq!(flags("1;3;23"), StyleFlags::BOLD);
    assert_eq!(flags("7;27"), StyleFlags::empty());
    assert_eq!(sgr("4").underline, Underline::Single);
    assert_eq!(sgr("4;24").underline, Underline::None);
    assert_eq!(sgr("1;4;31;42;0"), Style::default());
    assert_eq!(sgr(""), Style::default());
}

#[test]
fn sgr_colors() {
    assert_eq!(sgr("30").fg, Color::Palette(0));
    assert_eq!(sgr("37").fg, Color::Palette(7));
    assert_eq!(sgr("31;39").fg, Color::Default);
    assert_eq!(sgr("40").bg, Color::Palette(0));
    assert_eq!(sgr("47").bg, Color::Palette(7));
    assert_eq!(sgr("41;49").bg, Color::Default);
    assert_eq!(sgr("90").fg, Color::Palette(8));
    assert_eq!(sgr("97").fg, Color::Palette(15));
    assert_eq!(sgr("100").bg, Color::Palette(8));
    assert_eq!(sgr("107").bg, Color::Palette(15));
    assert_eq!(sgr("38;5;208").fg, Color::Palette(208));
    assert_eq!(sgr("48;5;17").bg, Color::Palette(17));
    assert_eq!(sgr("38;2;1;2;3").fg, Color::Rgb(1, 2, 3));
    assert_eq!(sgr("48;2;4;5;6").bg, Color::Rgb(4, 5, 6));
    // Several in one sequence, and the parameters after a colour still
    // apply.
    let s = sgr("38;2;1;2;3;48;5;9;1");
    assert_eq!((s.fg, s.bg), (Color::Rgb(1, 2, 3), Color::Palette(9)));
    assert_eq!(s.flags, StyleFlags::BOLD);
}

#[test]
fn sgr_walks_parameters_like_ghostty() {
    // Colon forms of the extended colours, with and without a colour space.
    assert_eq!(sgr("38:2:1:2:3").fg, Color::Rgb(1, 2, 3));
    assert_eq!(sgr("38:2::1:2:3").fg, Color::Rgb(1, 2, 3));
    assert_eq!(sgr("4:3").underline, Underline::Curly);
    // Unknown attributes are skipped one parameter at a time.
    assert_eq!(sgr("1000;1").flags, StyleFlags::BOLD);
    // Too short for a direct colour: 38 is unknown, then 2 (faint) and
    // 1 (bold) apply on their own.
    let s = sgr("38;2;1");
    assert_eq!(s.fg, Color::Default);
    assert_eq!(s.flags, StyleFlags::FAINT | StyleFlags::BOLD);
    // An unknown colon group is skipped whole.
    assert_eq!(sgr("7:1:1;3").flags, StyleFlags::ITALIC);
    // A private SGR (here `CSI > 4 m`, a key format setting) is no style.
    let t = fed(4, 1, b"\x1b[>4mX");
    assert_eq!(t.dump().active[0].cells[0].style, Style::default());
}

// Cursor movement.

// Found by fuzzing (docs/fuzzing.md). Ghostty's stream passes an explicit
// 0 through to cursorColRelative and cursorRowRelative, which add it: no
// move. Only a missing parameter is 1.
#[test]
fn hpr_and_vpr_with_an_explicit_zero_do_not_move() {
    let t = fed(10, 4, b"ab\x1b[0aX\r\ncd\x1b[0eY");
    assert_eq!(plain(&t), "abX\ncdY");
    let t = fed(10, 4, b"ab\x1b[aX\r\ncd\x1b[eY");
    assert_eq!(plain(&t), "ab X\ncd\n  Y");
}

// Erasing.

#[test]
fn erase_scrollback() {
    let mut t = fed(5, 2, b"1\r\n2\r\n3\r\n4");
    assert_eq!(t.dump().scrollback.len(), 2);
    t.feed(b"\x1b[3J");
    let d = t.dump();
    assert!(d.scrollback.is_empty());
    assert_eq!(plain(&t), "3\n4");
    // The limit still applies afterwards.
    t.feed(b"\r\n5");
    assert_eq!(t.dump().scrollback.len(), 1);
}

#[test]
fn selective_erase_display_keeps_row_metadata() {
    // `CSI 2 J` resets soft wraps; the selective `CSI ? 2 J` keeps them
    // (Ghostty clears protected rows without resetting the row).
    let plain_erase = fed(3, 3, b"abcd\x1b[2J");
    assert!(!plain_erase.dump().active[0].soft_wrapped);
    let selective = fed(3, 3, b"abcd\x1b[?2J");
    assert!(selective.dump().active[0].soft_wrapped);
    assert_eq!(plain(&selective), "");
}

// Events and replies.

#[test]
fn bell_raises_an_event() {
    let mut t = fed(5, 2, b"a\x07b\x07");
    let events: Vec<Event> = t.drain_events().collect();
    assert_eq!(events, [Event::Bell, Event::Bell]);
    assert_eq!(t.drain_events().count(), 0, "drained");
    // BEL inside an OSC terminates it; it is no bell.
    t.feed(b"\x1b]0;x\x07");
    let events: Vec<Event> = t.drain_events().collect();
    assert_eq!(events, [Event::Title("x".into())]);
    assert!(t.take_pty_output().is_empty(), "nothing to reply yet");
}

// Resize.

#[test]
fn resize_to_zero_is_ignored() {
    let mut t = fed(5, 3, b"abc\r\nde");
    let before = t.dump();
    t.resize(0, 3);
    t.resize(5, 0);
    t.resize(0, 0);
    assert_eq!(t.dump(), before);
}

#[test]
fn resize_rows_moves_lines_through_scrollback() {
    // Shrinking drops blank rows below the cursor first.
    let mut t = fed(5, 5, b"a\r\nb");
    t.resize(5, 2);
    assert_eq!(plain(&t), "a\nb");
    assert!(t.dump().scrollback.is_empty());
    assert_eq!((t.cursor().x, t.cursor().y), (1, 1));

    // With content below the cursor, top rows go into scrollback.
    let mut t = fed(5, 4, b"a\r\nb\r\nc\r\nd\x1b[3;1H");
    t.resize(5, 2);
    let d = t.dump();
    assert_eq!(
        d.scrollback.iter().map(|r| r.text()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(plain(&t), "c\nd");
    assert_eq!(t.cursor().y, 0);

    // Growing adds rows below while the cursor is above the bottom row,
    // as Ghostty does; with the cursor on the bottom row it pulls
    // scrollback back down.
    t.resize(5, 4);
    assert_eq!(t.dump().scrollback.len(), 2);
    assert_eq!(plain(&t), "c\nd");
    assert_eq!(t.cursor().y, 0);
    t.resize(5, 2);
    t.feed(b"\x1b[2;1H");
    t.resize(5, 4);
    assert!(t.dump().scrollback.is_empty());
    assert_eq!(plain(&t), "a\nb\nc\nd");
    assert_eq!(t.cursor().y, 3);
}

#[test]
fn resize_cols_rewraps_lines_or_cuts_them_without_wraparound() {
    // With wraparound (the default) the line rewraps and the cursor stays
    // after its last character.
    let mut t = fed(6, 2, b"abcdef");
    t.resize(3, 2);
    assert_eq!(plain(&t), "abc\ndef");
    t.feed(b"X");
    assert_eq!(plain(&t), "def\nX");
    t.resize(8, 2);
    assert_eq!(plain(&t), "abcdefX");

    // Without wraparound nothing reflows: the row is cut and the cursor
    // clamped, with no pending wrap.
    let mut t = fed(6, 2, b"\x1b[?7labcdef");
    t.resize(3, 2);
    assert_eq!(plain(&t), "abc");
    assert_eq!(t.cursor().x, 2);
    t.feed(b"X");
    assert_eq!(plain(&t), "abX");
    t.resize(8, 2);
    t.feed(b"\x1b[1;4HYZ");
    assert_eq!(plain(&t), "abXYZ");
}

// Clamping: storage panics on out-of-range indices, so nothing fed to the
// terminal may reach it unclamped.

#[test]
fn extreme_parameters_stay_on_the_grid() {
    for (cols, rows) in [(1, 1), (2, 1), (1, 3), (80, 24)] {
        let mut t = term(cols, rows);
        for seq in [
            "\x1b[65535;65535H",
            "\x1b[99999;99999HX",
            "\x1b[65535C\x1b[65535BX",
            "\x1b[65535D\x1b[65535AX",
            "\x1b[0;0HX\x1b[0A\x1b[0B\x1b[0C\x1b[0DX",
            "\x1b[1K\x1b[0K\x1b[2K\x1b[0J\x1b[1J\x1b[2J\x1b[3J\x1b[9J\x1b[9K",
            "XXXXXXXXXX\x08\x08\x08\t\t\t\t\t\t\t\t\t\t\tX",
            "\x1bD\x1bD\x1bD\x1bE\x1bE\x1bE",
        ] {
            t.feed(seq.as_bytes());
            let c = t.cursor();
            assert!(c.x < cols && c.y < rows, "{cols}x{rows} {seq:?}: {c:?}");
        }
    }
}

#[test]
fn random_input_and_resizes_never_panic() {
    let alphabet: &[&[u8]] = &[
        b"a",
        b"Z",
        b" ",
        b"\x7f",
        b"\r",
        b"\n",
        b"\t",
        b"\x08",
        b"\x07",
        b"\x1b",
        b"[",
        b";",
        b"?",
        b"1",
        b"9",
        b"65535",
        b"H",
        b"A",
        b"B",
        b"C",
        b"D",
        b"J",
        b"K",
        b"m",
        b"38;2;",
        b"48;5;",
        b"\x84",
        b"\x85",
        b"\x9b",
        b"\xc3\xa9",
        b"\xe2\x82",
        b"]0;",
        b"\x18",
        b"P",
        b"_",
        b"\\",
        b"D",
        b"E",
    ];
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut t = Terminal::new(
        7,
        4,
        Config {
            scrollback_lines: 20,
            ..Config::default()
        },
    );
    for i in 0..20_000 {
        let piece = alphabet[(next() % alphabet.len() as u64) as usize];
        t.feed(piece);
        if i % 997 == 0 {
            let cols = (next() % 12) as u16;
            let rows = (next() % 6) as u16;
            t.resize(cols, rows);
        }
        let c = t.cursor();
        let d = t.dump();
        assert!(c.x < d.cols && c.y < d.rows, "step {i}: {c:?}");
        assert!(d.scrollback.len() <= 20);
    }
}

// Memory.

#[test]
fn memory_bytes_follows_the_scrollback() {
    let config = Config {
        scrollback_lines: 1_000,
        ..Config::default()
    };
    let mut t = Terminal::new(80, 24, config.clone());
    let idle = t.memory_bytes();
    // At least the visible cells at 8 bytes each.
    assert!(idle >= 80 * 24 * 8, "{idle}");
    for _ in 0..500 {
        t.feed(b"line\r\n");
    }
    let half = t.memory_bytes();
    assert!(half > idle + 400 * 80 * 8, "{idle} -> {half}");
    // Past the limit, history stops growing: at most one page of evicted
    // rows plus a spare page stays allocated.
    for _ in 0..5_000 {
        t.feed(b"line\r\n");
    }
    let full = t.memory_bytes();
    let per_row = 80 * 8 + 64;
    assert!(full < (1_000 + 24 + 2 * 64) * per_row + 64 * 1024, "{full}");
    assert!(full > (1_000 + 24) * 80 * 8, "{full}");
    // A second terminal is not counted in the first.
    let other = Terminal::new(80, 24, config);
    assert_eq!(other.memory_bytes(), idle);
}

#[test]
fn a_terminal_debugs_as_its_size_not_its_grid() {
    let t = kimbo_vt::Terminal::new(80, 24, kimbo_vt::Config::default());
    assert_eq!(
        format!("{t:?}"),
        "Terminal { size: (80, 24), alt_screen: false, .. }"
    );
}
