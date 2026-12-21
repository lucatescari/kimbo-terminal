#![warn(unreachable_pub)]
#![warn(missing_debug_implementations)]

mod terminal;
pub use terminal::{PtyKiller, PtyOptions, PtySession, SpawnError};

#[cfg(unix)]
mod coalesce;
#[cfg(unix)]
pub use coalesce::{
    read_coalesced_nonblocking, wait_readable, wait_readable_any, wait_ready_any, FdReady,
};

pub mod claude_session;
pub use claude_session::{
    probe_claude_session_for_pid, probe_claude_status_for_pid, probe_claude_tab_states,
    run_shell_with_deadline, ClaudeStatus, PtyClaudeState, AGENTS_PROBE_BUDGET,
};
