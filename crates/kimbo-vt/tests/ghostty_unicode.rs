// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Unicode printing through the public API: widths, wide characters and
//! grapheme clusters as the dump shows them. The ports of Ghostty's print
//! tests that look at cell internals (width roles, stored codepoints,
//! pending wrap, dirty rows) are in `src/terminal/unicode_tests.rs`; the
//! comparisons with Ghostty itself are in
//! `tools/vt-reference/tests/differential_unicode.rs`.

use kimbo_vt::{Config, GraphemeWidthMethod, Mode, Terminal};

const CORPUS: &str = include_str!("data/unicode-corpus.txt");

fn corpus_bytes() -> Vec<u8> {
    CORPUS.replace('\n', "\r\n").into_bytes()
}

fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(cols, rows, Config::default())
}

#[test]
fn grapheme_clustering_is_on_by_default_as_in_ghostty() {
    // Ghostty's `grapheme-width-method = unicode` default turns mode 2027
    // on, and a full reset keeps it.
    let mut t = term(10, 2);
    assert!(t.modes().get(Mode::GraphemeCluster));
    t.feed(b"\x1b[?2027l\x1bc");
    assert!(t.modes().get(Mode::GraphemeCluster));

    let mut legacy = Terminal::new(
        10,
        2,
        Config {
            grapheme_width_method: GraphemeWidthMethod::Legacy,
            ..Config::default()
        },
    );
    assert!(!legacy.modes().get(Mode::GraphemeCluster));
    legacy.feed(b"\x1b[?2027h\x1bc");
    assert!(!legacy.modes().get(Mode::GraphemeCluster));
}

#[test]
fn a_family_emoji_is_one_wide_cell_with_mode_2027_and_three_without() {
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let mut t = term(10, 2);
    t.feed(family.as_bytes());
    let d = t.dump();
    assert_eq!(d.active[0].cells[0].text, family);
    assert_eq!(d.active[0].cells[0].width, 2);
    assert_eq!(d.active[0].cells[1].width, 0);
    assert_eq!((d.cursor.x, d.cursor.y), (2, 0));

    let mut t = term(10, 2);
    t.feed(b"\x1b[?2027l");
    t.feed(family.as_bytes());
    let d = t.dump();
    assert_eq!(d.active[0].cells[0].text, "\u{1F468}\u{200D}");
    assert_eq!(d.active[0].cells[2].text, "\u{1F469}\u{200D}");
    assert_eq!(d.active[0].cells[4].text, "\u{1F467}");
    assert_eq!(d.cursor.x, 6);
}

#[test]
fn widths_of_common_text() {
    let mut t = term(40, 2);
    t.feed("a\u{4E2D}\u{1F600}\u{E9}e\u{301}\u{2500}\u{2764}\u{FE0F}\u{1F1EF}\u{1F1F5}".as_bytes());
    let d = t.dump();
    let widths: Vec<u8> = d.active[0].cells[..12].iter().map(|c| c.width).collect();
    // a, 中 (2), 😀 (2), é, e + combining acute, ─, ❤️ (2), 🇯🇵 (2).
    assert_eq!(widths, [1, 2, 0, 2, 0, 1, 1, 1, 2, 0, 2, 0]);
    assert_eq!(d.active[0].cells[6].text, "e\u{301}");
    assert_eq!(d.cursor.x, 12);
}

/// The corpus fed in pieces of every size from 1 to 17 bytes (UTF-8
/// sequences and grapheme clusters split across feeds) gives the same
/// screen as one feed, at widths 10, 79 and 80, mode 2027 on and off.
#[test]
fn corpus_split_feed_matches_whole_feed() {
    for cols in [10, 79, 80] {
        for off in [false, true] {
            let mut bytes = Vec::new();
            if off {
                bytes.extend_from_slice(b"\x1b[?2027l");
            }
            bytes.extend_from_slice(&corpus_bytes());
            let mut whole = term(cols, 30);
            whole.feed(&bytes);
            let expected = whole.dump();
            for chunk in 1..=17 {
                let mut t = term(cols, 30);
                for part in bytes.chunks(chunk) {
                    t.feed(part);
                }
                let got = t.dump();
                assert!(
                    got == expected,
                    "cols {cols}, 2027 off {off}, chunk {chunk}:\n{}",
                    got.diff(&expected).join("\n")
                );
            }
        }
    }
}

/// Every row of the corpus at every width: each wide cell is followed by
/// its spacer, and the text reads back in order.
#[test]
fn corpus_rows_are_consistent() {
    for cols in [10, 79, 80] {
        let mut t = term(cols, 200);
        t.feed(&corpus_bytes());
        let d = t.dump();
        let mut text = String::new();
        for row in &d.active {
            assert_eq!(row.cells.len(), usize::from(cols));
            for (x, cell) in row.cells.iter().enumerate() {
                if cell.width == 2 {
                    assert_eq!(
                        row.cells[x + 1].width,
                        0,
                        "cols {cols}: tail after a wide cell"
                    );
                }
                if cell.width > 0 {
                    text.push_str(if cell.text.is_empty() {
                        " "
                    } else {
                        &cell.text
                    });
                }
            }
            if !row.soft_wrapped {
                text.truncate(text.trim_end_matches(' ').len());
                text.push('\n');
            }
        }
        // As in Ghostty, a variation selector that does not apply to its
        // base (VS15 after U+1F600) and, with mode 2027, a zero-width
        // codepoint that starts a cluster (U+200B, U+2060) are dropped.
        let no_vs = |s: &str| s.replace(['\u{FE0E}', '\u{FE0F}', '\u{200B}', '\u{2060}'], "");
        assert!(
            no_vs(&text).starts_with(&no_vs(CORPUS.trim_end())),
            "cols {cols}: corpus does not read back:\n{text}"
        );
    }
}
