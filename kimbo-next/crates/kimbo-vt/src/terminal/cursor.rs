// Ported from Ghostty (MIT), src/terminal/Screen.zig at vt-1.0.2.

//! The cursor: where the next character goes and the pen it is drawn with.

use serde::{Deserialize, Serialize};

use crate::storage::cell::Style;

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
