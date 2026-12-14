//! Differential cases for resize and reflow (Task 10): both engines are fed
//! the same bytes, resized mid-stream, and compared after every resize.
//!
//! Most cases end by printing a marker so the cursor position and a pending
//! wrap left by the resize show up in the cells, and by restoring a saved
//! cursor where one was saved. A case that differs from Ghostty belongs in
//! `differences.toml`, not here.

use vt_reference::{differential_steps, Step};

use Step::{Feed, Resize};

const SCROLLBACK: usize = 10_000;

fn case(name: &str, cols: u16, rows: u16, steps: &[Step<'_>]) {
    differential_steps(name, cols, rows, SCROLLBACK, steps);
}

/// `text`, then each size in turn, then the marker `X`.
fn sizes(name: &str, cols: u16, rows: u16, text: &str, to: &[(u16, u16)]) {
    let mut steps = vec![Feed(text.as_bytes())];
    steps.extend(to.iter().map(|&(c, r)| Resize(c, r)));
    steps.push(Feed(b"X"));
    case(name, cols, rows, &steps);
    // The same with the marker printed after every resize.
    let mut steps = vec![Feed(text.as_bytes())];
    for &(c, r) in to {
        steps.push(Resize(c, r));
        steps.push(Feed(b"X"));
    }
    case(&format!("{name}, marker after each"), cols, rows, &steps);
}

/// Width sequences that shrink, grow and cross the text's own widths.
const WIDTHS: [&[(u16, u16)]; 6] = [
    &[(5, 6)],
    &[(20, 6)],
    &[(3, 6), (10, 6)],
    &[(7, 6), (13, 6), (4, 6), (10, 6)],
    &[(1, 6), (10, 6)],
    &[(11, 6), (9, 6), (12, 6), (8, 6)],
];

fn for_widths(name: &str, text: &str) {
    for (i, to) in WIDTHS.iter().enumerate() {
        sizes(&format!("{name}, widths {i}"), 10, 6, text, to);
    }
}

#[test]
fn reflow_plain_text() {
    for_widths("one short line", "hello");
    for_widths("one full line", "0123456789");
    for_widths("a soft-wrapped line", "0123456789abcdefghijKLM");
    for_widths("two lines", "0123456789abc\r\nshort");
    for_widths("blank line between", "abc\r\n\r\ndefghijklmnop");
    for_widths("trailing spaces", "ab        \r\ncd");
    for_widths("hard line exactly full", "0123456789\r\n0123456789");
    for_widths(
        "fills the screen",
        "line1\r\nline2 is longer\r\nline3\r\nline4 also wraps around\r\nline5\r\nline6",
    );
}

#[test]
fn reflow_with_scrollback() {
    let mut text = String::new();
    for i in 0..40 {
        text.push_str(&format!("{i}:{}\r\n", "x".repeat(i % 23)));
    }
    text.push_str("end");
    for_widths("forty lines", &text);
    // Without a final newline the cursor sits after text on a wrapped row.
    for_widths("forty lines no end", &text[..text.len() - 3]);
}

#[test]
fn reflow_moves_the_cursor_with_its_text() {
    let text = "0123456789abcdefghijKLM\r\nnext line";
    for (name, cup) in [
        ("on wrapped row start", "\x1b[1;1H"),
        ("mid first row", "\x1b[1;5H"),
        ("end of first row", "\x1b[1;10H"),
        ("mid continuation", "\x1b[2;4H"),
        ("after text on continuation", "\x1b[3;6H"),
        ("in blanks after text", "\x1b[3;9H"),
        ("on next line", "\x1b[4;3H"),
        ("in blank rows below", "\x1b[6;7H"),
    ] {
        for_widths(&format!("cursor {name}"), &format!("{text}{cup}"));
    }
}

#[test]
fn pending_wrap_survives_or_resolves() {
    for (name, text) in [
        ("full row", "ABCDEFGHIJ"),
        ("full wrapped row", "ABCDEFGHIJKLMNOPQRST"),
        ("full row wide end", "ABCDEFGH\u{754c}"),
    ] {
        for_widths(&format!("pending wrap {name}"), text);
    }
}

#[test]
fn saved_cursor_follows_reflow() {
    for (name, text) in [
        (
            "on wrapped text",
            "0123456789abcdefghijKLM\x1b[2;3H\x1b7\x1b[6;1H",
        ),
        ("with pending wrap", "0123456789\x1b7\r\n"),
        ("on blank row", "abc\x1b[5;4H\x1b7\x1b[1;1H"),
        ("after wrapped text", "0123456789abcde\x1b7\r\nmore"),
    ] {
        for (i, to) in WIDTHS.iter().enumerate() {
            let mut steps = vec![Feed(text.as_bytes())];
            steps.extend(to.iter().map(|&(c, r)| Resize(c, r)));
            steps.push(Feed(b"\x1b8X"));
            case(&format!("saved cursor {name}, widths {i}"), 10, 6, &steps);
        }
    }
}

#[test]
fn wide_characters_at_the_new_edge() {
    let wide = "\u{4e00}\u{4e8c}\u{4e09}\u{56db}\u{4e94}\u{516d}";
    for_widths("wide only", wide);
    for_widths("wide offset by one", &format!("a{wide}{wide}"));
    for_widths("wide with spacer head", &format!("abcdefghi{wide}"));
    for_widths(
        "wide and narrow lines",
        &format!("a{wide}\r\nb{wide}b\r\n{wide}"),
    );
    for_widths(
        "emoji clusters",
        "a\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}b\u{1f1e9}\u{1f1ea}cde\u{301}f\u{2764}\u{fe0f}",
    );
    for_widths(
        "combining marks",
        "e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}",
    );
}

#[test]
fn styles_move_with_their_cells() {
    for_widths(
        "sgr runs",
        "\x1b[31mred\x1b[1;44mboldblue\x1b[0m plain \x1b[38;2;1;2;3mrgb text here\x1b[0m",
    );
    for_widths(
        "background erase",
        "\x1b[41mab\x1b[K\r\n\x1b[42m\x1b[2K\x1b[0mtext",
    );
    for_widths("protected cells", "ab\x1b[1\"qprotected\x1b[0\"qtail");
}

#[test]
fn rows_only() {
    let text = "a\r\nb\r\nc\r\nd\r\ne\r\nf";
    for (name, cup) in [
        ("cursor at bottom", ""),
        ("cursor at top", "\x1b[1;1H"),
        ("cursor in the middle", "\x1b[3;1H"),
    ] {
        for to in [
            &[(10, 3)][..],
            &[(10, 10)],
            &[(10, 3), (10, 8)],
            &[(10, 1), (10, 6)],
            &[(10, 2), (10, 1), (10, 12)],
        ] {
            sizes(
                &format!("rows only, {name}, {to:?}"),
                10,
                6,
                &format!("{text}{cup}"),
                to,
            );
        }
    }
    // Blank rows below the cursor go first when shrinking.
    sizes(
        "rows only, trailing blanks",
        10,
        6,
        "a\r\nb",
        &[(10, 2), (10, 6)],
    );
    sizes(
        "rows only, background rows",
        10,
        6,
        "a\r\n\x1b[41m\x1b[2K\x1b[0m\r\nb\x1b[1;1H",
        &[(10, 2), (10, 6)],
    );
    sizes(
        "rows only, wrapped trailing row",
        10,
        6,
        "a\r\n0123456789\x1b[1;1H",
        &[(10, 2), (10, 6)],
    );
}

#[test]
fn rows_and_cols_together() {
    let text = "0123456789abcdefghijKLM\r\nshort\r\nanother long line here";
    for to in [
        &[(5, 3)][..],
        &[(20, 10)],
        &[(5, 12)],
        &[(20, 2)],
        &[(3, 3), (30, 30), (10, 6)],
    ] {
        sizes(&format!("rows and cols {to:?}"), 10, 6, text, to);
    }
}

#[test]
fn wraparound_off_does_not_reflow() {
    for_widths("wraparound off", "\x1b[?7l0123456789\r\nabcdefghijklmn");
    // Reflow resumes once wraparound is back on.
    sizes(
        "wraparound back on",
        10,
        6,
        "0123456789abc\x1b[?7l",
        &[(5, 6), (10, 6)],
    );
}

#[test]
fn alternate_screen_does_not_reflow() {
    let text = "0123456789abcdefghijKLM\r\nshort\r\nthird line\r\n4\r\n5\r\n6";
    for (i, to) in WIDTHS.iter().enumerate() {
        sizes(
            &format!("alt screen, widths {i}"),
            10,
            6,
            &format!("\x1b[?1049h{text}"),
            to,
        );
        // The primary under it reflows while the alternate is shown.
        let mut steps = vec![Feed(text.as_bytes()), Feed(b"\x1b[?1049halt")];
        steps.extend(to.iter().map(|&(c, r)| Resize(c, r)));
        steps.push(Feed(b"\x1b[?1049lX"));
        case(&format!("primary under alt, widths {i}"), 10, 6, &steps);
    }
    for to in [&[(10, 3)][..], &[(10, 3), (10, 8)], &[(4, 2), (12, 9)]] {
        sizes(
            &format!("alt screen rows {to:?}"),
            10,
            6,
            &format!("\x1b[?1049h{text}\x1b[2;2H"),
            to,
        );
    }
}

// With a scrollback limit that the reflow crosses. kimbo-vt keeps exactly
// the limit by design and Ghostty keeps whole pages, so only a single
// narrowing is compared (the newest rows both keep). Once kimbo-vt has
// evicted rows Ghostty still has, a later widening rewraps different
// history and the two cannot agree; `ghostty_reflow.rs` checks the exact limit instead.
#[test]
fn small_scrollback_limit() {
    let mut text = String::new();
    for i in 0..30 {
        text.push_str(&format!("{i:02}-{}\r\n", "y".repeat(i % 15)));
    }
    for to in [(4, 6), (3, 2), (7, 9)] {
        let steps = [Feed(text.as_bytes()), Resize(to.0, to.1), Feed(b"X")];
        differential_steps(&format!("scrollback 12, {to:?}"), 10, 6, 12, &steps);
    }
}

/// A stream of about 2 KB: text with wide characters that land on the
/// right margin at 80 columns and at other widths, styles and line breaks.
fn extremes_stream() -> String {
    let mut s = String::new();
    let mut i = 0u32;
    while s.len() < 2048 {
        match i % 6 {
            0 => s.push_str(&"a".repeat(79)),
            1 => s.push('\u{4e2d}'),
            2 => s.push_str("\x1b[1;32mgreen\x1b[0m \u{1f600}\u{1f600} "),
            3 => s.push_str("\r\n"),
            4 => s.push_str(&format!("{i} \u{ff21}\u{ff22}\u{ff23} e\u{301}")),
            _ => s.push_str(&"b".repeat(13 + (i as usize % 7))),
        }
        i += 1;
    }
    s
}

const EXTREMES: [(u16, u16); 4] = [(1, 1), (300, 5), (13, 40), (80, 24)];

// The plan's case: wide characters at the margin, then 80x24 -> 1x1 ->
// 300x5 -> 13x40 -> 80x24, in the primary and in the alternate screen.
#[test]
fn resize_extremes_match_ghostty() {
    let stream = extremes_stream();
    assert!(stream.len() >= 2048);
    for (name, prefix) in [("primary", ""), ("alternate", "\x1b[?1049h")] {
        let text = format!("{prefix}{stream}");
        let mut steps = vec![Feed(text.as_bytes())];
        steps.extend(EXTREMES.iter().map(|&(c, r)| Resize(c, r)));
        steps.push(Feed(b"X"));
        case(&format!("extremes, {name}"), 80, 24, &steps);
    }
    // And with output between the resizes.
    let mut steps = vec![Feed(stream.as_bytes())];
    for &(c, r) in &EXTREMES {
        steps.push(Resize(c, r));
        steps.push(Feed(stream.as_bytes()));
    }
    case("extremes, output between", 80, 24, &steps);
}

/// Pseudo-random streams and sizes, hyperlinks and prompt marks among
/// them. Each round feeds a random stream, then
/// resizes, and both engines are compared after every resize. The
/// scrollback is large enough that its limit never applies (see
/// `small_scrollback_limit`).
#[test]
fn random_streams_and_resizes() {
    let alphabet: &[&str] = &[
        "a",
        "b",
        "xyz",
        " ",
        "\r\n",
        "\r\n",
        "\n",
        "\r",
        "\u{4e00}",
        "\u{1f600}",
        "e\u{301}",
        "\x1b[31m",
        "\x1b[0m",
        "\x1b[44m",
        "\x1b[K",
        "\x1b[2J",
        "\x1b[H",
        "\x1b[3;4H",
        "\x1b[A",
        "\x1b[2C",
        "\x1b7",
        "\x1b8",
        "\t",
        "\x08",
        "0123456789",
        "\x1b[?7l",
        "\x1b[?7h",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b[L",
        "\x1b[M",
        "\x1b[2;4r",
        // A region from the top over all but the last row: line feeds at
        // its bottom scroll into history under a pinned row.
        "\x1b[1;4r",
        "\x1b[r",
        "\x1b[S",
        "\x1b[T",
        "\x1bM",
        "\x1b[J",
        "\x1b[1J",
        "\x1b[3J",
        "\x1b[P",
        "\x1b[@",
        "\x1b[X",
        "\x1b#8",
        "\x1b[?47h",
        "\x1b[?47l",
        "\x1b[?1047h",
        "\x1b[?1047l",
        "\x1b[4h",
        "\x1b[4l",
        "\x1bc",
        // Hyperlinks (Task 11): implicit and explicit ids, and the end.
        "\x1b]8;;http://a\x07",
        "\x1b]8;id=x;http://b\x1b\\",
        "\x1b]8;;\x07",
        // Prompt marks (Task 11), so prompt redraw on resize is covered.
        "\x1b]133;A\x07",
        "\x1b]133;A;redraw=last\x07",
        "\x1b]133;A;k=s\x07",
        "\x1b]133;B\x07",
        "\x1b]133;I\x07",
        "\x1b]133;C\x07",
        "\x1b]133;D;0\x07",
    ];
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..1000 {
        let mut stream = String::new();
        for _ in 0..(next() % 200) {
            stream.push_str(alphabet[(next() % alphabet.len() as u64) as usize]);
        }
        let mut steps_owned: Vec<(String, (u16, u16))> = Vec::new();
        for _ in 0..(1 + next() % 6) {
            let cols = 1 + (next() % 20) as u16;
            let rows = 1 + (next() % 10) as u16;
            let mut tail = String::new();
            for _ in 0..(next() % 30) {
                tail.push_str(alphabet[(next() % alphabet.len() as u64) as usize]);
            }
            steps_owned.push((tail, (cols, rows)));
        }
        let mut steps = vec![Feed(stream.as_bytes())];
        for (tail, (c, r)) in &steps_owned {
            steps.push(Resize(*c, *r));
            steps.push(Feed(tail.as_bytes()));
        }
        steps.push(Feed(b"\x1b8X"));
        differential_steps(&format!("random round {round}"), 8, 5, SCROLLBACK, &steps);
    }
}
