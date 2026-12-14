//! Session recording for kimbo-vt's replay tests: the `.kvtrec` format, the
//! PTY recorder, the scrubber that removes personal data before a recording
//! is shared, and the rules for where recordings may be written.

#![forbid(unsafe_code)]

pub mod format;
pub mod paths;
pub mod record;
pub mod scrub;
