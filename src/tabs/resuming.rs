//! Continuing the Claude sessions that ran in panes before a restart.

use gpui::{Context, Window};
use kimbo_claude::SessionId;
use kimbo_core::saved_run::SavedRun;
use kimbo_core::session::ShapeNode;

use super::opening::BuiltTab;
use super::{forget_pane, Tabs, TabsHost};
use crate::claude::monitor::ClaudeMonitor;
use crate::claude::probe::child_started_since;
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
    /// with ([`saved_session`]), unless it started already.
    pub(super) fn note_sessions(&mut self, shape: &ShapeNode) {
        for (id, leaf) in self.ids.iter().zip(shape.leaves()) {
            if let Some(slot) = self.tab.panes.slot_mut(*id).filter(|s| s.resume.is_none()) {
                slot.resume = saved_session(leaf).map(SavedRun::offered);
            }
        }
    }
}

/// The Claude session `leaf` was saved with, unless the leaf's folder is
/// gone.
pub(super) fn saved_session(leaf: &ShapeNode) -> Option<SessionId> {
    let ShapeNode::Leaf { cwd, claude, .. } = leaf else {
        return None;
    };
    leaf_dir(cwd.as_deref(), None)?;
    SessionId::parse(claude.as_deref()?)
}

impl Tabs {
    /// Lets go of the saved session of each pane that runs one now, be it
    /// the same or another.
    pub(crate) fn note_claude_sessions(&mut self, cx: &gpui::App) {
        for (id, slot) in self.tabs.iter_mut().flat_map(|tab| tab.panes.slots_mut()) {
            if slot.resume.is_some() && ClaudeMonitor::session_of(cx, id).is_some() {
                slot.resume = None;
            }
        }
    }

    /// How many panes have a Claude session to offer.
    pub fn sessions_to_continue(&self) -> usize {
        self.tabs
            .iter()
            .flat_map(|tab| tab.panes.slots())
            .filter(|(_, slot)| slot.resume.as_ref().is_some_and(SavedRun::is_offered))
            .count()
    }

    /// The [`Self::resumable`] panes to continue together: not one the user
    /// went on in.
    pub(crate) fn resumable_together(&self, cx: &gpui::App) -> Vec<PaneId> {
        let mut panes = self.resumable(cx);
        panes.retain(|id| self.saved_run(*id).is_some_and(SavedRun::is_kept));
        panes
    }

    fn saved_run(&self, id: PaneId) -> Option<&SavedRun<SessionId>> {
        let slot = self.tabs[self.tab_of_pane(id)?].panes.slot(id)?;
        slot.resume.as_ref()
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

    /// What to look at in pane `id` before its shell is replaced.
    pub(crate) fn pane_to_replace(&self, id: PaneId, cx: &gpui::App) -> Option<PaneToReplace> {
        let slot = self.tabs[self.tab_of_pane(id)?].panes.slot(id)?;
        Some(PaneToReplace {
            id,
            handle: slot.view.read(cx).pane().handle(),
            shell: slot.pid,
            used_since: slot.resume.as_ref()?.used_since(),
        })
    }

    /// Continues the Claude session of pane `id`: a new shell that runs
    /// Claude first takes the pane's place, in the folder the pane started
    /// in, under `text` (what the pane showed). False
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
        let Some(saved) = slot.resume.clone() else {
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
            Some(resume_command(saved.session())),
        )?;
        let shell = super::opening::shell_name(shell.as_deref());
        let mut slot = Self::make_slot(tab_id, id, pane, shell, &font, &look, window, cx);
        slot.resume = Some(saved.started());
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

/// A pane whose shell [`Tabs::resume_claude`] is to replace.
pub(crate) struct PaneToReplace {
    pub(crate) id: PaneId,
    handle: PaneHandle,
    shell: u32,
    used_since: Option<u64>,
}

impl PaneToReplace {
    /// What the pane shows, or `None` when something the user started runs
    /// on in it, which would end with its shell. Asks the system and reads
    /// the whole scrollback: run it off the UI thread.
    pub(crate) fn text(&self) -> Option<Vec<u8>> {
        let runs_on = |since| child_started_since(self.shell, since);
        (!self.used_since.is_some_and(runs_on))
            .then(|| serialise_locked(&self.handle, MAX_PANE_BYTES))
    }
}
