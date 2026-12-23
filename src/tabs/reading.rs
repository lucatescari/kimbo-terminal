//! The file a tab shows beside its panes.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, Focusable, Subscription, Window};
use kimbo_core::reading::{self, Stop, Target};
use kimbo_core::showing::Open;

use super::{Tab, Tabs, TabsHost};
use crate::panes::PaneId;
use crate::reader::{ReaderEvent, ReaderView, Wanted};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenedBy {
    User,
    /// `kimbo show`.
    Program,
}

pub(super) struct Reader {
    view: Entity<ReaderView>,
    /// The file a program opened. A link the user follows leads away from
    /// it, and that file is the user's.
    shown: Option<PathBuf>,
    /// It has the tab's keys, not the focused pane.
    in_use: bool,
    _events: Subscription,
}

impl Tab {
    /// What has the keys while the tab is in front.
    pub(super) fn stop(&self) -> Stop {
        match &self.reader {
            Some(reader) if reader.in_use => Stop::Reader,
            _ => Stop::Pane(self.panes.active()),
        }
    }

    /// Makes `pane` the focused one, which also takes the keys from the
    /// reader. False when it is not in the tab.
    pub(super) fn focus(&mut self, pane: PaneId) -> bool {
        if !self.panes.focus(pane) {
            return false;
        }
        if let Some(reader) = &mut self.reader {
            reader.in_use = false;
        }
        true
    }

    /// What ⌘ and an arrow go to.
    pub(super) fn next_stop(&self, forward: bool) -> Option<Stop> {
        if self.reader.is_some() {
            reading::cycle(self.panes.tree(), self.stop(), forward)
        } else {
            self.panes.cycle(forward).map(Stop::Pane)
        }
    }
}

impl Tabs {
    /// What has the keys in tab `ix`: a pane or the reader.
    pub fn stop(&self, ix: usize) -> Stop {
        self.tabs[ix].stop()
    }

    /// Gives the keys to the reader of the tab in front. Its find bar
    /// keeps them when it has them.
    pub(crate) fn focus_reader<H: TabsHost>(&mut self, window: &mut Window, cx: &mut Context<H>) {
        let ix = self.active();
        let Some(reader) = self.tabs.front_mut().and_then(|tab| tab.reader.as_mut()) else {
            return;
        };
        reader.in_use = true;
        let view = reader.view.clone();
        self.dim_unfocused(ix, cx);
        if !view.read(cx).has_keys(window, cx) {
            window.focus(&view.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// The handle of what has the keys in the tab in front.
    pub(crate) fn front_focus(&self, cx: &App) -> Option<FocusHandle> {
        let tab = self.tabs.front()?;
        Some(match &tab.reader {
            Some(reader) if reader.in_use => reader.view.focus_handle(cx),
            _ => tab.panes.active_view().read(cx).focus_handle().clone(),
        })
    }

    /// The reader of the tab in front.
    pub fn reader(&self) -> Option<&Entity<ReaderView>> {
        if self.tabs.is_empty() {
            return None;
        }
        self.tabs[self.active()].reader.as_ref().map(|r| &r.view)
    }

    /// Hands `f` the file tab `ix` shows.
    pub(crate) fn with_open_file<R>(
        &self,
        ix: usize,
        cx: &App,
        f: impl FnOnce(Option<Open>) -> R,
    ) -> R {
        f(self.tabs[ix].reader.as_ref().map(|reader| {
            let path = reader.view.read(cx).path();
            Open {
                path,
                by_program: reader.shown.as_deref() == Some(path),
                has_keys: reader.in_use,
            }
        }))
    }

    /// Shows `file` in tab `ix`, in place of the file it shows. `on_event`
    /// hears what the reader asks for.
    pub(crate) fn read<H: TabsHost>(
        &mut self,
        ix: usize,
        file: Target,
        by: OpenedBy,
        on_event: impl Fn(&mut H, &Entity<ReaderView>, &ReaderEvent, &mut Context<H>) + 'static,
        cx: &mut Context<H>,
    ) {
        let front = ix == self.active();
        let wanted = file.line.map(Wanted::Line);
        let shown = (by == OpenedBy::Program).then(|| file.path.clone());
        let tab = &mut self.tabs[ix];
        if let Some(reader) = &mut tab.reader {
            reader.shown = shown;
            reader
                .view
                .update(cx, |view, cx| view.open(file.path, wanted, cx));
        } else {
            let view = cx.new(|cx| ReaderView::new(file.path, wanted, cx));
            let events = cx.subscribe(&view, move |host, view, event, cx| {
                on_event(host, &view, event, cx)
            });
            tab.reader = Some(Reader {
                view,
                shown,
                in_use: false,
                _events: events,
            });
        }
        self.show_reader(ix, front, cx);
        cx.notify();
    }

    /// Closes the reader `view`, whichever tab it is in.
    pub(crate) fn close_reader(&mut self, view: &Entity<ReaderView>, cx: &mut App) {
        for ix in 0..self.tabs.len() {
            let reader = &mut self.tabs[ix].reader;
            if reader.as_ref().is_some_and(|r| r.view == *view) {
                *reader = None;
                self.dim_unfocused(ix, cx);
            }
        }
    }

    pub(super) fn show_reader(&self, ix: usize, visible: bool, cx: &mut App) {
        if let Some(reader) = &self.tabs[ix].reader {
            reader
                .view
                .update(cx, |view, cx| view.set_visible(visible, cx));
        }
    }
}
