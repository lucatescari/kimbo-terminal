//! Settings: the model read from today's files (and kimbo-next's own), the
//! store that saves them to the own folder, and applying them live.

pub mod apply;
pub mod model;
pub mod shell;
pub mod store;
pub mod watch;

pub use store::{current, data, update};
