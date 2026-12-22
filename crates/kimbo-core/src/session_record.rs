//! When a window's part of the session is written, and what becomes of it
//! when the window closes.

use crate::panes::PaneId;
use crate::session::WindowEntry;

/// What a closing window does with its part of the session. Only windows
/// still open at quit stay in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinalSave {
    /// The final session is written already, or there is nothing to write.
    Nothing,
    /// Another session window stays open: the entry leaves the session.
    Leave,
    /// The last session window, the app keeps running: saved in the
    /// background.
    SaveInBackground,
    /// The last window, the app quits next: the save is waited for.
    SaveAndWait,
}

/// How the window stands when it closes.
#[derive(Clone, Copy, Debug)]
pub struct ClosingWindow {
    /// It has a tab, so there is something to save.
    pub has_tabs: bool,
    /// Another open window saves its session.
    pub other_session_window: bool,
    /// No other window of the app is open.
    pub last_window: bool,
}

/// What the window recorded last.
#[derive(Debug, Default)]
pub struct SessionRecord {
    /// The entry and its panes' ids per tab: two tabs with the same entry
    /// that swap places change only the ids.
    last: Option<(WindowEntry, Vec<Vec<PaneId>>)>,
    /// The final session is written: no later autosave may overwrite it (a
    /// closed last tab must stay closed).
    closed: bool,
    failed_writes: u32,
}

impl SessionRecord {
    /// A write failed: the next [`Self::changed`] is a change. Whether the
    /// user should hear of it: once, when it was not the only time.
    pub fn write_failed(&mut self) -> bool {
        self.last = None;
        self.failed_writes += 1;
        self.failed_writes == 2
    }

    /// Whether `entry` with `panes` is to be written, and takes it as the
    /// last one if so. It is when it differs from the last one, or `force`,
    /// but never after [`Self::close`].
    pub fn changed(&mut self, entry: &WindowEntry, panes: Vec<Vec<PaneId>>, force: bool) -> bool {
        if self.closed {
            return false;
        }
        let same = self
            .last
            .as_ref()
            .is_some_and(|(last, ids)| last == entry && *ids == panes);
        if same && !force {
            return false;
        }
        self.last = Some((entry.clone(), panes));
        true
    }

    /// The window closes. Once [`Self::finish`] is called nothing more is
    /// recorded.
    pub fn close(&self, window: ClosingWindow) -> FinalSave {
        if self.closed {
            FinalSave::Nothing
        } else if window.other_session_window {
            FinalSave::Leave
        } else if !window.has_tabs {
            FinalSave::Nothing
        } else if window.last_window {
            FinalSave::SaveAndWait
        } else {
            FinalSave::SaveInBackground
        }
    }

    /// [`Self::finish`] was called.
    pub fn finished(&self) -> bool {
        self.closed
    }

    /// The final session is recorded.
    pub fn finish(&mut self) {
        self.closed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_that_keeps_failing_is_reported_once() {
        let mut record = SessionRecord::default();
        let told: Vec<bool> = (0..4).map(|_| record.write_failed()).collect();
        assert_eq!(told, [false, true, false, false]);
    }

    fn entry(active_tab: usize) -> WindowEntry {
        WindowEntry {
            key: "main".into(),
            bounds: None,
            active_tab,
            tabs: Vec::new(),
        }
    }

    fn ids(ids: &[u32]) -> Vec<Vec<PaneId>> {
        ids.iter().map(|id| vec![PaneId(*id)]).collect()
    }

    const ALONE: ClosingWindow = ClosingWindow {
        has_tabs: true,
        other_session_window: false,
        last_window: true,
    };

    #[test]
    fn only_a_change_is_written() {
        let mut r = SessionRecord::default();
        assert!(r.changed(&entry(0), ids(&[1, 2]), false), "the first");
        assert!(!r.changed(&entry(0), ids(&[1, 2]), false), "the same");
        assert!(r.changed(&entry(1), ids(&[1, 2]), false), "another tab");
        assert!(r.changed(&entry(1), ids(&[2, 1]), false), "tabs swapped");
        assert!(r.changed(&entry(1), ids(&[2, 1]), true), "forced");
    }

    #[test]
    fn a_failed_write_is_tried_again() {
        let mut r = SessionRecord::default();
        r.changed(&entry(0), ids(&[1]), false);
        r.write_failed();
        assert!(r.changed(&entry(0), ids(&[1]), false));
    }

    #[test]
    fn nothing_is_written_after_the_final_session() {
        let mut r = SessionRecord::default();
        r.finish();
        assert!(!r.changed(&entry(0), ids(&[1]), false));
        assert!(!r.changed(&entry(0), ids(&[1]), true), "nor forced");
        assert_eq!(r.close(ALONE), FinalSave::Nothing);
    }

    #[test]
    fn a_closing_window_stays_in_the_session_only_as_the_last() {
        let close = |window| SessionRecord::default().close(window);
        assert_eq!(close(ALONE), FinalSave::SaveAndWait);
        assert_eq!(
            close(ClosingWindow {
                last_window: false,
                ..ALONE
            }),
            FinalSave::SaveInBackground
        );
        assert_eq!(
            close(ClosingWindow {
                has_tabs: false,
                ..ALONE
            }),
            FinalSave::Nothing
        );
        for has_tabs in [true, false] {
            assert_eq!(
                close(ClosingWindow {
                    has_tabs,
                    other_session_window: true,
                    last_window: false,
                }),
                FinalSave::Leave,
                "has tabs: {has_tabs}"
            );
        }
    }
}
