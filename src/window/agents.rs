//! Going to the pane whose agent wants the user, and how the palette's tab
//! list says what each tab does.

use std::time::Duration;

use gpui::{App, Context};
use kimbo_core::attention::next_pane;

use crate::chrome::tab_info::TabDot;
use crate::chrome::tab_row::dot_label;
use crate::host;
use crate::notice::{self, Toast};
use crate::palette::model::OpenTab;
use crate::panes::PaneId;
use crate::program_status::need_of;
use crate::KimboWindow;

const NOBODY_FOR: Duration = Duration::from_millis(2500);

impl KimboWindow {
    /// Brings the next pane that wants the user forward, in any window. It
    /// moves the focus and sends the pane nothing. Under an open dialog it
    /// does nothing.
    pub(crate) fn go_to_waiting_agent(&mut self, cx: &mut Context<Self>) {
        if !self.dialog_open() {
            let from =
                (!self.tabs.is_empty()).then(|| self.tabs.panes(self.tabs.active()).active());
            // The other windows and this one are read once this update ends.
            cx.defer(move |cx| go_from(from, cx));
        }
    }

    /// Tab `ix` as the palette lists it.
    pub(super) fn palette_tab(&self, ix: usize, cx: &App) -> OpenTab {
        let dot = self.tabs.dot(ix, cx);
        let status = (dot != TabDot::None && dot != TabDot::Idle).then(|| {
            let reason = self.tabs.dot_reason(ix, cx);
            reason.unwrap_or_else(|| dot_label(dot).to_owned())
        });
        OpenTab {
            id: self.tabs.id(ix),
            label: self.tabs.label(ix),
            status,
        }
    }
}

fn go_from(from: Option<PaneId>, cx: &mut App) {
    let panes: Vec<_> = host::panes(cx)
        .into_iter()
        .map(|pane| (pane.id, need_of(cx, pane.id, pane.unseen)))
        .collect();
    if let Some(pane) = next_pane(&panes, from) {
        host::focus_pane(cx, pane, true);
        return;
    }
    let toast = Toast::info("No agent is waiting for you").duration(NOBODY_FOR);
    notice::show(cx, toast);
}
