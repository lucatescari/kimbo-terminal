// Ported from Ghostty (MIT), src/terminal/page.zig at vt-1.0.2.

//! A page: a fixed number of rows of cells plus the intern tables they use.
//!
//! Every page holds [`ROWS_PER_PAGE`] rows. 64 rows balance three costs:
//!
//! - Eviction slack. The `PageList` evicts exact lines, but a page's memory
//!   is only freed once all its rows are gone, so up to one page of evicted
//!   rows (plus one recycled spare page) stays allocated. At 64 rows that is
//!   under 1.3 % of a 10_000 line scrollback.
//! - Fixed overhead. Each page carries its vectors, intern tables and a
//!   hyperlink map (408 bytes empty). Against 40 KiB of cells at 80
//!   columns that is under 1 %.
//! - Idle tabs. A fresh 80x24 screen needs one page: 41 KiB of cells and row
//!   metadata. Ghostty sizes pages by bytes (512 KiB standard); a smaller
//!   fixed row count keeps an idle tab small and makes row lookup plain
//!   arithmetic, since every page but the last is full.
//!
//! Intern tables are per page, so a style used on many pages costs one entry
//! per page, and evicting a page frees everything it referenced.

use std::collections::HashMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::cell::{Cell, CellContent, GraphemeId, Style, StyleId, Wide, DEFAULT_STYLE};
use super::intern::{map_buckets, map_bytes, FixedHasher, Intern, InternValue};
use super::row::{RowId, RowMeta, RowMut, RowRef};

/// Rows per page. See the module docs for the reasoning.
pub const ROWS_PER_PAGE: usize = 64;

/// An OSC 8 hyperlink.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Hyperlink {
    /// The `id=` parameter, if the program gave one.
    pub id: Option<String>,
    pub uri: String,
}

impl InternValue for Hyperlink {
    fn heap_bytes(&self) -> usize {
        self.uri.capacity() + self.id.as_ref().map_or(0, String::capacity)
    }
}

impl InternValue for Style {}

impl InternValue for Box<[char]> {
    fn heap_bytes(&self) -> usize {
        std::mem::size_of_val::<[char]>(self)
    }
}

/// Live entries in a page's intern tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InternCounts {
    pub styles: usize,
    pub graphemes: usize,
    pub hyperlinks: usize,
}

pub(crate) struct Page {
    cols: u16,
    /// Row-major, `rows.len() * cols` long; capacity for the full page is
    /// reserved up front so filling the page never reallocates.
    cells: Vec<Cell>,
    rows: Vec<RowMeta>,
    /// Style ids are `intern id + 1`; `StyleId(0)` is the default style.
    styles: Intern<Style>,
    graphemes: Intern<Box<[char]>>,
    hyperlinks: Intern<Hyperlink>,
    /// Cell index in this page to hyperlink id, for cells with the flag set.
    hyperlink_cells: HashMap<u32, u16, FixedHasher>,
    /// Largest bucket count `hyperlink_cells` has had.
    hyperlink_cell_buckets: usize,
}

impl Page {
    pub(crate) fn new(cols: u16) -> Self {
        Page {
            cols,
            cells: Vec::with_capacity(ROWS_PER_PAGE * cols as usize),
            rows: Vec::with_capacity(ROWS_PER_PAGE),
            styles: Intern::new(),
            graphemes: Intern::new(),
            hyperlinks: Intern::new(),
            hyperlink_cells: HashMap::default(),
            hyperlink_cell_buckets: 0,
        }
    }

    /// Empties the page for reuse, keeping the cell and row allocations and
    /// freeing everything interned.
    pub(crate) fn reset(&mut self) {
        self.cells.clear();
        self.rows.clear();
        self.styles = Intern::new();
        self.graphemes = Intern::new();
        self.hyperlinks = Intern::new();
        self.hyperlink_cells = HashMap::default();
        self.hyperlink_cell_buckets = 0;
    }

    pub(crate) fn cols(&self) -> u16 {
        self.cols
    }

    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn is_full(&self) -> bool {
        self.rows.len() == ROWS_PER_PAGE
    }

    /// Appends a blank row. False if the page is full.
    pub(crate) fn push_row(&mut self, id: RowId) -> bool {
        if self.is_full() {
            return false;
        }
        self.rows.push(RowMeta::new(id));
        let len = self.cells.len() + self.cols as usize;
        self.cells.resize(len, Cell::EMPTY);
        true
    }

    pub(crate) fn row(&self, row: usize) -> RowRef<'_> {
        assert!(row < self.rows.len(), "row {row} out of range");
        RowRef { page: self, row }
    }

    pub(crate) fn row_mut(&mut self, row: usize) -> RowMut<'_> {
        assert!(row < self.rows.len(), "row {row} out of range");
        RowMut { page: self, row }
    }

    pub(crate) fn interned(&self) -> InternCounts {
        InternCounts {
            styles: self.styles.len(),
            graphemes: self.graphemes.len(),
            hyperlinks: self.hyperlinks.len(),
        }
    }

    /// Bytes allocated by this page: capacities, not lengths.
    pub(crate) fn memory_bytes(&self) -> usize {
        std::mem::size_of::<Page>()
            + self.cells.capacity() * std::mem::size_of::<Cell>()
            + self.rows.capacity() * std::mem::size_of::<RowMeta>()
            + self.styles.memory_bytes()
            + self.graphemes.memory_bytes()
            + self.hyperlinks.memory_bytes()
            + map_bytes::<u32, u16>(self.hyperlink_cell_buckets)
    }

    // Row access used by RowRef and RowMut.

    pub(crate) fn meta(&self, row: usize) -> &RowMeta {
        &self.rows[row]
    }

    pub(crate) fn meta_mut(&mut self, row: usize) -> &mut RowMeta {
        &mut self.rows[row]
    }

    pub(crate) fn cells(&self, row: usize) -> &[Cell] {
        let start = row * self.cols as usize;
        &self.cells[start..start + self.cols as usize]
    }

    fn index(&self, row: usize, x: u16) -> usize {
        assert!(x < self.cols, "column {x} out of range");
        row * self.cols as usize + x as usize
    }

    pub(crate) fn style(&self, id: StyleId) -> &Style {
        match id.0 {
            0 => &DEFAULT_STYLE,
            n => self.styles.get(n - 1),
        }
    }

    pub(crate) fn style_ref_count(&self, id: StyleId) -> u32 {
        match id.0 {
            0 => 0,
            n => self.styles.ref_count(n - 1),
        }
    }

    pub(crate) fn grapheme(&self, id: GraphemeId) -> &[char] {
        self.graphemes.get(id.0)
    }

    pub(crate) fn hyperlink(&self, row: usize, x: u16) -> Option<&Hyperlink> {
        let i = self.index(row, x);
        if !self.cells[i].has_hyperlink() {
            return None;
        }
        let id = self.hyperlink_cells.get(&(i as u32))?;
        Some(self.hyperlinks.get(*id))
    }

    // Cell writes. Each drops the references the old cell held.

    /// Takes a reference to `style`; the default style (or a full table)
    /// gives `StyleId::DEFAULT`, which needs no reference.
    fn acquire_style(&mut self, style: &Style) -> StyleId {
        if style.is_default() {
            return StyleId::DEFAULT;
        }
        // Ids shift by one for the default style, so the last intern id has
        // no StyleId; that style falls back to the default like a full table.
        match self.styles.try_insert(*style) {
            Some(id) if id < u16::MAX => StyleId(id + 1),
            Some(id) => {
                self.styles.release(id);
                StyleId::DEFAULT
            }
            None => StyleId::DEFAULT,
        }
    }

    fn release_cell(&mut self, i: usize) {
        let cell = self.cells[i];
        if cell.style_id() != StyleId::DEFAULT {
            self.styles.release(cell.style_id().0 - 1);
        }
        if let CellContent::Grapheme(g) = cell.content() {
            self.graphemes.release(g.0);
        }
        if cell.has_hyperlink() {
            if let Some(id) = self.hyperlink_cells.remove(&(i as u32)) {
                self.hyperlinks.release(id);
            }
        }
        self.cells[i] = Cell::EMPTY;
    }

    pub(crate) fn set_char(&mut self, row: usize, x: u16, c: char, wide: Wide, style: &Style) {
        let i = self.index(row, x);
        self.release_cell(i);
        let style = self.acquire_style(style);
        self.cells[i] = Cell::with_char(c, style, wide);
        self.rows[row].dirty = true;
    }

    pub(crate) fn set_grapheme(
        &mut self,
        row: usize,
        x: u16,
        cluster: &[char],
        wide: Wide,
        style: &Style,
    ) {
        match cluster {
            [] => self.erase(row, x..x + 1, style),
            [c] => self.set_char(row, x, *c, wide, style),
            _ => {
                let i = self.index(row, x);
                self.release_cell(i);
                let style = self.acquire_style(style);
                // A full grapheme table keeps the base character only.
                self.cells[i] = match self.graphemes.try_insert(cluster.into()) {
                    Some(g) => Cell::with_grapheme(GraphemeId(g), style, wide),
                    None => Cell::with_char(cluster[0], style, wide),
                };
                self.rows[row].dirty = true;
            }
        }
    }

    pub(crate) fn set_hyperlink(&mut self, row: usize, x: u16, link: Option<&Hyperlink>) {
        let i = self.index(row, x);
        if let Some(old) = self.hyperlink_cells.remove(&(i as u32)) {
            self.hyperlinks.release(old);
        }
        // A full hyperlink table leaves the cell without a link.
        let id = link.and_then(|l| self.hyperlinks.try_insert(l.clone()));
        if let Some(id) = id {
            self.hyperlink_cells.insert(i as u32, id);
            let buckets = map_buckets(self.hyperlink_cells.capacity());
            self.hyperlink_cell_buckets = self.hyperlink_cell_buckets.max(buckets);
        }
        self.cells[i].set_hyperlink_flag(id.is_some());
        self.rows[row].dirty = true;
    }

    pub(crate) fn set_protected(&mut self, row: usize, x: u16, on: bool) {
        let i = self.index(row, x);
        self.cells[i].set_protected(on);
        self.rows[row].dirty = true;
    }

    pub(crate) fn erase(&mut self, row: usize, cols: Range<u16>, style: &Style) {
        let end = cols.end.min(self.cols);
        for x in cols.start..end {
            let i = self.index(row, x);
            self.release_cell(i);
            let style = self.acquire_style(style);
            self.cells[i] = Cell::blank(style);
        }
        self.rows[row].dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::{CellContent, Wide};
    use crate::storage::row::RowId;

    // Ghostty: page.zig "Page init".
    #[test]
    fn page_init() {
        let page = Page::new(120);
        assert_eq!(page.cols(), 120);
        assert_eq!(page.row_count(), 0);
        assert!(!page.is_full());
        // Cells for the whole page are reserved up front, so filling the page
        // never reallocates.
        assert!(page.memory_bytes() >= ROWS_PER_PAGE * 120 * 8);
    }

    // Ghostty: page.zig "Page read and write cells".
    #[test]
    fn page_read_and_write_cells() {
        let mut page = Page::new(10);
        for y in 0..ROWS_PER_PAGE {
            assert!(page.push_row(RowId(y as u64)));
        }
        assert!(page.is_full());
        assert!(!page.push_row(RowId(999)), "a full page takes no more rows");
        for y in 0..ROWS_PER_PAGE {
            let c = char::from_u32(0x41 + y as u32).unwrap();
            page.row_mut(y)
                .set_char(1, c, Wide::Narrow, &Default::default());
        }
        for y in 0..ROWS_PER_PAGE {
            let c = char::from_u32(0x41 + y as u32).unwrap();
            assert_eq!(page.row(y).cell(1).content(), CellContent::Char(c));
            assert_eq!(page.row(y).cell(0).content(), CellContent::Empty);
        }
    }
}
