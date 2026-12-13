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
//! The alternate screen keeps no scrollback, so Ghostty scrolls a region
//! that starts at the top in place there (unless it is the whole screen).
//! The alternate screen arrives with Task 7, which must add that condition
//! to [`Core::scrolls_into_scrollback`].

use crate::terminal::Core;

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
    fn scrolls_into_scrollback(&self) -> bool {
        self.region.top == 0 && self.full_width()
    }

    fn cursor_in_region(&self) -> bool {
        let (c, r) = (&self.cursor, &self.region);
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
        if !self.lr_margins {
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

    /// DECOM (`CSI ? 6 h/l`): changes how addressing works and homes the
    /// cursor.
    pub(crate) fn set_origin_mode(&mut self, on: bool) {
        self.origin = on;
        self.set_cursor_pos(1, 1);
    }

    /// DECLRMM (`CSI ? 69 h/l`). Turning it off drops the left and right
    /// margins.
    pub(crate) fn set_left_right_margin_mode(&mut self, on: bool) {
        self.lr_margins = on;
        if !on {
            self.region.left = 0;
            self.region.right = self.cols() - 1;
        }
    }

    // Index.

    /// IND and the line feed of a wrap: down one row, scrolling at the
    /// bottom of the region.
    #[inline]
    pub(crate) fn index(&mut self) {
        self.cursor.pending_wrap = false;
        let y = self.cursor.y;
        if y + 1 < self.rows() && y != self.region.bottom {
            // Away from the bottom of both the screen and the region (a
            // cursor below the region also lands here): one row down.
            // Only a cursor inside the region can be above its bottom, and
            // one outside it moves down the same way.
            self.cursor.y += 1;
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
        self.pages.scroll_up(1);
        self.full_damage = true;
        let blank = self.cursor.blank_style();
        if !blank.is_default() {
            let (cols, y) = (self.cols(), self.rows() - 1);
            self.pages.active_row_mut(y).erase(0..cols, &blank);
        }
    }

    /// [`Self::index`] for a cursor on the last row of the screen or of
    /// the region.
    #[inline(never)]
    fn index_at_edge(&mut self) {
        let r = self.region;
        let (x, y) = (self.cursor.x, self.cursor.y);

        // Outside the region: just move down, but not off the screen.
        if y < r.top || y > r.bottom {
            if y < self.rows() - 1 {
                self.cursor.y += 1;
            }
            return;
        }

        if y == r.bottom && x >= r.left && x <= r.right {
            if self.scrolls_into_scrollback() {
                self.scroll_above();
            } else if !self.full_width() {
                self.scroll_up(1);
            } else {
                self.scroll_region_up();
            }
            return;
        }

        if y < r.bottom {
            self.cursor.y += 1;
        }
    }

    /// RI: up one row, scrolling the region down at its top.
    pub(crate) fn reverse_index(&mut self) {
        let r = self.region;
        if self.cursor.y != r.top || self.cursor.x < r.left || self.cursor.x > r.right {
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
        let y = self.cursor.y;
        if y == self.rows() - 1 {
            self.scroll_screen_up();
            return;
        }
        // Full damage covers every row, the cursor's old row included.
        self.pages.scroll_up(1);
        self.full_damage = true;
        let blank = self.cursor.blank_style();
        {
            // The rows below the cursor moved up with the screen: put them
            // back and make room for the blank row.
            for from in (y..self.rows() - 1).rev() {
                self.pages.move_row(from, from + 1);
            }
            self.pages.blank_row(y, &blank);
        }
    }

    /// Scroll a full-width region that starts below the top of the screen
    /// up one row, discarding its top row. The cursor is on the bottom row.
    fn scroll_region_up(&mut self) {
        let (top, bottom) = (self.region.top, self.region.bottom);
        let blank = self.cursor.blank_style();
        for y in top..bottom {
            self.pages.move_row(y + 1, y);
        }
        self.pages.blank_row(bottom, &blank);
    }

    // SU and SD.

    /// SU: scroll the region up `count` rows. The cursor does not move.
    pub(crate) fn scroll_up(&mut self, count: u16) {
        let (x, y, wrap) = (self.cursor.x, self.cursor.y, self.cursor.pending_wrap);
        // Ghostty moves the cursor here, which marks its row dirty.
        self.pages.active_row_mut(y).mark_dirty();
        if self.scrolls_into_scrollback() {
            let count = count.min(self.region.bottom + 1);
            self.cursor.x = 0;
            self.cursor.y = self.region.bottom;
            for _ in 0..count {
                self.scroll_above();
            }
        } else {
            self.cursor.x = self.region.left;
            self.cursor.y = self.region.top;
            self.delete_lines(count);
        }
        self.cursor.x = x;
        self.cursor.y = y;
        self.cursor.pending_wrap = wrap;
    }

    /// SD: scroll the region down `count` rows. The cursor does not move.
    pub(crate) fn scroll_down(&mut self, count: u16) {
        let (x, y, wrap) = (self.cursor.x, self.cursor.y, self.cursor.pending_wrap);
        self.pages.active_row_mut(y).mark_dirty();
        self.cursor.x = self.region.left;
        self.cursor.y = self.region.top;
        self.insert_lines(count);
        self.cursor.x = x;
        self.cursor.y = y;
        self.cursor.pending_wrap = wrap;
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
        let start = self.cursor.y;
        let rem = r.bottom - start + 1;
        let n = count.min(rem);
        let blank = self.cursor.blank_style();
        if self.full_width() {
            for y in (start + n..=r.bottom).rev() {
                self.pages.move_row(y - n, y);
            }
            for y in start..start + n {
                self.pages.blank_row(y, &blank);
            }
            // Rows that moved together keep their soft wraps; a wrap breaks
            // only where a row's neighbour changed.
            if start > 0 {
                self.clear_wrap(start - 1);
            }
            self.clear_wrap(r.bottom);
        } else {
            let width = r.right - r.left + 1;
            for y in (start + n..=r.bottom).rev() {
                self.pages.move_cells(y - n, r.left, y, r.left, width);
            }
            for y in start..start + n {
                self.pages
                    .active_row_mut(y)
                    .erase(r.left..r.right + 1, &blank);
            }
        }
        self.cursor.x = r.left;
        self.cursor.pending_wrap = false;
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
        let start = self.cursor.y;
        let rem = r.bottom - start + 1;
        let n = count.min(rem);
        let blank = self.cursor.blank_style();
        if self.full_width() {
            for y in start..r.bottom + 1 - n {
                self.pages.move_row(y + n, y);
            }
            for y in r.bottom + 1 - n..=r.bottom {
                self.pages.blank_row(y, &blank);
            }
            if start > 0 {
                self.clear_wrap(start - 1);
            }
            if n < rem {
                self.clear_wrap(r.bottom - n);
            }
        } else {
            let width = r.right - r.left + 1;
            for y in start..r.bottom + 1 - n {
                self.pages.move_cells(y + n, r.left, y, r.left, width);
            }
            for y in r.bottom + 1 - n..=r.bottom {
                self.pages
                    .active_row_mut(y)
                    .erase(r.left..r.right + 1, &blank);
            }
        }
        self.cursor.x = r.left;
        self.cursor.pending_wrap = false;
    }

    /// Row `y` no longer continues onto the row below it.
    fn clear_wrap(&mut self, y: u16) {
        let mut row = self.pages.active_row_mut(y);
        if row.as_ref().soft_wrapped() {
            row.set_soft_wrapped(false);
        }
    }
}
