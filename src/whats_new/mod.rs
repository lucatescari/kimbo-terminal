//! What's new as the user sees it: the bubble next to the badge
//! ([`bubble`]) and the full dialog ([`view`]). [`crate::release_notes`]
//! fetches the notes and decides which ones to show.

pub mod bubble;
pub mod parts;
pub mod placement;
pub mod rich;
pub mod view;

pub use crate::release_notes::{
    fetch, install, notes, pick, set_presenter, window_opened, OnClose, Presenter, WhatsNewEnv,
};
