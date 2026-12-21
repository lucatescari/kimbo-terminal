// Ported from Ghostty (MIT), src/terminal/PageList.zig at vt-1.0.2.

//! Resizing a page list, with and without reflow.
//!
//! [`PageList::resize`] follows Ghostty's `PageList.resize`:
//!
//! - Without reflow (the alternate screen, or wraparound off), narrowing
//!   cuts every row at the new right edge (a wide character split by the
//!   cut is cleared) and widening adds empty cells (a spacer head at the
//!   old edge becomes an ordinary empty cell). Rows keep their soft-wrap
//!   marks.
//! - With reflow, soft-wrapped lines are rewrapped at the new width: each
//!   logical line (a row and the rows its soft wrap continues onto) is laid
//!   out again from its first cell. Trailing empty cells of a row that ends
//!   its line are dropped, empty rows at the very bottom are not kept, a
//!   wide character that does not fit at the new right edge leaves a spacer
//!   head and moves to the next row, and at one column a wide character is
//!   replaced by an empty cell. Cells keep their style, grapheme, hyperlink
//!   and protection; references are taken in the new pages' tables.
//! - Losing rows first drops empty rows at the bottom (rows with no text,
//!   none holding a pin, as macOS Terminal does); the rest move into
//!   scrollback. Gaining rows pulls rows back out of scrollback when the
//!   cursor is on the bottom row, and otherwise adds empty rows below.
//! - The cursor and other [`Pin`]s follow the cell they are on. A reflow
//!   also keeps as many rows below the cursor as it had, so the active area
//!   does not jump when, for example, the screen was cleared and output
//!   continues from the top.
//! - The scrollback limit is applied once at the end, in exact lines. A pin
//!   on an evicted row moves to the first cell of the oldest row left, as
//!   Ghostty moves tracked pins off pruned or erased history; for a screen
//!   without scrollback that is the top-left of the active area.
//! - The oldest row is always kept by a reflow, even when empty: Ghostty's
//!   viewport pin sits on it while the view follows the output.
//!
//! Row identity ([`RowId`]) through a resize:
//!
//! - A resize without reflow keeps every row's id; rows dropped at the
//!   bottom or evicted from the top lose theirs, and new empty rows get
//!   fresh ids.
//! - A reflow gives each new row the id of the old row whose first cell
//!   starts it. So a row that is not split or joined keeps its id, and the
//!   first row of a logical line keeps the id of the line's first row. Rows
//!   created by splitting a row get fresh ids. An old row that is joined
//!   onto the end of another row (widening) no longer exists on its own and
//!   its id stops resolving (`find_row` returns `None`), as does the id of
//!   an empty row dropped at the bottom. Ids are never reused.

use std::collections::VecDeque;

use super::cell::{Cell, CellContent, Style, Wide};
use super::page::Page;
use super::page_list::PageList;
use super::row::{PromptKind, RowId};

/// A position a resize keeps track of (Ghostty's tracked pin): row `y` over
/// scrollback plus active (as [`PageList::row`] numbers them) and column
/// `x`. A pin follows the cell it is on through a resize.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pin {
    pub y: usize,
    pub x: u16,
}

/// Rows a column reflow turns into blank rows (see
/// [`PageList::resize_with_blank`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Blank {
    /// Index into the pins of the pin on the first row.
    pub pin: usize,
    /// Every row from there to the bottom, not only the first.
    pub to_bottom: bool,
}

/// Id of a reflowed row that no old row starts; replaced by a fresh id
/// before the reflow returns.
const UNASSIGNED: RowId = RowId(u64::MAX);

impl PageList {
    /// Resize to `cols` x `rows` (each at least 1), reflowing soft-wrapped
    /// lines when `reflow` is set (see the module docs).
    ///
    /// `pins` are updated to where their cells went; a pin whose row was
    /// evicted from scrollback moves to the first cell of the oldest row
    /// kept. `None` entries stay `None`. The first pin, if any, is the
    /// cursor: it must be in the active area, and it is treated as Ghostty
    /// treats the cursor (the empty cells before it are kept, and the rows
    /// below it are preserved).
    ///
    /// Panics with more than 64 pins.
    #[cfg(test)]
    pub(crate) fn resize(&mut self, cols: u16, rows: u16, reflow: bool, pins: &mut [Option<Pin>]) {
        self.resize_with_blank(cols, rows, reflow, pins, None);
    }

    /// [`Self::resize`], with rows a column reflow turns into blank rows
    /// (Ghostty's `Resize.blank`): from the row of `pins[blank.pin]`, that
    /// row alone or every row to the bottom. Each becomes exactly one blank
    /// row that ends its line, keeping its prompt mark and its pins (their
    /// columns clamped), so a prompt the shell redraws after the resize
    /// keeps the row count it had. Blank rows with neither are dropped like
    /// any blank row. The cells are not cleared when the resize does not
    /// reflow; the caller clears them after.
    pub(crate) fn resize_with_blank(
        &mut self,
        cols: u16,
        rows: u16,
        reflow: bool,
        pins: &mut [Option<Pin>],
        blank: Option<Blank>,
    ) {
        assert!(pins.len() <= 64, "at most 64 pins");
        let (cols, rows) = (cols.max(1), rows.max(1));
        // Nothing is evicted until the end, so pins only move with their
        // rows while the list is rebuilt.
        self.hold_eviction = true;
        let top = self.scrollback_rows();
        let cursor_y = pins
            .first()
            .copied()
            .flatten()
            .map(|p| p.y.saturating_sub(top) as u16);

        if !reflow || cols == self.cols {
            self.resize_without_reflow(cols, rows, cursor_y, pins);
        } else if cols > self.cols {
            // Unwrap first, then change the row count.
            self.reflow_cols(cols, cursor_y, pins, blank);
            self.resize_without_reflow(cols, rows, cursor_y, pins);
        } else {
            // Change the row count first, so the narrower lines have the
            // rows they need. That moves the top of the active area, not
            // the content, so the cursor's active row moves the other way.
            let old_top = self.scrollback_rows();
            self.resize_without_reflow(self.cols, rows, cursor_y, pins);
            let cursor_y = cursor_y.map(|y| {
                let screen_y = old_top + usize::from(y);
                let new_top = self.scrollback_rows();
                if screen_y >= new_top {
                    (screen_y - new_top) as u16
                } else {
                    y
                }
            });
            self.reflow_cols(cols, cursor_y, pins, blank);
        }

        self.hold_eviction = false;
        let evicted = self.scrollback_rows().saturating_sub(self.scrollback_lines);
        self.enforce_limit();
        self.heat_active();
        // A pin on an evicted row moves to the first cell of the oldest row
        // left, as Ghostty's pruning and history erase move tracked pins.
        for p in pins.iter_mut().flatten() {
            *p = match p.y.checked_sub(evicted) {
                Some(y) => Pin { y, x: p.x },
                None => Pin { y: 0, x: 0 },
            };
        }
    }

    /// Ghostty's `resizeWithoutReflow`: change the width by cutting or
    /// extending rows, then the row count. `cursor_y` is the cursor's
    /// active row before the resize; it decides whether gaining rows pulls
    /// scrollback down.
    fn resize_without_reflow(
        &mut self,
        cols: u16,
        rows: u16,
        cursor_y: Option<u16>,
        pins: &mut [Option<Pin>],
    ) {
        if cols != self.cols {
            self.rewidth(cols);
            for p in pins.iter_mut().flatten() {
                p.x = p.x.min(cols - 1);
            }
        }

        match rows.cmp(&self.rows) {
            std::cmp::Ordering::Equal => {}
            std::cmp::Ordering::Less => {
                // Prefer dropping empty rows at the bottom to creating
                // history.
                self.trim_trailing_blank_rows(usize::from(self.rows - rows), pins);
                self.rows = rows;
            }
            std::cmp::Ordering::Greater => {
                // With the cursor above the bottom row, add rows below and
                // leave scrollback where it is.
                let pull = cursor_y.is_none_or(|y| y >= self.rows - 1);
                let delta = rows - self.rows;
                self.rows = rows;
                if !pull {
                    for _ in 0..delta {
                        self.push_row();
                    }
                } else {
                    // Pull rows down from scrollback, adding what is
                    // missing.
                    while self.total < usize::from(rows) {
                        self.push_row();
                    }
                }
            }
        }
    }

    /// Changes the width without reflow (Ghostty's `resizeWithoutReflow`
    /// column step). Narrowing empties the cells past the new edge (and a
    /// wide character the edge splits) and keeps each page's stride.
    /// Widening within a page's stride only shows the empty cells kept
    /// there. Otherwise, or when a row has a spacer head at the old edge,
    /// the page is copied at the new width: a spacer head at the old edge
    /// becomes an empty cell and, as in Ghostty, whose copy keeps the row
    /// flags only for a full-width copy, the rows lose their soft-wrap and
    /// wrap-continuation marks. A screen without scrollback is one Ghostty
    /// page, so it is copied or not as a whole. Rows keep their identity.
    ///
    /// Compressed pages are changed one at a time and compressed again
    /// (see [`super::compress`]).
    fn rewidth(&mut self, cols: u16) {
        let old_cols = self.cols;
        self.cols = cols;
        let mut scratch = Vec::new();
        if cols < old_cols {
            for page in self.pages.iter_mut() {
                page.edit_in_place(&mut scratch, |page| {
                    for r in 0..page.row_count() {
                        let cut = if page.cells(r)[usize::from(cols) - 1].wide() == Wide::Wide {
                            cols - 1
                        } else {
                            cols
                        };
                        page.erase(r, cut..old_cols, &Style::default());
                    }
                    page.set_cols(cols);
                });
            }
            return;
        }

        // Only live rows count: the first page still holds the evicted rows
        // before `front`.
        let front = self.front;
        let fits = |i: usize, page: &Page| {
            let first = if i == 0 { front } else { 0 };
            page.stride() >= cols
                && (first..page.row_count())
                    .all(|r| page.cells(r)[usize::from(old_cols) - 1].wide() != Wide::SpacerHead)
        };
        // A screen without scrollback is expected to have no compressed
        // pages (`compress_cold` only takes pages that are entirely
        // history, and such a screen keeps none), so reading them all here
        // should decode nothing. A cold page would be decoded here into its
        // kept copy, all of them at once, until the loop below compresses
        // each again: a memory spike, not a wrong result.
        let whole = self.scrollback_lines == 0;
        let all_fit = whole && self.pages.iter().enumerate().all(|(i, p)| fits(i, p));
        for (i, page) in self.pages.iter_mut().enumerate() {
            page.edit_in_place(&mut scratch, |page| {
                if if whole { all_fit } else { fits(i, page) } {
                    page.set_cols(cols);
                    return;
                }
                let mut new = Page::new(cols);
                for r in 0..page.row_count() {
                    let meta = *page.meta(r);
                    new.push_row(meta.id);
                    new.copy_cells_from(r, 0, page, r, 0, old_cols);
                    if page.cells(r)[usize::from(old_cols) - 1].wide() == Wide::SpacerHead {
                        new.set_wide(r, old_cols - 1, Wide::Narrow);
                    }
                    let m = new.meta_mut(r);
                    m.prompt = meta.prompt;
                    m.dirty = true;
                }
                *page = new;
            });
        }
    }

    /// Removes up to `max` rows from the bottom while they have no text and
    /// hold no pin (Ghostty's `trimTrailingBlankRows`).
    fn trim_trailing_blank_rows(&mut self, max: usize, pins: &[Option<Pin>]) {
        for _ in 0..max {
            let y = self.total - 1;
            let has_text = self
                .row(y)
                .cells()
                .iter()
                .any(|c| c.content() != CellContent::Empty);
            if has_text || pins.iter().flatten().any(|p| p.y == y) {
                return;
            }
            self.pop_row();
        }
    }

    /// Ghostty's `resizeCols`: rewrap every row at width `cols`. `cursor_y`
    /// is the cursor's active row as the row resize before this left it.
    fn reflow_cols(
        &mut self,
        cols: u16,
        cursor_y: Option<u16>,
        pins: &mut [Option<Pin>],
        blank: Option<Blank>,
    ) {
        let rows = usize::from(self.rows);

        // How many rows the cursor had below it, and how many rows of the
        // active area above it continue a wrap, so that extra wraps above
        // the cursor do not push the rows below it out of the screen.
        let preserved = match (pins.first().copied().flatten(), cursor_y) {
            (Some(p), Some(cy)) => {
                let top = self.scrollback_rows();
                let wrapped = if p.y < top {
                    0
                } else {
                    self.count_wrap_continuations(top, p.y)
                };
                Some((rows.saturating_sub(usize::from(cy) + 1), wrapped))
            }
            _ => None,
        };

        let mut dst = PageList::empty(cols, self.rows, self.scrollback_lines, self.next_id);
        let first_id = self.row_meta(0).id;
        dst.append_row(first_id);
        let mut cursor = ReflowCursor {
            dst,
            x: 0,
            pending_wrap: false,
            new_rows: 0,
            starts: VecDeque::new(),
            moved: 0,
            src_cold: false,
            page_cold: true,
            scratch: Vec::new(),
        };
        let mut front = self.front;
        let mut y = 0;
        // The first blanked row, checked before its pins move.
        let mut blank_start = blank.and_then(|b| pins.get(b.pin).copied().flatten().map(|p| p.y));
        let mut blanking = false;
        for slot in std::mem::take(&mut self.pages) {
            // A compressed page is decoded here and dropped with its copy
            // after the loop body; the new pages it fills are compressed
            // once full (see `ReflowCursor::new_row`).
            cursor.src_cold = slot.is_cold();
            let page: &Page = &slot;
            for r in front..page.row_count() {
                if blank_start == Some(y) {
                    blanking = true;
                    blank_start = None;
                }
                if blanking {
                    cursor.reflow_blank_row(page, r, y, pins);
                    blanking = blank.is_some_and(|b| b.to_bottom);
                } else {
                    cursor.reflow_row(page, r, y, pins);
                }
                y += 1;
            }
            front = 0;
            // The old page is dropped here, so memory does not double.
        }

        let mut dst = cursor.dst;
        dst.assign_unassigned_ids();
        while dst.total < rows {
            dst.push_row();
        }

        if let (Some((remaining, wrapped_before)), Some(p)) =
            (preserved, pins.first().copied().flatten())
        {
            let top = dst.scrollback_rows();
            if p.y >= top {
                let wrapped = dst.count_wrap_continuations(top, p.y);
                let below = rows - (p.y - top + 1);
                let need = remaining
                    .saturating_sub(wrapped.saturating_sub(wrapped_before))
                    .saturating_sub(below);
                for _ in 0..need {
                    dst.push_row();
                }
            }
        }
        self.adopt(dst);
    }

    /// Rows in `from..=to` marked as continuing a wrap.
    fn count_wrap_continuations(&self, from: usize, to: usize) -> usize {
        (from..=to)
            .filter(|&y| self.row_meta(y).wrap_continuation)
            .count()
    }

    /// An empty list (no rows at all) to build a reflowed copy into. It
    /// evicts nothing until [`Self::adopt`] hands its rows over.
    fn empty(cols: u16, rows: u16, scrollback_lines: usize, next_id: u64) -> PageList {
        PageList {
            cols,
            rows,
            scrollback_lines,
            pages: VecDeque::new(),
            front: 0,
            total: 0,
            next_id,
            spare: None,
            hold_eviction: true,
            index: super::row_index::RowIndex::off(),
            #[cfg(test)]
            find_row_probes: Default::default(),
            #[cfg(test)]
            index_rebuild_reads: Default::default(),
        }
    }

    /// Takes the rows of `new`, a resized copy of this list.
    fn adopt(&mut self, new: PageList) {
        self.cols = new.cols;
        self.pages = new.pages;
        self.front = new.front;
        self.total = new.total;
        self.next_id = new.next_id;
        self.spare = None;
        self.rebuild_index();
    }

    /// The page and in-page index of the bottom row.
    fn last_row(&mut self) -> (&mut Page, usize) {
        let page = self.pages.back_mut().expect("a page").make_hot();
        let row = page.row_count() - 1;
        (page, row)
    }

    fn assign_unassigned_ids(&mut self) {
        let mut next = self.next_id;
        for page in self.pages.iter_mut() {
            for r in 0..page.row_count() {
                let meta = page.meta_mut(r);
                if meta.id == UNASSIGNED {
                    meta.id = RowId(next);
                    next += 1;
                }
            }
        }
        self.next_id = next;
    }
}

/// Where the next reflowed cell goes (Ghostty's `ReflowCursor`). The
/// destination is always the bottom row of `dst`.
struct ReflowCursor {
    dst: PageList,
    x: u16,
    pending_wrap: bool,
    /// Line breaks still to make before the next cell. Empty rows are
    /// counted here rather than written, so empty rows at the very bottom
    /// are never written.
    new_rows: usize,
    /// Ids of the old rows that start the rows `new_rows` will create, in
    /// order.
    starts: VecDeque<RowId>,
    /// Pins already moved to the new list, one bit per index into the pins:
    /// their coordinates are new-list coordinates from then on.
    moved: u64,
    /// The old page being read was compressed.
    src_cold: bool,
    /// Every old row that reached the bottom page of `dst` came from a
    /// compressed page: the page is compressed once it is full.
    page_cold: bool,
    /// Reused by those compressions.
    scratch: Vec<u8>,
}

/// What writing one cell did.
enum Written {
    /// Go on with the next cell.
    Next,
    /// Go on with the cell after the next (a wide character dropped at one
    /// column takes its spacer tail with it).
    SkipNext,
    /// Write the same cell again (a wide character that did not fit left a
    /// spacer head and wraps).
    Repeat,
}

impl ReflowCursor {
    /// Rewrap row `r` of `src`, row `y` of the old list.
    fn reflow_row(&mut self, src: &Page, r: usize, y: usize, pins: &mut [Option<Pin>]) {
        self.page_cold &= self.src_cold;
        let meta = *src.meta(r);
        let cells = src.cells(r);
        let cols = self.dst.cols;

        // A row that ends its line ends at its last non-empty cell. A
        // prompt row counts even when it is empty.
        let mut len = cells.len();
        if !meta.soft_wrapped {
            while len > 0 && is_empty(cells[len - 1]) {
                len -= 1;
            }
            if len == 0 && meta.prompt != PromptKind::None {
                len = 1;
            }
        }

        // Ghostty's viewport pin, a tracked pin that stays on the first
        // cell of the oldest row while the viewport follows the output (as
        // it always does here: scrolling the view is the app's business),
        // keeps that row even when it is empty. It matters for an empty
        // oldest row that continues a wrap whose start was erased.
        let mut row_has_pins = y == 0;
        if y == 0 {
            len = len.max(1);
        }

        // Pins in the empty cells past the end are kept, moved left to fit
        // the new width. The cursor's empty cells are kept as they are:
        // they come before the next character written.
        let dst_x = if self.new_rows > 0 || self.pending_wrap {
            0
        } else {
            self.x
        };
        for (i, pin) in pins.iter_mut().enumerate() {
            let Some(p) = pin else { continue };
            if p.y != y || self.moved & (1 << i) != 0 {
                continue;
            }
            row_has_pins = true;
            if i == 0 {
                continue;
            }
            if usize::from(p.x) >= len {
                p.x = p.x.min(cols - 1 - dst_x);
            }
            len = len.max(usize::from(p.x) + 1);
        }
        if let Some(Some(p)) = pins.first() {
            if p.y == y && self.moved & 1 == 0 {
                len = len.max(usize::from(p.x) + 1);
            }
        }

        if len == 0 {
            // An empty row continuing a wrap belongs to the row before it.
            if !meta.wrap_continuation {
                if self.new_rows > 0 {
                    self.starts.push_back(meta.id);
                }
                self.new_rows += 1;
            }
            return;
        }

        if self.new_rows > 0 {
            self.starts.push_back(meta.id);
        }
        while self.new_rows > 0 {
            let id = self.starts.pop_front().unwrap_or(UNASSIGNED);
            self.new_row(id);
            self.new_rows -= 1;
        }

        // A row takes the prompt mark of the old row that starts it. A
        // continuation that joins the row only marks it if it has no mark.
        {
            let (page, dr) = self.dst.last_row();
            let row = page.meta_mut(dr);
            if !meta.wrap_continuation
                || (!self.pending_wrap && (self.x == 0 || row.prompt == PromptKind::None))
            {
                row.prompt = meta.prompt;
            }
        }

        let mut x = 0;
        while x < len {
            if self.pending_wrap {
                {
                    let (page, dr) = self.dst.last_row();
                    page.meta_mut(dr).soft_wrapped = true;
                }
                // The old row starts here if this is its first cell.
                self.new_row(if x == 0 { meta.id } else { UNASSIGNED });
                let (page, dr) = self.dst.last_row();
                let row = page.meta_mut(dr);
                // This row continues the old one, so it cannot be a prompt
                // start: splitting a prompt row gives the marks printing it
                // at the new width would.
                row.prompt = match meta.prompt {
                    PromptKind::Prompt => PromptKind::PromptContinuation,
                    other => other,
                };
                row.wrap_continuation = true;
            }

            if !row_has_pins {
                let window = &cells[x..len.min(x + usize::from(cols - self.x))];
                let run = bulk_run_length(window);
                if run > 0 {
                    self.copy_run(src, r, x, run);
                    x += run;
                    continue;
                }
            }

            if row_has_pins {
                self.move_pins(pins, y, x);
            }
            match self.write_cell(src, r, x) {
                Written::Next => x += 1,
                Written::SkipNext => {
                    if row_has_pins {
                        self.move_pins(pins, y, x + 1);
                    }
                    x += 2;
                }
                Written::Repeat => {}
            }
        }

        if !meta.soft_wrapped {
            self.new_rows += 1;
        }
    }

    /// Ghostty's `reflowBlankRow`: row `r` of `src` (old row `y`) becomes
    /// one blank row that ends its line, keeping only its prompt mark and
    /// its pins (see [`PageList::resize_with_blank`]).
    fn reflow_blank_row(&mut self, src: &Page, r: usize, y: usize, pins: &mut [Option<Pin>]) {
        self.page_cold &= self.src_cold;
        let meta = *src.meta(r);
        // A line this row continued now ends at the row before.
        if self.new_rows == 0 && (self.x > 0 || self.pending_wrap) {
            self.new_rows = 1;
        }
        let has_pins = y == 0
            || pins
                .iter()
                .enumerate()
                .any(|(i, p)| p.is_some_and(|p| p.y == y) && self.moved & (1 << i) == 0);
        if meta.prompt == PromptKind::None && !has_pins {
            if self.new_rows > 0 {
                self.starts.push_back(meta.id);
            }
            self.new_rows += 1;
            return;
        }
        if self.new_rows > 0 {
            self.starts.push_back(meta.id);
        }
        while self.new_rows > 0 {
            let id = self.starts.pop_front().unwrap_or(UNASSIGNED);
            self.new_row(id);
            self.new_rows -= 1;
        }
        let cols = self.dst.cols;
        let dst_y = self.dst.total - 1;
        {
            let (page, dr) = self.dst.last_row();
            page.meta_mut(dr).prompt = meta.prompt;
        }
        for (i, pin) in pins.iter_mut().enumerate() {
            let Some(p) = pin else { continue };
            let bit = 1u64 << i;
            if self.moved & bit == 0 && p.y == y {
                *p = Pin {
                    y: dst_y,
                    x: p.x.min(cols - 1),
                };
                self.moved |= bit;
            }
        }
        self.new_rows += 1;
    }

    /// Moves the pins on old cell `(x, y)` to the cursor.
    fn move_pins(&mut self, pins: &mut [Option<Pin>], y: usize, x: usize) {
        let dst_y = self.dst.total - 1;
        for (i, pin) in pins.iter_mut().enumerate() {
            let Some(p) = pin else { continue };
            let bit = 1u64 << i;
            if self.moved & bit == 0 && p.y == y && usize::from(p.x) == x {
                *p = Pin {
                    y: dst_y,
                    x: self.x,
                };
                self.moved |= bit;
            }
        }
    }

    /// Writes old cell `x` of row `r` at the cursor (Ghostty's
    /// `writeCell`).
    fn write_cell(&mut self, src: &Page, r: usize, x: usize) -> Written {
        let cols = self.dst.cols;
        let cell = src.cells(r)[x];
        match cell.wide() {
            Wide::Narrow => {}
            Wide::Wide if cols > 1 => {
                if self.x == cols - 1 {
                    // No room: a spacer head here, the character on the
                    // next row.
                    let (page, dr) = self.dst.last_row();
                    page.set_wide(dr, self.x, Wide::SpacerHead);
                    self.forward();
                    return Written::Repeat;
                }
            }
            Wide::Wide => {
                // At one column a wide character cannot be shown: it
                // becomes an empty cell and its spacer tail goes with it.
                self.forward();
                return Written::SkipNext;
            }
            Wide::SpacerTail if cols > 1 => {}
            // At one column spacer tails are dropped with their character.
            Wide::SpacerTail => return Written::Next,
            // Spacer heads are made again where a wide character needs one.
            Wide::SpacerHead => return Written::Next,
        }
        let (page, dr) = self.dst.last_row();
        page.copy_cells_from(dr, self.x, src, r, x as u16, 1);
        self.forward();
        Written::Next
    }

    /// Copies `n` old cells from `x` of row `r` at the cursor in one go. They
    /// fit in the row (see [`bulk_run_length`]).
    fn copy_run(&mut self, src: &Page, r: usize, x: usize, n: usize) {
        let cols = self.dst.cols;
        let (page, dr) = self.dst.last_row();
        page.copy_cells_from(dr, self.x, src, r, x as u16, n as u16);
        let end = usize::from(self.x) + n;
        if end == usize::from(cols) {
            self.x = cols - 1;
            self.pending_wrap = true;
        } else {
            self.x = end as u16;
        }
    }

    fn forward(&mut self) {
        if self.x == self.dst.cols - 1 {
            self.pending_wrap = true;
        } else {
            self.x += 1;
        }
    }

    /// Starts a new row at the bottom with identity `id`. When that starts
    /// a new page, the full page before it is compressed if all of its
    /// rows came from compressed pages, so reflowing compressed history
    /// holds about one page of it decoded at a time.
    fn new_row(&mut self, id: RowId) {
        let pages = self.dst.pages.len();
        self.dst.append_row(id);
        if self.dst.pages.len() > pages {
            if self.page_cold && pages > 0 {
                self.dst.pages[pages - 1].compress(&mut self.scratch);
            }
            self.page_cold = self.src_cold;
        }
        self.x = 0;
        self.pending_wrap = false;
    }
}

/// Ghostty's `Cell.isEmpty`: no text, narrow, and not a background-colour
/// fill. An empty cell that only kept a style counts as empty.
fn is_empty(cell: Cell) -> bool {
    cell.content() == CellContent::Empty && cell.wide() == Wide::Narrow && !cell.is_bg_fill()
}

/// How many cells from the start of `cells` can be copied as they are:
/// narrow cells and whole wide characters (a wide cell and its spacer
/// tail). Spacer heads and a wide character cut off by the end of `cells`
/// end the run, since writing them one by one does something else.
fn bulk_run_length(cells: &[Cell]) -> usize {
    let mut n = 0;
    while n < cells.len() {
        match cells[n].wide() {
            Wide::Narrow => n += 1,
            Wide::Wide if n + 1 < cells.len() && cells[n + 1].wide() == Wide::SpacerTail => n += 2,
            _ => break,
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::Color;
    use crate::storage::page::{Hyperlink, HyperlinkId};

    /// Fills the list with styled text, graphemes, hyperlinks, wide
    /// characters and soft wraps chosen by `next`.
    fn scribble(l: &mut PageList, next: &mut impl FnMut() -> u64) {
        let styles: Vec<Style> = (0..5u8)
            .map(|i| Style {
                fg: Color::Rgb(i, 0, 0),
                bg: if i % 2 == 0 {
                    Color::Default
                } else {
                    Color::Palette(i)
                },
                ..Style::default()
            })
            .collect();
        let links = [
            Hyperlink {
                id: HyperlinkId::Implicit(0),
                uri: "https://a".into(),
            },
            Hyperlink {
                id: HyperlinkId::Explicit("b".into()),
                uri: "https://b".into(),
            },
        ];
        let cols = l.cols();
        for _ in 0..(next() % 200) {
            let y = (next() % l.total_rows() as u64) as usize;
            let x = (next() % u64::from(cols)) as u16;
            let style = &styles[(next() % 5) as usize];
            let total = l.total_rows();
            let mut row = l.row_mut(y);
            match next() % 6 {
                0 | 1 => row.set_char(x, 'a', Wide::Narrow, style),
                2 => row.set_grapheme(x, &['e', '\u{301}'], Wide::Narrow, style),
                3 => {
                    row.set_char(x, 'h', Wide::Narrow, style);
                    row.set_hyperlink(x, Some(&links[(next() % 2) as usize]));
                }
                4 if x + 1 < cols => {
                    row.set_char(x, '一', Wide::Wide, style);
                    row.erase(x + 1..x + 2, style);
                    row.set_wide(x + 1, Wide::SpacerTail);
                }
                _ if y + 1 < total => {
                    row.set_soft_wrapped(true);
                    l.row_mut(y + 1).set_wrap_continuation(true);
                }
                _ => {}
            }
        }
    }

    // Intern reference counts stay exact on every page through any mix of
    // resizes, with and without reflow, of styled, linked and wide content.
    #[test]
    fn reference_counts_stay_consistent_through_resizes() {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..300 {
            let scrollback = [0, 5, 1000][(next() % 3) as usize];
            let mut l = PageList::new(
                1 + (next() % 20) as u16,
                1 + (next() % 10) as u16,
                scrollback,
            );
            for _ in 0..(next() % 80) {
                l.scroll_up(1);
            }
            for _ in 0..4 {
                scribble(&mut l, &mut next);
                l.assert_refs_consistent();
                let cols = 1 + (next() % 30) as u16;
                let rows = 1 + (next() % 12) as u16;
                let reflow = next() % 4 != 0;
                let pin = |n: u64, l: &PageList| Pin {
                    y: (n % l.total_rows() as u64) as usize,
                    x: (n % u64::from(l.cols())) as u16,
                };
                let mut pins = [Some(pin(next(), &l)), Some(pin(next(), &l))];
                l.resize(cols, rows, reflow, &mut pins);
                l.assert_refs_consistent();
                assert_eq!((l.cols(), l.rows()), (cols, rows), "round {round}");
                assert!(l.total_rows() >= usize::from(rows), "round {round}");
                assert!(l.scrollback_rows() <= scrollback, "round {round}");
                for p in pins.iter().flatten() {
                    assert!(p.y < l.total_rows() && p.x < cols, "round {round}");
                }
            }
        }
    }
}
