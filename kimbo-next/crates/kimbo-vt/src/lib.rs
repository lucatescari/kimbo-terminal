//! kimbo-vt: Kimbo's own pure-Rust, safe terminal engine.
#![forbid(unsafe_code)]

pub mod dump;
pub mod event;
pub mod parser;
pub mod storage;
mod stream;
pub mod terminal;

pub use dump::{DumpCell, DumpRow, GridDump};
pub use event::Event;
pub use terminal::{Config, CursorState, CursorStyle, Damage, Terminal};
