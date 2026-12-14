// Ported from Ghostty (MIT), src/terminal/Screen.zig at vt-1.0.2.

//! The cursor: where the next character goes and the pen it is drawn with,
//! and the movement operations (including tab stops and reverse wrap).

use serde::{Deserialize, Serialize};

use crate::storage::cell::{SemanticContent, Style};
use crate::storage::page::Hyperlink;
use crate::terminal::charsets::CharsetState;
use crate::terminal::modes::Mode;
use crate::terminal::Core;

/// Distance between the default tab stops.
pub(crate) const TABSTOP_INTERVAL: usize = 8;

/// What CUB does at the left margin.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReverseWrap {
    None,
    Reverse,
    Extended,
}

/// The cursor as the renderer and the app see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CursorState {
    /// Column, `0..cols`.
    pub x: u16,
    /// Active row, `0..rows`.
    pub y: u16,
    /// Mode 25 (DECTCEM).
    pub visible: bool,
    pub style: CursorStyle,
    /// Whether the cursor blinks (DECSCUSR, or mode 12).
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

/// The cursor as the terminal keeps it. Whether it is visible and whether
/// it blinks are terminal modes (25 and 12), not part of this.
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
    pub shape: CursorStyle,
    /// Printed cells are protected from selective erase (DECSCA, SPA).
    pub protected: bool,
    /// The OSC 8 link printed cells get, if one is open.
    pub hyperlink: Option<Hyperlink>,
    /// The id the next OSC 8 without an `id=` gets (Ghostty's
    /// `hyperlink_implicit_id`); it wraps.
    pub hyperlink_implicit_id: u32,
    /// What printed cells are marked as (OSC 133).
    pub semantic_content: SemanticContent,
    /// The semantic content goes back to output at the next line feed
    /// (OSC 133 `I`).
    pub semantic_clear_eol: bool,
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

/// What DECSC saves and DECRC restores.
#[derive(Clone, Debug, Default)]
pub(crate) struct SavedCursor {
    pub x: u16,
    pub y: u16,
    pub style: Style,
    pub protected: bool,
    pub pending_wrap: bool,
    pub origin: bool,
    pub charset: CharsetState,
}

impl Cursor {
    pub fn new() -> Self {
        Cursor::default()
    }

    /// Whether printed cells get a hyperlink or a semantic content besides
    /// the pen (the print path's rare case).
    #[inline(always)]
    pub fn decorates(&self) -> bool {
        self.hyperlink.is_some() || self.semantic_content != SemanticContent::Output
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
        self.screen.cursor.pending_wrap = false;
        self.screen.cursor.x =
            if self.modes.get(Mode::Origin) || self.screen.cursor.x >= self.region.left {
                self.region.left
            } else {
                0
            };
    }

    /// CUU: stops at the top margin when the cursor is below it.
    pub(crate) fn cursor_up(&mut self, n: u16) {
        self.screen.cursor.pending_wrap = false;
        let y = self.screen.cursor.y;
        let limit = if y >= self.region.top {
            self.region.top
        } else {
            0
        };
        self.screen.cursor.y -= n.max(1).min(y - limit);
    }

    /// CUD: stops at the bottom margin when the cursor is above it.
    pub(crate) fn cursor_down(&mut self, n: u16) {
        self.screen.cursor.pending_wrap = false;
        let y = self.screen.cursor.y;
        let limit = if y <= self.region.bottom {
            self.region.bottom
        } else {
            self.rows() - 1
        };
        self.screen.cursor.y += n.max(1).min(limit - y);
    }

    /// CUB (and BS): left `n` columns. Stops at the left margin unless the
    /// cursor is already left of it. With reverse wrap (mode 45) or extended
    /// reverse wrap (mode 1045), and wraparound on, it continues onto the
    /// end of the previous row: only a soft-wrapped one for mode 45, any row
    /// (and from the top of the region to its bottom) for mode 1045.
    pub(crate) fn cursor_left(&mut self, n: u16) {
        let wrap_mode = if !self.modes.get(Mode::Wraparound) {
            ReverseWrap::None
        } else if self.modes.get(Mode::ReverseWrapExtended) {
            ReverseWrap::Extended
        } else if self.modes.get(Mode::ReverseWrap) {
            ReverseWrap::Reverse
        } else {
            ReverseWrap::None
        };
        let mut count = n.max(1);

        // Without reverse wrap: move left and stop. The fast and common path.
        if wrap_mode == ReverseWrap::None {
            let x = self.screen.cursor.x;
            let left_margin = if x < self.region.left {
                0
            } else {
                self.region.left
            };
            self.screen.cursor.x -= count.min(x - left_margin);
            self.screen.cursor.pending_wrap = false;
            return;
        }

        // A pending wrap uses up one of the columns, as in xterm.
        if self.screen.cursor.pending_wrap {
            count -= 1;
            self.screen.cursor.pending_wrap = false;
            if count == 0 {
                return;
            }
        }

        let (top, bottom, right_margin) = (self.region.top, self.region.bottom, self.region.right);
        let left_margin = if self.screen.cursor.x < self.region.left {
            0
        } else {
            self.region.left
        };

        // Already on the left margin at or above the top margin: reverse
        // wrap has nowhere to go, so the cursor lands on the top left.
        if self.screen.cursor.x == left_margin
            && wrap_mode == ReverseWrap::Reverse
            && self.screen.cursor.y <= top
        {
            self.screen.cursor.x = left_margin;
            self.screen.cursor.y = top;
            return;
        }

        loop {
            // Move at most to the left margin.
            let amount = count.min(self.screen.cursor.x - left_margin);
            count -= amount;
            self.screen.cursor.x -= amount;
            if count == 0 {
                break;
            }

            if self.screen.cursor.y == top {
                if wrap_mode != ReverseWrap::Extended {
                    break;
                }
                self.screen.cursor.x = right_margin;
                self.screen.cursor.y = bottom;
                count -= 1;
                continue;
            }

            // Undefined in xterm (it crashes): stop at the top left of the
            // screen, as xterm would for a large enough count.
            if self.screen.cursor.y == 0 {
                break;
            }

            // Reverse wrap only goes back onto a soft-wrapped row.
            if wrap_mode != ReverseWrap::Extended {
                let above =
                    self.screen.pages.scrollback_rows() + usize::from(self.screen.cursor.y) - 1;
                if !self.screen.pages.row(above).soft_wrapped() {
                    break;
                }
            }

            self.screen.cursor.x = right_margin;
            self.screen.cursor.y -= 1;
            count -= 1;
        }
    }

    /// CUF: stops at the right margin unless the cursor is already right of it.
    pub(crate) fn cursor_right(&mut self, n: u16) {
        self.screen.cursor.pending_wrap = false;
        let x = self.screen.cursor.x;
        let limit = if x <= self.region.right {
            self.region.right
        } else {
            self.cols() - 1
        };
        self.screen.cursor.x += n.max(1).min(limit - x);
    }

    /// CUP: 1-based row and column, 0 meaning 1. In origin mode they count
    /// from the top left of the scrolling region and stop at its far edges.
    pub(crate) fn set_cursor_pos(&mut self, row: u16, col: u16) {
        self.screen.cursor.pending_wrap = false;
        let (x_offset, y_offset, x_max, y_max) = if self.modes.get(Mode::Origin) {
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
        self.screen.cursor.x = col.saturating_add(x_offset).min(x_max).saturating_sub(1);
        self.screen.cursor.y = row.saturating_add(y_offset).min(y_max).saturating_sub(1);
    }

    /// The cursor in the coordinates [`Self::set_cursor_pos`] takes: 1-based
    /// and, in origin mode, relative to the region.
    fn cursor_pos_for_set(&self) -> (u16, u16) {
        let (x_offset, y_offset) = if self.modes.get(Mode::Origin) {
            (self.region.left, self.region.top)
        } else {
            (0, 0)
        };
        (
            self.screen.cursor.y.saturating_sub(y_offset) + 1,
            self.screen.cursor.x.saturating_sub(x_offset) + 1,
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

    /// VPR: down `n` rows, stopping only at the screen (or region) edge. An
    /// explicit 0 is no move, as in Ghostty (only CUU and the like make it 1).
    pub(crate) fn cursor_row_relative(&mut self, n: u16) {
        let (row, col) = self.cursor_pos_for_set();
        self.set_cursor_pos(row.saturating_add(n), col);
    }

    /// HPR: right `n` columns, stopping only at the screen (or region) edge.
    /// An explicit 0 is no move, as with VPR.
    pub(crate) fn cursor_col_relative(&mut self, n: u16) {
        let (row, col) = self.cursor_pos_for_set();
        self.set_cursor_pos(row, col.saturating_add(n));
    }

    /// HT: to the next tab stop, or the right margin if there is none.
    pub(crate) fn horizontal_tab(&mut self) {
        while self.screen.cursor.x < self.region.right {
            self.screen.cursor.x += 1;
            // A tab stop under the cursor ends the move, so a character
            // printed there is written at the stop, not past it.
            if self.tabstops.get(usize::from(self.screen.cursor.x)) {
                return;
            }
        }
    }

    /// CBT's single step: to the previous tab stop, or the left edge (the
    /// left margin in origin mode) if there is none.
    pub(crate) fn horizontal_tab_back(&mut self) {
        let left_limit = if self.modes.get(Mode::Origin) {
            self.region.left
        } else {
            0
        };
        loop {
            // Already at the edge: done.
            if self.screen.cursor.x <= left_limit {
                return;
            }
            self.screen.cursor.x -= 1;
            if self.tabstops.get(usize::from(self.screen.cursor.x)) {
                return;
            }
        }
    }

    /// CHT: `n` tab stops forward. Stops early once the cursor cannot move.
    pub(crate) fn tab_forward(&mut self, n: u16) {
        for _ in 0..n {
            let x = self.screen.cursor.x;
            self.horizontal_tab();
            if x == self.screen.cursor.x {
                break;
            }
        }
    }

    /// CBT: `n` tab stops back. Stops early once the cursor cannot move.
    pub(crate) fn tab_back(&mut self, n: u16) {
        for _ in 0..n {
            let x = self.screen.cursor.x;
            self.horizontal_tab_back();
            if x == self.screen.cursor.x {
                break;
            }
        }
    }

    /// TBC 0 and CSI 2 W: clear the tab stop under the cursor.
    pub(crate) fn tab_clear_current(&mut self) {
        self.tabstops.unset(usize::from(self.screen.cursor.x));
    }

    /// TBC 3 and CSI 5 W: clear every tab stop.
    pub(crate) fn tab_clear_all(&mut self) {
        self.tabstops.reset(0);
    }

    /// HTS: set a tab stop under the cursor.
    pub(crate) fn tab_set(&mut self) {
        self.tabstops.set(usize::from(self.screen.cursor.x));
    }

    /// CSI ? 5 W: the default tab stops, one every 8 columns.
    pub(crate) fn tab_reset(&mut self) {
        self.tabstops.reset(TABSTOP_INTERVAL);
    }

    // Saved cursor.

    /// DECSC.
    pub(crate) fn save_cursor(&mut self) {
        self.screen.saved_cursor = Some(SavedCursor {
            x: self.screen.cursor.x,
            y: self.screen.cursor.y,
            style: self.screen.cursor.style,
            protected: self.screen.cursor.protected,
            pending_wrap: self.screen.cursor.pending_wrap,
            origin: self.modes.get(Mode::Origin),
            charset: self.screen.charset,
        });
    }

    /// DECRC. Without a prior save it restores the defaults.
    pub(crate) fn restore_cursor(&mut self) {
        let saved = self.screen.saved_cursor.clone().unwrap_or_default();
        self.screen.cursor.style = saved.style;
        self.screen.charset = saved.charset;
        self.modes.set(Mode::Origin, saved.origin);
        self.update_print_path();
        self.screen.cursor.pending_wrap = saved.pending_wrap;
        self.screen.cursor.protected = saved.protected;
        self.screen.cursor.x = saved.x.min(self.cols() - 1);
        self.screen.cursor.y = saved.y.min(self.rows() - 1);
    }

    /// SPA, EPA and DECSCA.
    pub(crate) fn set_protected_mode(&mut self, mode: ProtectedMode) {
        match mode {
            // The mode kept for erase decisions is never reset to off.
            ProtectedMode::Off => self.screen.cursor.protected = false,
            ProtectedMode::Iso | ProtectedMode::Dec => {
                self.screen.cursor.protected = true;
                self.screen.protected_mode = mode;
            }
        }
    }
}
