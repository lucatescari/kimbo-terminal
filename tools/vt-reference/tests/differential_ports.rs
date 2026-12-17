//! Differential cases for the byte streams of the `Screen.zig` and
//! `stream.zig` ports of Task 17 (`crates/kimbo-vt/tests/ghostty_screen.rs`
//! and `ghostty_stream.rs`). Ghostty's own tests call `Screen` methods or
//! record stream actions; the ports turn each into the sequence the
//! terminal sends for it, so these check that kimbo-vt and Ghostty agree
//! on what those sequences do. Each case ends with a marker, so the cursor
//! position shows in the cells.

use vt_reference::{differential_steps, Step};

fn case(name: &str, cols: u16, rows: u16, scrollback: usize, bytes: &str) {
    let marked = format!("{bytes}Z");
    differential_steps(
        name,
        cols,
        rows,
        scrollback,
        &[Step::Feed(marked.as_bytes())],
    );
}

#[test]
fn screen_ports_match_ghostty() {
    let p = "\x1b[1\"qPROTECTED\x1b[0\"q";
    let cases: Vec<(&str, u16, u16, usize, String)> = vec![
        (
            "no scrollback large",
            80,
            2,
            0,
            (0..1000).map(|i| format!("{i}\r\n")).collect::<String>() + "1000",
        ),
        (
            "style accumulates",
            80,
            24,
            10_000,
            "\x1b[1m\x1b[3mA\x1b[1;3;38;5;100mB\x1b[0;1;3;38;5;100mC\x1b[1;0mD\x1b[1m\x1b[mE\x1b[1mF\x1b[22mG".into(),
        ),
        (
            "clear rows protected",
            80,
            24,
            10_000,
            format!("UNPROTECTED{p}UNPROTECTED\r\n{p}UNPROTECTED{p}\x1b[?2J"),
        ),
        (
            "erase history",
            5,
            5,
            10_000,
            "A\r\nB\r\nC\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[3J".into(),
        ),
        (
            "scrolling with bg",
            10,
            3,
            0,
            "\x1b[48;2;155;0;0m1ABCD\r\n2EFGH\r\n3IJKL\n".into(),
        ),
        ("single row with scrollback", 10, 1, 10_000, "1ABCD\n".into()),
        (
            "region up simple",
            5,
            5,
            0,
            "1ABCD\r\n2EFGH\r\n3IJKL\r\n4MNOP\r\n5QRST\x1b[1;3r\x1b[3;2H\x1bD".into(),
        ),
        (
            "region up spans pages",
            10,
            5,
            10_000,
            "\r\n".repeat(65)
                + "\x1b[H1A\r\n2B\r\n3C\r\n4D\r\n5E\x1b[4;1H\x1b[48;2;255;0;0m\x1b[2;4r\x1b[4;1H\x1bD",
        ),
        (
            "region up styled erased row",
            5,
            3,
            0,
            "\x1b[1m1ABCD\x1b[0m\r\n2EFGH\r\n3IJKL\x1b[1;3r\x1b[3;1H\x1bD".into(),
        ),
        (
            "scroll and clear ignore blank lines",
            10,
            3,
            10_000,
            "1ABCD\r\n2EFGH\x1b[22J\x1b[1;1H3ABCD\r\n\x1b[22J\x1b[1;1HX".into(),
        ),
        ("scroll and clear empty", 10, 3, 10_000, "\x1b[22J".into()),
        (
            "scroll above same page",
            10,
            3,
            10_000,
            "\x1b[48;2;155;0;0m1ABCD\r\n2EFGH\r\n3IJKL\x1b[1;2r\x1b[2;1H\x1bD".into(),
        ),
        (
            "recycled region row",
            5,
            5,
            0,
            "\x1b]133;A\x071ABCD2EFGH3IJKL4MNOP5QRS\x1b]133;C\x07\x1b[1;3r\x1b[3;2H\x1bD".into(),
        ),
        (
            "recycled bottom row",
            5,
            3,
            0,
            "\x1b]133;A\x071ABCD2EFGH3IJK\x1b]133;C\x07\x1b[3;1H\n".into(),
        ),
        (
            "recycled single row",
            5,
            1,
            0,
            "\x1b]133;A\x071ABCD\x1b]133;C\x07\n".into(),
        ),
    ];
    for (name, cols, rows, scrollback, bytes) in &cases {
        case(name, *cols, *rows, *scrollback, bytes);
    }
}

/// Ghostty's "linefeed on single row screen prunes cursor page" stream:
/// bold, linked text wrapped on a 3x1 screen with a scrollback limit of 0
/// lines, widened to 80 columns, then 70 linefeeds and a `b`.
fn single_row_steps() -> (Vec<u8>, Vec<u8>) {
    let mut bytes = b"\x1b[1m\x1b]8;;http://example.com\x1b\\".to_vec();
    bytes.extend(std::iter::repeat_n(b'a', 103));
    (bytes, vec![b'\n'; 70])
}

/// With a limit of 0 lines Ghostty still keeps the rows of the page it
/// cannot prune whole, and widening reflows them back onto the screen (23
/// `a`s); kimbo-vt keeps no history, so one `a` is left. The same
/// page-granular pruning as the "alt ED 22" entry; both approved by the
/// owner. The `differences.toml` entry of kind `steps` records the exact
/// lines; every other compared step (the linefeeds and the `b` after the
/// resize) must agree.
#[test]
fn zero_scrollback_reflow() {
    let (bytes, lfs) = single_row_steps();
    differential_steps(
        "zero-scrollback reflow",
        3,
        1,
        0,
        &[
            Step::Feed(&bytes),
            Step::Resize(80, 1),
            Step::Feed(&lfs),
            Step::Feed(b"b"),
        ],
    );
    // The alternate screen, which keeps no scrollback in either engine,
    // agrees.
    let mut alt = b"\x1b[?1049h".to_vec();
    alt.extend_from_slice(&bytes);
    differential_steps(
        "single row reflow on the alternate screen",
        3,
        1,
        10_000,
        &[
            Step::Feed(&alt),
            Step::Resize(80, 1),
            Step::Feed(&lfs),
            Step::Feed(b"b"),
        ],
    );
}

/// A status line pinned below a scrolling region at 10x5 (`CSI 1;4 r`),
/// with output scrolling above it: every line feed at the region's bottom
/// is Ghostty's `cursorScrollAbove`. `lines` lines of output, some with a
/// background pen and some with an OSC 8 link, the status row redrawn
/// every fifth line with its own background and link. Long runs cross
/// kimbo-vt's 64-row pages many times.
fn status_line_stream(lines: usize, pen: &str) -> String {
    let mut s = String::from("\x1b[5;1H\x1b[44m\x1b]8;;http://status\x1b\\STATUS\x1b]8;;\x1b\\\x1b[K\x1b[0m\x1b[1;4r\x1b[4;1H");
    for i in 0..lines {
        s.push_str(pen);
        if i % 3 == 0 {
            s.push_str(&format!("\x1b]8;;http://l/{i}\x1b\\L{i}\x1b]8;;\x1b\\ x"));
        } else {
            s.push_str(&format!("line {i}"));
        }
        // The line feed comes before the reset, so a scroll fills the
        // new row with the pen's background.
        s.push_str("\r\n\x1b[0m");
        if i % 5 == 4 {
            s.push_str(&format!(
                "\x1b7\x1b[5;1H\x1b[42m\x1b]8;;http://s/{i}\x1b\\S{i}\x1b]8;;\x1b\\\x1b[K\x1b[0m\x1b8"
            ));
        }
    }
    s
}

#[test]
fn status_line_region_scroll_matches_ghostty() {
    // Default pen (the new row is left as the moved row left it), a
    // background pen (the new row is filled) and a pen that changes per
    // line; lengths before, at and past one and two 64-row pages; no,
    // small and default scrollback.
    let pens = ["", "\x1b[48;2;155;0;0m", "\x1b[1;45m"];
    for scrollback in [0, 7, 10_000] {
        for lines in [10, 59, 60, 61, 64, 65, 70, 130, 200] {
            for (k, pen) in pens.iter().enumerate() {
                let bytes = status_line_stream(lines, pen);
                // Compare part-way too: the steps are compared at the end
                // and after every resize, and a resize to the same size
                // changes nothing.
                let half = bytes.len() / 2;
                let cut = bytes[..half].rfind("\r\n").map_or(half, |i| i + 2);
                differential_steps(
                    &format!("status line {lines} lines, pen {k}, scrollback {scrollback}"),
                    10,
                    5,
                    scrollback,
                    &[
                        Step::Feed(&bytes.as_bytes()[..cut]),
                        Step::Resize(10, 5),
                        Step::Feed(&bytes.as_bytes()[cut..]),
                    ],
                );
            }
        }
    }
}

#[test]
fn stream_ports_match_ghostty() {
    let fill = "\x1b[H\x1b[2J\x1b[1\"qP\x1b[0\"qbc\r\nabc\r\nabc\x1b[2;2H";
    let fill_protected = format!("{fill}\x1b[3;1H\x1b[1\"qP\x1b[0\"q\x1b[2;2H");
    let mut cases: Vec<(String, u16, u16, String)> = Vec::new();
    for ed in ["?J", "?0J", "?1J", "?2J", "J", "0J", "1J", "2J", ">0J"] {
        let setup = if ed.starts_with('?') {
            &fill_protected
        } else {
            fill
        };
        cases.push((format!("ED {ed}"), 5, 3, format!("{setup}\x1b[{ed}")));
    }
    for el in ["?K", "?0K", "?1K", "?2K", "K", "0K", "1K", "2K", "<1K"] {
        cases.push((
            format!("EL {el}"),
            5,
            3,
            format!("a\x1b[1\"qP\x1b[0\"qcde\x1b[1;3H\x1b[{el}"),
        ));
    }
    for (name, s) in [
        ("SM RM dec", "\x1b[?6h\x1b[?6l\x1b[6 hA"),
        ("SM RM ansi", "\x1b[4hab\x1b[Hx\x1b[4l\x1b[>4hy"),
        ("SM unknown", "\x1b[6h\x1b[?6h\x1b[6l\x1b[5;5HA"),
        ("DECSTR", "\x1b[4h\x1b[!pab\x1b[Hc"),
        ("not DECSTR", "\x1b[4h\x1b[?!p\x1b[$pab\x1b[Hc"),
        ("restore mode", "\x1b[3;4H\x1b[?42r"),
        ("DECSCA", "\x1b[1\"q\x1b[2\"qAB\x1b[1\"qCD\x1b[0\"qEF\x1b[?2J"),
        ("ICH", "abc\x1b[1;1H\x1b[2@\x1b[?2@\x1b[0@"),
        (
            "DECIC DECDC",
            "abcdef\r\nabcdef\x1b[1;2H\x1b['}\x1b[3'}\x1b[0'~\x1b[5'~\x1b[3}\x1b[3~",
        ),
        ("DECBI DECFI", "\x1b[1;5H\x1b6\x1b9\x1b9"),
        ("SCOSC SCORC", "\x1b[2;3H\x1b[s\x1b[5;9H\x1b[u"),
        (
            "tab stops",
            "\x1b[1;9H\x1b[2W\r\tA\x1b[3g\x1b[1;4H\x1b[W\x1b[1;7H\x1b[0W\x1b[>W\x1b[99W\r\t\tB\x1b[?2W\x1b[?1;2;3W\r\t\t\tC",
        ),
        ("tab reset", "\x1b[3g\x1b[?5W\r\t\tA\x1b[1;17H\x1b[g\x1b[0g\r\t\tB"),
        ("tab clear overflow", "\x1b[388888888888888888888888888888888888g\x1b[0m\r\t\t"),
    ] {
        cases.push((name.into(), 40, 5, s.into()));
    }
    for (name, cols, rows, bytes) in &cases {
        case(name, *cols, *rows, 10_000, bytes);
    }
}
