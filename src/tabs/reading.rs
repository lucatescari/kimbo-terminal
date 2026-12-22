//! The Markdown file a tab shows beside its panes.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{App, Context, Entity, Subscription};

use super::{Tabs, TabsHost};
use crate::reader::{ReaderEvent, ReaderView};

pub(super) struct Reader {
    view: Entity<ReaderView>,
    _events: Subscription,
}

impl Tabs {
    /// The reader of the tab in front.
    pub fn reader(&self) -> Option<&Entity<ReaderView>> {
        if self.tabs.is_empty() {
            return None;
        }
        self.tabs[self.active()].reader.as_ref().map(|r| &r.view)
    }

    /// Shows `path` in tab `ix`, in place of the file it shows. `on_event`
    /// hears what the reader asks for.
    pub(crate) fn read<H: TabsHost>(
        &mut self,
        ix: usize,
        path: PathBuf,
        on_event: impl Fn(&mut H, &Entity<ReaderView>, &ReaderEvent, &mut Context<H>) + 'static,
        cx: &mut Context<H>,
    ) {
        let front = ix == self.active();
        let tab = &mut self.tabs[ix];
        if let Some(reader) = &tab.reader {
            reader.view.update(cx, |view, cx| view.open(path, None, cx));
        } else {
            let view = cx.new(|cx| ReaderView::new(path, cx));
            let events = cx.subscribe(&view, move |host, view, event, cx| {
                on_event(host, &view, event, cx)
            });
            tab.reader = Some(Reader {
                view,
                _events: events,
            });
        }
        self.show_reader(ix, front, cx);
        cx.notify();
    }

    /// Closes the reader `view`, whichever tab it is in.
    pub(crate) fn close_reader(&mut self, view: &Entity<ReaderView>) {
        for ix in 0..self.tabs.len() {
            let reader = &mut self.tabs[ix].reader;
            if reader.as_ref().is_some_and(|r| r.view == *view) {
                *reader = None;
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
