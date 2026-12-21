//! Session snapshots written off the UI thread.

use kimbo_core::session::{self, SessionFile};

use crate::data::{DataPaths, OrderedWriter, SESSION_FILE};

/// Writes session snapshots off the UI thread, one at a time, newest wins
/// (an [`OrderedWriter`] for `session.json`).
#[derive(Clone)]
pub struct SessionWriter {
    inner: OrderedWriter,
}

impl SessionWriter {
    pub fn new(data: DataPaths) -> Self {
        SessionWriter {
            inner: OrderedWriter::new(data, SESSION_FILE),
        }
    }

    /// Takes a number for the next write (on the UI thread, in order).
    pub fn issue(&self) -> u64 {
        self.inner.issue()
    }

    /// Writes `session` as write number `seq` unless a newer one is on disk.
    /// True when this write ran and landed.
    pub fn write(&self, seq: u64, session: &SessionFile) -> bool {
        matches!(
            self.inner.write(seq, &session::to_bytes(session)),
            Some(Ok(()))
        )
    }

    /// How many writes ran so far, failed ones included.
    pub fn writes_run(&self) -> u64 {
        self.inner.writes_run()
    }

    /// True once after a write failed: the caller saves again on its next
    /// tick instead of treating that snapshot as saved.
    pub fn take_failed(&self) -> bool {
        self.inner.take_failed().is_some()
    }

    /// Some issued write has not finished (or was skipped for a newer one
    /// still running).
    pub fn pending(&self) -> bool {
        self.inner.pending()
    }
}
