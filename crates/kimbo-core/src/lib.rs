//! Kimbo's app logic without a UI: what the app decides, in plain Rust that
//! tests run without a window. The gpui app crate draws it and wires it to
//! the platform.
#![forbid(unsafe_code)]
#![warn(unreachable_pub)]
#![warn(missing_debug_implementations)]

pub mod attention;
pub mod closed_tabs;
pub mod document;
pub mod excerpt;
pub mod grid;
pub mod matching;
pub mod names;
pub mod opening;
pub mod overlays;
pub mod panes;
pub mod plain_text;
pub mod program_status;
pub mod reading;
pub mod saved_run;
pub mod session;
pub mod session_record;
pub mod settings;
pub mod showing;
pub mod tab_list;
pub mod text;
pub mod themes;
pub mod update_schedule;
pub mod workspace;
