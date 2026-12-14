//! Differential cases for modes, the alternate screen, tab stops, character
//! sets, cursor style, reverse wrap and the resets (Task 7), through
//! kimbo-vt and Ghostty.
//!
//! The dump covers the cursor (position, visibility, shape, blink), the
//! active screen and its scrollback, and whether the alternate screen is
//! active. State it does not show (the pending wrap, the saved cursor, the
//! charset slots, margins, tab stops) is made visible by what the case
//! prints afterwards. A case that differs from Ghostty belongs in
//! `differences.toml`, not here.

use vt_reference::differential_case;

/// Six rows of ten distinct characters, the cursor left at the end of the
/// last row.
const FILL: &str =
    "\x1b[H\x1b[2J0123456789\r\nabcdefghij\r\nABCDEFGHIJ\r\n9876543210\r\njihgfedcba\r\nJIHGFEDCBA";

fn case(name: &str, bytes: &str) {
    differential_case(name, 10, 6, bytes.as_bytes());
}

fn case_at(name: &str, cols: u16, rows: u16, bytes: &str) {
    differential_case(name, cols, rows, bytes.as_bytes());
}

#[test]
fn every_mode_set_and_reset() {
    // Every mode number the table has, ANSI and DEC, set then reset with
    // some text and a cursor move around them.
    let ansi = [2u16, 4, 12, 20];
    let dec = [
        1u16, 4, 5, 7, 8, 9, 12, 25, 40, 45, 66, 67, 1000, 1002, 1003, 1004, 1005, 1006, 1007,
        1015, 1016, 1035, 1036, 1039, 1045, 2004, 2026, 2027, 2031, 2033, 2048, 5522, 9999,
    ];
    for n in ansi {
        case(
            &format!("ANSI mode {n} set"),
            &format!("{FILL}\x1b[H\x1b[{n}hxy\r\nz"),
        );
        case(
            &format!("ANSI mode {n} reset"),
            &format!("{FILL}\x1b[H\x1b[{n}h\x1b[{n}lxy\r\nz"),
        );
    }
    for n in dec {
        case(
            &format!("DEC mode {n} set"),
            &format!("{FILL}\x1b[H\x1b[?{n}hxy\r\nz"),
        );
        case(
            &format!("DEC mode {n} reset"),
            &format!("{FILL}\x1b[H\x1b[?{n}h\x1b[?{n}lxy\r\nz"),
        );
    }
}

#[test]
fn several_modes_in_one_sequence() {
    case("modes multi set", "\x1b[?1;7;25;2004h\x1b[4;20hab\r\ncd");
    case("modes multi reset", "\x1b[?7;25l\x1b[4;20lab\r\ncd");
    case("modes unknown in the middle", "\x1b[?9999;7l12345678901234");
}

#[test]
fn insert_mode() {
    for (name, bytes) in [
        ("IRM middle", format!("{FILL}\x1b[2;4H\x1b[4hXY")),
        ("IRM at the end", format!("{FILL}\x1b[2;10H\x1b[4hXY")),
        ("IRM run", format!("{FILL}\x1b[3;1H\x1b[4hQRSTUVWXYZ")),
        (
            "IRM with margins",
            format!("{FILL}\x1b[?69h\x1b[3;7s\x1b[2;4H\x1b[4hXYZ"),
        ),
        ("IRM then reset", format!("{FILL}\x1b[2;4H\x1b[4hX\x1b[4lY")),
        ("IRM at pending wrap", format!("{FILL}\x1b[4hXY")),
        (
            "IRM from the right margin",
            format!("{FILL}\x1b[?69h\x1b[3;7s\x1b[2;9H\x1b[4hXYZ"),
        ),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn autowrap() {
    for (name, bytes) in [
        ("DECAWM off overwrites", "\x1b[?7l0123456789abc".to_string()),
        (
            "DECAWM off then on",
            "\x1b[?7l0123456789\x1b[?7hab".to_string(),
        ),
        (
            "DECAWM off at pending wrap",
            "0123456789\x1b[?7lab".to_string(),
        ),
        (
            "DECAWM off with margins",
            "\x1b[?69h\x1b[3;6s\x1b[?7l\x1b[1;3Habcdefgh".to_string(),
        ),
        (
            "DECAWM off then CUB",
            "\x1b[?7l0123456789\x1b[Dx".to_string(),
        ),
        (
            "DECAWM off insert",
            "abcdefghij\x1b[?7l\x1b[4h\x1b[1;3HXY".to_string(),
        ),
        ("DECAWM off REP", "\x1b[?7la\x1b[40b".to_string()),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn linefeed_mode() {
    case("LNM on", "ab\x1b[20hcd\nef\x0bgh\x0c");
    case("LNM off after on", "ab\x1b[20hcd\n\x1b[20lef\ngh");
    case(
        "LNM with margins",
        "\x1b[?69h\x1b[3;8s\x1b[20h\x1b[1;5Hab\ncd",
    );
}

#[test]
fn reverse_wrap() {
    for (name, bytes) in [
        (
            "reverse wrap CUB across a soft wrap",
            format!("{FILL}\x1b[?45h\x1b[2;1H\x1b[3D"),
        ),
        (
            "reverse wrap CUB across a hard break",
            "\x1b[?45hab\r\ncd\x1b[5D".to_string(),
        ),
        (
            "reverse wrap BS across a soft wrap",
            "\x1b[?45h0123456789a\x08\x08\x08x".to_string(),
        ),
        (
            "reverse wrap with pending wrap",
            "\x1b[?45h0123456789\x1b[Dx".to_string(),
        ),
        (
            "reverse wrap pending wrap by two",
            "\x1b[?45h0123456789\x1b[2Dx".to_string(),
        ),
        (
            "reverse wrap at the top",
            "\x1b[?45h\x1b[1;1H\x1b[5Dx".to_string(),
        ),
        (
            "reverse wrap above the top margin",
            "\x1b[?45h\x1b[3;5r\x1b[1;1H\x1b[5Dx".to_string(),
        ),
        (
            "reverse wrap with margins",
            "\x1b[?69h\x1b[3;8s\x1b[?45h0123456789\x1b[2;1H\x1b[4D".to_string(),
        ),
        (
            "extended reverse wrap hard break",
            "\x1b[?1045hab\r\ncd\x1b[5Dx".to_string(),
        ),
        (
            "extended reverse wrap to the bottom",
            format!("{FILL}\x1b[?1045h\x1b[1;1H\x1b[3D"),
        ),
        (
            "extended reverse wrap top region",
            format!("{FILL}\x1b[?1045h\x1b[2;4r\x1b[2;1H\x1b[30D"),
        ),
        (
            "extended wins over reverse",
            format!("{FILL}\x1b[?45h\x1b[?1045h\x1b[1;1H\x1b[3D"),
        ),
        (
            "reverse wrap off at autowrap off",
            "\x1b[?45h\x1b[?7l0123456789\x1b[2;1H\x1b[3D".to_string(),
        ),
        (
            "reverse wrap huge count",
            format!("{FILL}\x1b[?1045h\x1b[1000D"),
        ),
        (
            "reverse wrap left of the left margin",
            "\x1b[?69h\x1b[4;8s\x1b[?45h0123456789\x1b[2;2H\x1b[5D".to_string(),
        ),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn alternate_screen() {
    for (name, bytes) in [
        ("47 plain", format!("{FILL}\x1b[?47hAB")),
        ("47 round trip", format!("{FILL}\x1b[?47hAB\x1b[?47lC")),
        ("47 return", format!("{FILL}\x1b[?47hAB\x1b[?47l\x1b[?47hC")),
        ("1047 plain", format!("{FILL}\x1b[?1047hAB")),
        (
            "1047 round trip",
            format!("{FILL}\x1b[?1047hAB\x1b[?1047lC"),
        ),
        (
            "1047 return",
            format!("{FILL}\x1b[?1047hAB\x1b[?1047l\x1b[?1047hC"),
        ),
        ("1049 plain", format!("{FILL}\x1b[?1049hAB")),
        (
            "1049 round trip",
            format!("{FILL}\x1b[?1049hAB\x1b[?1049lC"),
        ),
        (
            "1049 return",
            format!("{FILL}\x1b[?1049hAB\x1b[?1049l\x1b[?1049hC"),
        ),
        (
            "1049 cursor restore",
            format!("{FILL}\x1b[2;3H\x1b[?1049h\x1b[5;5HAB\x1b[?1049lC"),
        ),
        (
            "1049 enter twice",
            format!("{FILL}\x1b[2;3H\x1b[?1049h\x1b[5;5H\x1b[?1049h\x1b[1;1H\x1b[?1049lC"),
        ),
        (
            "1049 leave without enter",
            format!("{FILL}\x1b[2;3H\x1b[?1049l"),
        ),
        (
            "47 leave without enter",
            format!("{FILL}\x1b[2;3H\x1b[?47lX"),
        ),
        (
            "1047 leave without enter",
            format!("{FILL}\x1b[2;3H\x1b[?1047lX"),
        ),
        (
            "mixed 47 and 1049",
            format!("{FILL}\x1b[2;3H\x1b[?47hAB\x1b[?1049lC"),
        ),
        (
            "mixed 1049 and 1047",
            format!("{FILL}\x1b[2;3H\x1b[?1049hAB\x1b[?1047lC"),
        ),
        (
            "1047 clears on exit with a pen",
            format!("{FILL}\x1b[?1047h\x1b[41mAB\x1b[?1047l\x1b[?47h"),
        ),
        (
            "1049 clears with the alt pen",
            format!("{FILL}\x1b[44m\x1b[?1049hA\x1b[?1049l\x1b[41m\x1b[?1049h"),
        ),
        (
            "alt copies the pen",
            format!("{FILL}\x1b[1;31m\x1b[?47hA\x1b[32m\x1b[?47lB"),
        ),
        (
            "alt copies the shape",
            format!("{FILL}\x1b[5 q\x1b[?47h\x1b[3 q\x1b[?47l"),
        ),
        ("alt copies pending wrap", format!("{FILL}\x1b[?47hX")),
        (
            "alt keeps its content over 47",
            format!("{FILL}\x1b[?47hAB\x1b[?47l\x1b[?47h"),
        ),
        (
            "alt protected cursor",
            format!("{FILL}\x1b[1\"q\x1b[?47hAB\x1b[?47l\x1b[1;1H\x1b[?1049h\x1b[2J"),
        ),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn alternate_screen_never_has_scrollback() {
    let lines: String = (0..20).map(|i| format!("L{i}\r\n")).collect();
    for (name, bytes) in [
        ("alt output scrolls", format!("{lines}\x1b[?1049h{lines}")),
        (
            "alt output scrolls then leaves",
            format!("{lines}\x1b[?1049h{lines}\x1b[?1049l"),
        ),
        ("alt IND", format!("{lines}\x1b[?1049h\x1b[6;1H\x1bD\x1bD")),
        ("alt SU", format!("{lines}\x1b[?1049h{lines}\x1b[3S")),
        ("alt SU big", format!("{lines}\x1b[?1049h{lines}\x1b[30S")),
        (
            "alt LF with region",
            format!("{lines}\x1b[?1049h{lines}\x1b[1;4r\x1b[4;1H\n\n\n"),
        ),
        (
            "alt SU with region",
            format!("{lines}\x1b[?1049h{lines}\x1b[1;4r\x1b[3S"),
        ),
        (
            "alt SU with region at the bottom",
            format!("{lines}\x1b[?1049h{lines}\x1b[3;6r\x1b[3S"),
        ),
        ("alt NEL", format!("{lines}\x1b[?1049h\x1b[6;1H\x1bE\x1bE")),
        (
            "alt wrap",
            format!("{lines}\x1b[?1049h\x1b[6;1H0123456789012345678901234"),
        ),
        ("alt ED 3", format!("{lines}\x1b[?1049h{lines}\x1b[3J")),
        ("alt ED 22", format!("{lines}\x1b[?1049h{lines}\x1b[22J")),
        (
            "alt ED 2 after output",
            format!("{lines}\x1b[?1049h{lines}\x1b[2J"),
        ),
        (
            "alt left right margins scroll",
            format!("{lines}\x1b[?1049h\x1b[?69h\x1b[3;6s{lines}"),
        ),
        (
            "alt reverse index",
            format!("{lines}\x1b[?1049h\x1b[1;1H\x1bM\x1bM"),
        ),
        (
            "alt 47 round trip",
            format!("{lines}\x1b[?47h{lines}\x1b[?47l"),
        ),
        (
            "alt 1047 round trip",
            format!("{lines}\x1b[?1047h{lines}\x1b[?1047l"),
        ),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn saved_cursor_is_per_screen() {
    for (name, bytes) in [
        (
            "primary DECSC alt DECRC",
            format!("{FILL}\x1b[2;3H\x1b[1m\x1b7\x1b[0m\x1b[?47h\x1b8X"),
        ),
        (
            "alt DECSC primary DECRC",
            format!("{FILL}\x1b[?47h\x1b[4;5H\x1b7\x1b[?47l\x1b8X"),
        ),
        (
            "both screens save",
            format!("{FILL}\x1b[2;3H\x1b7\x1b[?47h\x1b[4;5H\x1b7\x1b[1;1H\x1b8A\x1b[?47l\x1b8B\x1b[?47h\x1b8C"),
        ),
        (
            "DECRC on a fresh alt screen",
            format!("{FILL}\x1b[2;3H\x1b[?1047h\x1b8X"),
        ),
        (
            "1049 uses the primary save",
            format!("{FILL}\x1b[2;3H\x1b7\x1b[5;5H\x1b[?1049h\x1b[?1049l\x1b8X"),
        ),
        (
            "1048 save and restore",
            format!("{FILL}\x1b[2;3H\x1b[?1048h\x1b[5;5H\x1b[?1048lX"),
        ),
        (
            "1048 across screens",
            format!("{FILL}\x1b[2;3H\x1b[?1048h\x1b[?47h\x1b[?1048lX"),
        ),
        (
            "protection is per screen",
            format!("{FILL}\x1bV\x1bW\x1b[?47h\x1b[H\x1b[2J\x1b[?47l\x1b[H\x1b[J"),
        ),
        (
            "SCOSC and SCORC",
            format!("{FILL}\x1b[2;3H\x1b[s\x1b[5;5H\x1b[uX"),
        ),
        (
            "SCOSC with margins mode",
            format!("{FILL}\x1b[?69h\x1b[2;3H\x1b[s\x1b[5;5H\x1b[uX"),
        ),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn save_and_restore_modes() {
    for (name, bytes) in [
        (
            "XTSAVE XTRESTORE",
            format!("{FILL}\x1b[?7s\x1b[?7l\x1b[?7r0123456789ab"),
        ),
        (
            "XTRESTORE no save",
            format!("{FILL}\x1b[?7l\x1b[?7r0123456789ab"),
        ),
        ("XTRESTORE no save off", format!("{FILL}\x1b[?25l\x1b[?25r")),
        (
            "XTSAVE twice",
            format!("{FILL}\x1b[?25l\x1b[?25s\x1b[?25h\x1b[?25s\x1b[?25l\x1b[?25r"),
        ),
        (
            "XTRESTORE twice",
            format!("{FILL}\x1b[?25l\x1b[?25s\x1b[?25h\x1b[?25r\x1b[?25l\x1b[?25r"),
        ),
        (
            "XTRESTORE 1049",
            format!("{FILL}\x1b[?1049s\x1b[?1049hAB\x1b[?1049rC"),
        ),
        (
            "XTRESTORE 1049 on",
            format!("{FILL}\x1b[?1049h\x1b[?1049s\x1b[?1049l\x1b[?1049rAB"),
        ),
        (
            "XTRESTORE 47",
            format!("{FILL}\x1b[?47h\x1b[?47s\x1b[?47l\x1b[?47rAB"),
        ),
        (
            "XTRESTORE origin",
            format!("{FILL}\x1b[2;5r\x1b[?6s\x1b[?6h\x1b[?6rX"),
        ),
        (
            "XTRESTORE 69",
            format!("{FILL}\x1b[?69h\x1b[?69s\x1b[?69l\x1b[?69r\x1b[3;7sX"),
        ),
        (
            "XTRESTORE 1048",
            format!("{FILL}\x1b[2;2H\x1b[?1048s\x1b[?1048h\x1b[5;5H\x1b[?1048r\x1b[?1048lX"),
        ),
        (
            "XTSAVE ANSI mode ignored",
            format!("{FILL}\x1b[4h\x1b[?4s\x1b[?4rX"),
        ),
        (
            "XTSAVE many",
            format!("{FILL}\x1b[?7;25s\x1b[?7;25l\x1b[?7;25rX"),
        ),
        (
            "XTRESTORE unknown",
            format!("{FILL}\x1b[?9999r\x1b[?9999sX"),
        ),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn tab_stops() {
    let wide = |name: &str, bytes: &str| case_at(name, 40, 4, bytes);
    wide("HT default", "\t\t\tx");
    wide("HT to the edge", "\t\t\t\t\t\t\tx");
    wide("HTS", "\x1b[1;4H\x1bH\x1b[1;1H\t\tx");
    wide("HTS twice", "\x1b[1;4H\x1bH\x1b[1;4H\x1bH\x1b[1;1H\t\tx");
    wide("TBC 0", "\x1b[1;9H\x1b[g\x1b[1;1H\t\tx");
    wide("TBC 0 explicit", "\x1b[1;9H\x1b[0g\x1b[1;1H\t\tx");
    wide("TBC 3", "\x1b[3g\t\tx");
    wide("TBC 1 ignored", "\x1b[1;9H\x1b[1g\x1b[1;1H\tx");
    wide("TBC 2 ignored", "\x1b[1;9H\x1b[2g\x1b[1;1H\tx");
    wide("TBC 3 then HTS", "\x1b[3g\x1b[1;6H\x1bH\x1b[1;1H\tx");
    wide("TBC unknown", "\x1b[9g\x1b[1;1H\tx");
    wide("CHT", "\x1b[2Ix");
    wide("CHT default", "\x1b[Ix");
    wide("CHT zero", "\x1b[0Ix");
    wide("CHT big", "\x1b[99Ix");
    wide("CHT with params", "\x1b[1;2Ix");
    wide("CBT", "\x1b[1;30H\x1b[2Zx");
    wide("CBT default", "\x1b[1;30H\x1b[Zx");
    wide("CBT zero", "\x1b[1;30H\x1b[0Zx");
    wide("CBT big", "\x1b[1;30H\x1b[99Zx");
    wide("CBT on a stop", "\x1b[1;17H\x1b[Zx");
    wide("CTC set", "\x1b[1;6H\x1b[W\x1b[1;1H\tx");
    wide("CTC set 0", "\x1b[1;6H\x1b[0W\x1b[1;1H\tx");
    wide("CTC clear current", "\x1b[1;9H\x1b[2W\x1b[1;1H\tx");
    wide("CTC clear all", "\x1b[5W\tx");
    wide("CTC reset", "\x1b[3g\x1b[?5W\tx");
    wide("CTC unknown", "\x1b[9W\x1b[?9W\tx");
    wide(
        "HT with right margin",
        "\x1b[?69h\x1b[3;12s\x1b[1;3H\t\t\tx",
    );
    wide("HT left of the margin", "\x1b[?69h\x1b[3;12s\x1b[1;1H\tx");
    wide(
        "CBT with left margin origin",
        "\x1b[?69h\x1b[5;20s\x1b[?6h\x1b[1;10H\x1b[3Zx",
    );
    wide(
        "CBT with left margin",
        "\x1b[?69h\x1b[5;20s\x1b[1;10H\x1b[3Zx",
    );
    wide(
        "CBT right of nothing",
        "\x1b[?69h\x1b[5;20s\x1b[1;3H\x1b[Zx",
    );
    wide(
        "HT at pending wrap",
        "0123456789012345678901234567890123456789\tx",
    );
    wide(
        "CBT at pending wrap",
        "0123456789012345678901234567890123456789\x1b[Zx",
    );
    wide("tab stops after a resize-free RIS", "\x1b[3g\x1bc\tx");
    wide("tab stops after DECSTR", "\x1b[3g\x1b[!p\tx");
    wide("HT print over", "a\tb\tc");
    wide(
        "HTS on alt screen",
        "\x1b[?1049h\x1b[1;4H\x1bH\x1b[?1049l\x1b[1;1H\tx",
    );
}

#[test]
fn charsets() {
    let line = "`abcdefghijklmnopqrstuvwxyz{|}~_#";
    let at = |name: &str, bytes: String| case_at(name, 40, 4, &bytes);
    at("G0 DEC special", format!("\x1b(0{line}"));
    at("G0 British", format!("\x1b(A{line}"));
    at("G0 ASCII", format!("\x1b(0\x1b(B{line}"));
    at("G1 not active", format!("\x1b)0{line}"));
    at("SO", format!("\x1b)0\x0e{line}"));
    at("SO SI", format!("\x1b)0\x0e{line}\x0f{line}"));
    at("G1 British SO", format!("\x1b)A\x0e{line}"));
    at("G2 not active", format!("\x1b*0{line}"));
    at("LS2", format!("\x1b*0\x1bn{line}"));
    at("LS3", format!("\x1b+0\x1bo{line}"));
    at("LS2 then SI", format!("\x1b*0\x1bn{line}\x0f{line}"));
    at("SS2", format!("\x1b*0\x1bN{line}"));
    at("SS3", format!("\x1b+0\x1bO{line}"));
    at("SS2 twice", format!("\x1b*0\x1bNa\x1bNb{line}"));
    at("SS2 over SO", "\x1b)A\x0e\x1b*0\x1bN`a`".to_string());
    at("SS2 with an unset G2", format!("\x1bN`{line}"));
    at("SS then LS", "\x1b*0\x1bN\x1bn`a".to_string());
    at("GR locking", format!("\x1b)0\x1b~{line}"));
    at("GR locking G2", format!("\x1b*0\x1b}}{line}"));
    at("GR locking G3", format!("\x1b+0\x1b|{line}"));
    at("charset with UTF-8", "\x1b(0`\u{e9}\u{25c6}`".to_string());
    at("charset above 0xff", "\x1b(0\u{25c6}\u{100}q".to_string());
    at("charset with C0", "\x1b(0a\x08b\tc\rd".to_string());
    at("charset with DEL", "\x1b(0a\x7fb".to_string());
    at(
        "charset with REP",
        "\x1b(0q\x1b[5b\x1b(Bq\x1b[3b".to_string(),
    );
    at(
        "charset with REP after SS",
        "\x1b*0\x1bNq\x1b[3b".to_string(),
    );
    at("charset wrap", format!("\x1b(0{line}{line}"));
    at(
        "charset with insert",
        "abcdef\x1b[1;1H\x1b(0\x1b[4hqqq".to_string(),
    );
    at(
        "charset with no autowrap",
        format!("\x1b[?7l\x1b(0{line}{line}"),
    );
    at(
        "charset with margins",
        format!("\x1b[?69h\x1b[3;9s\x1b[1;5H\x1b(0{line}"),
    );
    at(
        "designate unknown",
        "\x1b(Z`\x1b(1`\x1b(2`\x1b(<`".to_string(),
    );
    at(
        "designate with bad intermediate",
        "\x1b-0`\x1b.0`\x1b/0`".to_string(),
    );
    at("designate with two intermediates", "\x1b(!0`".to_string());
    at(
        "designate G0 to G3",
        "\x1b(0\x1b)0\x1b*0\x1b+0\x0e`\x0f`\x1bn`\x1bo`".to_string(),
    );
    at(
        "DECSC saves charset",
        "\x1b(0\x1b7\x1b(B`\x1b8`".to_string(),
    );
    at("DECSC saves GL", "\x1b)0\x0e\x1b7\x0f`\x1b8`".to_string());
    at(
        "DECSC saves single shift",
        "\x1b*0\x1bN\x1b7`\x1b8`".to_string(),
    );
    at("DECSC saves GR", "\x1b)0\x1b~\x1b7\x1b}\x1b8`".to_string());
    at("DECRC with no save", "\x1b(0\x0e\x1bN\x1b8`".to_string());
    at(
        "SCOSC saves charset",
        "\x1b(0\x1b[s\x1b(B`\x1b[u`".to_string(),
    );
    at(
        "1049 saves charset",
        "\x1b(0\x1b[?1049h\x1b(B\x1b[?1049l`".to_string(),
    );
    at(
        "47 carries charset",
        "\x1b(0\x1b[?47h`\x1b(B\x1b[?47l`".to_string(),
    );
    at(
        "1048 saves charset",
        "\x1b(0\x1b[?1048h\x1b(B\x1b[?1048l`".to_string(),
    );
    at(
        "alt screen charset per screen",
        "\x1b(0\x1b7\x1b[?47h\x1b8`".to_string(),
    );
    at(
        "DECSTR resets charset",
        "\x1b(0\x0e\x1bN\x1b[!p`".to_string(),
    );
    at("RIS resets charset", "\x1b(0\x0e\x1bN\x1bc`".to_string());
    at("charset and DECALN", "\x1b(0\x1b#8".to_string());
    at(
        "charset and erase",
        "\x1b(0abc\x1b[2K\x1b[1;1Hq".to_string(),
    );
    at("charset with 8-bit SS2", "\u{8e}`".to_string());
}

#[test]
fn cursor_style() {
    for (name, bytes) in [
        ("DECSCUSR default", "\x1b[ q"),
        ("DECSCUSR 0", "\x1b[0 q"),
        ("DECSCUSR 1", "\x1b[1 q"),
        ("DECSCUSR 2", "\x1b[2 q"),
        ("DECSCUSR 3", "\x1b[3 q"),
        ("DECSCUSR 4", "\x1b[4 q"),
        ("DECSCUSR 5", "\x1b[5 q"),
        ("DECSCUSR 6", "\x1b[6 q"),
        ("DECSCUSR 7", "\x1b[5 q\x1b[7 q"),
        ("DECSCUSR 99", "\x1b[5 q\x1b[99 q"),
        ("DECSCUSR two params", "\x1b[5 q\x1b[1;2 q"),
        ("DECSCUSR then 0", "\x1b[5 q\x1b[0 q"),
        ("DECSCUSR then default", "\x1b[5 q\x1b[ q"),
        ("DECSCUSR then mode 12 set", "\x1b[2 q\x1b[?12h"),
        ("DECSCUSR then mode 12 reset", "\x1b[1 q\x1b[?12l"),
        ("mode 12 then DECSCUSR", "\x1b[?12h\x1b[2 q"),
        ("cursor hidden", "\x1b[?25l"),
        ("cursor hidden then shown", "\x1b[?25l\x1b[?25h"),
        ("cursor hidden with DECSCUSR", "\x1b[?25l\x1b[5 q"),
        ("DECSCUSR on alt", "\x1b[5 q\x1b[?1049h\x1b[3 q"),
        (
            "DECSCUSR alt round trip",
            "\x1b[5 q\x1b[?1049h\x1b[3 q\x1b[?1049l",
        ),
        (
            "DECSCUSR 47 round trip",
            "\x1b[5 q\x1b[?47h\x1b[3 q\x1b[?47l",
        ),
        (
            "DECSCUSR 1047 round trip",
            "\x1b[5 q\x1b[?1047h\x1b[3 q\x1b[?1047l",
        ),
        ("DECSCUSR saved by DECSC", "\x1b[5 q\x1b7\x1b[3 q\x1b8"),
        ("DECSCA is not DECSCUSR", "\x1b[5 q\x1b[2\"q\x1b[1\"q"),
        ("DECSCUSR is not DECSCA", "\x1b[1 q\x1b[1;2 q"),
        ("DECSTR cursor style", "\x1b[5 q\x1b[?25l\x1b[!p"),
        ("RIS cursor style", "\x1b[5 q\x1b[?25l\x1bc"),
    ] {
        case(name, bytes);
    }
}

#[test]
fn resets() {
    for (name, bytes) in [
        ("RIS after content", format!("{FILL}\x1bcX")),
        (
            "RIS clears scrollback",
            format!("{}\x1bcX", "line\r\n".repeat(30)),
        ),
        (
            "RIS resets modes",
            format!("{FILL}\x1b[?7l\x1b[4h\x1b[?6h\x1bc0123456789ab"),
        ),
        (
            "RIS leaves the alt screen",
            format!("{FILL}\x1b[?1049hAB\x1bcX"),
        ),
        (
            "RIS drops the alt screen",
            format!("{FILL}\x1b[?47hAB\x1bc\x1b[?47hX"),
        ),
        (
            "RIS resets margins",
            format!("{FILL}\x1b[2;4r\x1b[?69h\x1b[3;7s\x1bc\x1b[6;1H\n\n"),
        ),
        ("RIS resets pen", format!("{FILL}\x1b[1;31;42m\x1bcX")),
        (
            "RIS resets saved cursor",
            format!("{FILL}\x1b[3;3H\x1b7\x1bc\x1b8X"),
        ),
        (
            "RIS resets protection",
            format!("{FILL}\x1bV\x1bc0123456789\x1b[H\x1b[2JX"),
        ),
        (
            "RIS resets tab stops",
            "\x1b[3g\x1b[1;4H\x1bH\x1bc\tX".to_string(),
        ),
        ("RIS resets the title", "\x1b]2;hello\x07\x1bcX".to_string()),
        (
            "RIS resets the cursor",
            format!("{FILL}\x1b[5 q\x1b[?25l\x1bc"),
        ),
        (
            "RIS in the middle of a wrap",
            "0123456789\x1bcX".to_string(),
        ),
        (
            "RIS with SGR background",
            format!("{FILL}\x1b[41m\x1bc\x1b[2J"),
        ),
        (
            "DECSTR modes",
            format!(
                "{FILL}\x1b[4h\x1b[?6h\x1b[?7l\x1b[?45h\x1b[?25l\x1b[?1h\x1b=\x1b[!p0123456789ab"
            ),
        ),
        (
            "DECSTR keeps the cursor",
            format!("{FILL}\x1b[3;4H\x1b[!pX"),
        ),
        ("DECSTR keeps the screen", format!("{FILL}\x1b[!p")),
        (
            "DECSTR resets margins",
            format!("{FILL}\x1b[2;4r\x1b[?69h\x1b[3;7s\x1b[!p\x1b[6;1H\n\n"),
        ),
        (
            "DECSTR resets origin",
            format!("{FILL}\x1b[2;4r\x1b[?6h\x1b[!p\x1b[1;1HX"),
        ),
        ("DECSTR resets pen", format!("{FILL}\x1b[1;31;42m\x1b[!pX")),
        (
            "DECSTR resets protection",
            format!("{FILL}\x1b[1\"q\x1b[!pX"),
        ),
        (
            "DECSTR forgets ISO protection",
            "\x1bVA\x1bW\x1b[!p\x1b[2J".to_string(),
        ),
        (
            "DECSTR forgets DEC protection",
            "\x1b[1\"qA\x1b[0\"q\x1b[!p\x1b[2J".to_string(),
        ),
        (
            "DECSTR resets the saved cursor",
            format!("{FILL}\x1b[3;3H\x1b7\x1b[!p\x1b8X"),
        ),
        (
            "DECSTR keeps tab stops",
            "\x1b[3g\x1b[1;4H\x1bH\x1b[!p\x1b[1;1H\tX".to_string(),
        ),
        (
            "DECSTR keeps bracketed paste",
            "\x1b[?2004h\x1b[!p".to_string(),
        ),
        ("DECSTR with a parameter", format!("{FILL}\x1b[4h\x1b[1!pX")),
        ("DECSTR on alt", format!("{FILL}\x1b[?47h\x1b[4h\x1b[!pX")),
        (
            "DECSTR resets reverse wrap",
            "\x1b[?45h\x1b[?1045h\x1b[!p0123456789\x1b[2;1H\x1b[3D".to_string(),
        ),
        (
            "DECSTR keeps the alt screen",
            format!("{FILL}\x1b[?1049hA\x1b[!pB"),
        ),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn deccolm() {
    for (name, bytes) in [
        ("DECCOLM ignored", format!("{FILL}\x1b[?3h")),
        ("DECCOLM 132", format!("{FILL}\x1b[?40h\x1b[?3h")),
        ("DECCOLM 80", format!("{FILL}\x1b[?40h\x1b[?3l")),
        (
            "DECCOLM with bg",
            format!("{FILL}\x1b[44m\x1b[?40h\x1b[?3h"),
        ),
        (
            "DECCOLM with margins",
            format!("{FILL}\x1b[?69h\x1b[2;5r\x1b[3;7s\x1b[?40h\x1b[?3h\x1b[6;1H\n\n"),
        ),
        (
            "DECCOLM pending wrap",
            "0123456789\x1b[?40h\x1b[?3hX".to_string(),
        ),
        ("DECCOLM then text", format!("{FILL}\x1b[?40h\x1b[?3hhello")),
        (
            "DECCOLM on alt",
            format!("{FILL}\x1b[1;1H\x1b[?1049h\x1b[?40h\x1b[?3hX\x1b[?1049l"),
        ),
        (
            "DECCOLM and tab stops",
            "\x1b[?40h\x1b[?3h\t\t\tX".to_string(),
        ),
        (
            "DECCOLM reset then 80",
            "\x1b[?40h\x1b[?3h\x1b[?3lX".to_string(),
        ),
        ("mode 40 reset", "\x1b[?40h\x1b[?40l\x1b[?3hX".to_string()),
    ] {
        case(name, &bytes);
    }
}

#[test]
fn keypad_and_misc_escapes() {
    for (name, bytes) in [
        ("keypad on", "\x1b=ab"),
        ("keypad off", "\x1b=\x1b>ab"),
        ("HTS escape with intermediate", "\x1b(Habc"),
        ("RIS with intermediate", "ab\x1b(cd"),
    ] {
        case(name, bytes);
    }
}
