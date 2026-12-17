//! kimbo-vt's Unicode tables against Ghostty's, for every Unicode scalar
//! value: the width of each codepoint alone (`ghostty_unicode_codepoint_width`)
//! and the clusters it forms (`ghostty_unicode_grapheme_width`, Ghostty's own
//! segmentation and cluster width rules), with probe codepoints chosen so
//! that every grapheme break class, the "zero width in a cluster" flag and
//! the emoji variation base flag change some result.
//!
//! The terminal-level comparison (each codepoint fed to both engines) is in
//! `differential_unicode.rs`.

use kimbo_vt::unicode;
use libghostty_vt::unicode as gu;

fn all_chars() -> impl Iterator<Item = char> {
    (0..=0x10FFFFu32).filter_map(char::from_u32)
}

/// Mismatching codepoints as ranges, for a readable failure.
fn ranges(cps: &[u32]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < cps.len() {
        let start = cps[i];
        let mut end = start;
        while i + 1 < cps.len() && cps[i + 1] == end + 1 {
            i += 1;
            end = cps[i];
        }
        out.push(if start == end {
            format!("U+{start:04X}")
        } else {
            format!("U+{start:04X}..U+{end:04X}")
        });
        i += 1;
    }
    format!("{} codepoints: {}", cps.len(), out.join(", "))
}

#[test]
fn widths_match_ghostty_for_every_scalar_value() {
    let mismatched: Vec<u32> = all_chars()
        .filter(|&c| unicode::width(c) != gu::codepoint_width(c))
        .map(u32::from)
        .collect();
    assert!(
        mismatched.is_empty(),
        "width differs for {}",
        ranges(&mismatched)
    );
}

/// One codepoint of each grapheme break class (and the variation
/// selectors), in uucode's order.
const PROBES: &[char] = &[
    'a',         // Other
    '\u{0600}',  // Prepend
    '\u{1F1E6}', // Regional_Indicator
    '\u{0903}',  // SpacingMark
    '\u{1100}',  // L
    '\u{1160}',  // V
    '\u{11A8}',  // T
    '\u{AC00}',  // LV
    '\u{AC01}',  // LVT
    '\u{200D}',  // ZWJ
    '\u{200C}',  // ZWNJ
    '\u{1F600}', // Extended_Pictographic
    '\u{1F44D}', // Emoji_Modifier_Base
    '\u{1F3FB}', // Emoji_Modifier
    '\u{0300}',  // InCB Extend
    '\u{094D}',  // InCB Linker (Extend)
    '\u{1CF5}',  // InCB Linker (Other)
    '\u{0915}',  // InCB Consonant
    unicode::VS15,
    unicode::VS16,
];

/// The sequences each codepoint `c` is measured in.
fn sequences(c: char) -> Vec<Vec<char>> {
    let mut seqs = vec![vec![c]];
    for &p in PROBES {
        seqs.push(vec![p, c]);
        seqs.push(vec![c, p]);
    }
    // State-dependent rules: after an Indic linker (GB9c), inside an emoji
    // ZWJ sequence (GB11) and after a regional indicator pair (GB12/13).
    seqs.push(vec!['\u{094D}', c, '\u{0915}']);
    seqs.push(vec!['\u{1F600}', c, '\u{200D}', '\u{1F600}']);
    seqs.push(vec!['\u{1F600}', '\u{200D}', c]);
    seqs.push(vec!['\u{1F1E6}', '\u{1F1E6}', c]);
    seqs.push(vec!['\u{1F1E6}', c, '\u{1F1E6}']);
    seqs
}

#[test]
fn grapheme_clusters_match_ghostty_for_every_scalar_value() {
    let mut mismatched = Vec::new();
    let mut first = None;
    for c in all_chars() {
        for seq in sequences(c) {
            let kimbo = unicode::grapheme_width(&seq);
            let ghostty = gu::grapheme_width(&seq);
            if kimbo != ghostty {
                first.get_or_insert((seq.clone(), kimbo, ghostty));
                mismatched.push(u32::from(c));
                break;
            }
        }
    }
    assert!(
        mismatched.is_empty(),
        "clusters differ for {}; first: {:x?} kimbo={:?} ghostty={:?}",
        ranges(&mismatched),
        first
            .as_ref()
            .map(|f| f.0.iter().map(|&c| u32::from(c)).collect::<Vec<_>>()),
        first.as_ref().map(|f| f.1),
        first.as_ref().map(|f| f.2),
    );
}
