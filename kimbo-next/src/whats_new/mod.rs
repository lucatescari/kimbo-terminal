//! What's new: after an update, the notes written for the versions the
//! user has not seen yet, read from the repository's `whats-new/` folder
//! (one Markdown file per channel), images included.

pub mod fetch;
pub mod notes;
pub mod pick;
pub mod view;
