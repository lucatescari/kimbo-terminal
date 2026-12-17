//! Settings: the model read from Kimbo's data folder, the store that saves
//! them there, and applying them live.

pub mod apply;
pub mod model;
pub mod shell;
pub mod store;
pub mod watch;

pub use store::{current, data, update};
