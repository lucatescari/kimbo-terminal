//! The engine's public API end to end: feed bytes, read the grid back.

use kimbo_vt::storage::cell::Color;
use kimbo_vt::{Config, Damage, GridDump, Terminal};

#[path = "support/mixed_stream.rs"]
mod mixed_stream;
use mixed_stream::mixed_stream;

fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(cols, rows, Config::default())
}

fn texts(rows: &[kimbo_vt::DumpRow]) -> Vec<String> {
    rows.iter().map(|r| r.text()).collect()
}

#[test]
fn prints_and_wraps() {
    let mut t = term(5, 3);
    t.feed(b"abcdefg");
    let d = t.dump();
    assert_eq!(d.active[0].text(), "abcde");
    assert!(d.active[0].soft_wrapped);
    assert_eq!(d.active[1].text(), "fg");
    assert!(!d.active[1].soft_wrapped);
    assert_eq!((d.cursor.x, d.cursor.y), (2, 1));
}

#[test]
fn crlf_and_scrollback() {
    let mut t = term(5, 2);
    t.feed(b"1\r\n2\r\n3");
    let d = t.dump();
    assert_eq!(texts(&d.scrollback), ["1"]);
    assert_eq!(texts(&d.active), ["2", "3"]);
}

#[test]
fn sgr_truecolor_cell() {
    let mut t = term(5, 2);
    t.feed(b"\x1b[38;2;1;2;3mX");
    let d = t.dump();
    let cell = &d.active[0].cells[0];
    assert_eq!(cell.text, "X");
    assert_eq!(cell.style.fg, Color::Rgb(1, 2, 3));
    assert_eq!(cell.style.bg, Color::Default);
}

#[test]
fn split_feed_matches_whole_feed() {
    let stream = mixed_stream();
    assert!(stream.len() >= 4096);
    let mut whole = term(80, 24);
    whole.feed(&stream);
    let expected = whole.dump();
    // The stream must actually have scrolled and styled something, or the
    // comparison proves little.
    assert!(!expected.scrollback.is_empty(), "stream scrolls");
    assert!(
        expected
            .active
            .iter()
            .flat_map(|r| &r.cells)
            .any(|c| !c.style.is_default()),
        "stream leaves styled cells"
    );
    for chunk in 1..=17 {
        let mut t = term(80, 24);
        for part in stream.chunks(chunk) {
            t.feed(part);
        }
        let got = t.dump();
        assert!(
            got == expected,
            "chunk size {chunk}:\n{}",
            got.diff(&expected).join("\n")
        );
    }
}

#[test]
fn damage_reports_changed_rows() {
    let mut t = term(10, 6);
    t.feed(b"\x1b[4;1H");
    // Everything is new before the first call.
    assert_eq!(t.take_damage(), Damage::Full);
    assert_eq!(t.take_damage(), Damage::Rows(vec![]));
    t.feed(b"x");
    assert_eq!(t.take_damage(), Damage::Rows(vec![3]));
    assert_eq!(t.take_damage(), Damage::Rows(vec![]));
    // Scrolling moves every row.
    t.feed(b"\x1b[6;1H\n");
    assert_eq!(t.take_damage(), Damage::Full);
}

#[test]
fn two_terminals_are_independent() {
    let mut a = term(20, 4);
    let mut b = term(20, 4);
    b.feed(b"\x1b[1;38;2;9;9;9mbee\r\nline two");
    let before: GridDump = b.dump();
    let b_cursor = b.cursor();

    // Same style, wrapping, scrolling into scrollback and erasing in `a`.
    a.feed(b"\x1b[1;38;2;9;9;9m");
    for _ in 0..50 {
        a.feed(b"aaaaaaaaaaaaaaaaaaaaaaaaa\r\n");
    }
    a.feed(b"\x1b[2J\x1b[H\x1b[0mreset\x07");
    a.resize(7, 3);

    assert_eq!(b.dump(), before);
    assert_eq!(b.cursor(), b_cursor);
    assert!(b.drain_events().next().is_none(), "a's bell is a's alone");
    assert_eq!(a.drain_events().count(), 1);

    // And `b` still behaves like a fresh terminal fed the same bytes.
    let mut fresh = term(20, 4);
    fresh.feed(b"\x1b[1;38;2;9;9;9mbee\r\nline two");
    assert_eq!(fresh.dump(), b.dump());
}
