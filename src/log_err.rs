//! Errors that are worth knowing about but not worth stopping for.
//!
//! `result.log_err()` logs a failure with the caller's file and line and
//! hands back the value as an `Option`. For a failure that is expected and
//! means nothing (a window that has closed, a temporary file already gone),
//! `result.ok()` says so instead. A bare `let _ =` is never used: clippy's
//! `let_underscore_must_use` turns it away.

use std::fmt::Display;
use std::panic::Location;

pub trait ResultExt<T> {
    /// The value, or `None` after logging the error at warn level with the
    /// caller's location.
    fn log_err(self) -> Option<T>;
}

impl<T, E: Display> ResultExt<T> for Result<T, E> {
    #[track_caller]
    fn log_err(self) -> Option<T> {
        match self {
            Ok(value) => Some(value),
            Err(err) => {
                let at = Location::caller();
                log::warn!("{}:{}: {err}", at.file(), at.line());
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ResultExt;

    #[test]
    fn passes_the_value_through_and_drops_the_error() {
        assert_eq!(Ok::<u8, String>(7).log_err(), Some(7));
        assert_eq!(Err::<u8, String>("disk full".into()).log_err(), None);
    }
}
