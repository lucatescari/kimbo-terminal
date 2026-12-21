// Ported from Ghostty (MIT), src/terminal/charsets.zig and the charset
// state of src/terminal/Screen.zig at vt-1.0.2.

//! Character sets: the four designation slots (G0 to G3), which of them
//! the left and right halves of the code space invoke, and the tables that
//! map ASCII to the DEC special graphics and British sets.
//!
//! Only characters up to 0xFF are ever mapped. GR is tracked (it is part of
//! the state DECSC saves) but printing does not use it, as in Ghostty.

/// A designation slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    G0,
    G1,
    G2,
    G3,
}

/// Which half of the code space a slot is invoked into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActiveSlot {
    Gl,
    Gr,
}

/// A supported character set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Charset {
    /// No translation; the default for every slot.
    Utf8,
    /// ASCII, which is no translation either.
    Ascii,
    British,
    DecSpecial,
}

impl Charset {
    /// Whether characters print as they are.
    #[inline(always)]
    pub(crate) fn is_unmapped(self) -> bool {
        matches!(self, Charset::Utf8 | Charset::Ascii)
    }

    /// The table for this set, or `None` for UTF-8, which has none.
    pub(crate) fn table(self) -> Option<&'static [u16; 256]> {
        match self {
            Charset::Utf8 => None,
            Charset::Ascii => Some(&ASCII),
            Charset::British => Some(&BRITISH),
            Charset::DecSpecial => Some(&DEC_SPECIAL),
        }
    }

    /// `c` as this set prints it. Characters above 0xFF have no entry and
    /// print as they are.
    #[inline]
    pub(crate) fn map(self, c: char) -> char {
        if self.is_unmapped() || u32::from(c) > 0xFF {
            return c;
        }
        match self.table() {
            Some(table) => char::from_u32(u32::from(table[usize::from(c as u8)]))
                .expect("table entries are valid"),
            None => c,
        }
    }
}

const fn init_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = i as u16;
        i += 1;
    }
    table
}

/// Just a basic c => c ascii table.
const ASCII: [u16; 256] = init_table();

/// https://vt100.net/docs/vt220-rm/chapter2.html
const BRITISH: [u16; 256] = {
    let mut table = init_table();
    table[0x23] = 0x00a3;
    table
};

/// https://en.wikipedia.org/wiki/DEC_Special_Graphics
const DEC_SPECIAL: [u16; 256] = {
    let mut table = init_table();
    let mapped: [u16; 31] = [
        0x25C6, 0x2592, 0x2409, 0x240C, 0x240D, 0x240A, 0x00B0, 0x00B1, 0x2424, 0x240B, 0x2518,
        0x2510, 0x250C, 0x2514, 0x253C, 0x23BA, 0x23BB, 0x2500, 0x23BC, 0x23BD, 0x251C, 0x2524,
        0x2534, 0x252C, 0x2502, 0x2264, 0x2265, 0x03C0, 0x2260, 0x00A3, 0x00B7,
    ];
    let mut i = 0;
    while i < mapped.len() {
        table[0x60 + i] = mapped[i];
        i += 1;
    }
    table
};

/// The charset state of a screen: what DECSC saves and DECRC restores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CharsetState {
    charsets: [Charset; 4],
    /// The slot used for 7-bit printable characters (up to 127).
    pub gl: Slot,
    /// The slot used for 8-bit printable characters.
    pub gr: Slot,
    /// A slot used for exactly one character (SS2 and SS3).
    pub single_shift: Option<Slot>,
}

impl Default for CharsetState {
    fn default() -> Self {
        CharsetState {
            charsets: [Charset::Utf8; 4],
            gl: Slot::G0,
            gr: Slot::G2,
            single_shift: None,
        }
    }
}

impl CharsetState {
    #[inline(always)]
    pub(crate) fn get(&self, slot: Slot) -> Charset {
        self.charsets[slot as usize]
    }

    pub(crate) fn set(&mut self, slot: Slot, set: Charset) {
        self.charsets[slot as usize] = set;
    }

    /// Whether printing a character right now maps nothing: no single
    /// shift is pending and the set in GL is unmapped.
    #[inline(always)]
    pub(crate) fn is_plain(&self) -> bool {
        self.single_shift.is_none() && self.get(self.gl).is_unmapped()
    }

    /// The set the next printed character uses. Uses up a single shift,
    /// whether or not the character takes a cell: xterm clears it for a
    /// combining character too.
    #[inline]
    pub(crate) fn take_print_set(&mut self) -> Charset {
        let slot = self.single_shift.take().unwrap_or(self.gl);
        self.get(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ghostty: charsets.zig, the test at the end of the file.
    #[test]
    fn every_table_has_256_entries() {
        for set in [Charset::Ascii, Charset::British, Charset::DecSpecial] {
            assert_eq!(set.table().expect("a table").len(), 256);
        }
        assert!(Charset::Utf8.table().is_none(), "utf8 has no table");
    }

    #[test]
    fn tables_map_what_the_standards_say() {
        assert_eq!(Charset::British.map('#'), '\u{a3}');
        assert_eq!(Charset::British.map('a'), 'a');
        assert_eq!(Charset::DecSpecial.map('`'), '\u{25C6}');
        assert_eq!(Charset::DecSpecial.map('q'), '\u{2500}');
        assert_eq!(Charset::DecSpecial.map('~'), '\u{b7}');
        assert_eq!(Charset::DecSpecial.map('_'), '_', "just below the table");
        assert_eq!(Charset::DecSpecial.map('\u{7f}'), '\u{7f}');
        assert_eq!(Charset::Ascii.map('q'), 'q');
        assert_eq!(Charset::Utf8.map('q'), 'q');
    }

    #[test]
    fn characters_above_ff_are_not_mapped() {
        assert_eq!(Charset::DecSpecial.map('\u{1F600}'), '\u{1F600}');
        assert_eq!(Charset::British.map('\u{100}'), '\u{100}');
    }
}
