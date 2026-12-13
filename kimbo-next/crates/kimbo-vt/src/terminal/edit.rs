// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Editing the grid: erase (ED, EL, ECH), insert and delete characters and
//! columns (ICH, DCH, DECIC, DECDC, DECBI, DECFI), DECALN and REP.
//!
//! Erased and inserted cells get the pen's background and nothing else.
//! Protection: the selective erases (DECSED, DECSEL) spare protected
//! cells, and so does every erase (ED, EL, ECH) when the last protection
//! mode set was ISO. Cells blanked by insert, delete, scroll and DECALN are
//! cleared regardless of protection.
//!
//! Wide characters (Task 9) need the boundary clean-up Ghostty does where
//! these operations would cut a two-column character in half; until then
//! every cell is one column wide and none is needed.

use std::ops::Range;

use crate::storage::cell::Style;
use crate::storage::row::PromptKind;
use crate::terminal::cursor::ProtectedMode;
use crate::terminal::scroll::Region;
use crate::terminal::{Core, Mode};

/// How many characters one REP print call writes.
const REP_CHUNK: usize = 256;

impl Core {
    // Erasing. Erased cells keep the pen's background.

    /// Whether an erase spares protected cells: asked for (the selective
    /// forms) or the last protection mode set was ISO.
    fn respects_protection(&self, selective: bool) -> bool {
        selective || self.screen.protected_mode == ProtectedMode::Iso
    }

    /// Blank the columns `range` of active row `y`, sparing protected
    /// cells if `protected`.
    fn erase_cells(&mut self, y: u16, range: Range<u16>, protected: bool) {
        let blank = self.screen.cursor.blank_style();
        let mut row = self.screen.pages.active_row_mut(y);
        if !protected {
            row.erase(range, &blank);
            return;
        }
        let mut x = range.start;
        while x < range.end {
            if row.as_ref().cell(x).protected() {
                x += 1;
                continue;
            }
            let start = x;
            while x < range.end && !row.as_ref().cell(x).protected() {
                x += 1;
            }
            row.erase(start..x, &blank);
        }
        row.mark_dirty();
    }

    /// EL. `mode` 0 erases from the cursor to the end of the row, 1 from the
    /// start of the row through the cursor, 2 the whole row. `selective` is
    /// the `CSI ? K` form (DECSEL).
    pub(crate) fn erase_line(&mut self, mode: u16, selective: bool) {
        let cols = self.cols();
        let x = self.screen.cursor.x;
        let (range, reset_wrap) = match mode {
            0 => (x..cols, true),
            1 => (0..x + 1, false),
            2 => (0..cols, true),
            _ => return,
        };
        self.screen.cursor.pending_wrap = false;
        let y = self.screen.cursor.y;
        if reset_wrap {
            self.screen.pages.active_row_mut(y).set_soft_wrapped(false);
        }
        let protected = self.respects_protection(selective);
        self.erase_cells(y, range, protected);
    }

    /// ED. `mode` 0 erases below the cursor (and right of it), 1 above (and
    /// left of it), 2 the whole screen, 3 the scrollback, 22 moves the
    /// screen into scrollback and clears it. `selective` is the `CSI ? J`
    /// form (DECSED). Rows cleared while sparing protected cells keep their
    /// metadata (soft wrap, prompt mark); other cleared rows lose it.
    pub(crate) fn erase_display(&mut self, mode: u16, selective: bool) {
        let protected = self.respects_protection(selective);
        match mode {
            0 => {
                self.erase_line(0, selective);
                for y in self.screen.cursor.y + 1..self.rows() {
                    self.clear_row(y, protected);
                }
            }
            1 => {
                self.erase_line(1, selective);
                for y in 0..self.screen.cursor.y {
                    self.clear_row(y, protected);
                }
            }
            2 => {
                for y in 0..self.rows() {
                    self.clear_row(y, protected);
                }
                self.screen.cursor.pending_wrap = false;
            }
            3 => self.screen.pages.erase_history(),
            22 => {
                let scrolled = self.screen.pages.scroll_clear();
                // The cursor stays on the row it was on, which moved up
                // with the content. A cursor whose row went into scrollback
                // lands on the top left of the screen, as in Ghostty.
                match self.screen.cursor.y.checked_sub(scrolled) {
                    Some(y) => self.screen.cursor.y = y,
                    None => {
                        self.screen.cursor.x = 0;
                        self.screen.cursor.y = 0;
                    }
                }
                self.screen.cursor.pending_wrap = false;
                self.full_damage = true;
            }
            _ => {}
        }
    }

    /// Blank a whole active row. A protected clear spares protected cells
    /// and keeps the row's metadata; otherwise the metadata is reset.
    fn clear_row(&mut self, y: u16, protected: bool) {
        let cols = self.cols();
        self.erase_cells(y, 0..cols, protected);
        if !protected {
            let mut row = self.screen.pages.active_row_mut(y);
            row.set_soft_wrapped(false);
            row.set_prompt(PromptKind::None);
        }
    }

    /// ECH: blank `count` cells from the cursor without moving anything.
    pub(crate) fn erase_chars(&mut self, count: u16) {
        let n = count.max(1).min(self.cols() - self.screen.cursor.x);
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
        self.screen.cursor.pending_wrap = false;
        self.screen.pages.active_row_mut(y).set_soft_wrapped(false);
        // Only the ISO mode makes ECH respect protection.
        let protected = self.screen.protected_mode == ProtectedMode::Iso;
        self.erase_cells(y, x..x + n, protected);
    }

    // Insert and delete characters.

    fn cursor_in_margins(&self) -> bool {
        self.screen.cursor.x >= self.region.left && self.screen.cursor.x <= self.region.right
    }

    /// ICH: insert `count` blanks at the cursor, pushing the cells to the
    /// right out of the right margin. The cursor does not move. Clears the
    /// pending wrap even when the cursor is outside the margins, as xterm.
    pub(crate) fn insert_blanks(&mut self, count: u16) {
        self.screen.cursor.pending_wrap = false;
        if count == 0 || !self.cursor_in_margins() {
            return;
        }
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
        let rem = self.region.right - x + 1;
        let n = count.min(rem);
        let blank = self.screen.cursor.blank_style();
        if rem > n {
            self.screen.pages.move_cells(y, x, y, x + n, rem - n);
        }
        self.screen.pages.active_row_mut(y).erase(x..x + n, &blank);
    }

    /// DCH: delete `count` cells at the cursor, pulling the cells to the
    /// right left and blanking up to the right margin. The cursor does not
    /// move, but the row stops being soft-wrapped.
    pub(crate) fn delete_chars(&mut self, count: u16) {
        if count == 0 || !self.cursor_in_margins() {
            return;
        }
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
        let rem = self.region.right - x + 1;
        let n = count.min(rem);
        let blank = self.screen.cursor.blank_style();
        if rem > n {
            self.screen.pages.move_cells(y, x + n, y, x, rem - n);
        }
        self.screen
            .pages
            .active_row_mut(y)
            .erase(self.region.right + 1 - n..self.region.right + 1, &blank);
        self.screen.cursor.pending_wrap = false;
        self.screen.pages.active_row_mut(y).set_soft_wrapped(false);
    }

    /// Run `op` once per row of the region with the cursor on that row, and
    /// put the cursor back. Does nothing if the cursor is outside the region.
    fn for_each_region_row(&mut self, mut op: impl FnMut(&mut Core)) {
        let r = self.region;
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
        if x < r.left || x > r.right || y < r.top || y > r.bottom {
            return;
        }
        for row in r.top..=r.bottom {
            self.screen.cursor.y = row;
            op(self);
        }
        self.screen.cursor.y = y;
    }

    /// DECIC: insert `count` blank columns at the cursor column in every
    /// row of the region.
    pub(crate) fn insert_columns(&mut self, count: u16) {
        self.for_each_region_row(|core| core.insert_blanks(count));
    }

    /// DECDC: delete `count` columns at the cursor column in every row of
    /// the region.
    pub(crate) fn delete_columns(&mut self, count: u16) {
        self.for_each_region_row(|core| core.delete_chars(count));
    }

    /// DECBI: at the left margin, shift the region right one column;
    /// otherwise move left, unless at the left edge of the screen.
    pub(crate) fn back_index(&mut self) {
        self.screen.cursor.pending_wrap = false;
        if self.screen.cursor.x == self.region.left {
            self.insert_columns(1);
        } else if self.screen.cursor.x > 0 {
            self.cursor_left(1);
        }
    }

    /// DECFI: at the right margin, shift the region left one column;
    /// otherwise move right, unless at the right edge of the screen.
    pub(crate) fn forward_index(&mut self) {
        self.screen.cursor.pending_wrap = false;
        if self.screen.cursor.x == self.region.right {
            // The leftmost column of the region goes, not the one under the
            // cursor.
            let x = self.screen.cursor.x;
            self.screen.cursor.x = self.region.left;
            self.delete_columns(1);
            self.screen.cursor.x = x;
        } else if self.screen.cursor.x < self.cols() - 1 {
            self.cursor_right(1);
        }
    }

    // DECALN and REP.

    /// DECALN: reset margins and origin mode, clear the screen (protected
    /// cells too) and fill it with `E` in the pen's colours. Homes the
    /// cursor.
    pub(crate) fn screen_alignment(&mut self) {
        // Only the colours stay: attributes such as bold do not.
        let pen = Style {
            fg: self.screen.cursor.style.fg,
            bg: self.screen.cursor.style.bg,
            ..Style::default()
        };
        self.screen.cursor.style = pen;
        self.region = Region::full(self.cols(), self.rows());
        self.modes.set(Mode::Origin, false);
        self.set_cursor_pos(1, 1);
        let cols = self.cols();
        for y in 0..self.rows() {
            self.clear_row(y, false);
            let mut row = self.screen.pages.active_row_mut(y);
            row.write_ascii(0, &vec![b'E'; usize::from(cols)], &pen);
        }
    }

    /// REP: print the last printed character `count` more times.
    pub(crate) fn repeat_previous(&mut self, count: u16) {
        let Some(c) = self.previous_char else { return };
        let mut remaining = usize::from(count.max(1));
        let chunk = [c; REP_CHUNK];
        while remaining > 0 {
            let n = remaining.min(REP_CHUNK);
            self.print_chars(&chunk[..n]);
            remaining -= n;
        }
    }
}
