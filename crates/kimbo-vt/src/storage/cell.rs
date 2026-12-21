// Ported from Ghostty (MIT), src/terminal/page.zig at vt-1.0.2.

//! Cells and styles.
//!
//! A [`Cell`] is 8 bytes and `Copy`: a 32-bit content word (a `char` or a
//! page-local [`GraphemeId`]), a page-local [`StyleId`] and 16 bits of flags.
//! Styles, graphemes and hyperlinks live in per-page intern tables (see
//! [`super::page`]); a cell only holds their ids, so a cell never owns heap
//! memory.

use serde::{Deserialize, Serialize};

/// Index into a page's style table. `StyleId(0)` is the default style and is
/// never stored in the table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct StyleId(pub u16);

impl StyleId {
    pub(crate) const DEFAULT: StyleId = StyleId(0);
}

/// Index into a page's grapheme table, which holds the whole cluster (base
/// character first) for cells with more than one codepoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GraphemeId(pub u16);

/// What a cell displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CellContent {
    Empty,
    Char(char),
    Grapheme(GraphemeId),
}

/// Width role of a cell.
// Ghostty's `Cell.Wide` names; clippy flags `Wide::Wide` now that the type
// is internal (it skipped it while the type was public API).
#[expect(
    clippy::enum_variant_names,
    reason = "the names follow Ghostty's Cell.Wide"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Wide {
    /// A one-column cell.
    #[default]
    Narrow,
    /// The first column of a two-column character.
    Wide,
    /// The second column of a two-column character; holds no content.
    SpacerTail,
    /// Last column of a soft-wrapped row whose wide character moved to the
    /// next row.
    SpacerHead,
}

/// What kind of text a cell holds, as the shell marked it with OSC 133
/// (Ghostty's `Cell.semantic_content`). Cells are output unless written
/// while the shell said a prompt or input was being written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SemanticContent {
    /// Command output, and everything not marked otherwise.
    #[default]
    Output,
    /// What the user typed at the prompt.
    Input,
    /// The prompt itself.
    Prompt,
}

// Flag layout, in `Cell::flags`.
const KIND_MASK: u16 = 0b11;
const KIND_EMPTY: u16 = 0;
const KIND_CHAR: u16 = 1;
const KIND_GRAPHEME: u16 = 2;
const WIDE_SHIFT: u16 = 2;
const WIDE_MASK: u16 = 0b11 << WIDE_SHIFT;
const HYPERLINK: u16 = 1 << 4;
const PROTECTED: u16 = 1 << 5;
const BG_FILL: u16 = 1 << 6;
const SEMANTIC_SHIFT: u16 = 7;
const SEMANTIC_MASK: u16 = 0b11 << SEMANTIC_SHIFT;

/// One grid cell. All zero bits is the empty, default-styled, narrow cell.
///
/// One `u64`: the content word in bits 0 to 31, the style id in 32 to 47
/// and the flags in 48 to 63. A single integer lets the print path build a
/// run of cells and check a run for references with plain integer
/// operations, which the compiler vectorizes.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Cell(u64);

const _: () = assert!(std::mem::size_of::<Cell>() == 8);

const STYLE_SHIFT: u32 = 32;
const FLAGS_SHIFT: u32 = 48;

impl std::fmt::Debug for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cell")
            .field("content", &self.content_word())
            .field("style", &self.style_word())
            .field("flags", &self.flags())
            .finish()
    }
}

impl Cell {
    pub(crate) const EMPTY: Cell = Cell(0);

    const fn pack(content: u32, style: u16, flags: u16) -> Cell {
        Cell(content as u64 | (style as u64) << STYLE_SHIFT | (flags as u64) << FLAGS_SHIFT)
    }

    fn content_word(&self) -> u32 {
        self.0 as u32
    }

    fn style_word(&self) -> u16 {
        (self.0 >> STYLE_SHIFT) as u16
    }

    fn flags(&self) -> u16 {
        (self.0 >> FLAGS_SHIFT) as u16
    }

    fn set_flag(&mut self, bit: u16, on: bool) {
        let bit = u64::from(bit) << FLAGS_SHIFT;
        if on {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
    }

    #[inline]
    pub(crate) fn with_char(c: char, style: StyleId, wide: Wide) -> Cell {
        Cell::pack(c as u32, style.0, KIND_CHAR | wide_bits(wide))
    }

    /// A narrow character cell for `c` with `style`: the same as
    /// [`Self::with_char`] with [`Wide::Narrow`], built from a template
    /// made once per run by [`Self::narrow_template`].
    #[inline(always)]
    pub(crate) fn narrow_from_template(template: Cell, c: u32) -> Cell {
        Cell(template.0 | u64::from(c))
    }

    /// A character cell template for [`Self::narrow_from_template`] with
    /// the width role `wide` (the name says what it is mostly used for).
    #[inline(always)]
    pub(crate) fn char_template(style: StyleId, wide: Wide) -> Cell {
        Cell::pack(0, style.0, KIND_CHAR | wide_bits(wide))
    }

    /// The raw 64 bits, so a check over many cells can OR them together
    /// and test the union once with [`Self::from_bits`].
    #[inline(always)]
    pub(crate) fn bits(&self) -> u64 {
        self.0
    }

    /// A cell from raw bits made by [`Self::bits`].
    #[inline(always)]
    pub(crate) fn from_bits(bits: u64) -> Cell {
        Cell(bits)
    }

    /// The template [`Self::narrow_from_template`] fills in.
    #[inline]
    pub(crate) fn narrow_template(style: StyleId) -> Cell {
        Cell::pack(0, style.0, KIND_CHAR | wide_bits(Wide::Narrow))
    }

    pub(crate) fn with_grapheme(id: GraphemeId, style: StyleId, wide: Wide) -> Cell {
        Cell::pack(u32::from(id.0), style.0, KIND_GRAPHEME | wide_bits(wide))
    }

    /// An empty cell with a width role, such as a spacer tail or head.
    pub(crate) fn blank_wide(style: StyleId, wide: Wide) -> Cell {
        Cell::pack(0, style.0, KIND_EMPTY | wide_bits(wide))
    }

    /// This cell with `style` and the protected flag added. The cell must
    /// have the default style and no protection yet, as the print path's
    /// unstyled cells do.
    #[inline(always)]
    pub(crate) fn styled(self, style: StyleId, protected: bool) -> Cell {
        let protected = if protected { PROTECTED } else { 0 };
        Cell(self.0 | Cell::pack(0, style.0, protected).0)
    }

    /// This cell with its style id replaced, everything else kept. For
    /// copying a cell into another page, whose tables give the style
    /// another id.
    #[inline(always)]
    pub(crate) fn restyled(self, style: StyleId) -> Cell {
        let mask = 0xFFFF_u64 << STYLE_SHIFT;
        Cell((self.0 & !mask) | u64::from(style.0) << STYLE_SHIFT)
    }

    /// The wide bits of the cell's flags, in place: non-zero exactly when
    /// the cell is not [`Wide::Narrow`]. Plain bits, so a check over many
    /// cells can OR them together.
    #[inline(always)]
    pub(crate) fn wide_bits(&self) -> u64 {
        self.0 & (u64::from(WIDE_MASK) << FLAGS_SHIFT)
    }

    pub(crate) fn set_wide(&mut self, wide: Wide) {
        let mask = u64::from(WIDE_MASK) << FLAGS_SHIFT;
        self.0 = (self.0 & !mask) | u64::from(wide_bits(wide)) << FLAGS_SHIFT;
    }

    /// This cell with its content replaced by a plain character, keeping
    /// style, width and flags.
    pub(crate) fn with_char_content(self, c: char) -> Cell {
        self.with_content(c as u32, KIND_CHAR)
    }

    /// This cell with its content replaced by a grapheme, keeping style,
    /// width and flags.
    pub(crate) fn with_grapheme_content(self, id: GraphemeId) -> Cell {
        self.with_content(u32::from(id.0), KIND_GRAPHEME)
    }

    /// This cell with no content, keeping style, width and flags.
    pub(crate) fn without_content(self) -> Cell {
        self.with_content(0, KIND_EMPTY)
    }

    fn with_content(self, word: u32, kind: u16) -> Cell {
        let keep = !(u64::from(u32::MAX) | u64::from(KIND_MASK) << FLAGS_SHIFT);
        Cell((self.0 & keep) | u64::from(word) | u64::from(kind) << FLAGS_SHIFT)
    }

    /// An empty cell carrying a style (erase keeps the background colour).
    pub(crate) fn blank(style: StyleId) -> Cell {
        Cell::pack(0, style.0, KIND_EMPTY)
    }

    /// An empty cell an erase filled with a background colour (`style` has
    /// a background): Ghostty's background-colour cell. It differs from
    /// an empty cell that only kept a style, such as a former spacer head:
    /// reflow keeps a filled cell at the end of a line and drops the other.
    pub(crate) fn bg_fill(style: StyleId) -> Cell {
        Cell::pack(0, style.0, KIND_EMPTY | BG_FILL)
    }

    /// Whether this is a background-colour fill made by an erase (see
    /// [`Self::bg_fill`]).
    pub(crate) fn is_bg_fill(&self) -> bool {
        self.flags() & BG_FILL != 0
    }

    /// Whether the cell holds a reference into its page's intern tables
    /// (a style, a grapheme or a hyperlink) that overwriting it must drop.
    #[inline]
    pub(crate) fn holds_refs(&self) -> bool {
        self.ref_bits() != 0
    }

    /// Non-zero exactly when [`Self::holds_refs`]. Plain bits, so a check
    /// over many cells can OR them together without branching. The kind
    /// is 0, 1 or 2, so its grapheme bit alone marks a grapheme.
    #[inline(always)]
    pub(crate) fn ref_bits(&self) -> u64 {
        const MASK: u64 =
            0xFFFF << STYLE_SHIFT | ((KIND_GRAPHEME | HYPERLINK) as u64) << FLAGS_SHIFT;
        self.0 & MASK
    }

    pub(crate) fn content(&self) -> CellContent {
        match self.flags() & KIND_MASK {
            KIND_CHAR => match char::from_u32(self.content_word()) {
                Some(c) => CellContent::Char(c),
                None => CellContent::Empty,
            },
            KIND_GRAPHEME => CellContent::Grapheme(GraphemeId(self.content_word() as u16)),
            _ => CellContent::Empty,
        }
    }

    pub(crate) fn style_id(&self) -> StyleId {
        StyleId(self.style_word())
    }

    pub(crate) fn wide(&self) -> Wide {
        match (self.flags() & WIDE_MASK) >> WIDE_SHIFT {
            0 => Wide::Narrow,
            1 => Wide::Wide,
            2 => Wide::SpacerTail,
            _ => Wide::SpacerHead,
        }
    }

    pub(crate) fn has_hyperlink(&self) -> bool {
        self.flags() & HYPERLINK != 0
    }

    pub(crate) fn protected(&self) -> bool {
        self.flags() & PROTECTED != 0
    }

    pub(crate) fn set_hyperlink_flag(&mut self, on: bool) {
        self.set_flag(HYPERLINK, on);
    }

    pub(crate) fn set_protected(&mut self, on: bool) {
        self.set_flag(PROTECTED, on);
    }

    pub(crate) fn semantic_content(&self) -> SemanticContent {
        match (self.flags() & SEMANTIC_MASK) >> SEMANTIC_SHIFT {
            0 => SemanticContent::Output,
            1 => SemanticContent::Input,
            _ => SemanticContent::Prompt,
        }
    }

    pub(crate) fn set_semantic_content(&mut self, content: SemanticContent) {
        let mask = u64::from(SEMANTIC_MASK) << FLAGS_SHIFT;
        self.0 = (self.0 & !mask) | u64::from(semantic_bits(content)) << FLAGS_SHIFT;
    }
}

const fn semantic_bits(content: SemanticContent) -> u16 {
    (match content {
        SemanticContent::Output => 0,
        SemanticContent::Input => 1,
        SemanticContent::Prompt => 2,
    }) << SEMANTIC_SHIFT
}

const fn wide_bits(wide: Wide) -> u16 {
    let n = match wide {
        Wide::Narrow => 0,
        Wide::Wide => 1,
        Wide::SpacerTail => 2,
        Wide::SpacerHead => 3,
    };
    n << WIDE_SHIFT
}

/// A colour as the program set it. Palette and default colours resolve at
/// render time, so a theme change recolours existing text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Color {
    #[default]
    Default,
    Palette(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub struct StyleFlags: u8 {
        const BOLD = 1 << 0;
        const FAINT = 1 << 1;
        const ITALIC = 1 << 2;
        const BLINK = 1 << 3;
        const INVERSE = 1 << 4;
        const INVISIBLE = 1 << 5;
        const STRIKETHROUGH = 1 << 6;
        const OVERLINE = 1 << 7;
    }
}

/// The visual attributes of a cell (SGR state).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Color,
    pub underline: Underline,
    pub flags: StyleFlags,
}

impl Style {
    pub fn is_default(&self) -> bool {
        *self == Style::default()
    }
}

pub(crate) static DEFAULT_STYLE: Style = Style {
    fg: Color::Default,
    bg: Color::Default,
    underline_color: Color::Default,
    underline: Underline::None,
    flags: StyleFlags::empty(),
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_is_8_bytes() {
        assert_eq!(std::mem::size_of::<Cell>(), 8);
        // Copy is part of the contract: cells move in bulk.
        fn is_copy<T: Copy>() {}
        is_copy::<Cell>();
    }

    // Ghostty: page.zig "Cell is zero by default".
    #[test]
    fn cell_is_zero_by_default() {
        let cell = Cell::default();
        assert_eq!(cell, Cell::EMPTY);
        assert_eq!(cell.content(), CellContent::Empty);
        assert_eq!(cell.style_id(), StyleId::DEFAULT);
        assert_eq!(cell.wide(), Wide::Narrow);
        assert!(!cell.has_hyperlink());
        assert!(!cell.protected());
    }

    // Ghostty: style.zig "Style.hash distinguishes the same value in
    // different fields".
    #[test]
    fn style_hash_distinguishes_the_same_value_in_different_fields() {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let hash = |s: &Style| BuildHasherDefault::<DefaultHasher>::default().hash_one(s);
        let flag = |f| Style {
            flags: f,
            ..Style::default()
        };
        let styles = [
            Style::default(),
            Style {
                fg: Color::Palette(1),
                ..Style::default()
            },
            Style {
                bg: Color::Palette(1),
                ..Style::default()
            },
            Style {
                underline_color: Color::Palette(1),
                ..Style::default()
            },
            Style {
                fg: Color::Rgb(1, 2, 3),
                ..Style::default()
            },
            Style {
                underline_color: Color::Rgb(1, 2, 3),
                ..Style::default()
            },
            flag(StyleFlags::BOLD),
            Style {
                underline: Underline::Single,
                ..Style::default()
            },
            Style {
                fg: Color::Palette(1),
                underline_color: Color::Palette(1),
                ..Style::default()
            },
            Style {
                bg: Color::Palette(0),
                flags: StyleFlags::BOLD,
                ..Style::default()
            },
        ];
        for (i, a) in styles.iter().enumerate() {
            // Hashing is a pure function of the value.
            assert_eq!(hash(a), hash(a));
            assert_eq!(a, a);
            for b in &styles[i + 1..] {
                assert_ne!(a, b);
                assert_ne!(hash(a), hash(b), "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn template_cells_match_with_char() {
        for style in [StyleId::DEFAULT, StyleId(1), StyleId(65535)] {
            let template = Cell::narrow_template(style);
            for c in [' ', 'a', '~', '\u{7f}', 'é', '日', '\u{10FFFF}'] {
                assert_eq!(
                    Cell::narrow_from_template(template, u32::from(c)),
                    Cell::with_char(c, style, Wide::Narrow)
                );
            }
        }
    }

    #[test]
    fn holds_refs_marks_cells_with_interned_data() {
        let plain = Cell::with_char('a', StyleId::DEFAULT, Wide::Wide);
        let mut protected = plain;
        protected.set_protected(true);
        assert!(!Cell::EMPTY.holds_refs());
        assert!(!plain.holds_refs());
        assert!(!protected.holds_refs());
        assert!(Cell::with_char('a', StyleId(1), Wide::Narrow).holds_refs());
        assert!(Cell::blank(StyleId(7)).holds_refs());
        assert!(Cell::with_grapheme(GraphemeId(0), StyleId::DEFAULT, Wide::Narrow).holds_refs());
        let mut linked = plain;
        linked.set_hyperlink_flag(true);
        assert!(linked.holds_refs());
    }

    #[test]
    fn cell_fields_round_trip() {
        for c in ['a', '\0', '\u{10FFFF}', '\u{1F600}'] {
            for wide in [Wide::Narrow, Wide::Wide, Wide::SpacerTail, Wide::SpacerHead] {
                let mut cell = Cell::with_char(c, StyleId(65535), wide);
                assert_eq!(cell.content(), CellContent::Char(c));
                assert_eq!(cell.style_id(), StyleId(65535));
                assert_eq!(cell.wide(), wide);
                cell.set_hyperlink_flag(true);
                cell.set_protected(true);
                assert!(cell.has_hyperlink() && cell.protected());
                assert_eq!(cell.content(), CellContent::Char(c));
                assert_eq!(cell.wide(), wide);
                cell.set_hyperlink_flag(false);
                assert!(!cell.has_hyperlink() && cell.protected());
            }
        }
        let g = Cell::with_grapheme(GraphemeId(65535), StyleId(3), Wide::Wide);
        assert_eq!(g.content(), CellContent::Grapheme(GraphemeId(65535)));
        assert_eq!(g.style_id(), StyleId(3));
    }
}
