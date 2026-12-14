// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! The scrolling region and everything that moves rows: IND, NEL, RI, SU,
//! SD, IL and DL.
//!
//! Which scrolls create scrollback follows Ghostty: when the region starts
//! at the top row and spans the full width, a scroll at the region's bottom
//! pushes the top row into scrollback, even when a bottom margin keeps the
//! rows below the region where they are. A region that starts lower, or
//! that has left and right margins, discards the row it scrolls out.
//!
//! The alternate screen keeps no scrollback (its page list has a limit of
//! zero lines, so a row pushed into it is dropped at once). Ghostty scrolls
//! a region that starts at the top in place there instead of creating
//! scrollback only to prune it; [`Core::scrolls_into_scrollback`] does the
//! same. The two callers differ in which region still takes the scrollback
//! path on the alternate screen, as in Ghostty (`index` and `scrollUp`
//! disagree: a one-row region, or the whole screen).

use crate::storage::cell::{SemanticContent, Wide};
use crate::terminal::{Core, Mode};

/// The scrolling region: inclusive row and column bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub top: u16,
    pub bottom: u16,
    pub left: u16,
    pub right: u16,
}

impl Region {
    pub fn full(cols: u16, rows: u16) -> Self {
        Region {
            top: 0,
            bottom: rows - 1,
            left: 0,
            right: cols - 1,
        }
    }
}

impl Core {
    /// Whether the region spans the full width (no left or right margins).
    fn full_width(&self) -> bool {
        self.region.left == 0 && self.region.right == self.cols() - 1
    }

    /// Whether a scroll of the region pushes its top row into scrollback.
    /// On the alternate screen only a region ending on `alt_bottom` does
    /// (the rows it pushes are dropped there; the grid is the same).
    fn scrolls_into_scrollback(&self, alt_bottom: u16) -> bool {
        self.region.top == 0
            && self.full_width()
            && (!self.alt_active || self.region.bottom == alt_bottom)
    }

    fn cursor_in_region(&self) -> bool {
        let (c, r) = (&self.screen.cursor, &self.region);
        c.x >= r.left && c.x <= r.right && c.y >= r.top && c.y <= r.bottom
    }

    // Setting the region.

    /// DECSTBM, 1-based. A missing or too large bottom means the last row.
    /// An empty or inverted region is ignored. Homes the cursor.
    pub(crate) fn set_top_and_bottom_margin(&mut self, top: u16, bottom: u16) {
        let top = top.max(1);
        let bottom = if bottom == 0 {
            self.rows()
        } else {
            bottom.min(self.rows())
        };
        if top >= bottom {
            return;
        }
        self.region.top = top - 1;
        self.region.bottom = bottom - 1;
        self.set_cursor_pos(1, 1);
    }

    /// DECSLRM, 1-based. Needs left and right margin mode.
    pub(crate) fn set_left_and_right_margin(&mut self, left: u16, right: u16) {
        if !self.modes.get(Mode::EnableLeftAndRightMargin) {
            return;
        }
        let left = left.max(1);
        let right = if right == 0 {
            self.cols()
        } else {
            right.min(self.cols())
        };
        if left >= right {
            return;
        }
        self.region.left = left - 1;
        self.region.right = right - 1;
        self.set_cursor_pos(1, 1);
    }

    // Index.

    /// IND and the line feed of a wrap: down one row, scrolling at the
    /// bottom of the region.
    #[inline]
    pub(crate) fn index(&mut self) {
        self.index_move();
        if self.screen.cursor.semantic_content != SemanticContent::Output {
            self.index_semantic();
        }
    }

    /// [`Self::index`] without the OSC 133 bookkeeping.
    #[inline(always)]
    fn index_move(&mut self) {
        self.screen.cursor.pending_wrap = false;
        let y = self.screen.cursor.y;
        if y + 1 < self.rows() && y != self.region.bottom {
            // Away from the bottom of both the screen and the region (a
            // cursor below the region also lands here): one row down.
            // Only a cursor inside the region can be above its bottom, and
            // one outside it moves down the same way.
            self.screen.cursor.y += 1;
            return;
        }
        // The common case by far: a line feed at the bottom of a screen
        // with no margins.
        let r = &self.region;
        if y == self.rows() - 1
            && r.bottom == y
            && r.top == 0
            && r.left == 0
            && r.right == self.cols() - 1
        {
            self.scroll_screen_up();
            return;
        }
        self.index_at_edge();
    }

    /// Scroll a screen with no margins up one row with the cursor on its
    /// last row: the top row goes into scrollback.
    #[inline]
    fn scroll_screen_up(&mut self) {
        self.screen.pages.scroll_up(1);
        self.full_damage = true;
        let blank = self.screen.cursor.blank_style();
        if !blank.is_default() {
            let (cols, y) = (self.cols(), self.rows() - 1);
            self.screen.pages.active_row_mut(y).erase(0..cols, &blank);
        }
    }

    /// [`Self::index`] for a cursor on the last row of the screen or of
    /// the region.
    #[inline(never)]
    fn index_at_edge(&mut self) {
        let r = self.region;
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);

        // Outside the region: just move down, but not off the screen.
        if y < r.top || y > r.bottom {
            if y < self.rows() - 1 {
                self.screen.cursor.y += 1;
            }
            return;
        }

        if y == r.bottom && x >= r.left && x <= r.right {
            if self.scrolls_into_scrollback(0) {
                self.scroll_above();
            } else if !self.full_width() {
                self.scroll_up(1);
            } else {
                self.scroll_region_up();
            }
            return;
        }

        if y < r.bottom {
            self.screen.cursor.y += 1;
        }
    }

    /// RI: up one row, scrolling the region down at its top.
    pub(crate) fn reverse_index(&mut self) {
        let r = self.region;
        if self.screen.cursor.y != r.top
            || self.screen.cursor.x < r.left
            || self.screen.cursor.x > r.right
        {
            self.cursor_up(1);
            return;
        }
        self.scroll_down(1);
    }

    /// Scroll the region up one row with the cursor on its bottom row: the
    /// top row of the screen goes into scrollback and a blank row appears
    /// under the cursor. Rows below the region stay where they are (the new
    /// row is rotated up to the cursor's row).
    fn scroll_above(&mut self) {
        let y = self.screen.cursor.y;
        if y == self.rows() - 1 {
            self.scroll_screen_up();
            return;
        }
        // Full damage covers every row, the cursor's old row included.
        self.screen.pages.scroll_up(1);
        self.full_damage = true;
        let blank = self.screen.cursor.blank_style();
        {
            // The rows below the cursor moved up with the screen: put them
            // back and make room for the blank row.
            for from in (y..self.rows() - 1).rev() {
                self.screen.pages.move_row(from, from + 1);
            }
            self.screen.pages.blank_row(y, &blank);
        }
    }

    /// Scroll a full-width region that starts below the top of the screen
    /// up one row, discarding its top row. The cursor is on the bottom row.
    fn scroll_region_up(&mut self) {
        let (top, bottom) = (self.region.top, self.region.bottom);
        let blank = self.screen.cursor.blank_style();
        for y in top..bottom {
            self.screen.pages.move_row(y + 1, y);
        }
        self.screen.pages.blank_row(bottom, &blank);
    }

    // SU and SD.

    /// SU: scroll the region up `count` rows. The cursor does not move.
    pub(crate) fn scroll_up(&mut self, count: u16) {
        let (x, y, wrap) = (
            self.screen.cursor.x,
            self.screen.cursor.y,
            self.screen.cursor.pending_wrap,
        );
        // Ghostty moves the cursor here, which marks its row dirty.
        self.screen.pages.active_row_mut(y).mark_dirty();
        if self.scrolls_into_scrollback(self.rows() - 1) {
            let count = count.min(self.region.bottom + 1);
            self.screen.cursor.x = 0;
            self.screen.cursor.y = self.region.bottom;
            for _ in 0..count {
                self.scroll_above();
            }
        } else {
            self.screen.cursor.x = self.region.left;
            self.screen.cursor.y = self.region.top;
            self.delete_lines(count);
        }
        self.screen.cursor.x = x;
        self.screen.cursor.y = y;
        self.screen.cursor.pending_wrap = wrap;
    }

    /// SD: scroll the region down `count` rows. The cursor does not move.
    pub(crate) fn scroll_down(&mut self, count: u16) {
        let (x, y, wrap) = (
            self.screen.cursor.x,
            self.screen.cursor.y,
            self.screen.cursor.pending_wrap,
        );
        self.screen.pages.active_row_mut(y).mark_dirty();
        self.screen.cursor.x = self.region.left;
        self.screen.cursor.y = self.region.top;
        self.insert_lines(count);
        self.screen.cursor.x = x;
        self.screen.cursor.y = y;
        self.screen.cursor.pending_wrap = wrap;
    }

    // IL and DL.

    /// IL: insert `count` blank rows at the cursor, pushing the rows below
    /// out of the bottom of the region. Does nothing outside the region.
    /// Leaves the cursor on the left margin with no pending wrap.
    pub(crate) fn insert_lines(&mut self, count: u16) {
        if count == 0 || !self.cursor_in_region() {
            return;
        }
        let r = self.region;
        let start = self.screen.cursor.y;
        let rem = r.bottom - start + 1;
        let n = count.min(rem);
        let blank = self.screen.cursor.blank_style();
        if self.full_width() {
            for y in (start + n..=r.bottom).rev() {
                self.screen.pages.move_row(y - n, y);
            }
            for y in start..start + n {
                self.screen.pages.blank_row(y, &blank);
            }
            // Rows that moved together keep their soft wraps; a wrap breaks
            // only where a row's neighbour changed.
            self.clear_wrap_above(start);
            if n < rem {
                self.clear_wrap_continuation(start + n);
            }
            self.clear_wrap(r.bottom);
            if r.bottom + 1 < self.rows() {
                self.clear_wrap_continuation(r.bottom + 1);
            }
        } else {
            for y in start..=r.bottom {
                self.row_will_be_shifted(y);
            }
            let width = r.right - r.left + 1;
            for y in (start + n..=r.bottom).rev() {
                self.screen
                    .pages
                    .move_cells(y - n, r.left, y, r.left, width);
            }
            for y in start..start + n {
                self.screen
                    .pages
                    .active_row_mut(y)
                    .erase(r.left..r.right + 1, &blank);
            }
        }
        self.screen.cursor.x = r.left;
        self.screen.cursor.pending_wrap = false;
    }

    /// DL: delete `count` rows at the cursor, pulling the rows below up and
    /// leaving blank rows at the bottom of the region. Does nothing outside
    /// the region. Leaves the cursor on the left margin with no pending
    /// wrap.
    pub(crate) fn delete_lines(&mut self, count: u16) {
        if count == 0 || !self.cursor_in_region() {
            return;
        }
        let r = self.region;
        let start = self.screen.cursor.y;
        let rem = r.bottom - start + 1;
        let n = count.min(rem);
        let blank = self.screen.cursor.blank_style();
        if self.full_width() {
            for y in start..r.bottom + 1 - n {
                self.screen.pages.move_row(y + n, y);
            }
            for y in r.bottom + 1 - n..=r.bottom {
                self.screen.pages.blank_row(y, &blank);
            }
            self.clear_wrap_above(start);
            self.clear_wrap_continuation(start);
            if n < rem {
                self.clear_wrap(r.bottom - n);
            }
            if r.bottom + 1 < self.rows() {
                self.clear_wrap_continuation(r.bottom + 1);
            }
        } else {
            for y in start..=r.bottom {
                self.row_will_be_shifted(y);
            }
            let width = r.right - r.left + 1;
            for y in start..r.bottom + 1 - n {
                self.screen
                    .pages
                    .move_cells(y + n, r.left, y, r.left, width);
            }
            for y in r.bottom + 1 - n..=r.bottom {
                self.screen
                    .pages
                    .active_row_mut(y)
                    .erase(r.left..r.right + 1, &blank);
            }
        }
        self.screen.cursor.x = r.left;
        self.screen.cursor.pending_wrap = false;
    }

    /// Row `y` no longer continues onto the row below it, so a spacer head
    /// at its end becomes a plain cell (Ghostty's `rowClearWrap`).
    fn clear_wrap(&mut self, y: u16) {
        let first = self.screen.pages.scrollback_rows();
        self.clear_wrap_at(first + usize::from(y));
    }

    /// [`Self::clear_wrap`] for the row above active row `y`, which for the
    /// top row is the newest scrollback row (Ghostty's `pin.up(1)` crosses
    /// into scrollback). Nothing for the top row of a screen without
    /// scrollback.
    fn clear_wrap_above(&mut self, y: u16) {
        let first = self.screen.pages.scrollback_rows();
        if let Some(above) = (first + usize::from(y)).checked_sub(1) {
            self.clear_wrap_at(above);
        }
    }

    fn clear_wrap_at(&mut self, y: usize) {
        let last = self.cols() - 1;
        let mut row = self.screen.pages.row_mut(y);
        if row.as_ref().soft_wrapped() {
            row.set_soft_wrapped(false);
            if row.as_ref().cell(last).wide() == Wide::SpacerHead {
                row.set_wide(last, Wide::Narrow);
            }
        }
    }

    /// Row `y` no longer continues a soft wrap from the row above (Ghostty's
    /// `rowClearWrapContinuation`).
    fn clear_wrap_continuation(&mut self, y: u16) {
        let mut row = self.screen.pages.active_row_mut(y);
        if row.as_ref().wrap_continuation() {
            row.set_wrap_continuation(false);
            row.mark_dirty();
        }
    }

    /// Ghostty's `rowWillBeShifted`, for a line insert or delete inside left
    /// and right margins: the region's part of row `y` is about to move, so
    /// a wide character across either margin loses its text and becomes
    /// two plain cells (keeping their style), and a spacer head whose wide
    /// character may move away becomes a plain cell.
    fn row_will_be_shifted(&mut self, y: u16) {
        let cols = self.cols();
        let (left, right) = (self.region.left, self.region.right);
        let mut row = self.screen.pages.active_row_mut(y);
        if (right == cols - 1 || left < 2) && row.as_ref().cell(cols - 1).wide() == Wide::SpacerHead
        {
            row.set_wide(cols - 1, Wide::Narrow);
        }
        if left > 0 && row.as_ref().cell(left).wide() == Wide::SpacerTail {
            row.set_cluster(left - 1, &[]);
            row.set_wide(left - 1, Wide::Narrow);
            row.set_wide(left, Wide::Narrow);
        }
        if right < cols - 1 && row.as_ref().cell(right).wide() == Wide::Wide {
            row.set_cluster(right, &[]);
            row.set_wide(right, Wide::Narrow);
            row.set_wide(right + 1, Wide::Narrow);
        }
    }
}
