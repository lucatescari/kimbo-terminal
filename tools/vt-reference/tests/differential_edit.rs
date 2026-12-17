//! Differential cases for cursor movement, editing and scrolling regions
//! (Task 6): every operation with margins set and unset, at several cursor
//! positions, through kimbo-vt and Ghostty.
//!
//! Each case ends by printing a marker, so the cursor position and a
//! pending wrap left by the operation show up in the cells. A case that
//! differs from Ghostty belongs in `differences.toml`, not here.

use vt_reference::differential_case;

/// Six rows of ten distinct characters, the cursor left at the end of the
/// last row.
const FILL: &str =
    "\x1b[H\x1b[2J0123456789\r\nabcdefghij\r\nABCDEFGHIJ\r\n9876543210\r\njihgfedcba\r\nJIHGFEDCBA";

/// Margin setups, none first. Each ends with the cursor homed.
const MARGINS: [(&str, &str); 6] = [
    ("no margins", ""),
    ("top and bottom", "\x1b[2;5r"),
    ("top margin at the top", "\x1b[1;4r"),
    ("left and right", "\x1b[?69h\x1b[3;8s"),
    ("all four", "\x1b[?69h\x1b[3;8s\x1b[2;5r"),
    (
        "all four with origin",
        "\x1b[?69h\x1b[3;8s\x1b[2;5r\x1b[?6h",
    ),
];

/// Where the cursor is when the operation runs (CUP, in the current
/// addressing mode).
const POSITIONS: [(u16, u16); 6] = [(1, 1), (2, 3), (3, 4), (4, 8), (4, 10), (5, 9)];

fn run_all(name: &str, op: &str) {
    for (margin_name, margins) in MARGINS {
        for (row, col) in POSITIONS {
            let bytes = format!("{FILL}{margins}\x1b[{row};{col}H{op}Z");
            differential_case(
                &format!("{name}, {margin_name}, at {row};{col}"),
                10,
                6,
                bytes.as_bytes(),
            );
        }
    }
}

#[test]
fn cursor_movement() {
    for (name, op) in [
        ("CUU", "\x1b[2A"),
        ("CUU big", "\x1b[99A"),
        ("CUD", "\x1b[2B"),
        ("CUD big", "\x1b[99B"),
        ("CUF", "\x1b[2C"),
        ("CUF big", "\x1b[99C"),
        ("CUB", "\x1b[2D"),
        ("CUB big", "\x1b[99D"),
        ("CUU zero", "\x1b[0A"),
        ("CNL", "\x1b[2E"),
        ("CPL", "\x1b[2F"),
        ("CHA", "\x1b[5G"),
        ("CHA big", "\x1b[99G"),
        ("HPA", "\x1b[5`"),
        ("HPR", "\x1b[3a"),
        ("HPR big", "\x1b[99a"),
        // Found by fuzzing (docs/fuzzing.md): an explicit 0 is no move.
        ("HPR zero", "\x1b[0a"),
        ("VPA", "\x1b[4d"),
        ("VPA big", "\x1b[99d"),
        ("VPR", "\x1b[2e"),
        ("VPR big", "\x1b[99e"),
        ("VPR zero", "\x1b[0e"),
        ("CUP", "\x1b[3;4H"),
        ("CUP big", "\x1b[99;99H"),
        ("HVP", "\x1b[3;4f"),
        ("BS", "\x08\x08"),
        ("CR", "\r"),
        ("HT", "\t"),
        ("HT twice", "\t\t"),
    ] {
        run_all(name, op);
    }
}

#[test]
fn index_and_scroll() {
    for (name, op) in [
        ("IND", "\x1bD"),
        ("NEL", "\x1bE"),
        ("LF", "\n"),
        ("RI", "\x1bM"),
        ("SU", "\x1b[S"),
        ("SU 2", "\x1b[2S"),
        ("SU big", "\x1b[99S"),
        ("SD", "\x1b[T"),
        ("SD 2", "\x1b[2T"),
        ("SD big", "\x1b[99T"),
        ("IL", "\x1b[L"),
        ("IL 2", "\x1b[2L"),
        ("IL big", "\x1b[99L"),
        ("IL zero", "\x1b[0L"),
        ("DL", "\x1b[M"),
        ("DL 2", "\x1b[2M"),
        ("DL big", "\x1b[99M"),
        ("DL zero", "\x1b[0M"),
    ] {
        run_all(name, op);
    }
}

#[test]
fn insert_delete_erase_characters() {
    for (name, op) in [
        ("ICH", "\x1b[@"),
        ("ICH 3", "\x1b[3@"),
        ("ICH big", "\x1b[99@"),
        ("DCH", "\x1b[P"),
        ("DCH 3", "\x1b[3P"),
        ("DCH big", "\x1b[99P"),
        ("ECH", "\x1b[X"),
        ("ECH 3", "\x1b[3X"),
        ("ECH big", "\x1b[99X"),
        ("DECIC", "\x1b[2'}"),
        ("DECIC big", "\x1b[99'}"),
        ("DECDC", "\x1b[2'~"),
        ("DECDC big", "\x1b[99'~"),
        ("DECBI", "\x1b6"),
        ("DECFI", "\x1b9"),
        ("EL 0", "\x1b[K"),
        ("EL 1", "\x1b[1K"),
        ("EL 2", "\x1b[2K"),
        ("ED 0", "\x1b[J"),
        ("ED 1", "\x1b[1J"),
        ("ED 2", "\x1b[2J"),
        ("ED 3", "\x1b[3J"),
    ] {
        run_all(name, op);
    }
}

#[test]
fn pending_wrap_is_handled_the_same() {
    // Fill the last column so a wrap is pending, then run the operation.
    for (margin_name, margins) in MARGINS {
        for (name, op) in [
            ("ICH", "\x1b[2@"),
            ("DCH", "\x1b[2P"),
            ("ECH", "\x1b[2X"),
            ("IL", "\x1b[L"),
            ("DL", "\x1b[M"),
            ("SU", "\x1b[S"),
            ("SD", "\x1b[T"),
            ("EL", "\x1b[K"),
            ("DECSC DECRC", "\x1b7\x1b[H\x1b8"),
            ("CUU", "\x1b[A"),
            ("CHA", "\x1b[3G"),
            ("HPR", "\x1b[a"),
            ("DECBI", "\x1b6"),
            ("DECFI", "\x1b9"),
            ("nothing", ""),
        ] {
            let bytes = format!("{FILL}{margins}\x1b[3;1HABCDEFGHIJ{op}Z");
            differential_case(
                &format!("pending wrap, {name}, {margin_name}"),
                10,
                6,
                bytes.as_bytes(),
            );
            // And a pending wrap at a right margin.
            let bytes = format!("{FILL}{margins}\x1b[3;1HABCDEFGH{op}Z");
            differential_case(
                &format!("pending wrap at the margin, {name}, {margin_name}"),
                10,
                6,
                bytes.as_bytes(),
            );
        }
    }
}

#[test]
fn printing_with_margins() {
    for (margin_name, margins) in MARGINS {
        for (row, col) in POSITIONS {
            let bytes = format!(
                "{FILL}{margins}\x1b[{row};{col}Hxyzxyzxyzxyzxyzxyzxyzxyzxyzxyzxyzxyzxyzxyzxyzxyz"
            );
            differential_case(
                &format!("print, {margin_name}, at {row};{col}"),
                10,
                6,
                bytes.as_bytes(),
            );
        }
    }
}

#[test]
fn repeat_previous_character() {
    differential_case("REP", 10, 3, b"a\x1b[4b");
    differential_case("REP default", 10, 3, b"a\x1b[b");
    differential_case("REP zero", 10, 3, b"a\x1b[0b");
    differential_case("REP wraps", 5, 3, b"ab\x1b[12b");
    differential_case("REP without a previous character", 10, 3, b"\x1b[5b");
    differential_case("REP after a control", 10, 3, b"a\r\x1b[3b");
    differential_case("REP after a run", 10, 3, b"hello\x1b[3b\x1b[2b");
    differential_case(
        "REP at a margin",
        10,
        3,
        b"\x1b[?69h\x1b[2;5sa\x1b[2;1Hxy\x1b[9b",
    );
    differential_case("REP with a style", 10, 3, b"\x1b[41ma\x1b[5b");
}

#[test]
fn save_and_restore_cursor() {
    differential_case("DECSC DECRC", 10, 5, b"ab\x1b7\x1b[4;4Hcd\x1b8e");
    differential_case("CSI s u", 10, 5, b"ab\x1b[s\x1b[4;4Hcd\x1b[ue");
    differential_case("restore without save", 10, 5, b"ab\x1b[3;3H\x1b8c");
    differential_case(
        "restore style",
        10,
        5,
        b"\x1b[31;1m\x1b7\x1b[0m\x1b[3;3H\x1b8c",
    );
    differential_case("restore pending wrap", 5, 3, b"abcde\x1b7\x1b[2;1H\x1b8f");
    differential_case(
        "restore origin",
        10,
        6,
        b"\x1b[2;5r\x1b[?6h\x1b7\x1b[?6l\x1b[1;1H\x1b8x",
    );
    differential_case(
        "save with origin off, restore with origin on",
        10,
        6,
        b"\x1b[2;5r\x1b[3;3H\x1b7\x1b[?6h\x1b8\x1b[1;1Hx",
    );
    differential_case(
        "restore clamps after a resize-sized margin",
        10,
        4,
        b"\x1b[4;9H\x1b7\x1b[1;1H\x1b8x",
    );
    // DECSLRM takes CSI s only with the mode on.
    differential_case(
        "CSI s with the margin mode on",
        10,
        4,
        b"\x1b[?69h\x1b[3;6s\x1b[2;1Hxxxxxxxxxxxx",
    );
    differential_case(
        "CSI s with one parameter, mode off",
        10,
        4,
        b"\x1b[3s\x1b[2;1Hxxxxxxxxxxxx",
    );
}

#[test]
fn protected_cells() {
    let dec_on = "\x1b[1\"q";
    let off = "\x1b[0\"q";
    let iso_on = "\x1bV";
    let iso_off = "\x1bW";
    // Protected text in the middle of every row.
    for (name, on, off_seq) in [
        ("dec", dec_on, off),
        ("iso", iso_on, iso_off),
        ("dec then off by 2", dec_on, "\x1b[2\"q"),
    ] {
        let fill = format!(
            "\x1b[H\x1b[2J\x1b[1;1Haaaa{on}BBBB{off_seq}cc\r\nddd{on}EEEEE{off_seq}ff\r\ngggggg{on}HH{off_seq}ii"
        );
        for (op_name, op) in [
            ("EL 0", "\x1b[2;5H\x1b[K"),
            ("EL 1", "\x1b[2;5H\x1b[1K"),
            ("EL 2", "\x1b[2;5H\x1b[2K"),
            ("DECSEL 0", "\x1b[2;5H\x1b[?K"),
            ("DECSEL 1", "\x1b[2;5H\x1b[?1K"),
            ("DECSEL 2", "\x1b[2;5H\x1b[?2K"),
            ("ED 0", "\x1b[2;5H\x1b[J"),
            ("ED 1", "\x1b[2;5H\x1b[1J"),
            ("ED 2", "\x1b[2;5H\x1b[2J"),
            ("DECSED 0", "\x1b[2;5H\x1b[?J"),
            ("DECSED 1", "\x1b[2;5H\x1b[?1J"),
            ("DECSED 2", "\x1b[2;5H\x1b[?2J"),
            ("ECH", "\x1b[2;3H\x1b[8X"),
            ("DCH", "\x1b[2;3H\x1b[3P"),
            ("ICH", "\x1b[2;3H\x1b[3@"),
            ("IL", "\x1b[2;3H\x1b[L"),
            ("DL", "\x1b[2;3H\x1b[M"),
            ("DECALN", "\x1b#8"),
        ] {
            differential_case(
                &format!("protected {name}, {op_name}"),
                12,
                4,
                format!("{fill}{op}Z").as_bytes(),
            );
            // A last mode of ISO sticks even after protection is switched
            // off; a last mode of DEC overrides it again.
            differential_case(
                &format!("protected {name} then dec, {op_name}"),
                12,
                4,
                format!("\x1bV\x1bW{fill}{dec_on}{off}{op}Z").as_bytes(),
            );
        }
    }
    // The protected flag is on printed cells only while the pen has it.
    differential_case(
        "protected pen from a margin print",
        12,
        3,
        b"\x1b[?69h\x1b[3;6s\x1b[1\"qabcdefgh\x1b[0\"qij\x1b[1;1H\x1b[?2J",
    );
}

#[test]
fn screen_alignment() {
    differential_case("DECALN", 8, 4, b"abc\x1b#8");
    differential_case("DECALN resets margins", 8, 5, b"\x1b[2;4r\x1b[?6h\x1b#8x");
    differential_case("DECALN keeps colours", 8, 4, b"\x1b[1;31;42m\x1b#8");
    differential_case("DECALN ignores protection", 8, 4, b"\x1b[1\"qabc\x1b#8");
    differential_case(
        "DECALN resets the left and right margins",
        8,
        4,
        b"\x1b[?69h\x1b[2;5s\x1b#8\x1b[Hxxxxxxxxxxxx",
    );
}

#[test]
fn scrollback_and_regions() {
    // Only a region that starts at the top row and spans the full width
    // pushes rows into scrollback, even with a bottom margin.
    let lines: String = (0..12).map(|i| format!("line{i:02}\r\n")).collect();
    for (name, setup) in [
        ("full screen", ""),
        ("bottom margin only", "\x1b[1;4r"),
        ("top margin", "\x1b[2;4r"),
        ("top margin at the bottom", "\x1b[3;6r"),
        ("left and right margins", "\x1b[?69h\x1b[2;5s"),
        (
            "left and right with a bottom margin",
            "\x1b[?69h\x1b[2;5s\x1b[1;4r",
        ),
        ("one-row region", "\x1b[3;3r"),
    ] {
        let bytes = format!("{setup}\x1b[H{lines}");
        differential_case(&format!("linefeeds, {name}"), 8, 6, bytes.as_bytes());
        let bytes = format!("{setup}\x1b[H{lines}\x1b[3S");
        differential_case(&format!("SU after text, {name}"), 8, 6, bytes.as_bytes());
        let bytes = format!("{setup}\x1b[H{lines}\x1b[2T");
        differential_case(&format!("SD after text, {name}"), 8, 6, bytes.as_bytes());
        let bytes = format!("{setup}\x1b[6;1H\x1bD\x1bD\x1bD\x1bDtail");
        differential_case(
            &format!("IND at the bottom, {name}"),
            8,
            6,
            bytes.as_bytes(),
        );
        let bytes = format!("{lines}{setup}\x1b[1;1H\x1bM\x1bM\x1bMhead");
        differential_case(&format!("RI at the top, {name}"), 8, 6, bytes.as_bytes());
    }
    differential_case("ED 22", 8, 4, b"a\r\nb\r\nc\x1b[22J");
    differential_case("ED 22 on a blank screen", 8, 4, b"\x1b[22J");
    differential_case(
        "ED 22 with a background",
        8,
        4,
        b"a\x1b[44m\x1b[3;1H \x1b[22J",
    );
    differential_case("ED 22 keeps the cursor", 8, 4, b"a\r\nb\x1b[2;2H\x1b[22Jx");
    differential_case("ED 22 resets a pending wrap", 4, 3, b"abcd\x1b[22Jx");
    differential_case(
        "ED 22 with a trailing blank row",
        8,
        4,
        b"a\r\n\r\n\r\n\x1b[22J",
    );
    differential_case(
        "ED 22 with a colour only",
        8,
        4,
        b"\x1b[31m\x1b[3;3H \x1b[22J",
    );
    differential_case("ED 22 with margins", 8, 5, b"a\r\nb\r\nc\x1b[2;4r\x1b[22J");
}

#[test]
fn soft_wrap_state_after_row_moves() {
    // Four lines of 13 characters at 10 columns: rows 1, 3, 5 and 7 wrap.
    let fill = "\x1b[H\x1b[2JaaaaaaaaaaAAA\r\nbbbbbbbbbbBBB\r\nccccccccccCCC\r\nddddddddddDDD";
    for ops in [
        "",
        "\x1b[3;1H\x1b[L",
        "\x1b[3;1H\x1b[3L",
        "\x1b[3;1H\x1b[99L",
        "\x1b[3;1H\x1b[2M",
        "\x1b[3;1H\x1b[99M",
        "\x1b[2;1H\x1b[L",
        "\x1b[3;6r\x1b[4;1H\x1b[L",
        "\x1b[3;1H\x1b[M",
        "\x1b[2;1H\x1b[M",
        "\x1b[4;1H\x1b[2M",
        "\x1b[3;6r\x1b[4;1H\x1b[M",
        "\x1b[3;6r\x1b[3;1H\x1b[L",
        "\x1b[3;6r\x1b[3;1H\x1b[M",
        "\x1b[2;5r\x1b[2;1H\x1b[L",
        "\x1b[2;5r\x1b[2;1H\x1b[M",
        "\x1b[2;5r\x1b[S",
        "\x1b[2;5r\x1b[T",
        "\x1b[2;5r\x1b[2;1H\x1bM",
        "\x1b[2;5r\x1b[5;1H\x1bD",
        "\x1b[3;6r\x1b[6;1H\x1bD",
        "\x1b[?69h\x1b[3;8s\x1b[3;3H\x1b[L",
        "\x1b[?69h\x1b[3;8s\x1b[3;3H\x1b[M",
        "\x1b[3;1H\x1b[2K",
        "\x1b[3;1H\x1b[K",
        "\x1b[2;1H\x1b[P",
        "\x1b[2;1H\x1b[X",
        "\x1b[2;1H\x1b[@",
        "\x1b[2;1H\x1b[J",
    ] {
        let bytes = format!("{fill}{ops}");
        differential_case(
            &format!("wrap state after {ops:?}"),
            10,
            8,
            bytes.as_bytes(),
        );
    }
    // The row above the top row is the newest scrollback row: IL and DL at
    // the top break its soft wrap too (Ghostty's `pin.up(1)` crosses into
    // scrollback). Found by the reflow tests, where the stale wrap joined
    // the scrollback row with the screen.
    for op in ["\x1b[H\x1b[M", "\x1b[H\x1b[L", "\x1b[H\x1b[3M"] {
        let bytes = format!("0123456789abc\r\n\n\r\n\r\n{op}");
        differential_case(
            &format!("wrap of the scrollback row after {op:?}"),
            10,
            5,
            bytes.as_bytes(),
        );
    }
}

#[test]
fn rows_move_across_a_page_boundary() {
    // 64 rows make a page in kimbo-vt, so this puts the active area across
    // two pages and moves rows between them.
    let feeds = "\n".repeat(61);
    for op in [
        "\x1b[1;1H\x1b[L",
        "\x1b[1;1H\x1b[M",
        "\x1b[1;1H\x1b[2L",
        "\x1b[1;1H\x1b[3M",
        "\x1b[S",
        "\x1b[T",
        "\x1b[2;5r\x1b[S",
        "\x1b[2;5r\x1b[T",
        "\x1b[2;4r\x1b[4;1H\x1bD",
        "\x1b[2;4r\x1b[2;1H\x1bM",
    ] {
        let bytes = format!("{feeds}1AAAA\r\n2BBBB\r\n3CCCC\r\n4DDDD\r\n5EEEE{op}");
        differential_case(&format!("page boundary {op:?}"), 10, 5, bytes.as_bytes());
    }
}

#[test]
fn styled_rows_move_with_their_styles() {
    // Styles and backgrounds travel with the rows and cells that move.
    let fill = "\x1b[H\x1b[2J\x1b[31mred\x1b[0m\r\n\x1b[1;42mbold on green\x1b[0m\r\n\x1b[4mul\x1b[0m\r\n\x1b[44m \x1b[0mplain\r\n\x1b[38;5;99mviolet";
    for op in [
        "\x1b[2;1H\x1b[L",
        "\x1b[2;1H\x1b[M",
        "\x1b[2;3H\x1b[2@",
        "\x1b[2;3H\x1b[2P",
        "\x1b[2;3H\x1b[3X",
        "\x1b[41m\x1b[2;1H\x1b[L",
        "\x1b[41m\x1b[2;1H\x1b[M",
        "\x1b[41m\x1b[2;3H\x1b[2@",
        "\x1b[41m\x1b[2;3H\x1b[2P",
        "\x1b[41m\x1b[2;3H\x1b[3X",
        "\x1b[41m\x1b[S",
        "\x1b[41m\x1b[T",
        "\x1b[41m\x1b[2;4r\x1b[4;1H\x1bD",
        "\x1b[41m\x1b[2;4r\x1b[2;1H\x1bM",
        "\x1b[41m\x1b[5;1H\x1bD",
        "\x1b[41m\x1b#8",
        "\x1b[?69h\x1b[2;6s\x1b[2;3H\x1b[L",
        "\x1b[?69h\x1b[2;6s\x1b[2;3H\x1b[M",
        "\x1b[?69h\x1b[2;6s\x1b[41m\x1b[S",
        "\x1b[?69h\x1b[2;6s\x1b[41m\x1b[2;3H\x1b[2'}",
        "\x1b[?69h\x1b[2;6s\x1b[41m\x1b[2;3H\x1b[2'~",
    ] {
        let bytes = format!("{fill}{op}");
        differential_case(&format!("styled rows {op:?}"), 12, 5, bytes.as_bytes());
    }
}

/// The alternate screen keeps no scrollback, so a scroll can leave a row
/// that continues a wrap at the top with no row above it. Editing at its
/// start must not look for one (kimbo-vt used to panic here).
#[test]
fn continued_top_row_without_scrollback() {
    for edit in ["\x1b[X", "\x1b[P", "\x1b[@", "\x1b[K", "\x1b[1K", "Z"] {
        let bytes = format!("\x1b[?1049ha\u{1f600}\r\n\x1b[H{edit}");
        differential_case(
            &format!("continued top row, {edit:?}"),
            2,
            2,
            bytes.as_bytes(),
        );
    }
}
