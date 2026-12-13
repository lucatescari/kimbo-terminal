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
pub struct StyleId(pub u16);

impl StyleId {
    pub const DEFAULT: StyleId = StyleId(0);
}

/// Index into a page's grapheme table, which holds the whole cluster (base
/// character first) for cells with more than one codepoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GraphemeId(pub u16);

/// What a cell displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellContent {
    Empty,
    Char(char),
    Grapheme(GraphemeId),
}

/// Width role of a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Wide {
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

// Flag layout, in `Cell::flags`.
const KIND_MASK: u16 = 0b11;
const KIND_EMPTY: u16 = 0;
const KIND_CHAR: u16 = 1;
const KIND_GRAPHEME: u16 = 2;
const WIDE_SHIFT: u16 = 2;
const WIDE_MASK: u16 = 0b11 << WIDE_SHIFT;
const HYPERLINK: u16 = 1 << 4;
const PROTECTED: u16 = 1 << 5;

/// One grid cell. All zero bits is the empty, default-styled, narrow cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    content: u32,
    style: u16,
    flags: u16,
}

const _: () = assert!(std::mem::size_of::<Cell>() == 8);

impl Cell {
    pub const EMPTY: Cell = Cell {
        content: 0,
        style: 0,
        flags: 0,
    };

    pub(crate) fn with_char(c: char, style: StyleId, wide: Wide) -> Cell {
        Cell {
            content: c as u32,
            style: style.0,
            flags: KIND_CHAR | wide_bits(wide),
        }
    }

    pub(crate) fn with_grapheme(id: GraphemeId, style: StyleId, wide: Wide) -> Cell {
        Cell {
            content: id.0 as u32,
            style: style.0,
            flags: KIND_GRAPHEME | wide_bits(wide),
        }
    }

    /// An empty cell carrying a style (erase keeps the background colour).
    pub(crate) fn blank(style: StyleId) -> Cell {
        Cell {
            content: 0,
            style: style.0,
            flags: KIND_EMPTY,
        }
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
    #[inline]
    pub(crate) fn ref_bits(&self) -> u16 {
        self.style | (self.flags & (KIND_GRAPHEME | HYPERLINK))
    }

    pub fn content(&self) -> CellContent {
        match self.flags & KIND_MASK {
            KIND_CHAR => match char::from_u32(self.content) {
                Some(c) => CellContent::Char(c),
                None => CellContent::Empty,
            },
            KIND_GRAPHEME => CellContent::Grapheme(GraphemeId(self.content as u16)),
            _ => CellContent::Empty,
        }
    }

    pub fn style_id(&self) -> StyleId {
        StyleId(self.style)
    }

    pub fn wide(&self) -> Wide {
        match (self.flags & WIDE_MASK) >> WIDE_SHIFT {
            0 => Wide::Narrow,
            1 => Wide::Wide,
            2 => Wide::SpacerTail,
            _ => Wide::SpacerHead,
        }
    }

    pub fn has_hyperlink(&self) -> bool {
        self.flags & HYPERLINK != 0
    }

    pub fn protected(&self) -> bool {
        self.flags & PROTECTED != 0
    }

    pub(crate) fn set_hyperlink_flag(&mut self, on: bool) {
        set_bit(&mut self.flags, HYPERLINK, on);
    }

    pub(crate) fn set_protected(&mut self, on: bool) {
        set_bit(&mut self.flags, PROTECTED, on);
    }
}

fn wide_bits(wide: Wide) -> u16 {
    let n = match wide {
        Wide::Narrow => 0,
        Wide::Wide => 1,
        Wide::SpacerTail => 2,
        Wide::SpacerHead => 3,
    };
    n << WIDE_SHIFT
}

fn set_bit(flags: &mut u16, bit: u16, on: bool) {
    if on {
        *flags |= bit;
    } else {
        *flags &= !bit;
    }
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
