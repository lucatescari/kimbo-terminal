// Ported from Ghostty (MIT), src/unicode/main.zig and src/unicode/grapheme.zig
// at vt-1.0.2.

use super::*;

fn brk(a: u32, b: u32, state: &mut BreakState) -> bool {
    let a = char::from_u32(a).unwrap();
    let b = char::from_u32(b).unwrap();
    grapheme_break(props(a).grapheme_break(), props(b).grapheme_break(), state)
}

fn gw(cps: &[u32]) -> (usize, u8) {
    let chars: Vec<char> = cps.iter().map(|&c| char::from_u32(c).unwrap()).collect();
    grapheme_width(&chars)
}

fn effect(a: u32, b: u32) -> WidthEffect {
    width_effect(char::from_u32(a).unwrap(), char::from_u32(b).unwrap())
}

#[test]
fn tables_are_unicode_18() {
    assert_eq!(UNICODE_VERSION, "18.0.0");
}

// Ghostty: main.zig "codepointWidth".
#[test]
fn codepoint_width() {
    // Narrow (width 1)
    assert_eq!(width('a'), 1);
    assert_eq!(width(' '), 1);
    assert_eq!(width('\u{10FFFF}'), 1);

    // C0/C1 control characters (width 0)
    assert_eq!(width('\u{00}'), 0);
    assert_eq!(width('\u{07}'), 0);
    assert_eq!(width('\u{1B}'), 0);
    assert_eq!(width('\u{7F}'), 0);
    assert_eq!(width('\u{80}'), 0);

    // Zero-width codepoints. Ghostty also checks the surrogate U+D800,
    // which is not a Rust `char`.
    assert_eq!(width('\u{0301}'), 0);
    assert_eq!(width('\u{200B}'), 0);
    assert_eq!(width('\u{200D}'), 0);
    assert_eq!(width('\u{FE0F}'), 0);

    // Wide (width 2)
    assert_eq!(width('\u{4E00}'), 2);
    assert_eq!(width('\u{FF21}'), 2);
    assert_eq!(width('\u{AC00}'), 2);
    assert_eq!(width('\u{1F600}'), 2);
    assert_eq!(width('\u{1F1E6}'), 2);
    assert_eq!(width('\u{2E3B}'), 2);
}

// Ghostty: grapheme.zig "grapheme break: emoji modifier".
#[test]
fn grapheme_break_emoji_modifier() {
    let mut state = BreakState::default();
    assert!(!brk(0x261D, 0x1F3FF, &mut state));
    let mut state = BreakState::default();
    assert!(brk(0x22, 0x1F3FF, &mut state));
}

// Ghostty: grapheme.zig "long emoji zwj sequences".
#[test]
fn long_emoji_zwj_sequences() {
    // 👩‍👩‍👧‍👦 (family: woman, woman, girl, boy), then `_`.
    let cps = [
        0x1F469, 0x200D, 0x1F469, 0x200D, 0x1F467, 0x200D, 0x1F466, 0x5F,
    ];
    let mut state = BreakState::default();
    for pair in cps.windows(2).take(6) {
        assert!(!brk(pair[0], pair[1], &mut state), "{pair:x?}");
    }
    assert!(brk(0x1F466, 0x5F, &mut state));
}

// Ghostty: grapheme.zig "grapheme width: variation selectors".
#[test]
fn grapheme_width_variation_selectors() {
    assert_eq!(effect(0x2764, 0xFE0F), WidthEffect::Wide);
    assert_eq!(effect(0x23, 0xFE0E), WidthEffect::Narrow);
    assert_eq!(effect('x' as u32, 0xFE0F), WidthEffect::Ignore);

    assert_eq!(gw(&[0x2764, 0xFE0F]), (2, 2));
    assert_eq!(gw(&[0x23, 0xFE0F]), (2, 2));
    assert_eq!(gw(&['x' as u32, 0xFE0F]), (2, 1));
    assert_eq!(gw(&['x' as u32, 0xFE0F, 0xFE0F]), (3, 1));
    assert_eq!(gw(&[0x23, 0xFE0E]), (2, 1));
    assert_eq!(gw(&[0x231A, 0xFE0E]), (2, 1));
    assert_eq!(gw(&[0x231A, 0xFE0E, 0xFE0F]), (3, 1));
    assert_eq!(gw(&[0x1F3F4, 0x200D, 0x2620, 0xFE0F]), (4, 2));
}

// Ghostty: grapheme.zig "grapheme width: emoji sequences".
#[test]
fn grapheme_width_emoji_sequences() {
    assert_eq!(gw(&[0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467]), (5, 2));
    assert_eq!(gw(&[0x23, 0xFE0F, 0x20E3]), (3, 2));
    assert_eq!(gw(&['1' as u32, 0x20E3]), (2, 1));
    assert_eq!(gw(&[0x1F44B, 0x1F3FF]), (2, 2));
}

// Ghostty: grapheme.zig "grapheme width: emoji modifiers widen text-default bases".
#[test]
fn grapheme_width_emoji_modifiers_widen_text_default_bases() {
    let bases = [
        0x261D, 0x26F9, 0x270C, 0x270D, 0x1F3CB, 0x1F3CC, 0x1F574, 0x1F575, 0x1F590,
    ];
    for base in bases {
        assert_eq!(gw(&[base]), (1, 1), "{base:x}");
        for modifier in 0x1F3FB..0x1F400 {
            assert_eq!(effect(base, modifier), WidthEffect::Wide);
            assert_eq!(gw(&[base, modifier]), (2, 2), "{base:x} {modifier:x}");
        }
    }
    assert_eq!(gw(&['a' as u32, 0x1F3FB]), (1, 1));
    assert_eq!(gw(&[0x1F3FB]), (1, 2));
    assert_eq!(gw(&[0x0600, 'a' as u32]), (2, 2));
    assert_eq!(gw(&[0x0600, 0x1F3FB]), (2, 2));
}

// Ghostty: grapheme.zig "grapheme width: spacing marks can widen narrow clusters".
#[test]
fn grapheme_width_spacing_marks_can_widen_narrow_clusters() {
    let mark = (0..=0x10FFFFu32)
        .filter_map(char::from_u32)
        .find(|&c| {
            let p = props(c);
            if p.width() != 1 || p.width_zero_in_grapheme() {
                return false;
            }
            let mut state = BreakState::default();
            !grapheme_break(props('a').grapheme_break(), p.grapheme_break(), &mut state)
        })
        .expect("a narrow mark that joins `a`");
    assert_eq!(props(mark).width(), 1);
    assert!(!props(mark).width_zero_in_grapheme());
    assert_eq!(grapheme_width(&['a', mark]), (2, 2));
}

// Ghostty: grapheme.zig "grapheme width: segmentation".
#[test]
fn grapheme_width_segmentation() {
    assert_eq!(gw(&['a' as u32]), (1, 1));
    assert_eq!(gw(&['a' as u32, 'b' as u32]), (1, 1));
    assert_eq!(gw(&[0x1F1E6, 0x1F1E7, 0x1F1E8]), (2, 2));
    assert_eq!(gw(&[0x1F1E8]), (1, 2));
    assert_eq!(gw(&[]), (0, 0));
    assert_eq!(gw(&[0x0301, 0x0302]), (2, 0));
}

// The Unicode 18 break cases of uucode's grapheme.zig ("Unicode 18 Indic
// linker boundaries and overlapping emoji sequences"), which Ghostty's
// tables are built from: GB9c with linkers, and its overlap with GB11.
#[test]
fn unicode_18_indic_linker_and_emoji_boundaries() {
    let cases: &[(&[u32], &[bool])] = &[
        (&[0x094D, 0x0915], &[false]),
        (&[0x0061, 0x094D, 0x0915], &[false, false]),
        (&[0x094D, 0x0300, 0x200D, 0x0915], &[false, false, false]),
        (&[0x094D, 0x094D, 0x0915], &[false, false]),
        (&[0x0915, 0x0300, 0x0915], &[false, true]),
        (&[0x094D, 0x0915, 0x0300, 0x0915], &[false, false, true]),
        (&[0x094D, 0x200C, 0x0300, 0x0915], &[false, false, true]),
        (&[0x094D, 0x0903, 0x0915], &[false, true]),
        (&[0x094D, 0x1F3FB, 0x0915], &[true, true]),
        (&[0x0061, 0x1CF5, 0x0300, 0x0915], &[true, false, false]),
        (&[0x0061, 0x1CF6, 0x0915], &[true, false]),
        (&[0x0061, 0x11A3A, 0x11A0B], &[true, false]),
        (&[0x11A3A, 0x0061], &[true]),
        (
            &[0x1F600, 0x094D, 0x0300, 0x200D, 0x1F600],
            &[false, false, false, false],
        ),
        (&[0x1F600, 0x094D, 0x0300, 0x0915], &[false, false, false]),
        (
            &[0x1F600, 0x094D, 0x200C, 0x200D, 0x1F600],
            &[false, false, false, false],
        ),
        (&[0x1F600, 0x094D, 0x200C, 0x0915], &[false, false, true]),
        (&[0x1F44D, 0x1F3FB, 0x094D, 0x0915], &[false, false, false]),
        (&[0x1F600, 0x1CF5, 0x0915], &[true, false]),
    ];
    for (cps, breaks) in cases {
        let mut state = BreakState::default();
        let got: Vec<bool> = cps
            .windows(2)
            .map(|pair| brk(pair[0], pair[1], &mut state))
            .collect();
        assert_eq!(&got, breaks, "{cps:x?}");
    }
}

/// The break table is the rule function applied to every key.
#[test]
fn break_table_matches_the_rules() {
    for state in 0..BreakState::COUNT {
        for gb1 in 0..GraphemeBreak::COUNT {
            for gb2 in 0..GraphemeBreak::COUNT {
                let s = BreakState(state as u8);
                let (g1, g2) = (GraphemeBreak::ALL[gb1], GraphemeBreak::ALL[gb2]);
                let mut by_rule = s;
                let expected = compute_break(g1, g2, &mut by_rule);
                let mut by_table = s;
                assert_eq!(grapheme_break(g1, g2, &mut by_table), expected);
                assert_eq!(by_table, by_rule);
            }
        }
    }
}
