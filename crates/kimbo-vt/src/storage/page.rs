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

use super::cell::{
    Cell, CellContent, Color, GraphemeId, SemanticContent, Style, StyleId, Wide, DEFAULT_STYLE,
};
use super::compress::{Reader, Writer};
use super::intern::{map_buckets, map_bytes, IdHashBuilder, Intern, InternValue};
use super::row::{RowId, RowMeta, RowMut, RowRef};

/// Rows per page. See the module docs for the reasoning.
pub const ROWS_PER_PAGE: usize = 64;

/// The most codepoints a cell keeps after its base codepoint (Ghostty's
/// `grapheme_max_len`); further ones are dropped. Terminal input is
/// untrusted, and this bounds what one cell can hold.
pub(crate) const GRAPHEME_MAX_LEN: usize = 64;

/// An OSC 8 hyperlink.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Hyperlink {
    pub id: HyperlinkId,
    pub uri: String,
}

/// What makes an OSC 8 link the same link (Ghostty's `hyperlink.Id`): the
/// `id=` the program gave, or else a number the terminal gives each OSC 8
/// that has none.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HyperlinkId {
    Explicit(String),
    Implicit(u32),
}

impl InternValue for Hyperlink {
    fn heap_bytes(&self) -> usize {
        self.uri.capacity()
            + match &self.id {
                HyperlinkId::Explicit(id) => id.capacity(),
                HyperlinkId::Implicit(_) => 0,
            }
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
pub(crate) struct InternCounts {
    pub styles: usize,
    pub graphemes: usize,
    pub hyperlinks: usize,
}

/// One cell with everything it refers to resolved, so it can be written
/// into a page with different intern tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CellData {
    pub(crate) content: CellText,
    pub(crate) wide: Wide,
    pub(crate) style: Style,
    pub(crate) link: Option<Hyperlink>,
    pub(crate) protected: bool,
    pub(crate) semantic: SemanticContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CellText {
    Empty,
    Char(char),
    Grapheme(Box<[char]>),
}

pub(crate) struct Page {
    /// Width of the rows: cells past it are not part of the grid.
    cols: u16,
    /// Cells per row in `cells`, at least `cols` (Ghostty's capacity
    /// columns). A page narrowed without reflow keeps its stride, and the
    /// cells past `cols` are kept empty, so widening it again back up to
    /// the stride needs no copy.
    stride: u16,
    /// Row-major, `rows.len() * stride` long; capacity for the full page
    /// is reserved up front so filling the page never reallocates.
    cells: Vec<Cell>,
    rows: Vec<RowMeta>,
    /// Style ids are `intern id + 1`; `StyleId(0)` is the default style.
    styles: Intern<Style>,
    graphemes: Intern<Box<[char]>>,
    hyperlinks: Intern<Hyperlink>,
    /// Cell index in this page to hyperlink id, for cells with the flag set.
    hyperlink_cells: HashMap<u32, u16, IdHashBuilder>,
    /// Largest bucket count `hyperlink_cells` has had.
    hyperlink_cell_buckets: usize,
    /// Styles acquired recently and their intern ids, newest replacing the
    /// oldest. Output switches between a handful of styles (`ls --color`,
    /// syntax highlighting), so checking these first turns most acquires
    /// into a few comparisons and a reference count increment instead of a
    /// hash lookup. Entries may be stale (the entry freed, the id reused);
    /// the comparison in `retain_if_eq` catches that.
    recent_styles: [Option<(Style, u16)>; RECENT_STYLES],
    /// Slot in `recent_styles` the next new style goes to.
    recent_next: usize,
}

/// How many recently acquired styles a page remembers.
const RECENT_STYLES: usize = 8;

impl Page {
    pub(crate) fn new(cols: u16) -> Self {
        Page::with_stride(cols, cols)
    }

    /// A page of `cols` columns that keeps `stride` cells per row
    /// (`stride >= cols`).
    pub(crate) fn with_stride(cols: u16, stride: u16) -> Self {
        debug_assert!(stride >= cols);
        Page {
            cols,
            stride,
            cells: Vec::with_capacity(ROWS_PER_PAGE * stride as usize),
            rows: Vec::with_capacity(ROWS_PER_PAGE),
            styles: Intern::new(),
            graphemes: Intern::new(),
            hyperlinks: Intern::new(),
            hyperlink_cells: HashMap::default(),
            hyperlink_cell_buckets: 0,
            recent_styles: [None; RECENT_STYLES],
            recent_next: 0,
        }
    }

    /// Empties the page for reuse, keeping the cell and row allocations and
    /// freeing everything interned.
    pub(crate) fn reset(&mut self) {
        self.cols = self.stride;
        self.cells.clear();
        self.rows.clear();
        self.styles = Intern::new();
        self.graphemes = Intern::new();
        self.hyperlinks = Intern::new();
        self.hyperlink_cells = HashMap::default();
        self.hyperlink_cell_buckets = 0;
        self.recent_styles = [None; RECENT_STYLES];
        self.recent_next = 0;
    }

    pub(crate) fn cols(&self) -> u16 {
        self.cols
    }

    pub(crate) fn stride(&self) -> u16 {
        self.stride
    }

    /// Changes the width within the stride, without moving cells. The
    /// caller has emptied every cell past the narrower of the two widths.
    pub(crate) fn set_cols(&mut self, cols: u16) {
        assert!(cols <= self.stride, "{cols} columns past the stride");
        self.cols = cols;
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
        let len = self.cells.len() + self.stride as usize;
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
        std::mem::size_of::<Page>() + self.heap_bytes()
    }

    /// [`Self::memory_bytes`] without the `Page` struct itself, for a page
    /// stored inline in a struct whose size is already counted (a hot
    /// [`PageSlot`](super::compress::PageSlot), the page list's spare).
    pub(crate) fn heap_bytes(&self) -> usize {
        self.cells.capacity() * std::mem::size_of::<Cell>()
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

    /// Every row's metadata, in order.
    pub(crate) fn metas(&self) -> &[RowMeta] {
        &self.rows
    }

    pub(crate) fn meta_mut(&mut self, row: usize) -> &mut RowMeta {
        &mut self.rows[row]
    }

    pub(crate) fn cells(&self, row: usize) -> &[Cell] {
        let start = row * self.stride as usize;
        &self.cells[start..start + self.cols as usize]
    }

    fn index(&self, row: usize, x: u16) -> usize {
        assert!(x < self.cols, "column {x} out of range");
        row * self.stride as usize + x as usize
    }

    pub(crate) fn style(&self, id: StyleId) -> &Style {
        match id.0 {
            0 => &DEFAULT_STYLE,
            n => self.styles.get(n - 1),
        }
    }

    #[cfg(test)]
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

    /// Every link in the page's hyperlink table.
    pub(crate) fn hyperlinks(&self) -> impl Iterator<Item = &Hyperlink> {
        self.hyperlinks.values()
    }

    // Cell writes. Each drops the references the old cell held.

    /// Takes a reference to `style`; the default style (or a full table)
    /// gives `StyleId::DEFAULT`, which needs no reference.
    fn acquire_style(&mut self, style: &Style) -> StyleId {
        if style.is_default() {
            return StyleId::DEFAULT;
        }
        for &(recent, id) in self.recent_styles.iter().flatten() {
            if recent == *style && self.styles.retain_if_eq(id, style) {
                return StyleId(id + 1);
            }
        }
        // Ids shift by one for the default style, so the last intern id has
        // no StyleId; that style falls back to the default like a full table.
        match self.styles.try_insert(*style) {
            Some(id) if id < u16::MAX => {
                self.recent_styles[self.recent_next] = Some((*style, id));
                self.recent_next = (self.recent_next + 1) % RECENT_STYLES;
                StyleId(id + 1)
            }
            Some(id) => {
                self.styles.release(id);
                StyleId::DEFAULT
            }
            None => StyleId::DEFAULT,
        }
    }

    /// Takes `n` references to `style` at once, as `n` calls to
    /// [`Self::acquire_style`] would.
    fn acquire_style_n(&mut self, style: &Style, n: u32) -> StyleId {
        if n == 0 {
            return StyleId::DEFAULT;
        }
        let id = self.acquire_style(style);
        if id != StyleId::DEFAULT && n > 1 {
            self.styles.retain_n(id.0 - 1, n - 1);
        }
        id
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
        if cols.start < end {
            let start = self.index(row, cols.start);
            let range = start..start + usize::from(end - cols.start);
            self.release_range(range.clone());
            let fill = style.bg != Color::Default;
            let style = self.acquire_style_n(style, range.len() as u32);
            self.cells[range].fill(if fill {
                Cell::bg_fill(style)
            } else {
                Cell::blank(style)
            });
        }
        self.rows[row].dirty = true;
    }

    /// Writes `text` from column `x` on, one byte per cell as `char::from`
    /// maps it (the print path passes printable ASCII). The same result as
    /// calling [`Self::set_char`] for each byte with a narrow width, but the
    /// old cells are released in one pass, the style is acquired once for
    /// the whole run and the row is marked dirty once. Panics if the run
    /// does not fit in the row.
    ///
    /// Writes nothing and returns false if any cell in the range is part
    /// of a wide character (not [`Wide::Narrow`]): overwriting one needs
    /// the clean-up of its other half, which the caller does cell by cell.
    pub(crate) fn write_ascii(&mut self, row: usize, x: u16, text: &[u8], style: &Style) -> bool {
        self.write_run(row, x, text, style, char::from)
    }

    /// [`Self::write_ascii`] for any characters, each one narrow cell.
    #[cfg(test)]
    pub(crate) fn write_chars(&mut self, row: usize, x: u16, text: &[char], style: &Style) -> bool {
        self.write_run(row, x, text, style, |c| c)
    }

    #[inline(always)]
    fn write_run<T: Copy>(
        &mut self,
        row: usize,
        x: u16,
        text: &[T],
        style: &Style,
        to_char: impl Fn(T) -> char,
    ) -> bool {
        let Some(range) = self.claim_run(row, x, text.len()) else {
            return false;
        };
        let style = self.acquire_style_n(style, text.len() as u32);
        let template = Cell::narrow_template(style);
        for (cell, &c) in self.cells[range].iter_mut().zip(text) {
            *cell = Cell::narrow_from_template(template, u32::from(to_char(c)));
        }
        self.rows[row].dirty = true;
        true
    }

    /// Writes `cells` from column `x` on, each given its style and the
    /// protected flag. The cells come from the print path: content and
    /// width only (default style, no flags). Like [`Self::write_ascii`]
    /// it writes nothing and returns false if any cell it would replace is
    /// part of a wide character.
    pub(crate) fn write_cells(
        &mut self,
        row: usize,
        x: u16,
        cells: &[Cell],
        style: &Style,
        protected: bool,
    ) -> bool {
        let Some(range) = self.claim_run(row, x, cells.len()) else {
            return false;
        };
        let style = self.acquire_style_n(style, cells.len() as u32);
        for (cell, &new) in self.cells[range].iter_mut().zip(cells) {
            *cell = new.styled(style, protected);
        }
        self.rows[row].dirty = true;
        true
    }

    /// Checks that the `n` cells from `(row, x)` are all narrow and, if
    /// so, releases them and returns their index range. One pass over the
    /// cells for both checks.
    #[inline(always)]
    fn claim_run(&mut self, row: usize, x: u16, n: usize) -> Option<Range<usize>> {
        assert!(row < self.rows.len(), "row {row} out of range");
        assert!(
            usize::from(x) + n <= usize::from(self.cols),
            "columns {x}..{} out of range",
            usize::from(x) + n
        );
        let start = row * self.stride as usize + x as usize;
        let range = start..start + n;
        // One OR over the raw cells; both masks are applied after.
        let bits = self.cells[range.clone()]
            .iter()
            .fold(0, |acc, c| acc | c.bits());
        if Cell::from_bits(bits).wide_bits() != 0 {
            return None;
        }
        if Cell::from_bits(bits).ref_bits() != 0 {
            self.release_refs(range.clone());
        }
        Some(range)
    }

    /// Replaces one cell with `cell` (content and width, as for
    /// [`Self::write_cells`]), whatever was there.
    pub(crate) fn put_cell(
        &mut self,
        row: usize,
        x: u16,
        cell: Cell,
        style: &Style,
        protected: bool,
    ) {
        let i = self.index(row, x);
        self.release_cell(i);
        let style = self.acquire_style(style);
        self.cells[i] = cell.styled(style, protected);
        self.rows[row].dirty = true;
    }

    /// Changes the width role of one cell and nothing else. Does not mark
    /// the row dirty (Ghostty's direct `cell.wide` writes).
    pub(crate) fn set_wide(&mut self, row: usize, x: u16, wide: Wide) {
        let i = self.index(row, x);
        self.cells[i].set_wide(wide);
    }

    /// Replaces the codepoints of a cell, keeping its style, width and
    /// flags (Ghostty's `setGraphemes`). An empty `cluster` empties it;
    /// codepoints past [`GRAPHEME_MAX_LEN`] after the base are dropped.
    pub(crate) fn set_cluster(&mut self, row: usize, x: u16, cluster: &[char]) {
        let cluster = &cluster[..cluster.len().min(1 + GRAPHEME_MAX_LEN)];
        let i = self.index(row, x);
        let old = self.cells[i];
        let cell = match cluster {
            [] => old.without_content(),
            [c] => old.with_char_content(*c),
            _ => match self.graphemes.try_insert(cluster.into()) {
                Some(g) => old.with_grapheme_content(GraphemeId(g)),
                // A full grapheme table keeps the base character only.
                None => old.with_char_content(cluster[0]),
            },
        };
        if let CellContent::Grapheme(g) = old.content() {
            self.graphemes.release(g.0);
        }
        self.cells[i] = cell;
    }

    /// Adds `c` to the codepoints of a cell that has content (Ghostty's
    /// `appendGrapheme`). A cell that already holds
    /// [`GRAPHEME_MAX_LEN`] codepoints after its base keeps them and drops
    /// `c`. Does not mark the row dirty.
    pub(crate) fn append_grapheme(&mut self, row: usize, x: u16, c: char) {
        let i = self.index(row, x);
        let mut cluster: Vec<char> = match self.cells[i].content() {
            CellContent::Empty => return,
            CellContent::Char(base) => vec![base],
            CellContent::Grapheme(g) => self.grapheme(g).to_vec(),
        };
        if cluster.len() > GRAPHEME_MAX_LEN {
            return;
        }
        cluster.push(c);
        self.set_cluster(row, x, &cluster);
    }

    // Moving cells. Used by insert and delete (lines, characters, columns)
    // and by scrolling.

    /// Moves `n` cells from `(src_row, src_x)` to `(dst_row, dst_x)` within
    /// this page. The cells keep their content, style, grapheme, hyperlink
    /// and protection (their references move with them, none are taken or
    /// dropped). Cells the move overwrites are released; cells it vacates
    /// become empty. The two ranges may overlap, as in a shift along one
    /// row. Both rows are marked dirty.
    pub(crate) fn move_cells(
        &mut self,
        src_row: usize,
        src_x: u16,
        dst_row: usize,
        dst_x: u16,
        n: u16,
    ) {
        if n == 0 {
            return;
        }
        let n = usize::from(n);
        assert!(
            usize::from(src_x) + n <= usize::from(self.cols)
                && usize::from(dst_x) + n <= usize::from(self.cols),
            "move of {n} cells out of range"
        );
        let s = self.index(src_row, src_x);
        let d = self.index(dst_row, dst_x);
        self.rows[src_row].dirty = true;
        self.rows[dst_row].dirty = true;
        if src_row != dst_row {
            let full = src_x == 0 && dst_x == 0 && n == usize::from(self.cols);
            let src_prompt = self.rows[src_row].prompt;
            self.rows[dst_row].prompt = moved_prompt(self.rows[dst_row].prompt, src_prompt, full);
        }
        if s == d {
            return;
        }
        let src = s..s + n;
        let dst = d..d + n;

        // Hyperlink entries are keyed by cell index: take the moving ones
        // out now and put them back under their new index.
        let mut links: Vec<(u32, u16)> = Vec::new();
        // One branch-free pass, not a search that stops at the first link.
        let linked = self.cells[src.clone()]
            .iter()
            .fold(false, |acc, c| acc | c.has_hyperlink());
        if linked {
            for i in src.clone() {
                if self.cells[i].has_hyperlink() {
                    if let Some(id) = self.hyperlink_cells.remove(&(i as u32)) {
                        links.push(((i - s + d) as u32, id));
                    }
                }
            }
        }

        if src_row != dst_row {
            // Ranges on different rows never overlap: release what the
            // destination held (only if any cell holds a reference, the
            // common case being a blank row), copy, empty the source.
            if self.cells[dst.clone()]
                .iter()
                .fold(0, |a, c| a | c.ref_bits())
                != 0
            {
                for i in dst {
                    if self.cells[i].holds_refs() {
                        self.release_cell(i);
                    }
                }
            }
            self.cells.copy_within(src.clone(), d);
            self.cells[src].fill(Cell::EMPTY);
        } else {
            // Destination cells that are not themselves moving are
            // overwritten.
            for i in dst.clone() {
                if !src.contains(&i) && self.cells[i].holds_refs() {
                    self.release_cell(i);
                }
            }
            self.cells.copy_within(src.clone(), d);
            for i in src {
                if !dst.contains(&i) {
                    self.cells[i] = Cell::EMPTY;
                }
            }
        }
        for (i, id) in links {
            self.hyperlink_cells.insert(i, id);
        }
        let buckets = map_buckets(self.hyperlink_cells.capacity());
        self.hyperlink_cell_buckets = self.hyperlink_cell_buckets.max(buckets);
    }

    /// Sets the hyperlink and the semantic content of the `n` cells from
    /// `(row, x)` (the print path's cell attributes besides style and
    /// protection; Ghostty's `printCell` sets them on every cell written).
    /// The link is interned once for all of them. A full hyperlink table
    /// leaves the cells without a link.
    pub(crate) fn decorate(
        &mut self,
        row: usize,
        x: u16,
        n: u16,
        semantic: SemanticContent,
        link: Option<&Hyperlink>,
    ) {
        if n == 0 {
            return;
        }
        let start = self.index(row, x);
        let range = start..start + usize::from(n);
        if semantic != SemanticContent::Output {
            for cell in &mut self.cells[range.clone()] {
                cell.set_semantic_content(semantic);
            }
        }
        let Some(link) = link else { return };
        for i in range.clone() {
            if let Some(old) = self.hyperlink_cells.remove(&(i as u32)) {
                self.hyperlinks.release(old);
            }
        }
        // Look the link up by reference first: it is usually already
        // interned (a run of prints with one link open), so no clone.
        let id = if let Some(id) = self.hyperlinks.find(link) {
            self.hyperlinks.retain_n(id, u32::from(n));
            id
        } else {
            let Some(id) = self.hyperlinks.try_insert(link.clone()) else {
                for cell in &mut self.cells[range] {
                    cell.set_hyperlink_flag(false);
                }
                return;
            };
            if n > 1 {
                self.hyperlinks.retain_n(id, u32::from(n) - 1);
            }
            id
        };
        for i in range {
            self.hyperlink_cells.insert(i as u32, id);
            self.cells[i].set_hyperlink_flag(true);
        }
        let buckets = map_buckets(self.hyperlink_cells.capacity());
        self.hyperlink_cell_buckets = self.hyperlink_cell_buckets.max(buckets);
    }

    /// A copy of `n` cells that can be written into another page.
    pub(crate) fn export_cells(&self, row: usize, x: u16, n: u16) -> Vec<CellData> {
        let start = self.index(row, x);
        assert!(usize::from(x) + usize::from(n) <= usize::from(self.cols));
        (start..start + usize::from(n))
            .map(|i| {
                let cell = self.cells[i];
                CellData {
                    content: match cell.content() {
                        CellContent::Empty => CellText::Empty,
                        CellContent::Char(c) => CellText::Char(c),
                        CellContent::Grapheme(g) => CellText::Grapheme(self.grapheme(g).into()),
                    },
                    wide: cell.wide(),
                    style: *self.style(cell.style_id()),
                    link: self
                        .hyperlink_cells
                        .get(&(i as u32))
                        .filter(|_| cell.has_hyperlink())
                        .map(|id| self.hyperlinks.get(*id).clone()),
                    protected: cell.protected(),
                    semantic: cell.semantic_content(),
                }
            })
            .collect()
    }

    /// Writes cells made by [`Self::export_cells`] from column `x` on,
    /// replacing what was there (re-interning styles and links here).
    pub(crate) fn import_cells(&mut self, row: usize, x: u16, cells: &[CellData]) {
        for (k, data) in cells.iter().enumerate() {
            let x = x + k as u16;
            match &data.content {
                CellText::Empty => {
                    self.erase(row, x..x + 1, &data.style);
                    self.set_wide(row, x, data.wide);
                }
                CellText::Char(c) => self.set_char(row, x, *c, data.wide, &data.style),
                CellText::Grapheme(g) => self.set_grapheme(row, x, g, data.wide, &data.style),
            }
            if data.link.is_some() {
                self.set_hyperlink(row, x, data.link.as_ref());
            }
            if data.protected {
                self.set_protected(row, x, true);
            }
            if data.semantic != SemanticContent::Output {
                let i = self.index(row, x);
                self.cells[i].set_semantic_content(data.semantic);
            }
        }
        self.rows[row].dirty = true;
    }

    /// Copies columns `x0..x1` of row `src_row` of `src` into the same
    /// columns of `dst_row`, replacing what was there. Columns outside the
    /// range are untouched in both pages, and references (styles, graphemes,
    /// hyperlinks) are taken in this page's own tables. `src` keeps its
    /// cells. The range is cut at the narrower page.
    #[cfg(test)]
    pub(crate) fn clone_partial_row_from(
        &mut self,
        dst_row: usize,
        src: &Page,
        src_row: usize,
        x0: u16,
        x1: u16,
    ) {
        let x1 = x1.min(self.cols).min(src.cols);
        if x0 < x1 {
            let cells = src.export_cells(src_row, x0, x1 - x0);
            self.import_cells(dst_row, x0, &cells);
        }
        // Part of a row brings its prompt mark along (Ghostty's
        // `clonePartialRowFrom`); a whole row's is set by `clone_row_from`.
        let dst = &mut self.rows[dst_row];
        dst.prompt = dst.prompt.combine(src.meta(src_row).prompt);
    }

    /// Copies a whole row of `src` into `dst_row`: its cells (cut at the
    /// narrower page) and its soft-wrap, wrap-continuation and prompt marks. The row keeps its
    /// own identity.
    #[cfg(test)]
    pub(crate) fn clone_row_from(&mut self, dst_row: usize, src: &Page, src_row: usize) {
        self.clone_partial_row_from(dst_row, src, src_row, 0, self.cols);
        let meta = *src.meta(src_row);
        let dst = &mut self.rows[dst_row];
        dst.soft_wrapped = meta.soft_wrapped;
        dst.wrap_continuation = meta.wrap_continuation;
        dst.prompt = meta.prompt;
        dst.dirty = true;
    }

    /// Removes the last row, dropping what its cells hold. Panics if the
    /// page has no rows.
    pub(crate) fn pop_row(&mut self) {
        let row = self.rows.len().checked_sub(1).expect("a row to pop");
        let start = row * self.stride as usize;
        self.release_range(start..start + self.stride as usize);
        self.cells.truncate(start);
        self.rows.pop();
    }

    /// Copies `n` cells from `(src_row, src_x)` of `src` (another page) to
    /// `(dst_row, dst_x)` here, everything included: content, width,
    /// style, grapheme, hyperlink and protection. References are taken in
    /// this page's tables; `src` is not changed. What the destination
    /// cells held is dropped. Runs of cells that hold no grapheme or
    /// hyperlink and share a style are copied as raw cells with one style
    /// acquire, the common case when reflowing.
    pub(crate) fn copy_cells_from(
        &mut self,
        dst_row: usize,
        dst_x: u16,
        src: &Page,
        src_row: usize,
        src_x: u16,
        n: u16,
    ) {
        if n == 0 {
            return;
        }
        let n = usize::from(n);
        assert!(usize::from(dst_x) + n <= usize::from(self.cols));
        assert!(usize::from(src_x) + n <= usize::from(src.cols));
        let d = self.index(dst_row, dst_x);
        let s = src.index(src_row, src_x);
        self.release_range(d..d + n);
        let cells = &src.cells[s..s + n];
        let mut i = 0;
        while i < n {
            let cell = cells[i];
            if matches!(cell.content(), CellContent::Grapheme(_)) || cell.has_hyperlink() {
                self.copy_one_cell(d + i, src, s + i);
                i += 1;
                continue;
            }
            // A run of cells with this style and nothing else interned.
            let style_id = cell.style_id();
            let mut end = i + 1;
            while end < n {
                let next = cells[end];
                if next.style_id() != style_id
                    || next.has_hyperlink()
                    || matches!(next.content(), CellContent::Grapheme(_))
                {
                    break;
                }
                end += 1;
            }
            let run = &cells[i..end];
            if style_id == StyleId::DEFAULT {
                self.cells[d + i..d + end].copy_from_slice(run);
            } else {
                let style = *src.style(style_id);
                let id = self.acquire_style_n(&style, run.len() as u32);
                for (dst, c) in self.cells[d + i..d + end].iter_mut().zip(run) {
                    *dst = c.restyled(id);
                }
            }
            i = end;
        }
        self.rows[dst_row].dirty = true;
    }

    /// Copies cell `s` of `src` into the empty cell `d` of this page.
    fn copy_one_cell(&mut self, d: usize, src: &Page, s: usize) {
        let cell = src.cells[s];
        let style = self.acquire_style(src.style(cell.style_id()));
        let mut new = cell.restyled(style);
        if let CellContent::Grapheme(g) = cell.content() {
            new = match self.graphemes.try_insert(src.grapheme(g).into()) {
                Some(id) => new.with_grapheme_content(GraphemeId(id)),
                // A full grapheme table keeps the base character only.
                None => new.with_char_content(src.grapheme(g)[0]),
            };
        }
        new.set_hyperlink_flag(false);
        if cell.has_hyperlink() {
            if let Some(link) = src.hyperlink_cells.get(&(s as u32)) {
                if let Some(id) = self
                    .hyperlinks
                    .try_insert(src.hyperlinks.get(*link).clone())
                {
                    self.hyperlink_cells.insert(d as u32, id);
                    let buckets = map_buckets(self.hyperlink_cells.capacity());
                    self.hyperlink_cell_buckets = self.hyperlink_cell_buckets.max(buckets);
                    new.set_hyperlink_flag(true);
                }
            }
        }
        self.cells[d] = new;
    }

    /// Replaces a cell with raw bits, without touching any reference
    /// count. For tests that need cells the write paths cannot make yet.
    #[cfg(test)]
    pub(crate) fn set_raw_cell(&mut self, row: usize, x: u16, cell: Cell) {
        let i = self.index(row, x);
        self.release_cell(i);
        self.cells[i] = cell;
    }

    /// Empties `n` cells from column `x`, dropping what they hold.
    pub(crate) fn vacate(&mut self, row: usize, x: u16, n: u16) {
        let start = self.index(row, x);
        assert!(usize::from(x) + usize::from(n) <= usize::from(self.cols));
        let range = start..start + usize::from(n);
        self.release_range(range.clone());
        self.cells[range].fill(Cell::EMPTY);
        self.rows[row].dirty = true;
    }

    /// Drops the references held by the cells in `range` (cell indices),
    /// leaving them empty. Plain cells hold none, so a range of them costs
    /// one branch-free pass.
    fn release_range(&mut self, range: Range<usize>) {
        let bits = self.cells[range.clone()]
            .iter()
            .fold(0, |acc, c| acc | c.ref_bits());
        if bits != 0 {
            self.release_refs(range);
        }
    }

    #[inline(never)]
    fn release_refs(&mut self, range: Range<usize>) {
        for i in range {
            if self.cells[i].holds_refs() {
                self.release_cell(i);
            }
        }
    }
}

// Serialisation for cold pages (see `super::compress`).
impl Page {
    /// Writes the cells and everything they refer to: the intern tables
    /// with their reference counts and the hyperlink map. Width, stride
    /// and row metadata are kept outside by the cold page. The recent
    /// style list is a cache and is not kept.
    pub(crate) fn encode_body(&self, w: &mut Writer<'_>) {
        w.cells(&self.cells);
        self.styles.encode(w, |w, style| w.style(style));
        self.graphemes.encode(w, |w, cluster| w.grapheme(cluster));
        self.hyperlinks.encode(w, |w, link| w.hyperlink(link));
        w.len(self.hyperlink_cells.len());
        for (&cell, &id) in &self.hyperlink_cells {
            w.u32(cell);
            w.u16(id);
        }
    }

    /// The page [`Self::encode_body`] wrote, with its width, stride and
    /// row metadata. Vectors and maps are sized to fit (a read-only copy);
    /// [`Self::reserve_full`] gives it a hot page's capacity.
    pub(crate) fn decode_body(
        cols: u16,
        stride: u16,
        rows: Vec<RowMeta>,
        r: &mut Reader<'_>,
    ) -> Page {
        let cells = r.cells();
        assert_eq!(
            cells.len(),
            rows.len() * usize::from(stride),
            "cells of a cold page"
        );
        let styles = Intern::decode(r, |r| r.style());
        let graphemes = Intern::decode(r, |r| r.grapheme());
        let hyperlinks = Intern::decode(r, |r| r.hyperlink());
        let n = r.len();
        let mut hyperlink_cells = HashMap::with_capacity_and_hasher(n, IdHashBuilder::default());
        for _ in 0..n {
            let cell = r.u32();
            hyperlink_cells.insert(cell, r.u16());
        }
        let hyperlink_cell_buckets = map_buckets(hyperlink_cells.capacity());
        Page {
            cols,
            stride,
            cells,
            rows,
            styles,
            graphemes,
            hyperlinks,
            hyperlink_cells,
            hyperlink_cell_buckets,
            recent_styles: [None; RECENT_STYLES],
            recent_next: 0,
        }
    }

    /// Free entries in the style, grapheme and hyperlink tables.
    #[cfg(test)]
    pub(crate) fn free_counts(&self) -> [usize; 3] {
        [
            self.styles.free_count(),
            self.graphemes.free_count(),
            self.hyperlinks.free_count(),
        ]
    }

    /// Reserves the cells and rows of a full page, as a new page has, so
    /// a page that was decoded can be written like any other.
    pub(crate) fn reserve_full(&mut self) {
        let stride = usize::from(self.stride);
        self.cells
            .reserve_exact((ROWS_PER_PAGE * stride).saturating_sub(self.cells.len()));
        self.rows
            .reserve_exact(ROWS_PER_PAGE.saturating_sub(self.rows.len()));
    }
}

/// The prompt mark of a row that cells were moved into (Ghostty's
/// `moveCells`): a whole row takes the source's mark, part of one combines
/// them.
fn moved_prompt(
    dst: super::row::PromptKind,
    src: super::row::PromptKind,
    full: bool,
) -> super::row::PromptKind {
    if full {
        src
    } else {
        dst.combine(src)
    }
}

/// Integrity check: every intern table's reference counts are exactly the
/// references the page's cells hold, and no entry is live without a
/// reference. Panics otherwise. Tests (also the integration tests, through
/// `Terminal::assert_consistent`) call it; it walks every cell.
impl Page {
    pub(crate) fn assert_refs_consistent(&self) {
        let mut styles: HashMap<u16, u32> = HashMap::new();
        let mut graphemes: HashMap<u16, u32> = HashMap::new();
        let mut hyperlinks: HashMap<u16, u32> = HashMap::new();
        let mut linked = 0;
        for (i, cell) in self.cells.iter().enumerate() {
            if cell.style_id() != StyleId::DEFAULT {
                *styles.entry(cell.style_id().0 - 1).or_default() += 1;
            }
            if let CellContent::Grapheme(g) = cell.content() {
                *graphemes.entry(g.0).or_default() += 1;
            }
            if cell.has_hyperlink() {
                linked += 1;
                let id = self.hyperlink_cells[&(i as u32)];
                *hyperlinks.entry(id).or_default() += 1;
            }
        }
        assert_eq!(self.hyperlink_cells.len(), linked, "hyperlink cell map");
        fn check<T: InternValue>(name: &str, table: &Intern<T>, counts: &HashMap<u16, u32>) {
            for (&id, &n) in counts {
                assert_eq!(table.ref_count(id), n, "{name} {id} references");
            }
            assert_eq!(table.len(), counts.len(), "live {name} entries");
        }
        check("style", &self.styles, &styles);
        check("grapheme", &self.graphemes, &graphemes);
        check("hyperlink", &self.hyperlinks, &hyperlinks);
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

    // More styles than the recent-style list holds, freed and reused in a
    // churning order: every cell must still resolve to its own style and
    // every reference count must match the cells using it.
    #[test]
    fn style_references_stay_exact_with_many_styles() {
        let mut page = Page::new(40);
        for y in 0..4 {
            page.push_row(RowId(y));
        }
        let mut expected = vec![Style::default(); 4 * 40];
        let mut k = 7usize;
        for step in 0..2000 {
            k = (k * 31 + 17) % 997;
            let (y, x) = (k % 4, (k / 4) % 40);
            let style = if step % 5 == 0 {
                Style::default()
            } else {
                fg((k % (RECENT_STYLES * 2 + 3)) as u8)
            };
            page.set_char(y, x as u16, 'x', Wide::Narrow, &style);
            expected[y * 40 + x] = style;
        }
        let mut uses = std::collections::HashMap::new();
        for (i, style) in expected.iter().enumerate() {
            let row = page.row(i / 40);
            let id = row.cell((i % 40) as u16).style_id();
            assert_eq!(row.style(id), style, "cell {i}");
            if !style.is_default() {
                *uses.entry(id).or_insert(0u32) += 1;
            }
        }
        for (id, n) in &uses {
            assert_eq!(page.style_ref_count(*id), *n);
        }
        assert_eq!(page.interned().styles, uses.len());
    }

    /// A page whose first row holds every kind of cell a write can
    /// replace: styled (two styles, one shared with the run below),
    /// grapheme, hyperlinked, protected, blank with a background, empty.
    fn mixed_page() -> Page {
        let mut page = Page::new(12);
        page.push_row(RowId(0));
        page.push_row(RowId(1));
        let link = Hyperlink {
            id: HyperlinkId::Implicit(0),
            uri: "https://example.com".into(),
        };
        page.set_char(0, 0, 'a', Wide::Narrow, &fg(1));
        page.set_char(0, 1, 'b', Wide::Narrow, &fg(2));
        page.set_grapheme(0, 2, &['e', '\u{301}'], Wide::Narrow, &fg(1));
        page.set_char(0, 3, 'c', Wide::Narrow, &Style::default());
        page.set_hyperlink(0, 3, Some(&link));
        page.set_char(0, 4, 'd', Wide::Narrow, &fg(3));
        page.set_protected(0, 4, true);
        page.erase(0, 5..7, &fg(4));
        page.set_char(0, 8, 'f', Wide::Narrow, &fg(2));
        // The second row keeps references alive across the rewrite.
        page.set_char(1, 0, 'g', Wide::Narrow, &fg(2));
        page.set_hyperlink(1, 0, Some(&link));
        page.rows[0].dirty = false;
        page
    }

    /// Everything a reader can see in a page: resolved cells, flags, live
    /// intern entries and the reference count of every style in use.
    fn observe(page: &Page) -> String {
        let mut out = String::new();
        for y in 0..page.row_count() {
            let row = page.row(y);
            out += &format!("row {y} dirty {}\n", row.meta().dirty);
            for (x, cell) in row.cells().iter().enumerate() {
                let content = match cell.content() {
                    CellContent::Grapheme(g) => format!("{:?}", row.grapheme(g)),
                    other => format!("{other:?}"),
                };
                out += &format!(
                    "  {x}: {content} {:?} {:?} refs {} link {:?} protected {}\n",
                    cell.wide(),
                    row.style(cell.style_id()),
                    row.style_ref_count(cell.style_id()),
                    row.hyperlink(x as u16),
                    cell.protected(),
                );
            }
        }
        out + &format!("{:?}", page.interned())
    }

    // Writing a run must leave the page exactly as writing its characters
    // one at a time does, whatever the replaced cells held.
    #[test]
    fn write_ascii_matches_set_char() {
        let styles = [Style::default(), fg(2), fg(9)];
        for style in styles {
            for (x, text) in [
                (0u16, &b"hello world!"[..]),
                (2, b"xyz"),
                (8, b"q"),
                (5, b""),
            ] {
                let mut run = mixed_page();
                let mut chars = mixed_page();
                run.write_ascii(0, x, text, &style);
                for (i, &b) in text.iter().enumerate() {
                    chars.set_char(0, x + i as u16, char::from(b), Wide::Narrow, &style);
                }
                if text.is_empty() {
                    // set_char never ran, but a run write marks the row.
                    chars.rows[0].dirty = true;
                }
                assert_eq!(
                    observe(&run),
                    observe(&chars),
                    "style {style:?}, x {x}, text {text:?}"
                );
            }
        }
    }

    #[test]
    fn write_chars_matches_set_char() {
        for style in [Style::default(), fg(2), fg(9)] {
            for (x, text) in [(0u16, "日本語éüñαβγ😀🦀€"), (2, "éü"), (11, "€")]
            {
                let chars: Vec<char> = text.chars().collect();
                let mut run = mixed_page();
                let mut each = mixed_page();
                run.write_chars(0, x, &chars, &style);
                for (i, &c) in chars.iter().enumerate() {
                    each.set_char(0, x + i as u16, c, Wide::Narrow, &style);
                }
                assert_eq!(observe(&run), observe(&each), "style {style:?}, x {x}");
            }
        }
    }

    // Erasing a range at once must match erasing one cell at a time.
    #[test]
    fn erase_range_matches_cell_by_cell() {
        for style in [Style::default(), fg(4), fg(1)] {
            for range in [0..12, 1..4, 6..7, 3..3] {
                let mut whole = mixed_page();
                let mut cells = mixed_page();
                whole.erase(0, range.clone(), &style);
                for x in range.clone() {
                    cells.erase(0, x..x + 1, &style);
                }
                cells.rows[0].dirty = true;
                assert_eq!(
                    observe(&whole),
                    observe(&cells),
                    "style {style:?}, range {range:?}"
                );
            }
        }
    }

    #[test]
    #[should_panic(expected = "out of range")]
    fn write_ascii_past_the_edge_panics() {
        let mut page = Page::new(4);
        page.push_row(RowId(0));
        page.write_ascii(0, 2, b"abc", &Style::default());
    }

    fn fg(r: u8) -> Style {
        Style {
            fg: crate::storage::cell::Color::Rgb(r, 0, 0),
            ..Style::default()
        }
    }

    // The recent-style shortcut in `acquire_style` must never use a stale
    // id: the remembered style can be freed (its slot empty or reused)
    // before it is written again.
    #[test]
    fn style_shortcut_survives_freed_and_reused_ids() {
        let mut page = Page::new(4);
        page.push_row(RowId(0));
        let (a, b) = (fg(1), fg(2));
        // `a` is remembered, then freed by overwriting its only cell.
        page.set_char(0, 0, 'a', Wide::Narrow, &a);
        page.set_char(0, 0, 'x', Wide::Narrow, &Style::default());
        assert_eq!(page.interned().styles, 0);
        // Writing `a` again must intern it afresh.
        page.set_char(0, 1, 'a', Wide::Narrow, &a);
        // Free it again and let `b` take the id while `a` is remembered...
        page.set_char(0, 1, 'x', Wide::Narrow, &Style::default());
        page.set_char(0, 2, 'b', Wide::Narrow, &b);
        // ...then write `a` twice more.
        page.set_char(0, 3, 'a', Wide::Narrow, &a);
        page.set_char(0, 0, 'a', Wide::Narrow, &a);
        let row = page.row(0);
        assert_eq!(*row.style(row.cell(2).style_id()), b);
        assert_eq!(*row.style(row.cell(3).style_id()), a);
        assert_eq!(*row.style(row.cell(0).style_id()), a);
        assert_eq!(row.style_ref_count(row.cell(0).style_id()), 2);
        assert_eq!(row.style_ref_count(row.cell(2).style_id()), 1);
        assert_eq!(page.interned().styles, 2);
    }

    fn page_with_rows(cols: u16, rows: usize) -> Page {
        let mut page = Page::new(cols);
        for y in 0..rows {
            assert!(page.push_row(RowId(y as u64)));
        }
        page
    }

    fn codepoints(page: &Page, x: u16) -> Vec<char> {
        match page.row(0).cell(x).content() {
            CellContent::Empty => vec![],
            CellContent::Char(c) => vec![c],
            CellContent::Grapheme(g) => page.grapheme(g).to_vec(),
        }
    }

    // Ghostty: page.zig "Page appendGrapheme small".
    #[test]
    fn page_append_grapheme_small() {
        let mut page = page_with_rows(10, 10);
        page.set_char(0, 0, '\u{9}', Wide::Narrow, &Style::default());
        page.append_grapheme(0, 0, '\u{A}');
        assert_eq!(codepoints(&page, 0), ['\u{9}', '\u{A}']);
        page.append_grapheme(0, 0, '\u{B}');
        assert_eq!(codepoints(&page, 0), ['\u{9}', '\u{A}', '\u{B}']);
        assert_eq!(page.interned().graphemes, 1, "the old cluster was released");
        page.set_cluster(0, 0, &['\u{9}']);
        assert_eq!(page.row(0).cell(0).content(), CellContent::Char('\u{9}'));
        assert_eq!(page.interned().graphemes, 0);
    }

    // Ghostty: page.zig "Page appendGrapheme larger than chunk".
    #[test]
    fn page_append_grapheme_larger_than_chunk() {
        let mut page = page_with_rows(10, 10);
        page.set_char(0, 0, '\u{9}', Wide::Narrow, &Style::default());
        let count = 40;
        for i in 0..count {
            page.append_grapheme(0, 0, char::from_u32(0x0A + i).unwrap());
        }
        let cps = codepoints(&page, 0);
        assert_eq!(cps.len(), count as usize + 1);
        for i in 0..count {
            assert_eq!(cps[i as usize + 1], char::from_u32(0x0A + i).unwrap());
        }
    }

    // Ghostty: page.zig "Page appendGrapheme caps codepoints per cell".
    #[test]
    fn page_append_grapheme_caps_codepoints_per_cell() {
        let mut page = page_with_rows(10, 10);
        page.set_char(0, 0, 'A', Wide::Narrow, &Style::default());
        for i in 0..GRAPHEME_MAX_LEN as u32 + 16 {
            page.append_grapheme(0, 0, char::from_u32(0x0300 + i).unwrap());
        }
        let cps = codepoints(&page, 0);
        assert_eq!(cps.len(), GRAPHEME_MAX_LEN + 1);
        for i in 0..GRAPHEME_MAX_LEN {
            assert_eq!(cps[i + 1], char::from_u32(0x0300 + i as u32).unwrap());
        }
    }

    // Ghostty: page.zig "Page setGraphemes caps codepoints per cell".
    #[test]
    fn page_set_graphemes_caps_codepoints_per_cell() {
        let mut page = page_with_rows(10, 10);
        page.set_char(0, 0, 'A', Wide::Narrow, &Style::default());
        let mut cluster = vec!['A'];
        cluster
            .extend((0..GRAPHEME_MAX_LEN as u32 + 16).map(|i| char::from_u32(0x0300 + i).unwrap()));
        page.set_cluster(0, 0, &cluster);
        assert_eq!(codepoints(&page, 0).len(), GRAPHEME_MAX_LEN + 1);
    }

    // Ghostty: page.zig "Page clearGrapheme not all cells".
    #[test]
    fn page_clear_grapheme_not_all_cells() {
        let mut page = page_with_rows(10, 10);
        for x in [0, 1] {
            page.set_char(0, x, '\u{9}', Wide::Narrow, &Style::default());
            page.append_grapheme(0, x, '\u{A}');
        }
        page.set_cluster(0, 0, &['\u{9}']);
        assert_eq!(codepoints(&page, 0), ['\u{9}']);
        assert_eq!(codepoints(&page, 1), ['\u{9}', '\u{A}']);
        assert_eq!(page.interned().graphemes, 1);
    }
}
