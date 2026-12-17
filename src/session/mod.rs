//! The saved session: windows, tabs, split trees and scrollback references.
//! [`model`] holds the format (v2) and reads Kimbo 1's v1.

pub mod ansi;
pub mod book;
pub mod closed;
pub mod model;
pub mod restore;
pub mod scrollback_file;

pub use model::{
    parse, to_bytes, SavedBounds, SessionFile, ShapeNode, TabEntry, WindowEntry, MAX_SESSION_JSON,
    SESSION_VERSION,
};
