//! Differential cases for Unicode printing: widths, wide characters and
//! their spacer cells, zero-width codepoints and grapheme clusters, with
//! mode 2027 on (the default of both engines here, see `GhosttyTerminal`)
//! and off.

#[path = "../../../crates/kimbo-vt/tests/support/mixed_stream.rs"]
mod mixed_stream;

use kimbo_vt::{Config, Terminal};
use vt_reference::{compare_dumps, differential_case, GhosttyTerminal};

const CORPUS: &str = include_str!("../../../crates/kimbo-vt/tests/data/unicode-corpus.txt");

const MODE_2027_OFF: &str = "\x1b[?2027l";

/// The corpus as the terminal gets it: lines ending in CR LF.
fn corpus_bytes() -> Vec<u8> {
    CORPUS.replace('\n', "\r\n").into_bytes()
}

#[test]
fn corpus_matches_at_widths_10_79_and_80() {
    for cols in [10, 79, 80] {
        let bytes = corpus_bytes();
        differential_case(&format!("unicode corpus at {cols}"), cols, 30, &bytes);
        let mut off = MODE_2027_OFF.as_bytes().to_vec();
        off.extend_from_slice(&bytes);
        differential_case(
            &format!("unicode corpus at {cols}, mode 2027 off"),
            cols,
            30,
            &off,
        );
    }
}

/// Each corpus line printed again over itself shifted by one column, so
/// every character lands on halves of wide characters already there.
#[test]
fn corpus_overwritten_at_an_offset_matches() {
    for cols in [10, 79, 80] {
        for off in ["", MODE_2027_OFF] {
            let mut bytes = off.as_bytes().to_vec();
            for line in CORPUS.lines() {
                bytes
                    .extend_from_slice(format!("\x1b[2J\x1b[H{line}\x1b[H\x1b[C{line}").as_bytes());
                bytes.extend_from_slice(
                    format!("\x1b[3;1H{line}\x1b[3;2H\u{1F600}x\u{4E2D}").as_bytes(),
                );
            }
            differential_case(
                &format!("unicode corpus overwritten at {cols}{off:?}"),
                cols,
                8,
                &bytes,
            );
        }
    }
}

/// Wide characters and clusters at the right edge, at a right margin, in a
/// one-column region, without autowrap and in insert mode.
#[test]
fn wide_characters_at_edges_and_margins_match() {
    let cases: &[(&str, &str)] = &[
        ("wide at the edge", "\x1b[1;5H\u{1F600}"),
        (
            "wide at the right margin",
            "\x1b[?69h\x1b[1;4s\x1b[1;4H\u{1F600}x",
        ),
        (
            "wide in a one-column region",
            "\x1b[?69h\x1b[2;2s\x1b[1;2H\u{1F600}\u{1F600}",
        ),
        (
            "wide without autowrap",
            "\x1b[?7l\x1b[1;5H\u{1F600}x\u{1F600}",
        ),
        (
            "wide in insert mode",
            "abcd\x1b[1;2H\x1b[4h\u{1F600}\u{4E2D}",
        ),
        (
            "wide right of the right margin",
            "\x1b[?69h\x1b[1;2s\x1b[1;4H\u{1F600}\u{1F600}",
        ),
        ("vs16 at the edge", "\x1b[1;5H\u{2764}\u{FE0F}"),
        (
            "vs16 at the right margin",
            "\x1b[?69h\x1b[1;3s\x1b[1;3H#\u{FE0F}",
        ),
        ("vs15 with pending wrap", "abc\u{2614}\u{FE0E}x"),
        (
            "zwj widening at the edge",
            "\x1b[1;5H\u{263A}\u{200D}\u{2764}",
        ),
        ("zero width at column 0", "\u{301}\u{200D}a"),
        ("charset with wide", "\x1b(0\u{1F600}q\x1b(Bq"),
        ("single shift then combining", "a\x1bN\u{301}b"),
        (
            "protected wide",
            "\x1b[1\"q\u{1F600}\x1b[0\"q\x1b[1;1H\x1b[?K",
        ),
        ("rep of a wide", "\u{4E2D}\x1b[3b"),
        ("rep of a combining mark", "a\u{301}\x1b[2b"),
        (
            "over a wrapped wide",
            "abcd\u{1F600}\x1b[2;1Hx\x1b[1;1Habcd\u{1F600}\x1b[2;2Hy",
        ),
    ];
    for (name, input) in cases {
        for off in ["", MODE_2027_OFF] {
            let bytes = format!("{off}{input}");
            differential_case(&format!("{name}{off:?}"), 5, 4, bytes.as_bytes());
        }
    }
}

/// Edits across wide characters and spacer heads: ECH, ICH, DCH, IL and
/// DL, with and without margins, and after a region scroll that moves a
/// row under a wrapped row (Ghostty's `wrap_continuation`).
#[test]
fn edits_across_wide_characters_match() {
    // Row 0 ends in a spacer head; row 1 continues it with a wide
    // character at column 0.
    const W: &str = "abcde\u{4E2D}f\u{4E2D}\r\n\u{1F600}xy\u{4E8C}";
    let edits: &[(&str, &str)] = &[
        ("ECH on a tail", "\x1b[2;2H\x1b[X"),
        ("ECH at a continued row's start", "\x1b[2;1H\x1b[X"),
        ("ECH over two wide", "\x1b[2;2H\x1b[3X"),
        ("ECH on the spacer head", "\x1b[1;6H\x1b[X"),
        ("ICH on a tail", "\x1b[2;2H\x1b[@"),
        ("ICH pushes a wide off", "\x1b[2;1H\x1b[2@"),
        ("DCH on a tail", "\x1b[2;2H\x1b[P"),
        ("DCH before the spacer head", "\x1b[1;5H\x1b[P"),
        ("DCH at a continued row's start", "\x1b[2;1H\x1b[P"),
        ("IL at the continued row", "\x1b[2;1H\x1b[L"),
        ("DL at the wrapped row", "\x1b[1;1H\x1b[M"),
        ("DL at the continued row", "\x1b[2;1H\x1b[M"),
        ("EL right from a tail", "\x1b[2;2H\x1b[K"),
        ("EL left to a head", "\x1b[2;3H\x1b[1K"),
        ("margins ECH", "\x1b[?69h\x1b[2;4s\x1b[2;2H\x1b[X"),
        ("margins ICH", "\x1b[?69h\x1b[2;4s\x1b[2;2H\x1b[@"),
        ("margins DCH", "\x1b[?69h\x1b[2;4s\x1b[2;2H\x1b[P"),
        ("margins IL", "\x1b[?69h\x1b[2;4s\x1b[1;2H\x1b[L"),
        ("margins DL", "\x1b[?69h\x1b[2;4s\x1b[1;2H\x1b[M"),
        (
            "margins DL from the left",
            "\x1b[?69h\x1b[1;5s\x1b[1;1H\x1b[M",
        ),
        (
            "margins IL at the right edge",
            "\x1b[?69h\x1b[3;6s\x1b[1;3H\x1b[L",
        ),
        ("margins DECIC", "\x1b[?69h\x1b[2;5s\x1b[2;2H\x1b[2'}"),
        ("margins DECDC", "\x1b[?69h\x1b[2;5s\x1b[2;2H\x1b[2'~"),
    ];
    for (name, edit) in edits {
        let bytes = format!("{W}\x1b[41m{edit}");
        differential_case(name, 6, 4, bytes.as_bytes());
    }

    // The reproducer from the Task 9 review: a region scroll moves a row
    // that does not continue a wrap under the wrapped row 0, so ECH at
    // its start must leave row 0's spacer head alone.
    differential_case(
        "region scroll keeps wrap_continuation",
        5,
        4,
        "\x1b[2;4r\x1b[1;1Habcd\u{4E2D}\r\n\u{4E2D}x\x1b[4;1H\n\x1b[2;1H\x1b[41m\x1b[X".as_bytes(),
    );
    // The same with DCH, ICH and EL at the moved row's start.
    for (name, edit) in [("DCH", "\x1b[P"), ("ICH", "\x1b[@"), ("EL 1", "\x1b[1K")] {
        let bytes = format!(
            "\x1b[2;4r\x1b[1;1Habcd\u{4E2D}\r\n\u{4E2D}x\x1b[4;1H\n\x1b[2;1H\x1b[41m{edit}"
        );
        differential_case(
            &format!("region scroll then {name}"),
            5,
            4,
            bytes.as_bytes(),
        );
    }
}

/// Ghostty's "Zalgo" test text (`res/glitch.txt`): stacks of combining
/// marks, past the per-cell cap.
#[test]
fn glitch_text_matches() {
    let glitch = include_str!("../../../crates/kimbo-vt/tests/data/glitch.txt");
    let bytes = glitch.replace('\n', "\r\n").repeat(3);
    for off in ["", MODE_2027_OFF] {
        let input = format!("{off}{bytes}");
        differential_case(&format!("glitch text{off:?}"), 30, 30, input.as_bytes());
    }
}

// Ruling R11: Task 4's mixed stream (`basic.rs`) through both engines.
#[test]
fn mixed_stream_matches() {
    let stream = mixed_stream::mixed_stream();
    differential_case("basic.rs mixed stream", 80, 24, &stream);
}

/// Feeds `bytes` to both engines and returns the first few differences
/// between their dumps.
fn diff(k: &mut Terminal, g: &mut GhosttyTerminal, bytes: &[u8]) -> Vec<String> {
    k.feed(bytes);
    g.feed(bytes);
    let mut out = compare_dumps(&k.dump(), &g.dump())
        .err()
        .unwrap_or_default();
    out.truncate(6);
    out
}

/// The printable scalar values: everything but C0, DEL and C1 controls.
fn printable() -> impl Iterator<Item = char> {
    (0x20u32..=0x10FFFF)
        .filter_map(char::from_u32)
        .filter(|c| !matches!(u32::from(*c), 0x7F..=0x9F))
}

/// The line each codepoint is tested in: after `a` (combining marks attach
/// to it), after an emoji in the same batch of non-ASCII (clusters across
/// the batched path), after a text-default emoji (VS16 and skin tones
/// widen it), and before `b` and `x` (breaks after it).
fn probe_line(c: char) -> String {
    format!("a{c}b\u{1F600}{c}x\u{2764}{c}")
}

fn engines(off: bool, cols: u16, rows: u16) -> (Terminal, GhosttyTerminal) {
    let mut k = Terminal::new(cols, rows, Config::default());
    let mut g = GhosttyTerminal::new(cols, rows, 10_000);
    if off {
        k.feed(MODE_2027_OFF.as_bytes());
        g.feed(MODE_2027_OFF.as_bytes());
    }
    (k, g)
}

/// Every scalar value printed through both engines, mode 2027 on and off:
/// the cursor must end in the same column, so every codepoint takes the
/// same number of columns and joins the same neighbours in both.
#[test]
fn every_scalar_value_moves_the_cursor_like_ghostty() {
    for off in [false, true] {
        let (mut k, mut g) = engines(off, 40, 2);
        let mut bad: Vec<String> = Vec::new();
        let mut count = 0;
        for c in printable() {
            let bytes = format!("\r\x1b[2K{}", probe_line(c));
            k.feed(bytes.as_bytes());
            g.feed(bytes.as_bytes());
            let (kc, gc) = (k.cursor(), g.cursor());
            if (kc.x, kc.y) != gc {
                count += 1;
                if bad.len() < 20 {
                    bad.push(format!(
                        "U+{:04X}: kimbo {:?} ghostty {gc:?}",
                        u32::from(c),
                        (kc.x, kc.y)
                    ));
                }
            }
        }
        assert!(
            count == 0,
            "mode 2027 {}: {count} codepoints differ:\n{}",
            if off { "off" } else { "on" },
            bad.join("\n")
        );
    }
}

/// Codepoints that behave alike in the print path: the same Unicode
/// properties (width, grapheme break class, emoji variation base), on the
/// same side of U+00FF, and not a variation selector (those are matched by
/// value). A few of each class, and every codepoint up to U+00FF, are
/// compared cell by cell.
#[test]
fn every_property_class_prints_like_ghostty() {
    use std::collections::BTreeMap;
    let mut classes: BTreeMap<(u16, bool, u32), Vec<char>> = BTreeMap::new();
    for c in printable() {
        let vs = if c == '\u{FE0E}' || c == '\u{FE0F}' {
            u32::from(c)
        } else {
            0
        };
        let latin1 = u32::from(c) <= 0xFF;
        let key = (
            props_bits(c),
            latin1,
            if latin1 { u32::from(c) } else { vs },
        );
        classes.entry(key).or_default().push(c);
    }
    let mut picks: Vec<char> = Vec::new();
    for members in classes.values() {
        let n = members.len();
        for i in [0, n / 3, n / 2, 2 * n / 3, n - 1] {
            if !picks.contains(&members[i]) {
                picks.push(members[i]);
            }
        }
    }
    const ROWS: u16 = 64;
    for off in [false, true] {
        let (mut k, mut g) = engines(off, 16, ROWS);
        let mut failures = Vec::new();
        for chunk in picks.chunks(usize::from(ROWS)) {
            let mut bytes = String::from("\x1b[2J");
            for (y, &c) in chunk.iter().enumerate() {
                bytes.push_str(&format!("\x1b[{};1H{}", y + 1, probe_line(c)));
            }
            let d = diff(&mut k, &mut g, bytes.as_bytes());
            if !d.is_empty() {
                let cps: Vec<String> = chunk
                    .iter()
                    .map(|c| format!("{:04X}", u32::from(*c)))
                    .collect();
                failures.push(format!(
                    "2027 {} [{}]: {}",
                    if off { "off" } else { "on" },
                    cps.join(" "),
                    d.join("; ")
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
    assert!(classes.len() > 50, "{} classes", classes.len());
}

/// The packed property bits kimbo-vt's tables hold for `c` (compared with
/// Ghostty's in `differential_unicode_tables`).
fn props_bits(c: char) -> u16 {
    let p = kimbo_vt::unicode::props(c);
    u16::from(p.width())
        | u16::from(p.width_zero_in_grapheme()) << 2
        | (p.grapheme_break() as u16) << 3
        | u16::from(p.emoji_vs_base()) << 8
}
