//! The window's side of the saved session: its entry in the book, the
//! autosave and the final save.

use gpui::prelude::*;
use gpui::{App, AsyncApp, Task, WeakEntity};

use kimbo_core::panes::PaneId;
use kimbo_core::session_record::{ClosingWindow, FinalSave};

use super::{Autosave, AUTOSAVE_EVERY};
use crate::notice::{self, Toast};
use crate::session::book::{BookWindow, SaveReason, SessionBook, SessionSaver};
use crate::session::WindowEntry;
use crate::startup::Startup;
use crate::KimboWindow;

impl KimboWindow {
    /// Starts the autosave (nothing without a [`Startup`] global). The
    /// state the window opened with is the baseline: opening writes
    /// nothing, the first change does. `adopted` are the scrollback files
    /// its restored panes came from.
    pub(super) fn start_autosave(
        &mut self,
        adopted: Vec<(PaneId, String, usize)>,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = cx.try_global::<Startup>().map(|s| s.data.clone()) else {
            return;
        };
        SessionSaver::ensure(cx, data);
        let timer = cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| loop {
                cx.background_executor().timer(AUTOSAVE_EVERY).await;
                if this.update(cx, |this, cx| this.autosave_now(cx)).is_err() {
                    break;
                }
            },
        );
        self.autosave = Some(Autosave {
            writer: SessionSaver::writer(cx).expect("installed above"),
            _timer: timer,
        });
        for (id, name, raw_len) in adopted {
            SessionSaver::adopt(cx, id, name, raw_len, 0);
        }
        if let Some(entry) = self.book_window(cx) {
            self.record(entry, true, cx);
        }
        SessionBook::set_focused(cx, &self.key);
    }

    /// The window as the session saves it: every tab's split tree (each
    /// pane's folder), labels and names, the tab in front, and a handle on
    /// each pane's engine for the scrollback. `None` with no tab.
    pub(super) fn book_window(&self, cx: &App) -> Option<BookWindow> {
        if self.tabs.is_empty() {
            return None;
        }
        let (tabs, panes) = (0..self.tabs.len())
            .map(|ix| self.tabs.session_tab(ix, cx))
            .unzip();
        Some(BookWindow {
            entry: WindowEntry {
                key: self.key.clone(),
                bounds: self.bounds,
                active_tab: self.tabs.active(),
                tabs,
            },
            panes,
        })
    }

    /// Puts `window` in the [`SessionBook`] when it differs from the last
    /// entry recorded (or `force`), or a write failed since. False when
    /// nothing changed, the window keeps no session, or its final session
    /// is written.
    pub(super) fn record(&mut self, window: BookWindow, force: bool, cx: &mut App) -> bool {
        let Some(autosave) = self.autosave.as_ref() else {
            return false;
        };
        // The writer is shared: a closing window must not take the failure
        // another window has to make up for.
        if self.workspace.record.finished() {
            return false;
        }
        if autosave.writer.take_failed() {
            log::warn!("the session was not saved");
            if self.workspace.record.write_failed() {
                let toast = Toast::error("Kimbo can't save your tabs")
                    .detail(
                        "They may not come back after a restart. Check that the disk is not full.",
                    )
                    .sticky();
                notice::show(cx, toast);
            }
        }
        let ids: Vec<Vec<PaneId>> = window
            .panes
            .iter()
            .map(|tab| tab.iter().map(|(id, _)| *id).collect())
            .collect();
        if !self.workspace.record.changed(&window.entry, ids, force) {
            return false;
        }
        SessionBook::set_window(cx, window);
        true
    }

    /// Saves the session to `session.json` (through `DataPaths`) when it
    /// changed since the last save. The snapshot is taken here; the write runs
    /// on a background thread. Returns the write, or `None` when nothing
    /// changed, there is no tab, or no `Startup` global.
    pub(crate) fn autosave(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        let entry = self.book_window(cx)?;
        if !self.record(entry, false, cx) {
            return None;
        }
        SessionSaver::save_shape(cx)
    }

    /// Quit: puts the window as it is now in the [`SessionBook`] (the live
    /// folders of the last 2 s included). The app's Quit handler then
    /// saves the book once, scrollback included.
    pub(crate) fn save_session_blocking(&mut self, cx: &mut Context<Self>) {
        if let Some(entry) = self.book_window(cx) {
            self.record(entry, true, cx);
        }
    }

    /// The window is closing; the autosave stops so nothing written later
    /// replaces its final state. Only windows still
    /// open at quit stay in the session:
    /// - another session window stays open: the entry leaves the book and
    ///   `session.json` is rewritten without it, in the background (its
    ///   files go at that save's collection);
    /// - it is the last session window and the app keeps running (other
    ///   windows open): its entry and scrollback are saved in the
    ///   background, then frozen (names kept, panes let go);
    /// - it is the last window (the app quits next): the same save, but
    ///   waited for at most [`crate::session::book::QUIT_BUDGET`], as Quit.
    ///
    /// `window` `None` (no terminal) saves nothing.
    pub(super) fn save_final_session(
        &mut self,
        window: Option<BookWindow>,
        cx: &mut Context<Self>,
    ) {
        if self.autosave.is_none() {
            return;
        }
        let key = self.key.clone();
        let save = self.workspace.record.close(ClosingWindow {
            has_tabs: window.is_some(),
            other_session_window: SessionBook::has_other_live(cx, &key),
            last_window: cx.windows().len() <= 1,
        });
        if let (FinalSave::SaveAndWait | FinalSave::SaveInBackground, Some(window)) = (save, window)
        {
            self.record(window, true, cx);
        }
        match save {
            FinalSave::Nothing => {}
            FinalSave::Leave => {
                SessionBook::remove_window(cx, &key);
                if let Some(write) = SessionSaver::save_shape(cx) {
                    write.detach();
                }
            }
            FinalSave::SaveAndWait => {
                SessionSaver::save_scrollback(cx, SaveReason::Quit);
                SessionBook::freeze(cx, &key);
            }
            FinalSave::SaveInBackground => {
                let save = SessionSaver::save_scrollback(cx, SaveReason::WindowClosed);
                cx.spawn(async move |_, cx: &mut AsyncApp| {
                    if let Some(save) = save {
                        save.await;
                    }
                    cx.update(|cx| SessionBook::freeze(cx, &key));
                })
                .detach();
            }
        }
        self.workspace.record.finish();
    }

    /// [`KimboWindow::autosave`], not waited for.
    pub(crate) fn autosave_now(&mut self, cx: &mut Context<Self>) {
        if let Some(write) = self.autosave(cx) {
            write.detach();
        }
    }

    /// How many session writes ran so far (0 without a `Startup` global).
    pub fn session_writes_run(&self) -> u64 {
        self.autosave.as_ref().map_or(0, |a| a.writer.writes_run())
    }

    /// A session write is still running.
    pub fn saves_pending(&self) -> bool {
        self.autosave.as_ref().is_some_and(|a| a.writer.pending())
    }
}

/// Saves the session of every window that owns one, now (Quit). A window
/// gpui has out for a dispatch is skipped: it saved itself first.
pub(crate) fn save_all_sessions(cx: &mut App) {
    for window in cx.windows() {
        if let Some(window) = window.downcast::<KimboWindow>() {
            window
                .update(cx, |root, _, cx| root.save_session_blocking(cx))
                .ok();
        }
    }
}
