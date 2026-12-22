//! A session that ran in a pane before a restart, from the offer to
//! continue it until it runs again or something else took its place.

/// Most sessions that start together, at launch or by one click.
pub const MAX_AT_ONCE: usize = 8;

/// Session `S` of one pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRun<S> {
    session: S,
    stage: Stage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Offered,
    /// The user went on in the pane, first at this time (Unix seconds).
    Used(u64),
    /// Its program was started and has not shown up yet.
    Started,
}

impl<S> SavedRun<S> {
    pub fn offered(session: S) -> Self {
        SavedRun {
            session,
            stage: Stage::Offered,
        }
    }

    pub fn session(&self) -> &S {
        &self.session
    }

    /// The user is told of it.
    pub fn is_offered(&self) -> bool {
        self.stage == Stage::Offered
    }

    /// It is saved again, and continues when the user continues all. Not
    /// once they went on in the pane: then only when they ask for this one.
    pub fn is_kept(&self) -> bool {
        !matches!(self.stage, Stage::Used(_))
    }

    /// The user typed in the pane at `now` (Unix seconds). Also after a
    /// start that failed: they went on, so it is not tried at every launch.
    pub fn typed(&mut self, now: u64) {
        if !matches!(self.stage, Stage::Used(_)) {
            self.stage = Stage::Used(now);
        }
    }

    /// Since when the pane may run programs the user started.
    pub fn used_since(&self) -> Option<u64> {
        match self.stage {
            Stage::Used(since) => Some(since),
            Stage::Offered | Stage::Started => None,
        }
    }

    /// Its program was started. It stays until the program shows up, so one
    /// that fails to start loses nothing.
    pub fn started(self) -> Self {
        SavedRun {
            stage: Stage::Started,
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_used_pane_is_continued_only_when_asked_for() {
        let mut run = SavedRun::offered("a");
        assert!(run.is_offered() && run.is_kept());
        assert_eq!(run.used_since(), None);
        run.typed(70);
        run.typed(90);
        assert!(!run.is_offered() && !run.is_kept());
        assert_eq!(run.used_since(), Some(70), "the first time counts");
        assert_eq!(run.session(), &"a");
    }

    #[test]
    fn a_started_session_is_kept_and_not_offered() {
        let mut run = SavedRun::offered("a").started();
        assert!(!run.is_offered() && run.is_kept());
        assert_eq!(run.used_since(), None);
        run.typed(70);
        assert!(!run.is_kept(), "it failed to start and the user went on");
    }
}
