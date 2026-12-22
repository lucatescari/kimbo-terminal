// Ported from Ghostty (MIT), src/terminal/PageList.zig at vt-1.0.2.

//! The screen and its scrollback as a list of pages.
//!
//! Rows are numbered over scrollback plus the active area, 0 being the
//! oldest kept row; the active area is the last `rows` rows. New rows are
//! appended at the bottom and the scrollback limit is enforced in exact
//! lines: rows beyond it are evicted from the top one at a time. (Ghostty
//! prunes whole pages, so it keeps slightly more history than configured.)
//! A page's memory is released once every row in it is evicted; the most
//! recently emptied page is kept as a spare and reused for the next page.
//!
//! Every page except the last is full ([`ROWS_PER_PAGE`] rows) and the first
//! page may start with evicted rows, so finding row `y` is arithmetic.
//!
//! Pages that are entirely history can be compressed on request
//! ([`PageList::compress_cold`], see `storage::compress`); every read and
//! write below works on compressed pages too.

use std::collections::VecDeque;

use super::cell::{Cell, CellContent, Color, Style, Wide};
use super::compress::PageSlot;
use super::page::{Hyperlink, Page, ROWS_PER_PAGE};
use super::row::{RowId, RowMeta, RowMut, RowRef};
use super::row_index::RowIndex;

pub(crate) struct PageList {
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) scrollback_lines: usize,
    pub(super) pages: VecDeque<PageSlot>,
    /// Evicted rows still physically at the front of `pages[0]`.
    pub(super) front: usize,
    /// Rows kept: scrollback plus the active area.
    pub(super) total: usize,
    pub(super) next_id: u64,
    /// An emptied page kept for reuse, already reset.
    pub(super) spare: Option<Page>,
    /// Set while a resize rebuilds the list: the scrollback limit is
    /// applied once at the end instead of on every new row.
    pub(super) hold_eviction: bool,
    /// Where each row is by its id (see `storage::row_index`).
    pub(super) index: RowIndex,
    /// Rows `find_row` read, for the tests that keep a lookup from
    /// scanning.
    #[cfg(test)]
    pub(crate) find_row_probes: std::cell::Cell<usize>,
    /// Rows the index rebuilds read, for the test that keeps them
    /// amortized constant per new row.
    #[cfg(test)]
    pub(super) index_rebuild_reads: std::cell::Cell<usize>,
}

impl PageList {
    /// A blank screen of `cols` x `rows` (each at least 1) that keeps up to
    /// `scrollback_lines` rows of history.
    #[cfg(test)]
    pub(crate) fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        Self::with_first_id(cols, rows, scrollback_lines, RowId(0))
    }

    /// [`Self::new`], handing out row ids from `first` on. The two screens
    /// of a terminal count from different starts, so an id names one row
    /// of one screen.
    pub(crate) fn with_first_id(
        cols: u16,
        rows: u16,
        scrollback_lines: usize,
        first: RowId,
    ) -> Self {
        let mut list = PageList {
            cols: cols.max(1),
            rows: rows.max(1),
            scrollback_lines,
            pages: VecDeque::new(),
            front: 0,
            total: 0,
            next_id: first.0,
            spare: None,
            hold_eviction: false,
            index: RowIndex::default(),
            #[cfg(test)]
            find_row_probes: Default::default(),
            #[cfg(test)]
            index_rebuild_reads: Default::default(),
        };
        for _ in 0..list.rows {
            list.push_row();
        }
        list
    }

    /// Back to a blank screen of the same size: all content and scrollback
    /// gone. Row ids keep counting, so no id of a row that was dropped
    /// names a new row.
    pub(crate) fn reset(&mut self) {
        *self = PageList::with_first_id(
            self.cols,
            self.rows,
            self.scrollback_lines,
            RowId(self.next_id),
        );
    }

    /// The id the next new row gets.
    pub(crate) fn next_id(&self) -> RowId {
        RowId(self.next_id)
    }

    pub(crate) fn cols(&self) -> u16 {
        self.cols
    }

    pub(crate) fn rows(&self) -> u16 {
        self.rows
    }

    /// Rows kept: scrollback plus the active area.
    pub(crate) fn total_rows(&self) -> usize {
        self.total
    }

    /// Rows of scrollback currently kept.
    pub(crate) fn scrollback_rows(&self) -> usize {
        self.total.saturating_sub(self.rows as usize)
    }

    #[inline(always)]
    fn locate(&self, y: usize) -> (usize, usize) {
        assert!(y < self.total, "row {y} out of range ({} rows)", self.total);
        let abs = self.front + y;
        (abs / ROWS_PER_PAGE, abs % ROWS_PER_PAGE)
    }

    /// Row `y` over scrollback plus active, 0 being the oldest kept row.
    /// Panics if `y >= total_rows()`.
    pub(crate) fn row(&self, y: usize) -> RowRef<'_> {
        let (page, row) = self.locate(y);
        self.pages[page].row(row)
    }

    /// The metadata of row `y` (id, wrap and prompt marks). Unlike
    /// [`Self::row`] it never decodes a compressed page.
    pub(crate) fn row_meta(&self, y: usize) -> &RowMeta {
        let (page, row) = self.locate(y);
        self.pages[page].meta(row)
    }

    /// Row `y` over scrollback plus active, writable. Panics if
    /// `y >= total_rows()`.
    pub(crate) fn row_mut(&mut self, y: usize) -> RowMut<'_> {
        let (page, row) = self.locate(y);
        self.pages[page].row_mut(row)
    }

    /// Row `y` of the active area. Panics if `y >= rows()`.
    #[inline(always)]
    pub(crate) fn active_row_mut(&mut self, y: u16) -> RowMut<'_> {
        assert!(y < self.rows, "active row {y} out of range");
        let (page, row) = self.locate(self.scrollback_rows() + y as usize);
        self.pages[page].row_mut(row)
    }

    /// Moves the top `n` active rows into scrollback, adding `n` blank rows
    /// at the bottom and evicting the oldest rows beyond the limit.
    pub(crate) fn scroll_up(&mut self, n: u16) {
        for _ in 0..n {
            self.push_row();
        }
    }

    // Editing rows and cells of the active area. These are the storage
    // half of insert, delete and scroll: they move whole rows (cells and
    // metadata) or ranges of cells, across page boundaries when they must.

    /// Moves `n` cells from `(src_x, src_y)` to `(dst_x, dst_y)` in active
    /// coordinates. The cells keep everything they carry; the cells they
    /// overwrite are dropped and the ones they leave become empty. Ranges
    /// may overlap. Panics if either range is outside the active area.
    pub(crate) fn move_cells(&mut self, src_y: u16, src_x: u16, dst_y: u16, dst_x: u16, n: u16) {
        assert!(src_y < self.rows && dst_y < self.rows, "row out of range");
        let (sp, sr) = self.locate(self.scrollback_rows() + usize::from(src_y));
        let (dp, dr) = self.locate(self.scrollback_rows() + usize::from(dst_y));
        if sp == dp {
            self.pages[sp].move_cells(sr, src_x, dr, dst_x, n);
        } else {
            // Different pages have different intern tables: copy the cells
            // into the destination page's tables, then empty the source.
            let cells = self.pages[sp].export_cells(sr, src_x, n);
            self.pages[dp].import_cells(dr, dst_x, &cells);
            self.pages[sp].vacate(sr, src_x, n);
            let full = src_x == 0 && dst_x == 0 && n == self.cols;
            let src_prompt = self.pages[sp].meta(sr).prompt;
            let dst = self.pages[dp].meta_mut(dr);
            dst.prompt = if full {
                src_prompt
            } else {
                dst.prompt.combine(src_prompt)
            };
        }
    }

    /// Moves active row `src_y` onto `dst_y`: its cells and its metadata
    /// (identity, soft wrap, wrap continuation, prompt mark). What `dst_y` held is dropped.
    /// `src_y` is left with empty cells and its old metadata; the caller
    /// overwrites or blanks it.
    pub(crate) fn move_row(&mut self, src_y: u16, dst_y: u16) {
        if src_y == dst_y {
            return;
        }
        let dst = self.scrollback_rows() + usize::from(dst_y);
        let old = self.row_meta(dst).id;
        let new = self.move_row_cells(src_y, dst_y);
        self.index.replace(dst, old, new);
    }

    /// [`Self::move_row`] without telling the row index; returns the id
    /// the destination row has now.
    fn move_row_cells(&mut self, src_y: u16, dst_y: u16) -> RowId {
        self.move_cells(src_y, 0, dst_y, 0, self.cols);
        let (sp, sr) = self.locate(self.scrollback_rows() + usize::from(src_y));
        let (dp, dr) = self.locate(self.scrollback_rows() + usize::from(dst_y));
        let meta = *self.pages[sp].meta(sr);
        *self.pages[dp].meta_mut(dr) = RowMeta {
            dirty: true,
            ..meta
        };
        meta.id
    }

    /// Makes active row `y` a new blank row: cells filled with `style`
    /// (the background an erase keeps), a fresh identity and default
    /// metadata, as a row that scrolled in.
    pub(crate) fn blank_row(&mut self, y: u16, style: &Style) {
        let id = self.fresh_id();
        self.blank_row_as(y, style, id);
    }

    /// Ghostty's `cursorScrollAbove`, the storage half: the top active row
    /// goes into history (evicting the oldest beyond the limit), the
    /// active rows from `y` down move one row down (the bottom one is
    /// dropped) and row `y` is a new blank row filled with `style`. As in
    /// Ghostty, which rotates the row added at the bottom up to `y`, the
    /// new row has that row's id, so the rows reaching history keep
    /// consecutive ids.
    ///
    /// In list terms a blank row is inserted under the cursor's row, so
    /// the row index learns it as one insertion: the new row continues the
    /// run of history above it, and only the rows below `y` change places
    /// (see [`RowIndex::insert`]).
    pub(crate) fn scroll_above(&mut self, y: u16, style: &Style) {
        assert!(y < self.rows, "active row {y} out of range");
        // Where the new row goes, counted before the bottom row is added
        // (the row below the cursor's), and the rows from there down.
        let at = self.scrollback_rows() + usize::from(y) + 1;
        // Usually only the status rows: kept on the stack.
        let n = self.total - at;
        let mut small = [RowId(0); 4];
        let mut big = Vec::new();
        let shifted: &mut [RowId] = if n <= small.len() {
            &mut small[..n]
        } else {
            big.resize(n, RowId(0));
            &mut big
        };
        for (k, id) in shifted.iter_mut().enumerate() {
            *id = self.row_meta(at + k).id;
        }
        let id = self.fresh_id();
        self.append_row_cells(id);
        for from in (y..self.rows - 1).rev() {
            self.move_row_cells(from, from + 1);
        }
        let (page, row) = self.locate(self.scrollback_rows() + usize::from(y));
        let cols = self.cols;
        let page = &mut self.pages[page];
        // Row `y` is the new bottom row or the row moved down from it:
        // either way its cells are already empty, so a default style has
        // nothing left to write.
        debug_assert!(page.row(row).cells().iter().all(|c| *c == Cell::EMPTY));
        if !style.is_default() {
            page.erase(row, 0..cols, style);
        }
        *page.meta_mut(row) = RowMeta::new(id);
        self.index.insert(at, id, shifted);
        self.enforce_limit();
        if self.index.wants_rebuild(self.total) {
            self.rebuild_index();
        }
    }

    /// [`Self::blank_row`] with the identity `id`, which no other row has.
    fn blank_row_as(&mut self, y: u16, style: &Style, id: RowId) {
        let cols = self.cols;
        let at = self.scrollback_rows() + usize::from(y);
        let (page, row) = self.locate(at);
        let page = &mut self.pages[page];
        page.erase(row, 0..cols, style);
        self.index.replace(at, page.meta(row).id, id);
        *page.meta_mut(row) = RowMeta::new(id);
    }

    /// Moves every non-blank row of the active area into scrollback, so
    /// the screen is blank and nothing is lost (`CSI 22 J`). A row is blank
    /// when no cell has text and none has a background colour. Rows below
    /// the last non-blank one are not scrolled. Returns how many rows were
    /// scrolled.
    pub(crate) fn scroll_clear(&mut self) -> u16 {
        let trailing_blank = (0..self.rows)
            .rev()
            .take_while(|&y| self.active_row_is_blank(y))
            .count() as u16;
        let scrolled = self.rows - trailing_blank;
        for _ in 0..scrolled {
            self.push_row();
        }
        scrolled
    }

    fn active_row_is_blank(&self, y: u16) -> bool {
        let row = self.row(self.scrollback_rows() + usize::from(y));
        row.cells().iter().all(|cell| {
            cell.content() == CellContent::Empty
                && cell.wide() == Wide::Narrow
                && row.style(cell.style_id()).bg == Color::Default
        })
    }

    pub(crate) fn erase_history(&mut self) {
        for _ in 0..self.scrollback_rows() {
            self.evict_oldest();
        }
    }

    /// Removes active row `y`: every row below it moves up and the bottom
    /// row is blank. Rows move whole, with their metadata.
    #[cfg(test)]
    pub(crate) fn erase_row(&mut self, y: u16) {
        self.erase_row_bounded(y, self.rows);
    }

    /// Like [`Self::erase_row`], but only the `limit` rows below `y` move
    /// up; the blank row appears where the last of them was, and rows past
    /// that are not touched. A limit past the bottom is cut there.
    #[cfg(test)]
    pub(crate) fn erase_row_bounded(&mut self, y: u16, limit: u16) {
        assert!(y < self.rows, "active row {y} out of range");
        let last = y.saturating_add(limit).min(self.rows - 1);
        for from in y + 1..=last {
            self.move_row(from, from - 1);
        }
        self.blank_row(last, &Style::default());
    }

    /// Removes active rows `0..=y`: the rows below move up and the rows
    /// that freed at the bottom are blank. Clamped to the active area.
    #[cfg(test)]
    pub(crate) fn erase_active(&mut self, y: u16) {
        let erased = y.saturating_add(1).min(self.rows);
        for from in erased..self.rows {
            self.move_row(from, from - erased);
        }
        for blank in self.rows - erased..self.rows {
            self.blank_row(blank, &Style::default());
        }
    }

    /// How many pages are allocated (the spare page is not counted).
    #[cfg(test)]
    pub(crate) fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Changes the scrollback limit. Lowering it evicts immediately.
    pub(crate) fn set_scrollback_lines(&mut self, lines: usize) {
        self.scrollback_lines = lines;
        self.enforce_limit();
    }

    /// Where the row with `id` is now (same numbering as [`Self::row`]), or
    /// `None` once the row is gone (evicted, removed by a line delete or a
    /// region scroll, dropped by a reflow or a reset). A row rewritten in
    /// place keeps its id. Reads the metadata of at most two rows,
    /// whatever edits came before, and decodes no compressed page (see
    /// `storage::row_index`).
    pub(crate) fn find_row(&self, id: RowId) -> Option<usize> {
        self.index.find(id, |y| {
            #[cfg(test)]
            self.find_row_probes.set(self.find_row_probes.get() + 1);
            self.row_meta(y).id == id
        })
    }

    /// Indexes the rows from scratch, after a resize rebuilt the list or
    /// the index asked for it.
    pub(super) fn rebuild_index(&mut self) {
        #[cfg(test)]
        self.index_rebuild_reads
            .set(self.index_rebuild_reads.get() + self.total);
        let ids: Vec<RowId> = (0..self.total).map(|y| self.row_meta(y).id).collect();
        self.index.rebuild(&ids);
    }

    /// Compresses every page that is entirely history (none of its rows in
    /// the active area), drops the decoded copies reads made of pages
    /// already compressed, and frees the spare page. See
    /// `storage::compress`.
    pub(crate) fn compress_cold(&mut self) {
        let active = self.front + self.scrollback_rows();
        let mut scratch = Vec::new();
        for page in self.pages.iter_mut().take(active / ROWS_PER_PAGE) {
            page.compress(&mut scratch);
        }
        self.spare = None;
    }

    /// Drops the decoded copies reads left of compressed pages, and
    /// compresses nothing.
    pub(crate) fn drop_decoded(&mut self) {
        for page in &mut self.pages {
            page.drop_decoded();
        }
    }

    /// Makes the pages holding active rows hot again, after a resize that
    /// may have moved compressed history into the active area. Only a
    /// matter of speed: a write to a compressed page decodes it anyway.
    pub(super) fn heat_active(&mut self) {
        let first = (self.front + self.scrollback_rows()) / ROWS_PER_PAGE;
        for page in self.pages.range_mut(first..) {
            page.make_hot();
        }
    }

    /// Bytes allocated by the list: page vector capacities, intern tables,
    /// the spare page, the page deque itself and the row index.
    pub(crate) fn memory_bytes(&self) -> usize {
        std::mem::size_of::<PageList>()
            + self.pages.capacity() * std::mem::size_of::<PageSlot>()
            + self.pages.iter().map(PageSlot::memory_bytes).sum::<usize>()
            // The spare is inline in the list, counted by its size.
            + self.spare.as_ref().map_or(0, Page::heap_bytes)
            + self.index.memory_bytes()
    }

    /// Live hyperlink entries summed over the pages (a link used on two
    /// pages counts twice).
    pub(crate) fn hyperlink_count(&self) -> usize {
        self.pages.iter().map(|p| p.interned().hyperlinks).sum()
    }

    /// Calls `f` with every link in the pages' hyperlink tables (a link
    /// used on two pages comes twice). Decodes no page for good (see
    /// `PageSlot::for_each_hyperlink`).
    pub(crate) fn for_each_hyperlink(&self, mut f: impl FnMut(&Hyperlink)) {
        for page in &self.pages {
            page.for_each_hyperlink(&mut f);
        }
    }

    /// What [`Self::for_each_hyperlink`] costs, in links visited plus rows
    /// decoded. Reads only metadata.
    pub(crate) fn link_scan_cost(&self) -> usize {
        self.pages.iter().map(PageSlot::link_scan_cost).sum()
    }

    pub(super) fn push_row(&mut self) {
        let id = self.fresh_id();
        self.append_row(id);
        self.enforce_limit();
        if self.index.wants_rebuild(self.total) {
            self.rebuild_index();
        }
    }

    /// A row id never handed out before.
    pub(super) fn fresh_id(&mut self) -> RowId {
        let id = RowId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Appends a blank row with identity `id` at the bottom, without
    /// enforcing the scrollback limit.
    pub(super) fn append_row(&mut self, id: RowId) {
        self.append_row_cells(id);
        self.index.push(id);
    }

    /// [`Self::append_row`] without telling the row index.
    fn append_row_cells(&mut self, id: RowId) {
        if self.pages.back().is_none_or(PageSlot::is_full) {
            let stride = self.new_page_stride();
            let page = match self.spare.take() {
                Some(page) if page.stride() == stride => page,
                _ => Page::with_stride(self.cols, stride),
            };
            let mut page = page;
            page.set_cols(self.cols);
            self.pages.push_back(page.into());
        }
        let pushed = self.pages.back_mut().expect("a page").push_row(id);
        debug_assert!(pushed);
        self.total += 1;
    }

    /// Removes the bottom row. The caller keeps `total_rows() >= 1`.
    pub(super) fn pop_row(&mut self) {
        debug_assert!(self.total > 0);
        let last = self.pages.back_mut().expect("a page");
        let id = last.meta(last.row_count() - 1).id;
        last.pop_row();
        self.total -= 1;
        self.index.pop(id);
        if last.row_count() == 0 && self.pages.len() > 1 {
            let page = self.pages.pop_back().expect("last page");
            self.recycle(page);
        }
    }

    /// Cells per row for a new page. Ghostty sizes a new page for the
    /// current width; a screen without scrollback never makes new pages
    /// there (it rotates its rows in place), so here its new pages keep the
    /// widest stride it has, as its one Ghostty page would.
    fn new_page_stride(&self) -> u16 {
        if self.scrollback_lines == 0 {
            self.pages
                .iter()
                .map(PageSlot::stride)
                .fold(self.cols, u16::max)
        } else {
            self.cols
        }
    }

    pub(super) fn enforce_limit(&mut self) {
        if self.hold_eviction {
            return;
        }
        let excess = self.scrollback_rows().saturating_sub(self.scrollback_lines);
        for _ in 0..excess {
            self.evict_oldest();
        }
    }

    fn evict_oldest(&mut self) {
        self.index.evict(self.pages[0].meta(self.front).id);
        self.front += 1;
        self.total -= 1;
        // The active area is never evicted, so an emptied first page is
        // never the last page.
        if self.front == self.pages[0].row_count() {
            let page = self.pages.pop_front().expect("first page");
            self.front = 0;
            self.recycle(page);
        }
    }

    /// Keeps an emptied page as the spare. A compressed page has no cell
    /// allocation to reuse; it is simply freed.
    fn recycle(&mut self, page: PageSlot) {
        if let Some(mut page) = page.into_hot() {
            page.reset();
            self.spare = Some(page);
        }
    }
}

impl PageList {
    /// [`Page::assert_refs_consistent`] on every page (decoding compressed
    /// ones) and on the spare page.
    pub(crate) fn assert_refs_consistent(&self) {
        for page in &self.pages {
            page.assert_refs_consistent();
        }
        if let Some(spare) = &self.spare {
            spare.assert_refs_consistent();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::{CellContent, Color, Style, Wide};
    use crate::storage::page::{Hyperlink, HyperlinkId, ROWS_PER_PAGE};
    use crate::storage::row::PromptKind;

    fn rgb(i: u32) -> Style {
        Style {
            fg: Color::Rgb((i >> 16) as u8, (i >> 8) as u8, i as u8),
            ..Style::default()
        }
    }

    fn link(i: usize) -> Hyperlink {
        Hyperlink {
            id: HyperlinkId::Explicit(format!("id-{i}")),
            uri: format!("https://example.com/{i}"),
        }
    }

    fn ids(list: &PageList) -> Vec<u64> {
        (0..list.total_rows()).map(|y| list.row(y).id().0).collect()
    }

    #[test]
    fn scrollback_limit_evicts_oldest() {
        let rows = 5;
        let mut list = PageList::new(10, rows, 10);
        // The rows that scroll into scrollback are the oldest rows, in order:
        // first the initial screen, then each row added at the bottom.
        let mut pushed: Vec<RowId> = (0..rows).map(|y| list.row(y as usize).id()).collect();
        for _ in 0..25 {
            list.scroll_up(1);
            pushed.push(list.row(list.total_rows() - 1).id());
        }
        assert_eq!(list.total_rows(), rows as usize + 10);
        // 25 rows went into scrollback, the 15 oldest were evicted, so the
        // oldest kept row is pushed[15] (the 16th, counting from one).
        assert_eq!(list.row(0).id(), pushed[15]);
        // The active area is the 5 newest rows.
        assert_eq!(
            list.row(list.total_rows() - 1).id(),
            *pushed.last().unwrap()
        );
    }

    #[test]
    fn row_ids_are_never_reused() {
        let mut list = PageList::new(4, 3, 7);
        let mut seen = ids(&list);
        let mut last = *seen.last().unwrap();
        for _ in 0..(3 * ROWS_PER_PAGE + 5) {
            list.scroll_up(1);
            let now = ids(&list);
            assert!(now.windows(2).all(|w| w[0] < w[1]), "ids increase: {now:?}");
            let newest = *now.last().unwrap();
            assert!(newest > last, "new row got a fresh id");
            last = newest;
            seen.push(newest);
        }
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(
            seen.len(),
            3 + 3 * ROWS_PER_PAGE + 5,
            "no id handed out twice"
        );
    }

    #[test]
    fn find_row_maps_ids_and_reports_evicted() {
        let mut list = PageList::new(4, 3, 5);
        let first = list.row(0).id();
        list.scroll_up(2);
        let mid = list.row(4).id();
        assert_eq!(list.find_row(first), Some(0));
        assert_eq!(list.find_row(mid), Some(4));
        list.scroll_up(4);
        // 6 rows of scrollback against a limit of 5: the oldest is gone.
        assert_eq!(list.find_row(first), None, "evicted");
        assert_eq!(list.find_row(mid), Some(3));
        assert_eq!(list.find_row(RowId(u64::MAX)), None, "never issued");
    }

    #[test]
    fn written_rows_keep_their_content_in_scrollback() {
        let mut list = PageList::new(8, 2, 100);
        for i in 0..(2 * ROWS_PER_PAGE as u32) {
            let c = char::from_u32(0x100 + i).unwrap();
            let mut row = list.active_row_mut(1);
            row.set_char(0, c, Wide::Narrow, &rgb(i));
            row.set_soft_wrapped(i.is_multiple_of(2));
            list.scroll_up(1);
        }
        // Scrollback holds the newest 100 rows; each written row sits one row
        // above the row written after it.
        let total = list.total_rows();
        assert_eq!(total, 102);
        for back in 0..99u32 {
            let i = 2 * ROWS_PER_PAGE as u32 - 1 - back;
            let row = list.row(total - 2 - back as usize);
            let cell = row.cell(0);
            assert_eq!(
                cell.content(),
                CellContent::Char(char::from_u32(0x100 + i).unwrap())
            );
            assert_eq!(*row.style(cell.style_id()), rgb(i));
            assert_eq!(row.soft_wrapped(), i.is_multiple_of(2));
        }
    }

    #[test]
    fn style_interning_shares_entries() {
        // 1000 cells with the same style in one page.
        let mut list = PageList::new(200, 5, 0);
        let style = rgb(0x123456);
        for y in 0..5 {
            let mut row = list.active_row_mut(y);
            for x in 0..200 {
                row.set_char(x, 'x', Wide::Narrow, &style);
            }
        }
        let row = list.row(0);
        assert_eq!(row.interned().styles, 1);
        assert_eq!(row.style_ref_count(row.cell(0).style_id()), 1000);
        // Overwriting cells drops their references.
        for y in 0..5 {
            list.active_row_mut(y).erase(0..200, &Style::default());
        }
        assert_eq!(list.row(0).interned().styles, 0);
    }

    #[test]
    fn hyperlinks_and_graphemes_are_per_cell() {
        let mut list = PageList::new(10, 2, 0);
        let mut row = list.active_row_mut(0);
        row.set_char(0, 'a', Wide::Narrow, &Style::default());
        row.set_hyperlink(0, Some(&link(1)));
        row.set_grapheme(1, &['e', '\u{301}'], Wide::Narrow, &Style::default());
        row.set_hyperlink(1, Some(&link(1)));
        row.set_protected(2, true);
        let row = list.row(0);
        assert_eq!(row.hyperlink(0), Some(&link(1)));
        assert_eq!(row.hyperlink(1), Some(&link(1)));
        assert_eq!(row.hyperlink(2), None);
        assert!(row.cell(2).protected());
        assert_eq!(row.interned().hyperlinks, 1);
        let CellContent::Grapheme(g) = row.cell(1).content() else {
            panic!("expected a grapheme");
        };
        assert_eq!(row.grapheme(g), &['e', '\u{301}']);
        // Another row of the same page and the other screen row are untouched.
        assert_eq!(list.row(1).hyperlink(0), None);

        // Overwriting a cell drops its hyperlink and grapheme.
        let mut row = list.active_row_mut(0);
        row.set_char(0, 'b', Wide::Narrow, &Style::default());
        row.set_char(1, 'c', Wide::Narrow, &Style::default());
        let row = list.row(0);
        assert_eq!(row.hyperlink(0), None);
        assert!(!row.cell(0).has_hyperlink());
        assert_eq!(row.interned().hyperlinks, 0);
        assert_eq!(row.interned().graphemes, 0);
    }

    #[test]
    fn writes_mark_rows_dirty() {
        let mut list = PageList::new(4, 2, 0);
        list.active_row_mut(0).clear_dirty();
        list.active_row_mut(1).clear_dirty();
        list.active_row_mut(1)
            .set_char(0, 'x', Wide::Narrow, &Style::default());
        assert!(!list.row(0).meta().dirty);
        assert!(list.row(1).meta().dirty);
        list.active_row_mut(0).set_prompt(PromptKind::Prompt);
        assert_eq!(list.row(0).meta().prompt, PromptKind::Prompt);
    }

    /// Fill `lines` rows, each with a unique RGB style and a unique hyperlink
    /// on every other cell, then return `memory_bytes()`.
    fn memory_after_unique_rows(lines: usize) -> usize {
        let mut list = PageList::new(80, 24, 1_000);
        for i in 0..lines {
            let style = rgb(i as u32);
            let link = link(i);
            let mut row = list.active_row_mut(23);
            for x in (0..80).step_by(2) {
                row.set_char(x, 'x', Wide::Narrow, &style);
                row.set_hyperlink(x, Some(&link));
            }
            list.scroll_up(1);
        }
        assert_eq!(list.total_rows(), 24 + lines.min(1_000));
        list.memory_bytes()
    }

    #[test]
    fn evicted_pages_free_interned_entries() {
        let small = memory_after_unique_rows(1_000);
        let large = memory_after_unique_rows(100_000);
        assert!(
            large <= 2 * small,
            "memory {large} bytes after 100k rows vs {small} after 1k"
        );
    }

    #[test]
    fn two_page_lists_share_nothing() {
        let mut a = PageList::new(10, 3, 10);
        let mut b = PageList::new(10, 3, 10);
        let style = rgb(7);
        b.active_row_mut(0).set_char(0, 'b', Wide::Narrow, &style);
        let b_before: Vec<_> = (0..b.total_rows())
            .map(|y| b.row(y).cells().to_vec())
            .collect();
        let b_interned = b.row(0).interned();
        let b_ids = ids(&b);

        // Same style, same cell, plus scrolling and eviction in `a`.
        a.active_row_mut(0).set_char(0, 'a', Wide::Narrow, &style);
        a.active_row_mut(1).set_char(0, 'a', Wide::Narrow, &rgb(8));
        a.active_row_mut(1).set_hyperlink(0, Some(&link(0)));
        a.scroll_up(40);
        a.active_row_mut(0).erase(0..10, &rgb(9));

        let b_after: Vec<_> = (0..b.total_rows())
            .map(|y| b.row(y).cells().to_vec())
            .collect();
        assert_eq!(b_before, b_after);
        assert_eq!(b.row(0).interned(), b_interned);
        assert_eq!(*b.row(0).style(b.row(0).cell(0).style_id()), style);
        assert_eq!(ids(&b), b_ids);
        // Row ids are per list: both lists started from the same counter.
        assert_eq!(a.find_row(b.row(0).id()), None, "evicted in a");
        assert_eq!(b.find_row(b.row(0).id()), Some(0));
    }

    // A hot page and the spare live inline (in the page deque's slots and
    // in the list), so their `Page` structs are in the sizes already
    // counted; only a boxed decoded copy adds its struct.
    #[test]
    fn memory_bytes_counts_each_page_struct_once() {
        let mut list = PageList::new(10, 5, 50);
        // Scroll until an evicted page waits as the spare.
        for _ in 0..1_000 {
            list.scroll_up(1);
            if list.spare.is_some() {
                break;
            }
        }
        assert!(list.spare.is_some(), "a page was recycled");
        let pages: usize = list
            .pages
            .iter()
            .map(|p| match p {
                PageSlot::Hot(page) => page.memory_bytes() - std::mem::size_of::<Page>(),
                PageSlot::Cold(_) => unreachable!("nothing compressed"),
            })
            .sum();
        let spare = list.spare.as_ref().unwrap().memory_bytes() - std::mem::size_of::<Page>();
        assert_eq!(
            list.memory_bytes(),
            std::mem::size_of::<PageList>()
                + list.pages.capacity() * std::mem::size_of::<PageSlot>()
                + pages
                + spare
                + list.index.memory_bytes()
        );
    }

    #[test]
    fn memory_for_10k_lines_80_cols() {
        let mut list = PageList::new(80, 24, 10_000);
        let text: Vec<char> = "the quick brown fox jumps over the lazy dog 0123456789 "
            .chars()
            .cycle()
            .take(80)
            .collect();
        let budget = |list: &PageList| {
            let cells = list.total_rows() * 80;
            // 8 bytes per cell plus 15 % overhead.
            cells * 8 * 115 / 100
        };
        // Fill exactly 10_000 scrollback lines, then keep going so eviction
        // and page recycling run in steady state.
        for i in 0..20_000 {
            let mut row = list.active_row_mut(23);
            for (x, &c) in text.iter().enumerate() {
                row.set_char(x as u16, c, Wide::Narrow, &Style::default());
            }
            list.scroll_up(1);
            if i == 9_999 || i == 19_999 {
                assert_eq!(list.total_rows(), 10_024);
                let used = list.memory_bytes();
                println!(
                    "memory_for_10k_lines_80_cols: {used} bytes for {} cells ({:.3} bytes per cell)",
                    list.total_rows() * 80,
                    used as f64 / (list.total_rows() * 80) as f64
                );
                assert!(used <= budget(&list), "{used} > {}", budget(&list));
            }
        }
    }

    // Ghostty: PageList.zig "PageList".
    #[test]
    fn page_list() {
        let list = PageList::new(80, 24, 10_000);
        assert_eq!(list.cols(), 80);
        assert_eq!(list.rows(), 24);
        assert_eq!(list.total_rows(), 24);
    }

    // Ghostty: PageList.zig "PageList init rows across two pages".
    #[test]
    fn page_list_init_rows_across_two_pages() {
        let rows = (ROWS_PER_PAGE + ROWS_PER_PAGE / 2) as u16;
        let list = PageList::new(50, rows, 10_000);
        assert_eq!(list.total_rows(), rows as usize);
        let ids = ids(&list);
        assert_eq!(ids, (0..rows as u64).collect::<Vec<_>>());
    }

    // Ghostty: PageList.zig "PageList active after grow".
    #[test]
    fn page_list_active_after_grow() {
        let mut list = PageList::new(80, 24, 10_000);
        let top = list.row(0).id();
        list.scroll_up(10);
        assert_eq!(list.total_rows(), 34);
        // The screen top is still the first row; the active area starts 10
        // rows below it.
        assert_eq!(list.row(0).id(), top);
        assert_eq!(list.active_row_mut(0).id(), list.row(10).id());
    }

    // Ghostty: PageList.zig "PageList grow fit in capacity".
    #[test]
    fn page_list_grow_fit_in_capacity() {
        let mut list = PageList::new(80, 24, 10_000);
        let second = list.row(1).id();
        list.scroll_up(1);
        assert_eq!(list.active_row_mut(0).id(), second);
    }

    // Ghostty: PageList.zig "PageList grow allocate".
    #[test]
    fn page_list_grow_allocate() {
        let mut list = PageList::new(80, 24, 10_000);
        let one_page = list.memory_bytes();
        list.scroll_up((ROWS_PER_PAGE - 24) as u16);
        assert_eq!(list.memory_bytes(), one_page, "fits in the first page");
        list.scroll_up(1);
        assert!(
            list.memory_bytes() > one_page,
            "a second page was allocated"
        );
        let bottom = list.active_row_mut(23).id();
        assert_eq!(list.find_row(bottom), Some(ROWS_PER_PAGE));
        assert_eq!(list.row(ROWS_PER_PAGE).id(), bottom);
    }

    // Ghostty: PageList.zig "PageList Cell screenPoint supports long scrollback".
    #[test]
    fn page_list_cell_screen_point_supports_long_scrollback() {
        let mut list = PageList::new(1, 1, 100_000);
        list.scroll_up(u16::MAX);
        list.scroll_up(10_000);
        let y = list.total_rows() - 1;
        assert!(y > u16::MAX as usize);
        let id = list.row(y).id();
        assert_eq!(id, RowId(y as u64));
        assert_eq!(list.find_row(id), Some(y));
    }

    // Ghostty: PageList.zig "PageList set max lines prunes immediately and
    // can be raised". kimbo-vt evicts exact lines where Ghostty prunes whole
    // pages, so the counts below are exact.
    #[test]
    fn page_list_set_max_lines_prunes_immediately_and_can_be_raised() {
        let mut list = PageList::new(80, 1, usize::MAX);
        list.scroll_up((4 * ROWS_PER_PAGE) as u16);
        assert_eq!(list.total_rows(), 4 * ROWS_PER_PAGE + 1);
        let lowered = ROWS_PER_PAGE + ROWS_PER_PAGE / 2;
        let kept_oldest = list.row(list.total_rows() - 1 - lowered).id();
        let before = list.memory_bytes();

        list.set_scrollback_lines(lowered);
        assert_eq!(list.total_rows() - 1, lowered);
        assert_eq!(list.row(0).id(), kept_oldest);
        assert!(list.memory_bytes() < before, "pruned pages are freed");

        let rows_before = list.total_rows();
        list.set_scrollback_lines(4 * ROWS_PER_PAGE);
        assert_eq!(list.total_rows(), rows_before, "raising keeps the rows");
        list.scroll_up((2 * ROWS_PER_PAGE) as u16);
        assert_eq!(list.total_rows() - 1, 3 * ROWS_PER_PAGE + ROWS_PER_PAGE / 2);

        list.set_scrollback_lines(usize::MAX);
        list.scroll_up((3 * ROWS_PER_PAGE) as u16);
        assert!(list.total_rows() - 1 > 4 * ROWS_PER_PAGE);
    }
}
