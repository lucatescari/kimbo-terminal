//! Continuing the Claude sessions that ran in panes before a restart.

use gpui::{Context, Window};
use kimbo_claude::SessionId;
use kimbo_core::session::ShapeNode;

use super::opening::BuiltTab;
use super::{forget_pane, Tabs, TabsHost};
use crate::claude::resume::resume_command;
use crate::look;
use crate::pane::PaneHandle;
use crate::panes::PaneId;
use crate::session::ansi::MAX_PANE_BYTES;
use crate::session::book::serialise_locked;
use crate::session::restore::{leaf_dir, replay_bytes};
use crate::term_view::spawn_pane_preloaded;

impl BuiltTab {
    /// Notes on each pane the Claude session its leaf of `shape` was saved
    /// with, unless the leaf's folder is gone.
    pub(super) fn note_sessions(&mut self, shape: &ShapeNode) {
        for (id, leaf) in self.ids.iter().zip(shape.leaves()) {
            let ShapeNode::Leaf { cwd, claude, .. } = leaf else {
                continue;
            };
            if let Some(slot) = self.tab.panes.slot_mut(*id) {
                slot.resume = claude
                    .as_deref()
                    .and_then(SessionId::parse)
                    .filter(|_| leaf_dir(cwd.as_deref(), None).is_some());
            }
        }
    }
}

impl Tabs {
    /// How many panes have a Claude session to continue.
    pub fn sessions_to_continue(&self) -> usize {
        self.tabs
            .iter()
            .flat_map(|tab| tab.panes.slots())
            .filter(|(_, slot)| slot.resume.is_some())
            .count()
    }

    /// The panes with a Claude session to continue whose shell waits at its
    /// prompt, in tab and pane order.
    pub fn resumable(&self, cx: &gpui::App) -> Vec<PaneId> {
        self.tabs
            .iter()
            .flat_map(|tab| tab.panes.ids().into_iter().map(move |id| (tab, id)))
            .filter(|(tab, id)| {
                tab.panes.slot(*id).is_some_and(|slot| {
                    let busy = slot.view.read(cx).pane().busy_probe().try_now();
                    slot.resume.is_some() && busy == Some(false)
                })
            })
            .map(|(_, id)| id)
            .collect()
    }

    /// The engine of pane `id`, to read its text from.
    pub(crate) fn pane_handle(&self, id: PaneId, cx: &gpui::App) -> Option<PaneHandle> {
        let slot = self.tabs[self.tab_of_pane(id)?].panes.slot(id)?;
        Some(slot.view.read(cx).pane().handle())
    }

    /// Continues the Claude session of pane `id`: a new shell that runs
    /// Claude first takes the pane's place, in the folder the pane started
    /// in, under `text` (what the pane showed, from [`pane_text`]). False
    /// when the pane has no session to continue any more.
    pub(crate) fn resume_claude<H: TabsHost>(
        &mut self,
        id: PaneId,
        text: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<bool> {
        if !self.resumable(cx).contains(&id) {
            return Ok(false);
        }
        let Some(ix) = self.tab_of_pane(id) else {
            return Ok(false);
        };
        let tab = &self.tabs[ix];
        let Some(slot) = tab.panes.slot(id) else {
            return Ok(false);
        };
        let Some(session) = slot.resume.clone() else {
            return Ok(false);
        };
        let tab_id = tab.id;
        let (cwd, grid) = {
            let pane = slot.view.read(cx).pane();
            (pane.start_cwd(), pane.engine().size())
        };
        let look = look::current(cx).clone();
        let (pane, font, shell) = spawn_pane_preloaded(
            window,
            &look,
            cx,
            cwd,
            Some(grid),
            replay_bytes(Some(text), "\r\n", None),
            Some(resume_command(&session)),
        )?;
        let shell = super::opening::shell_name(shell.as_deref());
        let slot = Self::make_slot(tab_id, id, pane, shell, &font, &look, window, cx);
        if ix != self.tabs.active() {
            slot.view.update(cx, |view, cx| view.set_visible(false, cx));
        }
        forget_pane(id, cx);
        let old = self.tabs[ix].panes.replace(id, slot);
        self.dim_unfocused(ix, cx);
        if ix == self.tabs.active() {
            self.focus_active(window, cx);
        }
        cx.notify();
        drop(old);
        Ok(true)
    }
}

/// What the pane behind `handle` shows, for [`Tabs::resume_claude`]. Reads
/// the whole scrollback: run it off the UI thread.
pub(crate) fn pane_text(handle: PaneHandle) -> Vec<u8> {
    serialise_locked(&handle, MAX_PANE_BYTES)
}
