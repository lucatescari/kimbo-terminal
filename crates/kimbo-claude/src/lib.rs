//! Claude Code integration without a UI: finding a running session, what a
//! session costs and what a tab is titled. Plain Rust that tests run
//! without a window; the gpui app draws and wires it.
#![warn(unreachable_pub)]
#![warn(missing_debug_implementations)]

pub mod notification;
pub mod pricing;
pub mod session;
pub mod session_id;
pub mod title;

pub use session::{
    probe_claude_session_for_pid, probe_claude_status_for_pid, probe_claude_tab_states,
    run_shell_with_deadline, ClaudeStatus, PtyClaudeState, AGENTS_PROBE_BUDGET,
};
pub use session_id::SessionId;
