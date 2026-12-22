//! When the app looks for an update by itself.

use std::time::{Duration, SystemTime};

/// How long a finished check holds.
pub const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long after a failed check the next one runs.
pub const RETRY_AFTER: Duration = Duration::from_secs(15 * 60);

/// The last check that ended, whoever asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastCheck {
    /// Wall clock, which goes on while the Mac sleeps.
    pub at: SystemTime,
    pub failed: bool,
}

/// Whether a check is due at `now`. A `now` before the last check means the
/// clock was set back: nothing says how long ago the check was, so it is due.
pub fn check_due(last: Option<LastCheck>, now: SystemTime) -> bool {
    let Some(last) = last else {
        return true;
    };
    let wait = if last.failed {
        RETRY_AFTER
    } else {
        CHECK_EVERY
    };
    now.duration_since(last.at).map_or(true, |age| age >= wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    fn last(secs: u64, failed: bool) -> Option<LastCheck> {
        Some(LastCheck {
            at: at(secs),
            failed,
        })
    }

    #[test]
    fn the_first_check_is_due_at_once() {
        assert!(check_due(None, at(0)));
    }

    #[test]
    fn a_finished_check_holds_for_a_day() {
        assert!(!check_due(last(0, false), at(0)));
        assert!(!check_due(last(0, false), at(86_399)));
        assert!(check_due(last(0, false), at(86_400)));
        assert!(check_due(last(0, false), at(7 * 86_400)), "after a week");
    }

    #[test]
    fn a_failed_check_runs_again_after_a_quarter_of_an_hour() {
        assert!(!check_due(last(0, true), at(899)));
        assert!(check_due(last(0, true), at(900)));
    }

    #[test]
    fn a_clock_set_back_does_not_put_the_check_off() {
        assert!(check_due(last(10 * 86_400, false), at(0)));
    }
}
