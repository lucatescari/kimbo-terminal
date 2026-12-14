//! kimbo-vt: Kimbo's own pure-Rust, safe terminal engine.
#![forbid(unsafe_code)]

pub mod dump;
pub mod event;
pub mod osc;
pub mod parser;
pub mod storage;
mod stream;
pub mod terminal;
pub mod unicode;

pub use dump::{DumpCell, DumpRow, GridDump};
pub use event::{clipboard_reply, ClipboardTarget, Event, MouseShape, PromptEvent, PromptStart};
pub use terminal::{
    mode_from_int, Config, CursorState, CursorStyle, Damage, GraphemeWidthMethod, Mode, Modes,
    Palette, PromptClick, Rgb, Terminal,
};
