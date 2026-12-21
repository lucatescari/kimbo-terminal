//! kimbo-vt: Kimbo's own pure-Rust, safe terminal engine.
#![forbid(unsafe_code)]
#![warn(unreachable_pub)]
#![warn(missing_debug_implementations)]

pub mod dump;
pub mod event;
pub mod input;
pub mod kitty;
pub mod links;
pub mod osc;
pub mod parser;
pub mod render;
pub(crate) mod storage;
mod stream;
pub mod terminal;
pub mod unicode;

/// The crate version, which XTVERSION reports (`kimbo-vt <version>`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use dump::{DumpCell, DumpRow, GridDump};
pub use event::{
    clipboard_reply, ClipboardTarget, Event, InlineImage, MouseShape, PromptEvent, PromptStart,
};
pub use kitty::{KittyGraphics, KittyImage, KittyLocation, KittyPlacement};
pub use links::{CellPos, Hyperlink, LineText, RowText};
pub use render::{CellText, CellWidth, RenderCell, RenderRow};
pub use storage::cell::{Color, SemanticContent, Style, StyleFlags, Underline};
pub use storage::row::{PromptKind, RowId};

// Storage details only the ported Ghostty tests need: the page size, to
// build page-boundary cases, and a stored link's own id, which
// `Terminal::active_hyperlink` gives. Not part of the API.
#[doc(hidden)]
pub use storage::page::{HyperlinkId, ROWS_PER_PAGE};
pub use terminal::{
    mode_from_int, ColorScheme, Config, CursorState, CursorStyle, Damage, DeviceAttributes,
    GraphemeWidthMethod, Mode, Modes, Palette, PromptClick, PromptClickMove, Rgb, StatusDisplay,
    Terminal,
};
