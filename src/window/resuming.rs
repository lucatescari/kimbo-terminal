//! Offering to continue the Claude sessions that ran before a restart. None
//! starts by itself.

use std::time::Duration;

use gpui::{AsyncWindowContext, Context, WeakEntity, Window};

use crate::notice::Toast;
use crate::panes::PaneId;
use crate::KimboWindow;

/// Most sessions one click starts; the rest are offered again.
const MAX_AT_ONCE: usize = 8;
const OFFER_FOR: Duration = Duration::from_secs(20);

impl KimboWindow {
    /// Offers the sessions that can be continued in this window, if any.
    pub(super) fn offer_claude_sessions(&mut self, cx: &mut Context<Self>) {
        let count = self.tabs.sessions_to_continue();
        let message = match count {
            0 => return,
            1 => "A Claude session was running here".to_string(),
            n => format!("{n} Claude sessions were running here"),
        };
        let detail = if count == 1 {
            "Click to resume it."
        } else {
            "Click to resume them."
        };
        let this = cx.weak_entity();
        let toast = Toast::info(message)
            .detail(detail)
            .duration(OFFER_FOR)
            .on_click(move |window, cx| {
                this.update(cx, |this, cx| this.resume_all_claude(window, cx))
                    .ok();
            });
        self.show_toast(toast, cx);
    }

    /// Continues the Claude session of the focused pane.
    pub(crate) fn resume_claude_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = (!self.tabs.is_empty()).then(|| self.tabs.panes(self.tabs.active()).active());
        let panes = self.tabs.resumable(cx);
        match here.filter(|pane| panes.contains(pane)) {
            Some(pane) => self.resume_claude(vec![pane], window, cx),
            None => self.nothing_to_resume("No Claude session to resume in this pane", cx),
        }
    }

    /// Continues the window's Claude sessions, [`MAX_AT_ONCE`] at a time.
    pub(crate) fn resume_all_claude(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut panes = self.tabs.resumable_together(cx);
        if panes.is_empty() {
            self.nothing_to_resume("No Claude session to resume in this window", cx);
            return;
        }
        panes.truncate(MAX_AT_ONCE);
        self.resume_claude(panes, window, cx);
    }

    fn nothing_to_resume(&mut self, message: &'static str, cx: &mut Context<Self>) {
        self.show_toast(Toast::info(message), cx);
    }

    fn resume_claude(&mut self, panes: Vec<PaneId>, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<_> = panes
            .into_iter()
            .filter_map(|pane| self.tabs.pane_to_replace(pane, cx))
            .collect();
        let read = cx.background_executor().spawn(async move {
            panes
                .into_iter()
                .map(|pane| (pane.id, pane.text()))
                .collect::<Vec<_>>()
        });
        cx.spawn_in(
            window,
            async move |this: WeakEntity<Self>, cx: &mut AsyncWindowContext| {
                let texts = read.await;
                this.update_in(cx, |this, window, cx| this.start_claude(texts, window, cx))
                    .ok();
            },
        )
        .detach();
    }

    fn start_claude(
        &mut self,
        texts: Vec<(PaneId, Option<Vec<u8>>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let several = texts.len() > 1;
        for (pane, text) in texts {
            let Some(text) = text else {
                let toast = Toast::info("Something still runs in this pane")
                    .detail("Stop it first, then resume Claude.");
                self.show_toast(toast, cx);
                continue;
            };
            if let Err(error) = self.tabs.resume_claude(pane, text, window, cx) {
                log::warn!("could not continue a Claude session: {error:#}");
                let toast = Toast::error("Kimbo could not start Claude in a pane")
                    .detail("The pane is as it was. Close some tabs and try again.");
                self.show_toast(toast, cx);
                break;
            }
        }
        // The panes kept their ids: an open find bar and the saved
        // scrollback would go on with the old engines.
        self.after_focus_change(window, cx);
        if let Some(entry) = self.book_window(cx) {
            self.record(entry, true, cx);
        }
        if several {
            self.offer_claude_sessions(cx);
        }
    }
}
