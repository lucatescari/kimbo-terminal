//! The tabs of a window, and hibernation tier 1 for the hidden ones.
//!
//! [`Tabs`] belongs to its [`TabsHost`], the window: each tab is a [`PaneGroup`]
//! (split panes, one [`TerminalView`] and one shell each, and the focused
//! pane, which each tab remembers), and only the tab in front is drawn.
//! The window renders the active tab's panes under the tab row
//! ([`crate::chrome::tab_row`], [`crate::panes::render`]), which read the
//! labels, activity and hover state kept here.
//!
//! Hibernation tier 1, what keeps memory low with many tabs:
//!
//! - A tab that goes behind another calls the engine's
//!   `set_visible(false)`, and its view drops its shaped rows and its copy
//!   of the grid at once ([`TerminalView::set_visible`]).
//! - Once it has been hidden for [`HIBERNATE_HIDDEN_FOR`] and has had no
//!   output for [`HIBERNATE_IDLE_FOR`], it calls the engine's
//!   `hibernate()`, which compresses its cold history.
//! - Its shell keeps running: output is still fed while hidden, and each
//!   output re-arms the idle timer, so a busy tab is hibernated 2 s after
//!   it goes quiet (and again after each later burst).
//! - The tab in front has its history compressed too, after the same
//!   [`HIBERNATE_IDLE_FOR`] without output. A tab that is never quiet has it
//!   every [`COMPRESS_BUSY_AFTER`]. Only pages that became history since
//!   the last time cost anything, and scrolling back reads them as before.
//! - Coming to the front calls `set_visible(true)` and draws from scratch.
//!
//! Hibernation covers every pane of a hidden tab.
//!
//! Events: the view is the only consumer of its pane's events (see
//! `term_view`); the tab handles what it re-emits, knowing which pane sent
//! it. The latest title from any of its panes labels the tab (else the
//! basename of the focused pane's cwd, else
//! the shell's name; a title's activity glyph is stripped by
//! [`classify_title`]), an OSC 7 folder is kept for its pane, a bell in a
//! pane flashes and may beep ([`crate::bell`]) and, unless the user was
//! looking at that pane, gives its tab [`Badge::Bell`] (a dot in the tab
//! row, see [`Tabs::dot`]) until it is selected, an OSC 52 clipboard
//! write goes to the system clipboard (reads are answered empty by the engine), a
//! notification is shown ([`crate::program_notice`]). A shell that exited leaves its pane open with
//! "[Process exited]" under its output (the view writes it); the pane
//! closes only when the user closes it.
//!
//! Each pane's working folder is read from its shell when the pane opens
//! and whenever its tab comes to the front, and the window's cwd poll reads
//! the panes of the tab in front every [`CWD_POLL`] (hidden tabs are not
//! read); the folder labels the tab and fills the pane heads and status
//! bar ([`PaneInfo`]).
//!
//! The timers run on gpui's executor clock, which tests advance.

mod events;
mod hibernation;
mod labels;
mod opening;
mod reading;
mod resuming;

use std::path::PathBuf;
use std::time::Duration;

use crate::claude::monitor::ClaudeMonitor;
use crate::panes::{PaneGroup, PaneId, SplitId};
use crate::term_view::{TerminalEvent, TerminalView};
use gpui::{App, AsyncApp, Context, Entity, Task, WeakEntity, Window};

pub use crate::chrome::tab_info::{tab_dot, PaneInfo, TabDot, TabInfo};
pub use crate::host::Badge;
use hibernation::Rest;
pub use hibernation::COMPRESS_BUSY_AFTER;
pub use hibernation::HIBERNATE_HIDDEN_FOR;
pub use hibernation::HIBERNATE_IDLE_FOR;
pub use labels::DOT_REASON_MAX;
pub(crate) use reading::OpenedBy;

/// How often the working folder of the tab in front is read from its
/// shell.
pub const CWD_POLL: Duration = Duration::from_secs(2);

use kimbo_core::reading::Stop;
use kimbo_core::tab_list::{HasTabId, TabList};
pub use kimbo_core::workspace::TabId;

struct Tab {
    id: TabId,
    panes: PaneGroup,
    /// The latest title any of its panes' programs set (OSC 0, 2); `None`
    /// until then or once cleared.
    title: Option<String>,
    /// The folder the tab was opened in (`None`: the launch's default).
    opened_in: Option<PathBuf>,
    /// The name the user gave the tab (rename,
    /// [`crate::chrome::tab_rename`]); it wins over every other label.
    /// Carried through sessions and closed-tab reopen.
    user_name: Option<String>,
    /// A fixed title that wins over the programs' titles. Carried through
    /// sessions.
    title_override: Option<String>,
    /// The most urgent thing that happened since the tab was last
    /// selected ([`Tabs::set_badge`]).
    badge: Option<Badge>,
    /// The panes whose bell gave the tab [`Badge::Bell`] since it was
    /// last selected ([`Tabs::note_watched`]).
    bell_panes: Vec<PaneId>,
    rest: Rest,
    /// The Markdown file open beside its panes.
    reader: Option<reading::Reader>,
    /// Wall time of the last `hibernate()` call, which runs on the UI
    /// thread holding the engine lock (the bench harness reports it).
    hibernate_took: Option<Duration>,
}

impl HasTabId for Tab {
    fn tab_id(&self) -> TabId {
        self.id
    }
}

/// A tab a user close took off the row ([`Tabs::take_tab`]): what reopening
/// it needs, and the tab itself, whose panes (and shells) live until it is
/// dropped.
pub struct TakenTab {
    tab: Tab,
    /// Its split tree, each leaf's folder filled in, scrollback `None`.
    pub shape: crate::session::ShapeNode,
    pub name: Option<String>,
    pub user_name: Option<String>,
    pub title_override: Option<String>,
    pub index: usize,
    pub focused_leaf: usize,
    /// Each pane in leaf order, to capture.
    pub sources: Vec<crate::session::closed::CaptureSource>,
}

impl TakenTab {
    pub fn len(&self) -> usize {
        self.tab.panes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tab.panes.is_empty()
    }
}

/// The view that owns [`Tabs`] and is told what happens in its panes.
pub trait TabsHost: Sized + 'static {
    fn tabs_mut(&mut self) -> &mut Tabs;

    /// Pane `pane`, drawn by `view`, reported `event`, which the tabs have
    /// handled already.
    fn on_pane_event(
        &mut self,
        pane: PaneId,
        view: &Entity<TerminalView>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    );
}

/// The tabs of one window. Always at least one while the window is open,
/// unless the first shell could not start.
pub struct Tabs {
    tabs: TabList<Tab>,
    /// The label of a tab whose program set no title and whose cwd is
    /// not known.
    shell_name: String,
    /// The tab under the pointer in the tab row.
    hovered: Option<TabId>,
}

impl Default for Tabs {
    fn default() -> Self {
        Self::new()
    }
}

impl Tabs {
    pub fn new() -> Self {
        Tabs {
            tabs: TabList::default(),
            shell_name: String::from("shell"),
            hovered: None,
        }
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active(&self) -> usize {
        self.tabs.active()
    }

    /// The focused pane's view of tab `ix`. Panics when there is no such
    /// tab.
    pub fn view(&self, ix: usize) -> &Entity<TerminalView> {
        self.tabs[ix].panes.active_view()
    }

    /// The focused pane's view of the tab in front.
    pub fn active_view(&self) -> Option<&Entity<TerminalView>> {
        self.tabs.front().map(|tab| tab.panes.active_view())
    }

    /// The panes of tab `ix`. Panics when there is no such tab.
    pub fn panes(&self, ix: usize) -> &PaneGroup {
        &self.tabs[ix].panes
    }

    /// The panes of tab `ix`, to change. Panics when there is no such
    /// tab.
    pub(crate) fn panes_mut(&mut self, ix: usize) -> &mut PaneGroup {
        &mut self.tabs[ix].panes
    }

    /// Tab `ix` as the session saves it (scrollback names left out: the
    /// session book fills them in), and a handle on each pane's engine in
    /// leaf order.
    pub fn session_tab(
        &self,
        ix: usize,
        cx: &gpui::App,
    ) -> (
        crate::session::TabEntry,
        Vec<(PaneId, crate::pane::PaneHandle)>,
    ) {
        let tab = &self.tabs[ix];
        let mut tree = tab.panes.shape(|_| None, cx);
        if let Some(dir) = &tab.opened_in {
            tree.fill_missing_cwd(&dir.display().to_string());
        }
        let ids = tab.panes.ids();
        let focused_leaf = ids
            .iter()
            .position(|id| *id == tab.panes.active())
            .unwrap_or(0);
        (
            crate::session::TabEntry {
                name: Some(self.auto_label(ix)),
                user_name: tab.user_name.clone(),
                title_override: tab.title_override.clone(),
                focused_leaf,
                tree,
            },
            tab.panes.handles(cx),
        )
    }

    /// The tabs' ids, in order.
    pub fn ids(&self) -> Vec<TabId> {
        self.tabs.iter().map(|tab| tab.id).collect()
    }

    /// Reads the working folder of every pane of the tab in front from its
    /// shell and stores it. Hidden tabs are not read. Returns whether any
    /// changed.
    pub(crate) fn poll_cwd(&mut self, cx: &mut App) -> bool {
        let Some(tab) = self.tabs.front_mut() else {
            return false;
        };
        tab.panes.read_cwds(cx)
    }

    /// The window's cwd poll: every [`CWD_POLL`] on the executor's clock,
    /// [`Self::poll_cwd`], redrawing only on a change. Ends with the
    /// window.
    pub(crate) fn start_cwd_poll<H: TabsHost>(cx: &mut Context<H>) -> Task<()> {
        cx.spawn(async move |this: WeakEntity<H>, cx: &mut AsyncApp| loop {
            cx.background_executor().timer(CWD_POLL).await;
            let polled = this.update(cx, |this, cx| {
                if this.tabs_mut().poll_cwd(cx) {
                    cx.notify();
                }
            });
            if polled.is_err() {
                break;
            }
        })
    }

    /// The window is going away with every pane still in it: the Claude
    /// watchers let go of them.
    pub(crate) fn forget_panes(&self, cx: &mut App) {
        for pane in self.tabs.iter().flat_map(|tab| tab.panes.ids()) {
            forget_pane(pane, cx);
        }
    }

    /// Notes whether pane `pane` runs a command; returns what it was. The
    /// pane holds it, so it goes when the pane does.
    pub(crate) fn set_command_running(&mut self, pane: PaneId, running: bool) -> bool {
        self.tabs
            .iter_mut()
            .find_map(|tab| tab.panes.slot_mut(pane))
            .is_some_and(|slot| {
                if running {
                    slot.resume = None;
                }
                std::mem::replace(&mut slot.command_running, running)
            })
    }

    /// Whether the pointer is over tab `ix` in the tab row.
    pub fn is_hovered(&self, ix: usize) -> bool {
        self.tabs
            .get(ix)
            .is_some_and(|tab| self.hovered == Some(tab.id))
    }

    /// The pointer entered (`true`) or left tab `ix` in the tab row.
    pub(crate) fn set_hovered(&mut self, ix: usize, hovered: bool) -> bool {
        let Some(id) = self.tabs.get(ix).map(|tab| tab.id) else {
            return false;
        };
        let before = self.hovered;
        if hovered {
            self.hovered = Some(id);
        } else if self.hovered == Some(id) {
            self.hovered = None;
        }
        before != self.hovered
    }

    /// No tab is hovered (the window lost focus).
    pub(crate) fn clear_hover(&mut self) {
        self.hovered = None;
    }

    /// The tab holding pane `pane`.
    pub fn tab_of_pane(&self, pane: PaneId) -> Option<usize> {
        self.tabs.iter().position(|t| t.panes.slot(pane).is_some())
    }

    /// Focuses pane `pane` of the tab in front: it takes the keys, its
    /// head the dot, and the title and status bar follow it. Writes
    /// nothing to any pane. An unknown pane does nothing.
    pub fn focus_pane<H: TabsHost>(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        let Some(tab) = self.tabs.front_mut() else {
            return;
        };
        if !tab.focus(pane) {
            return;
        }
        self.note_watched(window.is_window_active());
        self.dim_unfocused(self.tabs.active(), cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Files dropped on pane `pane` of the tab in front: their quoted
    /// paths ([`crate::file_drop::join_paths_for_paste`]) are pasted into
    /// it (bracketed when its program asked; a refused paste rings the
    /// bell), and it takes focus. An unknown pane, or no path, does
    /// nothing.
    pub fn drop_paths<H: TabsHost>(
        &mut self,
        pane: PaneId,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        if paths.is_empty() {
            return;
        }
        let Some(view) = self
            .tabs
            .front()
            .and_then(|tab| tab.panes.view(pane))
            .cloned()
        else {
            return;
        };
        let text = crate::file_drop::join_paths_for_paste(paths);
        if !view.update(cx, |view, cx| view.paste(&text, cx)) {
            window.play_system_bell();
        }
        self.focus_pane(pane, window, cx);
    }

    /// Sets the ratio of split `split` of the tab in front (a divider
    /// drag). Each pane then fits its own grid to its new bounds. False,
    /// with nothing changed, when that tab has no such split.
    pub fn set_split_ratio<H: TabsHost>(
        &mut self,
        split: SplitId,
        ratio: f32,
        cx: &mut Context<H>,
    ) -> bool {
        let Some(tab) = self.tabs.front_mut() else {
            return false;
        };
        let same = tab.panes.tree().split_by_id(split).map(|s| s.ratio) == Some(ratio);
        if same {
            return true;
        }
        if !tab.panes.set_ratio(split, ratio) {
            return false;
        }
        cx.notify();
        true
    }

    /// Focuses the next (`forward`) or previous pane of the tab in front
    /// in tree order, then its reader, wrapping, for every ⌘ arrow: ⌘↓ and
    /// ⌘→ forward, ⌘↑ and ⌘← back. One pane and no reader: nothing.
    pub fn focus_cycle<H: TabsHost>(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        let next = self.tabs.front().and_then(|tab| tab.next_stop(forward));
        match next {
            Some(Stop::Pane(pane)) => self.focus_pane(pane, window, cx),
            Some(Stop::Reader) => self.focus_reader(window, cx),
            None => {}
        }
    }

    /// Closes pane `pane` of tab `tab` in a split: the tree and the focus
    /// change first, its sibling takes its place and, when it was focused,
    /// the first leaf of that sibling takes the focus (and the keys, when
    /// the tab is in front). Its view is dropped last, which ends its
    /// shell's process tree, so a slow teardown cannot leave a half closed
    /// pane.
    ///
    /// Returns true, with nothing changed, when `pane` is its tab's last
    /// pane: closing it closes the tab, which the caller does through
    /// `KimboWindow::close_tab` (that route saves the session before the
    /// last tab closes the window). Nothing happens for an unknown tab or
    /// pane. `KimboWindow::request_close_pane` is the route for ⌘W.
    pub fn close_pane<H: TabsHost>(
        &mut self,
        tab: usize,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> bool {
        let Some(group) = self.tabs.get_mut(tab).map(|t| &mut t.panes) else {
            return false;
        };
        if group.slot(pane).is_none() {
            return false;
        }
        if group.len() == 1 {
            return true;
        }
        let was_focused = group.active() == pane;
        let Some(slot) = group.remove(pane) else {
            return false;
        };
        self.dim_unfocused(tab, cx);
        if was_focused && tab == self.tabs.active() {
            self.focus_active(window, cx);
        }
        forget_pane(pane, cx);
        cx.notify();
        drop(slot);
        false
    }

    /// Takes tab `ix` off the row (not the last one: `None`), with what
    /// reopening it needs. The tab after it (or before, at the end) comes
    /// to front when it was in front. Its panes live until the
    /// [`TakenTab`] is dropped.
    pub fn take_tab<H: TabsHost>(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> Option<TakenTab> {
        if !self.tabs.can_take(ix) {
            return None;
        }
        let (entry, _) = self.session_tab(ix, cx);
        let (tab, was_front) = self.tabs.take(ix)?;
        // Its panes are gone for the Claude watchers (a reopen makes new
        // ones).
        for pane in tab.panes.ids() {
            forget_pane(pane, cx);
        }
        if self.hovered == Some(tab.id) {
            self.hovered = None;
        }
        if was_front {
            self.show(self.tabs.active(), cx);
        }
        self.focus_active(window, cx);
        cx.notify();
        // The folders the tree saved (the tab's own folder where a pane's
        // is not known), in leaf order as the panes are.
        let cwds: Vec<Option<PathBuf>> = entry
            .tree
            .leaves()
            .into_iter()
            .map(|leaf| match leaf {
                crate::session::ShapeNode::Leaf { cwd, .. } => cwd.as_ref().map(PathBuf::from),
                _ => None,
            })
            .collect();
        let sources = tab
            .panes
            .tree()
            .leaves()
            .into_iter()
            .zip(cwds)
            .filter_map(|(id, cwd)| {
                let pane = tab.panes.slot(id)?.view.read(cx).pane();
                Some(crate::session::closed::CaptureSource {
                    handle: pane.handle(),
                    pid: pane.pid(),
                    cwd,
                })
            })
            .collect();
        Some(TakenTab {
            tab,
            shape: entry.tree,
            name: entry.name,
            user_name: entry.user_name,
            title_override: entry.title_override,
            index: ix,
            focused_leaf: entry.focused_leaf,
            sources,
        })
    }

    /// Brings tab `ix` to the front and hides the one that was there.
    pub fn activate<H: TabsHost>(&mut self, ix: usize, window: &mut Window, cx: &mut Context<H>) {
        if ix >= self.tabs.len() {
            return;
        }
        if let Some(old) = self.tabs.activate(ix) {
            self.hide(old, cx);
        }
        self.show(ix, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The tab after the one in front, wrapping.
    pub fn activate_next<H: TabsHost>(&mut self, window: &mut Window, cx: &mut Context<H>) {
        if let Some(ix) = self.tabs.neighbour(true) {
            self.activate(ix, window, cx);
        }
    }

    /// The tab before the one in front, wrapping.
    pub fn activate_prev<H: TabsHost>(&mut self, window: &mut Window, cx: &mut Context<H>) {
        if let Some(ix) = self.tabs.neighbour(false) {
            self.activate(ix, window, cx);
        }
    }

    /// Applies `f` to every pane's view (theme and opacity changes reach
    /// hidden tabs too).
    pub fn for_each_view(
        &self,
        cx: &mut App,
        mut f: impl FnMut(&mut TerminalView, &mut Context<TerminalView>),
    ) {
        for tab in &self.tabs {
            for (_, slot) in tab.panes.slots() {
                slot.view.update(cx, |view, cx| f(view, cx));
            }
        }
    }

    /// Moves tab `from` to index `to` (the others close up). The tab in
    /// front stays in front wherever it ends up, and every tab keeps its
    /// [`TabId`]. False when nothing moved.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        self.tabs.move_tab(from, to)
    }

    /// Tab `ix`'s identity. Panics when there is no such tab.
    pub fn id(&self, ix: usize) -> TabId {
        self.tabs[ix].id
    }

    /// Where tab `id` is now (`None` once it closed).
    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.index_of(id)
    }

    /// Makes `pane` the focused one of tab `ix`, for when the tab comes to
    /// the front: its old focused pane is then not taken as looked at.
    pub(crate) fn focus_ahead(&mut self, ix: usize, pane: PaneId, cx: &mut App) {
        if self.tabs[ix].focus(pane) {
            self.dim_unfocused(ix, cx);
        }
    }

    /// Draws every pane of tab `ix` but the one with the keys dimmed (see
    /// [`TerminalView::set_dimmed`]). Called whenever that changes, so
    /// rendering never has to change a view.
    fn dim_unfocused(&self, ix: usize, cx: &mut App) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        let stop = tab.stop();
        for id in tab.panes.ids() {
            if let Some(view) = tab.panes.view(id) {
                view.update(cx, |view, cx| view.set_dimmed(stop != Stop::Pane(id), cx));
            }
        }
    }

    fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.front_focus(cx) {
            window.focus(&focus, cx);
        }
    }
}

/// Pane `pane` is gone: the Claude watchers let go of it.
fn forget_pane(pane: PaneId, cx: &mut App) {
    ClaudeMonitor::forget_pane(cx, pane);
    crate::program_status::forget_pane(cx, pane);
    crate::claude::lineage::forget(cx, pane);
}

#[cfg(test)]
mod tests {
    use crate::{open_main_window, TerminalLaunch};
    use gpui::{TestAppContext, VisualTestContext};
    use std::path::PathBuf;

    /// F12: the label is the program's title, else the basename of the
    /// cwd (read when the tab opens, then by the poll),
    /// else the shell's name.
    #[gpui::test]
    async fn label_prefers_title_then_cwd_basename_then_shell(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let home =
            std::env::temp_dir().join(format!("kimbo-unit-tabs-label-{}", std::process::id()));
        cx.update(|cx| {
            crate::init(cx);
            cx.set_global(TerminalLaunch::isolated_sh(home.clone()));
        });
        let handle = cx
            .update(open_main_window)
            .await
            .expect("main window opens");
        let mut vcx = VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();

        let label = |vcx: &mut VisualTestContext| {
            handle
                .update(vcx, |root, _, _| root.tabs().label(0))
                .expect("window open")
        };
        // The cwd is read when the tab opens: the shell's launch folder,
        // this test process's own (no launch folder is set).
        let launch_folder = std::env::current_dir().unwrap();
        let launch_name = launch_folder.file_name().unwrap().to_string_lossy();
        assert_eq!(label(&mut vcx), launch_name, "the launch folder, at once");

        let set_folder = |vcx: &mut VisualTestContext, folder: Option<&str>| {
            handle
                .update(vcx, |root, _, _| {
                    let panes = &mut root.tabs_mut().tabs[0].panes;
                    let focused = panes.active();
                    panes.slot_mut(focused).unwrap().polled = folder.map(PathBuf::from);
                })
                .unwrap()
        };
        set_folder(&mut vcx, None);
        assert_eq!(label(&mut vcx), "sh", "no title, no cwd: the shell");

        handle
            .update(&mut vcx, |root, _, _| {
                let panes = &mut root.tabs_mut().tabs[0].panes;
                let focused = panes.active();
                panes.slot_mut(focused).unwrap().osc7 = Some("/srv/reported".into());
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "reported", "OSC 7 when nothing else says");

        set_folder(&mut vcx, Some("/Users/someone/demo-app"));
        assert_eq!(label(&mut vcx), "demo-app", "the cwd's basename");

        set_folder(&mut vcx, Some("/"));
        assert_eq!(label(&mut vcx), "/", "the root folder has no basename");

        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut().tabs[0].title = Some("vim".into());
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "vim", "a title wins over the cwd");

        // The saved name is the label without the user name: a user name
        // cleared later must not come back as the title after a restart.
        let saved_name = |vcx: &mut VisualTestContext| {
            handle
                .update(vcx, |root, _, cx| root.tabs().session_tab(0, cx).0.name)
                .expect("window open")
        };
        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut().set_names(0, Some("Mine".into()), None)
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "Mine", "a user name wins");
        assert_eq!(saved_name(&mut vcx).as_deref(), Some("vim"));
        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut().set_names(0, None, None)
            })
            .unwrap();
        assert_eq!(saved_name(&mut vcx).as_deref(), Some("vim"));

        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut().tabs[0].title = None;
            })
            .unwrap();
        set_folder(&mut vcx, Some("/tmp/project"));
        assert_eq!(label(&mut vcx), "project", "the cwd again once cleared");
        std::fs::remove_dir_all(&home).ok();
    }

    /// A pane closed while its command ran takes the running state with
    /// it, and leaves the other pane's alone.
    #[gpui::test]
    async fn a_running_command_goes_with_its_pane(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let home =
            std::env::temp_dir().join(format!("kimbo-unit-tabs-command-{}", std::process::id()));
        cx.update(|cx| {
            crate::init(cx);
            cx.set_global(TerminalLaunch::isolated_sh(home.clone()));
        });
        let handle = cx
            .update(open_main_window)
            .await
            .expect("main window opens");
        handle
            .update(cx, |root, window, cx| {
                let stays = root.tabs().panes(0).active();
                root.split(crate::panes::SplitDirection::Right, window, cx);
                let goes = root.tabs().panes(0).active();
                assert_ne!(stays, goes, "the split opened a pane");
                let tabs = root.tabs_mut();
                assert!(!tabs.set_command_running(goes, false), "no start yet");
                tabs.set_command_running(stays, true);
                tabs.set_command_running(goes, true);
                root.close_pane(0, goes, window, cx);
                let tabs = root.tabs_mut();
                assert!(!tabs.set_command_running(goes, false), "gone");
                assert!(tabs.set_command_running(stays, false), "still ran");
                assert!(!tabs.set_command_running(stays, false), "ended once");
            })
            .expect("window open");
        std::fs::remove_dir_all(&home).ok();
    }
}
