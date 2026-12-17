//! Shortcut chords and the registry of rebindable actions.

pub mod chord;
pub mod keymap;
pub mod registry;

pub use chord::Chord;
pub use registry::{find, for_action, ActionDef, Category, ACTIONS, RESERVED};
