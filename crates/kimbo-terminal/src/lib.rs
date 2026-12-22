#![warn(unreachable_pub)]
#![warn(missing_debug_implementations)]

mod descriptor;
mod terminal;
pub use terminal::{PtyKiller, PtyOptions, PtySession, SpawnError};

#[cfg(unix)]
mod coalesce;
#[cfg(unix)]
pub use coalesce::{
    read_coalesced_nonblocking, wait_readable, wait_readable_any, wait_ready_any, FdReady,
};
