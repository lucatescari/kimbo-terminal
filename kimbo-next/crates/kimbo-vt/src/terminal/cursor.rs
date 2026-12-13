// Ported from Ghostty (MIT), src/terminal/Screen.zig at vt-1.0.2.

//! The cursor: where the next character goes and the pen it is drawn with.

use serde::{Deserialize, Serialize};

use crate::storage::cell::Style;
use crate::terminal::Core;

/// Distance between the default tab stops.
const TAB_INTERVAL: u16 = 8;

/// The cursor as the renderer and the app see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CursorState {
    /// Column, `0..cols`.
    pub x: u16,
    /// Active row, `0..rows`.
    pub y: u16,
    pub visible: bool,
    pub style: CursorStyle,
    pub blinking: bool,
}

/// The cursor shape (DECSCUSR).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CursorStyle {
    #[default]
    Block,
    Underline,
    Bar,
}

/// The cursor as the terminal keeps it.
///
/// Invariant: `x < cols` and `y < rows` at all times. Every operation that
/// moves the cursor clamps to the grid, so the storage layer (which panics on
/// out-of-range indices) is only ever called with valid coordinates.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cursor {
    pub x: u16,
    pub y: u16,
    /// The last column was just written and autowrap is on: the next printed
    /// character goes to the start of the next row.
    pub pending_wrap: bool,
    /// The SGR pen for printed cells.
    pub style: Style,
    pub visible: bool,
    pub shape: CursorStyle,
    pub blinking: bool,
    /// Printed cells are protected from selective erase (DECSCA, SPA).
    pub protected: bool,
}

/// Which kind of protection was set most recently (see `Core`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ProtectedMode {
    #[default]
    Off,
    /// ISO (SPA, `ESC V`): every erase respects protected cells.
    Iso,
    /// DEC (DECSCA, `CSI 1 " q`): only selective erase respects them.
    Dec,
}

/// What DECSC saves and DECRC restores. Charsets join this in Task 7.
#[derive(Clone, Debug, Default)]
pub(crate) struct SavedCursor {
    pub x: u16,
    pub y: u16,
    pub style: Style,
    pub protected: bool,
    pub pending_wrap: bool,
    pub origin: bool,
}

impl Cursor {
    pub fn new() -> Self {
        Cursor {
            visible: true,
            ..Cursor::default()
        }
    }

    pub fn state(&self) -> CursorState {
        CursorState {
            x: self.x,
            y: self.y,
            visible: self.visible,
            style: self.shape,
            blinking: self.blinking,
        }
    }

    /// The style erased and scrolled-in cells get: the pen's background
    /// only, as Ghostty's `Screen.blankCell`.
    pub fn blank_style(&self) -> Style {
        Style {
            bg: self.style.bg,
            ..Style::default()
        }
    }
}

impl Core {
    // Movement. Counts of 0 mean 1. All of it clears the pending wrap.

    /// CR: to the left margin, or to column 0 when the cursor is left of
    /// the margin (and origin mode is off).
    pub(crate) fn carriage_return(&mut self) {
        self.cursor.pending_wrap = false;
        self.cursor.x = if self.origin || self.cursor.x >= self.region.left {
            self.region.left
        } else {
            0
        };
    }

    /// CUU: stops at the top margin when the cursor is below it.
    pub(crate) fn cursor_up(&mut self, n: u16) {
        self.cursor.pending_wrap = false;
        let y = self.cursor.y;
        let limit = if y >= self.region.top {
            self.region.top
        } else {
            0
        };
        self.cursor.y -= n.max(1).min(y - limit);
    }

    /// CUD: stops at the bottom margin when the cursor is above it.
    pub(crate) fn cursor_down(&mut self, n: u16) {
        self.cursor.pending_wrap = false;
        let y = self.cursor.y;
        let limit = if y <= self.region.bottom {
            self.region.bottom
        } else {
            self.rows() - 1
        };
        self.cursor.y += n.max(1).min(limit - y);
    }

    /// CUB: stops at the left margin unless the cursor is already left of it.
    pub(crate) fn cursor_left(&mut self, n: u16) {
        self.cursor.pending_wrap = false;
        let x = self.cursor.x;
        let limit = if x < self.region.left {
            0
        } else {
            self.region.left
        };
        self.cursor.x -= n.max(1).min(x - limit);
    }

    /// CUF: stops at the right margin unless the cursor is already right of it.
    pub(crate) fn cursor_right(&mut self, n: u16) {
        self.cursor.pending_wrap = false;
        let x = self.cursor.x;
        let limit = if x <= self.region.right {
            self.region.right
        } else {
            self.cols() - 1
        };
        self.cursor.x += n.max(1).min(limit - x);
    }

    /// CUP: 1-based row and column, 0 meaning 1. In origin mode they count
    /// from the top left of the scrolling region and stop at its far edges.
    pub(crate) fn set_cursor_pos(&mut self, row: u16, col: u16) {
        self.cursor.pending_wrap = false;
        let (x_offset, y_offset, x_max, y_max) = if self.origin {
            (
                self.region.left,
                self.region.top,
                self.region.right + 1,
                self.region.bottom + 1,
            )
        } else {
            (0, 0, self.cols(), self.rows())
        };
        let col = col.max(1);
        let row = row.max(1);
        self.cursor.x = col.saturating_add(x_offset).min(x_max).saturating_sub(1);
        self.cursor.y = row.saturating_add(y_offset).min(y_max).saturating_sub(1);
    }

    /// The cursor in the coordinates [`Self::set_cursor_pos`] takes: 1-based
    /// and, in origin mode, relative to the region.
    fn cursor_pos_for_set(&self) -> (u16, u16) {
        let (x_offset, y_offset) = if self.origin {
            (self.region.left, self.region.top)
        } else {
            (0, 0)
        };
        (
            self.cursor.y.saturating_sub(y_offset) + 1,
            self.cursor.x.saturating_sub(x_offset) + 1,
        )
    }

    /// VPA: to row `row` (1-based), keeping the column.
    pub(crate) fn set_cursor_row(&mut self, row: u16) {
        let (_, col) = self.cursor_pos_for_set();
        self.set_cursor_pos(row, col);
    }

    /// CHA and HPA: to column `col` (1-based), keeping the row.
    pub(crate) fn set_cursor_col(&mut self, col: u16) {
        let (row, _) = self.cursor_pos_for_set();
        self.set_cursor_pos(row, col);
    }

    /// VPR: down `n` rows, stopping only at the screen (or region) edge.
    pub(crate) fn cursor_row_relative(&mut self, n: u16) {
        let (row, col) = self.cursor_pos_for_set();
        self.set_cursor_pos(row.saturating_add(n.max(1)), col);
    }

    /// HPR: right `n` columns, stopping only at the screen (or region) edge.
    pub(crate) fn cursor_col_relative(&mut self, n: u16) {
        let (row, col) = self.cursor_pos_for_set();
        self.set_cursor_pos(row, col.saturating_add(n.max(1)));
    }

    /// HT: to the next tab stop, or the right margin if there is none.
    pub(crate) fn horizontal_tab(&mut self) {
        while self.cursor.x < self.region.right {
            self.cursor.x += 1;
            if self.cursor.x.is_multiple_of(TAB_INTERVAL) {
                return;
            }
        }
    }

    // Saved cursor.

    /// DECSC.
    pub(crate) fn save_cursor(&mut self) {
        self.saved_cursor = Some(SavedCursor {
            x: self.cursor.x,
            y: self.cursor.y,
            style: self.cursor.style,
            protected: self.cursor.protected,
            pending_wrap: self.cursor.pending_wrap,
            origin: self.origin,
        });
    }

    /// DECRC. Without a prior save it restores the defaults.
    pub(crate) fn restore_cursor(&mut self) {
        let saved = self.saved_cursor.clone().unwrap_or_default();
        self.cursor.style = saved.style;
        self.origin = saved.origin;
        self.cursor.pending_wrap = saved.pending_wrap;
        self.cursor.protected = saved.protected;
        self.cursor.x = saved.x.min(self.cols() - 1);
        self.cursor.y = saved.y.min(self.rows() - 1);
    }

    /// SPA, EPA and DECSCA.
    pub(crate) fn set_protected_mode(&mut self, mode: ProtectedMode) {
        match mode {
            // The mode kept for erase decisions is never reset to off.
            ProtectedMode::Off => self.cursor.protected = false,
            ProtectedMode::Iso | ProtectedMode::Dec => {
                self.cursor.protected = true;
                self.protected_mode = mode;
            }
        }
    }
}
