//! Settings: the model read from Kimbo's data folder, the store that saves
//! them there. Applying them live is the shell's (`settings_apply`).

pub mod model;
pub mod shell;
pub mod store;
pub mod watch;

pub use store::{current, data, update};
