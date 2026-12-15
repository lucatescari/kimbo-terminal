//! Text of the engine grid: points that follow rows as output scrolls
//! them, logical lines (soft-wrapped runs joined) and the copy rules.
//!
//! Two kinds of point: a [`GridPoint`] is a place in engine coordinates
//! (`y` 0 the top of the screen, negative history, as in
//! [`TerminalEngine::read_row`]), valid until the next feed; a
//! [`TextPoint`] names the row by its [`RowId`] so it keeps naming the same
//! text while the row scrolls, and stops resolving once the row is gone.

pub mod cursor_move;
pub mod line;
pub mod prompts;
pub mod search;
pub mod select;

pub use line::{logical_line, row_line, text_in, LogicalLine, MAX_WRAP_ROWS};

use crate::engine::{RowId, TerminalEngine};

/// A cell in engine coordinates. Ordered by row, then column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GridPoint {
    pub y: isize,
    pub col: u16,
}

/// A cell named by its row's identity, so it follows the row as output
/// scrolls it into history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextPoint {
    pub row: RowId,
    pub col: u16,
}

/// The [`TextPoint`] for `p`, or `None` for a row outside history and
/// screen.
pub fn anchor(engine: &dyn TerminalEngine, p: GridPoint) -> Option<TextPoint> {
    Some(TextPoint {
        row: engine.row_id_at(p.y)?,
        col: p.col,
    })
}

/// Where `p` is now, or `None` once its row is gone (evicted, or on the
/// other screen).
pub fn locate(engine: &dyn TerminalEngine, p: TextPoint) -> Option<GridPoint> {
    Some(GridPoint {
        y: engine.row_y(p.row)?,
        col: p.col,
    })
}
