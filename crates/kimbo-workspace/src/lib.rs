#![warn(unreachable_pub)]
#![warn(missing_debug_implementations)]

pub mod detector;

pub use detector::{detect_project, expand_tilde, scan_directory, DetectedProject, ProjectType};
