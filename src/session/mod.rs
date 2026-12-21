//! The saved session: windows, tabs, split trees and scrollback references.
//! `kimbo_core::session` holds the format (v2) and reads Kimbo 1's v1.

pub use crate::engine::ansi;
pub mod book;
pub mod closed;
pub mod restore;
pub mod scrollback_file;
pub mod writer;

pub use kimbo_core::session::{
    parse, to_bytes, SavedBounds, SessionFile, ShapeNode, TabEntry, WindowEntry, MAX_SESSION_JSON,
    SESSION_VERSION,
};
pub use writer::SessionWriter;
