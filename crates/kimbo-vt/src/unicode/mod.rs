// Ported from Ghostty (MIT), src/unicode/grapheme.zig, src/unicode/props.zig
// and src/unicode/main.zig at vt-1.0.2, and from uucode (MIT)
// src/grapheme.zig (`computeGraphemeBreakNoControl`), the library Ghostty
// builds its tables with.

//! Unicode widths and grapheme clusters, as Ghostty vt-1.0.2 computes them.
//!
//! Every codepoint has packed [`Props`] in a generated two-stage table
//! ([`tables`], made by `scripts/gen-unicode.sh` from the Unicode 18 data
//! Ghostty builds from). A lookup is two loads: the block of the codepoint's
//! top bits, then the entry. The print path never looks up ASCII, and treats
//! every codepoint up to U+00FF as one column, as Ghostty's `print` does.
//!
//! Widths: 0 for controls, combining and enclosing marks, default-ignorable
//! codepoints (ZWJ, variation selectors) and other codepoints that take no
//! column of their own; 2 for East Asian Wide and Fullwidth (which includes
//! the emoji with emoji presentation) and regional indicators; 1 otherwise.
//!
//! Grapheme breaks follow Unicode's rules for extended grapheme clusters
//! without the control rules (the parser never prints controls), with the
//! emoji modifier rule of UTS #51 that uucode adds. [`grapheme_break`] is a
//! lookup in a table of every (state, property, property) key, built at
//! compile time from [`compute_break`].
//!
//! Inside a cluster, [`width_effect`] says how a continuing codepoint changes
//! the cluster's width: VS16 after a valid base makes it wide, VS15 narrow,
//! an invalid variation selector is dropped, and any codepoint that is not
//! zero-width in a cluster (a skin tone modifier, a spacing mark, an emoji
//! after ZWJ) makes it wide.
//!
//! [`tables::UNICODE_VERSION`] names the Unicode version.

#[rustfmt::skip]
mod tables;

#[cfg(test)]
mod tests;

pub use tables::UNICODE_VERSION;

/// A codepoint's properties packed in 16 bits, Ghostty's `Properties`:
/// bits 0 and 1 the width, bit 2 whether the codepoint is zero-width inside
/// a cluster, bits 3 to 7 its [`GraphemeBreak`], bit 8 whether it is a base
/// of an emoji variation sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Props(u16);

impl Props {
    /// Columns the codepoint takes on its own: 0, 1 or 2.
    #[inline(always)]
    pub fn width(self) -> u8 {
        (self.0 & 0b11) as u8
    }

    /// Whether the codepoint adds no width when it continues a cluster.
    #[inline(always)]
    pub fn width_zero_in_grapheme(self) -> bool {
        self.0 & 0b100 != 0
    }

    #[inline(always)]
    pub fn grapheme_break(self) -> GraphemeBreak {
        GraphemeBreak::ALL[usize::from((self.0 >> 3) & 0x1F)]
    }

    /// Whether the codepoint followed by VS15 or VS16 is a valid emoji
    /// variation sequence.
    #[inline(always)]
    pub fn emoji_vs_base(self) -> bool {
        self.0 & 0x100 != 0
    }
}

/// The properties of `c`.
#[inline(always)]
pub fn props(c: char) -> Props {
    let cp = c as usize;
    let block = usize::from(tables::STAGE1[cp >> 8]);
    Props(tables::STAGE2[(block << 8) | (cp & 0xFF)])
}

/// The width of `c` in columns: 0, 1 or 2 (Ghostty's `codepointWidth`). A
/// cluster's width can differ; see [`grapheme_width`].
#[inline]
pub fn width(c: char) -> u8 {
    props(c).width()
}

/// Grapheme cluster break property, without the control classes (uucode's
/// `GraphemeBreakNoControl`). The order is the table encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum GraphemeBreak {
    Other,
    Prepend,
    RegionalIndicator,
    SpacingMark,
    L,
    V,
    T,
    Lv,
    Lvt,
    Zwj,
    Zwnj,
    ExtendedPictographic,
    EmojiModifierBase,
    EmojiModifier,
    IndicConjunctBreakExtend,
    IndicConjunctBreakLinkerExtend,
    IndicConjunctBreakLinkerOther,
    IndicConjunctBreakConsonant,
}

impl GraphemeBreak {
    pub const COUNT: usize = 18;

    pub const ALL: [GraphemeBreak; 32] = {
        use GraphemeBreak::*;
        [
            Other,
            Prepend,
            RegionalIndicator,
            SpacingMark,
            L,
            V,
            T,
            Lv,
            Lvt,
            Zwj,
            Zwnj,
            ExtendedPictographic,
            EmojiModifierBase,
            EmojiModifier,
            IndicConjunctBreakExtend,
            IndicConjunctBreakLinkerExtend,
            IndicConjunctBreakLinkerOther,
            IndicConjunctBreakConsonant,
            // Unused encodings.
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
            Other,
        ]
    };
}

/// What the break rules remember between two calls (uucode's `BreakState`):
/// bit 0 "after an Indic linker", bits 1 and 2 the sequence being matched
/// (0 none, 1 emoji, 2 regional indicators).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BreakState(pub(crate) u8);

impl BreakState {
    /// Number of encodings, the impossible one (regional indicators after a
    /// linker) included.
    pub const COUNT: usize = 6;
}

/// The break rule itself (uucode's `computeGraphemeBreakNoControl`): whether
/// there is a cluster break between a codepoint with property `gb1` and the
/// next one with `gb2`, updating `state`.
pub(crate) const fn compute_break(
    gb1: GraphemeBreak,
    gb2: GraphemeBreak,
    state: &mut BreakState,
) -> bool {
    use GraphemeBreak::*;
    const fn incb_extend(g: GraphemeBreak) -> bool {
        matches!(g, IndicConjunctBreakExtend | Zwj)
    }
    const fn incb_linker(g: GraphemeBreak) -> bool {
        matches!(
            g,
            IndicConjunctBreakLinkerExtend | IndicConjunctBreakLinkerOther
        )
    }
    // uucode counts the emoji modifier apart from Extend (UTS #51).
    const fn extend(g: GraphemeBreak) -> bool {
        matches!(
            g,
            Zwnj | IndicConjunctBreakExtend | IndicConjunctBreakLinkerExtend
        )
    }
    const fn pictographic(g: GraphemeBreak) -> bool {
        matches!(g, ExtendedPictographic | EmojiModifierBase)
    }
    const fn in_emoji_sequence(g: GraphemeBreak) -> bool {
        matches!(
            g,
            IndicConjunctBreakExtend
                | IndicConjunctBreakLinkerExtend
                | Zwnj
                | Zwj
                | ExtendedPictographic
                | EmojiModifierBase
                | EmojiModifier
        )
    }
    const LINKER: u8 = 1;
    const BASE_DEFAULT: u8 = 0;
    const BASE_EMOJI: u8 = 2;
    const BASE_RI: u8 = 4;
    const BASE_MASK: u8 = 6;

    // Whether the next flag is set depends only on the input.
    let after_linker = incb_linker(gb1) || (state.0 & LINKER != 0 && incb_extend(gb1));
    let mut base = state.0 & BASE_MASK;
    let linker = if after_linker && incb_extend(gb2) {
        LINKER
    } else {
        0
    };

    // Back to the default when gb1 or gb2 cannot continue the sequence.
    if base == BASE_RI {
        if !matches!(gb1, RegionalIndicator) || !matches!(gb2, RegionalIndicator) {
            base = BASE_DEFAULT;
        }
    } else if base == BASE_EMOJI && (!in_emoji_sequence(gb1) || !in_emoji_sequence(gb2)) {
        base = BASE_DEFAULT;
    }

    let result = 'rules: {
        // GB6: L x (L | V | LV | LVT)
        if matches!(gb1, L) && matches!(gb2, L | V | Lv | Lvt) {
            break 'rules false;
        }
        // GB7: (LV | V) x (V | T)
        if matches!(gb1, Lv | V) && matches!(gb2, V | T) {
            break 'rules false;
        }
        // GB8: (LVT | T) x T
        if matches!(gb1, Lvt | T) && matches!(gb2, T) {
            break 'rules false;
        }
        // GB9a: x SpacingMark
        if matches!(gb2, SpacingMark) {
            break 'rules false;
        }
        // GB9b: Prepend x
        if matches!(gb1, Prepend) {
            break 'rules false;
        }
        // GB9c: InCB=Linker InCB=Extend* x InCB=Consonant
        if after_linker && matches!(gb2, IndicConjunctBreakConsonant) {
            base = BASE_DEFAULT;
            break 'rules false;
        }
        // GB11: emoji ZWJ sequences and emoji modifier sequences.
        if pictographic(gb1) {
            if extend(gb2) || matches!(gb2, Zwj) {
                base = BASE_EMOJI;
                break 'rules false;
            }
            if matches!(gb1, EmojiModifierBase) && matches!(gb2, EmojiModifier) {
                base = BASE_EMOJI;
                break 'rules false;
            }
        } else if base == BASE_EMOJI {
            if (extend(gb1) || matches!(gb1, EmojiModifier)) && (extend(gb2) || matches!(gb2, Zwj))
            {
                break 'rules false;
            } else if matches!(gb1, Zwj) && pictographic(gb2) {
                base = BASE_DEFAULT;
                break 'rules false;
            } else {
                base = BASE_DEFAULT;
            }
        }
        // GB12 and GB13: regional indicator pairs.
        if matches!(gb1, RegionalIndicator) && matches!(gb2, RegionalIndicator) {
            if base == BASE_DEFAULT {
                base = BASE_RI;
                break 'rules false;
            }
            base = BASE_DEFAULT;
            break 'rules true;
        }
        // GB9: x (Extend | ZWJ)
        if extend(gb2) || matches!(gb2, Zwj) {
            break 'rules false;
        }
        // GB999
        true
    };
    *state = BreakState(base | linker);
    result
}

/// Every (state, gb1, gb2) key: bit 0 the break, bits 1 to 3 the new state.
/// Indexed by `state << 10 | gb1 << 5 | gb2`, as Ghostty's table.
static BREAKS: [u8; 1 << 13] = {
    let mut table = [0u8; 1 << 13];
    let mut s = 0;
    while s < BreakState::COUNT {
        let mut a = 0;
        while a < GraphemeBreak::COUNT {
            let mut b = 0;
            while b < GraphemeBreak::COUNT {
                let mut state = BreakState(s as u8);
                let brk = compute_break(GraphemeBreak::ALL[a], GraphemeBreak::ALL[b], &mut state);
                table[(s << 10) | (a << 5) | b] = (brk as u8) | (state.0 << 1);
                b += 1;
            }
            a += 1;
        }
        s += 1;
    }
    table
};

/// Whether there is a grapheme cluster break between a codepoint with break
/// property `gb1` and the next codepoint, with `gb2`. Call it for each pair
/// of a sequence in order, keeping `state` (start from the default).
#[inline(always)]
pub fn grapheme_break(gb1: GraphemeBreak, gb2: GraphemeBreak, state: &mut BreakState) -> bool {
    let v = BREAKS[(usize::from(state.0) << 10) | ((gb1 as usize) << 5) | gb2 as usize];
    state.0 = v >> 1;
    v & 1 != 0
}

/// How a codepoint that continues a cluster changes the cluster's width
/// (Ghostty's `GraphemeWidthEffect`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidthEffect {
    /// Drop the codepoint (an invalid variation selector): do not store it
    /// and leave the break state as it was before it.
    Ignore,
    /// Store it; the width stays.
    NoChange,
    /// Store it; the cluster becomes two columns wide.
    Wide,
    /// Store it; the cluster becomes one column wide.
    Narrow,
}

/// The width effect of `c` continuing a cluster whose last codepoint is
/// `prev` (Ghostty's `graphemeWidthEffect`). Assumes there is no break
/// between them.
#[inline]
pub fn width_effect(prev: char, c: char) -> WidthEffect {
    if c == VS15 || c == VS16 {
        if !props(prev).emoji_vs_base() {
            return WidthEffect::Ignore;
        }
        return if c == VS16 {
            WidthEffect::Wide
        } else {
            WidthEffect::Narrow
        };
    }
    // A codepoint that adds width makes the cluster at least two wide: the
    // first codepoint already took one.
    if !props(c).width_zero_in_grapheme() {
        return WidthEffect::Wide;
    }
    WidthEffect::NoChange
}

/// Variation selector 15, text presentation.
pub const VS15: char = '\u{FE0E}';
/// Variation selector 16, emoji presentation.
pub const VS16: char = '\u{FE0F}';

/// The length (in codepoints) and width of the first grapheme cluster of
/// `cps`, as the terminal prints it with mode 2027 on (Ghostty's
/// `graphemeWidth`). `cps` must hold the whole first cluster.
pub fn grapheme_width(cps: &[char]) -> (usize, u8) {
    let Some(&first) = cps.first() else {
        return (0, 0);
    };
    let mut width = width(first);
    let mut prev = first;
    let mut state = BreakState::default();
    let mut len = 1;
    while len < cps.len() {
        let c = cps[len];
        let before = state;
        if grapheme_break(
            props(prev).grapheme_break(),
            props(c).grapheme_break(),
            &mut state,
        ) {
            break;
        }
        match width_effect(prev, c) {
            WidthEffect::Ignore => state = before,
            WidthEffect::NoChange => prev = c,
            WidthEffect::Wide => {
                width = 2;
                prev = c;
            }
            WidthEffect::Narrow => {
                width = 1;
                prev = c;
            }
        }
        len += 1;
    }
    (len, width)
}
