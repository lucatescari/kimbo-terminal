//! Panes and splits. The layout rules (split, close, focus order, divider
//! drags) are plain data in `kimbo_core::panes`, with no gpui entity, so they are unit
//! testable. [`PaneGroup`] is one tab's panes: that tree, one
//! [`TerminalView`] (one shell) per leaf, and the focused leaf.

mod geometry;
pub(crate) mod render;

use std::collections::HashMap;
use std::path::PathBuf;

use std::time::Instant;

use gpui::{App, Entity, Subscription, Task};

use kimbo_claude::SessionId;

use crate::claude::monitor::ClaudeMonitor;
use crate::tabs::Badge;
use crate::term_view::TerminalView;

use kimbo_core::attention::Unseen;
use kimbo_core::saved_run::SavedRun;

pub use geometry::{dragged_ratio, predicted_grid};
pub use kimbo_core::panes::{Node, PaneId, PaneLayout, PaneTree, Split, SplitDirection, SplitId};

/// One pane of a [`PaneGroup`]: its view and what the head shows about it.
pub(crate) struct PaneSlot {
    pub(crate) view: Entity<TerminalView>,
    /// The basename of the program the pane started.
    pub(crate) shell: String,
    /// The shell's OS process id.
    pub(crate) pid: u32,
    /// The folder last reported with OSC 7. Any output can claim one, so it
    /// counts only while the OS has said none. Only the
    /// [`PaneGroup`] changes the two folders, which keeps the one the
    /// view's links start from in step.
    pub(crate) osc7: Option<PathBuf>,
    /// The shell process's folder as last read (when the pane opened, by
    /// the cwd poll, when its tab comes to the front).
    pub(crate) polled: Option<PathBuf>,
    /// What its head's badge dot shows; cleared when it takes the focus.
    pub(crate) badge: Option<Badge>,
    /// A command start came since the last end: an end without one (the
    /// precmd mark before each prompt) is no command.
    pub(crate) command_running: bool,
    /// What it raised and the user has not looked at.
    pub(crate) unseen: Unseen,
    /// The Claude session that ran here before a restart; none once a
    /// command or any Claude session runs here.
    pub(crate) resume: Option<SavedRun<SessionId>>,
    /// While a bell flashes it: when the flash ends, and the timer that
    /// ends it.
    pub(crate) flash: Option<(Instant, Task<()>)>,
    pub(crate) _events: Subscription,
}

impl PaneSlot {
    /// The folder its shell is in as far as known: the last one read, else
    /// the OSC 7 value.
    fn known_cwd(&self) -> Option<&PathBuf> {
        self.polled.as_ref().or(self.osc7.as_ref())
    }

    /// Reads the folder from the shell. Returns whether it changed.
    fn read_cwd(&mut self, cx: &App) -> bool {
        let cwd = self.view.read(cx).pane().cwd();
        let changed = cwd.is_some() && self.polled != cwd;
        if changed {
            self.polled = cwd;
        }
        changed
    }

    /// Tells the view the folder its relative link paths start from.
    fn push_link_cwd(&self, cx: &mut App) {
        let cwd = self.known_cwd().cloned();
        self.view.update(cx, |view, _| view.set_link_cwd(cwd));
    }
}

/// One tab's panes. Always at least one; the focused pane is one of them.
pub struct PaneGroup {
    layout: PaneLayout,
    panes: HashMap<PaneId, PaneSlot>,
}

impl PaneGroup {
    pub(crate) fn new(id: PaneId, slot: PaneSlot) -> Self {
        PaneGroup {
            layout: PaneLayout::new(PaneTree::new(id), id),
            panes: HashMap::from([(id, slot)]),
        }
    }

    /// A restored tab's panes: `tree` with a slot for each of its leaves,
    /// `active` focused (the first leaf when it is not one of them).
    pub(crate) fn restored(
        tree: PaneTree,
        panes: HashMap<PaneId, PaneSlot>,
        active: PaneId,
    ) -> Self {
        debug_assert!(tree.leaves().iter().all(|id| panes.contains_key(id)));
        PaneGroup {
            layout: PaneLayout::new(tree, active),
            panes,
        }
    }

    pub fn active(&self) -> PaneId {
        self.layout.active()
    }

    pub fn active_view(&self) -> &Entity<TerminalView> {
        &self.panes[&self.layout.active()].view
    }

    pub fn view(&self, id: PaneId) -> Option<&Entity<TerminalView>> {
        self.panes.get(&id).map(|slot| &slot.view)
    }

    pub fn ids(&self) -> Vec<PaneId> {
        self.layout.tree().leaves()
    }

    pub fn len(&self) -> usize {
        self.panes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.panes.is_empty()
    }

    pub fn tree(&self) -> &PaneTree {
        self.layout.tree()
    }

    pub(crate) fn set_ratio(&mut self, split: SplitId, ratio: f32) -> bool {
        self.layout.set_ratio(split, ratio)
    }

    /// The folder a pane opened from `id` starts in: the shell process's
    /// folder now, else the last one read, else the OSC 7 value. Each only
    /// while it is a folder that exists (one deleted since is skipped).
    pub fn cwd(&self, id: PaneId, cx: &App) -> Option<PathBuf> {
        let slot = self.panes.get(&id)?;
        let exists = |p: &PathBuf| p.is_dir();
        let now = slot.view.read(cx).pane().cwd();
        now.filter(exists)
            .or_else(|| slot.polled.clone().filter(exists))
            .or_else(|| slot.osc7.clone().filter(exists))
    }

    /// The tab's layout as the session saves it: each leaf with its
    /// shell's live folder (else the last one known) and the scrollback
    /// file `scrollback_for` names.
    pub fn shape(
        &self,
        scrollback_for: impl Fn(PaneId) -> Option<String>,
        cx: &App,
    ) -> crate::session::ShapeNode {
        self.layout
            .tree()
            .shape(|id| crate::session::ShapeNode::Leaf {
                cwd: self.panes.get(&id).and_then(|slot| {
                    slot.view
                        .read(cx)
                        .pane()
                        .cwd()
                        .or_else(|| self.known_cwd(id).cloned())
                        .map(|p| p.display().to_string())
                }),
                scrollback: scrollback_for(id),
                claude: ClaudeMonitor::session_of(cx, id)
                    .or_else(|| {
                        let saved = self.panes.get(&id)?.resume.as_ref()?;
                        saved.is_kept().then(|| saved.session().clone())
                    })
                    .map(|session| session.to_string()),
            })
    }

    /// The panes with a handle on each engine, in tree order.
    pub fn handles(&self, cx: &App) -> Vec<(PaneId, crate::pane::PaneHandle)> {
        self.layout
            .tree()
            .leaves()
            .into_iter()
            .filter_map(|id| {
                let slot = self.panes.get(&id)?;
                Some((id, slot.view.read(cx).pane().handle()))
            })
            .collect()
    }

    /// The folder the head and tab label show for `id` without asking the
    /// OS: the last one read, else the OSC 7 value.
    pub fn known_cwd(&self, id: PaneId) -> Option<&PathBuf> {
        self.panes.get(&id)?.known_cwd()
    }

    /// The output of pane `id` reported a folder. A shell does so when it
    /// changed folder, so its own is read again.
    pub(crate) fn set_osc7_cwd(&mut self, id: PaneId, path: PathBuf, cx: &mut App) {
        if let Some(slot) = self.panes.get_mut(&id) {
            slot.osc7 = Some(path);
            slot.read_cwd(cx);
            slot.push_link_cwd(cx);
        }
    }

    /// Reads every pane's folder from its shell. Returns whether any
    /// changed.
    pub(crate) fn read_cwds(&mut self, cx: &mut App) -> bool {
        let mut changed = false;
        for slot in self.panes.values_mut() {
            if slot.read_cwd(cx) {
                slot.push_link_cwd(cx);
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn slot(&self, id: PaneId) -> Option<&PaneSlot> {
        self.panes.get(&id)
    }

    pub(crate) fn slot_mut(&mut self, id: PaneId) -> Option<&mut PaneSlot> {
        self.panes.get_mut(&id)
    }

    pub(crate) fn slots(&self) -> impl Iterator<Item = (PaneId, &PaneSlot)> {
        self.panes.iter().map(|(id, slot)| (*id, slot))
    }

    pub(crate) fn slots_mut(&mut self) -> impl Iterator<Item = (PaneId, &mut PaneSlot)> {
        self.panes.iter_mut().map(|(id, slot)| (*id, slot))
    }

    /// Makes `id` the focused pane, which clears its badge. False
    /// (nothing changed) when `id` is not in the group.
    pub(crate) fn focus(&mut self, id: PaneId) -> bool {
        let Some(slot) = self.panes.get_mut(&id) else {
            return false;
        };
        slot.badge = None;
        self.layout.focus(id)
    }

    /// Sets pane `id`'s badge (`None` clears it). It goes with the pane.
    pub fn set_pane_badge(&mut self, id: PaneId, badge: Option<Badge>) {
        if let Some(slot) = self.panes.get_mut(&id) {
            slot.badge = badge;
        }
    }

    /// When pane `id`'s bell flash ends; `None` while it does not flash.
    pub fn flash_until(&self, id: PaneId) -> Option<Instant> {
        self.panes.get(&id)?.flash.as_ref().map(|(until, _)| *until)
    }

    pub fn pane_badge(&self, id: PaneId) -> Option<Badge> {
        self.panes.get(&id)?.badge
    }

    /// The pane after (or before) the focused one in tree order, wrapping;
    /// `None` with one pane.
    pub fn cycle(&self, forward: bool) -> Option<PaneId> {
        self.layout.cycle(forward)
    }

    /// Puts `slot` as `new` in the second half of `target`, split in
    /// `direction`, and focuses it. False (nothing changed) when `target`
    /// is not in the group.
    pub(crate) fn split(
        &mut self,
        target: PaneId,
        direction: SplitDirection,
        new: PaneId,
        split: SplitId,
        slot: PaneSlot,
    ) -> bool {
        if !self.layout.split(target, direction, new, split) {
            return false;
        }
        self.panes.insert(new, slot);
        true
    }

    /// Puts `slot` in the place of pane `id`'s and returns the old one,
    /// which the caller drops last. `None` (nothing changed) for an unknown
    /// pane.
    pub(crate) fn replace(&mut self, id: PaneId, slot: PaneSlot) -> Option<PaneSlot> {
        let old = self.panes.get_mut(&id)?;
        Some(std::mem::replace(old, slot))
    }

    /// Takes pane `id` out of the tree: its sibling takes its place, and
    /// when `id` was focused the first leaf of that sibling takes the
    /// focus. Returns the removed slot, which the caller drops last (that
    /// ends the pane's shell). `None` (nothing changed) for the last pane
    /// or an unknown one.
    pub(crate) fn remove(&mut self, id: PaneId) -> Option<PaneSlot> {
        if !self.layout.remove(id) {
            return None;
        }
        self.panes.remove(&id)
    }
}
