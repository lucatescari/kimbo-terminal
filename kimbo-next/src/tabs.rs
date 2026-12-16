//! The tabs of a window, and hibernation tier 1 for the hidden ones.
//!
//! [`Tabs`] belongs to its [`KimboWindow`]: each tab is a [`PaneGroup`]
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
//!   `hibernate()` (kimbo-vt compresses its cold history; alacritty has
//!   nothing to compress and returns 0).
//! - Its shell keeps running: output is still fed while hidden, and each
//!   output re-arms the idle timer, so a busy tab is hibernated 2 s after
//!   it goes quiet (and again after each later burst).
//! - Coming to the front calls `set_visible(true)` and draws from scratch.
//!
//! Hibernation covers every pane of a hidden tab.
//!
//! Events: the view is the only consumer of its pane's events (see
//! `term_view`); the tab handles what it re-emits, knowing which pane sent
//! it. The latest title from any of its panes labels the tab, as today's
//! `setTabTitle` does (else the basename of the focused pane's cwd, else
//! the shell's name; a title's activity glyph is stripped by
//! [`classify_title`]), an OSC 7 folder is kept for its pane, a bell in a
//! pane flashes and may beep ([`crate::bell`]) and, unless the user was
//! looking at that pane, gives its tab [`Badge::Bell`] (a dot in the tab
//! row, see [`Tabs::dot`]) until it is selected, an OSC 52 clipboard
//! write goes to the system clipboard (reads are answered empty by the engine, ruling P6), a
//! notification is logged. A shell that exited leaves its pane open with
//! "[Process exited]" under its output (the view writes it, as today's
//! app does, ruling P1-6); the pane closes only when the user closes it.
//!
//! Each pane's working folder is read from its shell when the pane opens
//! and whenever its tab comes to the front, and the window's cwd poll reads
//! the panes of the tab in front every [`CWD_POLL`] (hidden tabs are not
//! read); the folder labels the tab and fills the pane heads and status
//! bar ([`PaneInfo`]).
//!
//! The timers run on gpui's executor clock, which tests advance.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::bell;
use crate::claude::activity::{Activity, PaneActivity};
use crate::claude::monitor::ClaudeMonitor;
use crate::claude::title::classify_title;
use crate::controls::{perform, WindowControl};
use crate::engine::{ClipboardKind, EngineEvent};
use crate::look::{self, Look};
use crate::pane::Pane;
use crate::panes::{
    local_osc7_path, predicted_grid, PaneGroup, PaneId, PaneSlot, SplitDirection, SplitId,
};
use crate::term_view::{spawn_pane_preloaded, spawn_pane_with, TerminalEvent, TerminalView};
use crate::KimboWindow;
use gpui::prelude::*;
use gpui::{App, AsyncApp, ClipboardItem, Context, Entity, Task, WeakEntity, Window};
use kimbo_config::look::TerminalFont;

/// The shortest time between two re-arms of a pane's bell flash (one
/// frame at 60 Hz).
const FLASH_REARM: Duration = Duration::from_millis(16);

/// Something that happened in a tab or pane the user has not looked at
/// since, least to most urgent (the order is the priority).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Badge {
    /// The bell rang.
    Bell,
    /// Claude finished.
    Stop,
    /// Claude needs permission.
    Perm,
}

/// What a tab's dot slot shows (spike 1c), from its Claude activity and its
/// badge ([`tab_dot`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabDot {
    None,
    Idle,
    Busy,
    Bell,
    Stop,
    Perm,
    Waiting,
}

/// The dot for a tab whose most urgent pane does `activity` and which
/// carries `badge`: waiting, then the permission badge, the stop badge,
/// busy, the bell badge, idle.
pub fn tab_dot(activity: &PaneActivity, badge: Option<Badge>) -> TabDot {
    match (activity.activity, badge) {
        (Activity::Waiting, _) => TabDot::Waiting,
        (_, Some(Badge::Perm)) => TabDot::Perm,
        (_, Some(Badge::Stop)) => TabDot::Stop,
        (Activity::Busy, _) => TabDot::Busy,
        (_, Some(Badge::Bell)) => TabDot::Bell,
        (Activity::Idle, None) => TabDot::Idle,
        (Activity::None, None) => TabDot::None,
    }
}

/// A dot tooltip's reason is cut to this many characters.
pub const DOT_REASON_MAX: usize = 120;

/// A hidden tab is hibernated once it has been hidden this long...
pub const HIBERNATE_HIDDEN_FOR: Duration = Duration::from_secs(5);
/// ...and has had no output for this long.
pub const HIBERNATE_IDLE_FOR: Duration = Duration::from_secs(2);
/// How often the working folder of the tab in front is read from its
/// shell (spec 9: every 2 s, parity with today's app).
pub const CWD_POLL: Duration = Duration::from_secs(2);

/// What the pane head and the status bar show about a pane.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneInfo {
    /// The pane's id ([`PaneId`]), process-wide from 1 (`pty<N>`). It
    /// stays when other panes or tabs close.
    pub number: u32,
    /// The basename of the program the pane started (`zsh`).
    pub shell: String,
    /// The shell's OS process id.
    pub pid: u32,
    /// The shell's working folder, once the poll has read it.
    pub cwd: Option<PathBuf>,
}

/// A tab's identity for the life of its window (indices move when a tab
/// before it closes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(u64);

impl TabId {
    /// A made-up id for unit tests.
    #[cfg(test)]
    pub(crate) fn test(n: u64) -> TabId {
        TabId(n)
    }
}

/// The hibernation state of a hidden tab.
struct Hidden {
    since: Instant,
    last_output: Instant,
    /// `hibernate()` ran after the last output.
    hibernated: bool,
    /// Wakes at the next deadline; `None` once hibernated (output arms it
    /// again).
    timer: Option<Task<()>>,
}

impl Hidden {
    fn deadline(&self) -> Instant {
        (self.since + HIBERNATE_HIDDEN_FOR).max(self.last_output + HIBERNATE_IDLE_FOR)
    }
}

struct Tab {
    id: TabId,
    panes: PaneGroup,
    /// The latest title any of its panes' programs set (OSC 0, 2), as
    /// today's `setTabTitle`; `None` until then or once cleared.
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
    /// last selected (ruling P6C-11, [`Tabs::clear_watched_bell`]).
    bell_panes: Vec<PaneId>,
    /// `Some` while the tab is behind another.
    hidden: Option<Hidden>,
    /// Wall time of the last `hibernate()` call, which runs on the UI
    /// thread holding the engine lock (the bench harness reports it).
    hibernate_took: Option<Duration>,
}

/// A tab built by [`Tabs::build_tab`], not yet in the row, and its panes
/// in leaf order.
struct BuiltTab {
    tab: Tab,
    ids: Vec<PaneId>,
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
    /// The tab's pane count.
    pub fn len(&self) -> usize {
        self.tab.panes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tab.panes.is_empty()
    }
}

/// The tabs of one window. Always at least one while the window is open,
/// unless the first shell could not start.
pub struct Tabs {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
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
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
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

    /// The index of the tab in front.
    pub fn active(&self) -> usize {
        self.active
    }

    /// The focused pane's view of tab `ix`. Panics when there is no such
    /// tab.
    pub fn view(&self, ix: usize) -> &Entity<TerminalView> {
        self.tabs[ix].panes.active_view()
    }

    /// The focused pane's view of the tab in front.
    pub fn active_view(&self) -> Option<&Entity<TerminalView>> {
        self.tabs
            .get(self.active)
            .map(|tab| tab.panes.active_view())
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

    /// The name tab `ix` shows: the user's name for it, else its title
    /// (the title override, else the latest title a program in any of its
    /// panes set), else the basename of its focused pane's cwd, else the
    /// shell's name.
    pub fn label(&self, ix: usize) -> String {
        match &self.tabs[ix].user_name {
            Some(name) => name.clone(),
            None => self.auto_label(ix),
        }
    }

    /// [`Tabs::label`] without the user name: what the session saves as
    /// the tab's `name` (the user name is saved on its own, so clearing it
    /// leaves no trace).
    fn auto_label(&self, ix: usize) -> String {
        let tab = &self.tabs[ix];
        if let Some(name) = tab.title_override.as_ref().or(tab.title.as_ref()) {
            return name.clone();
        }
        let panes = &tab.panes;
        let focused = panes.active();
        if let Some(cwd) = panes.known_cwd(focused) {
            // A folder name can come from a link or Finder: no control or
            // format (bidi) characters in what the tab shows.
            return crate::confirm::printable(&match cwd.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => cwd.display().to_string(),
            });
        }
        self.shell_name.clone()
    }

    /// The name the user gave tab `ix`, if any.
    pub fn user_name(&self, ix: usize) -> Option<&str> {
        self.tabs.get(ix)?.user_name.as_deref()
    }

    /// Gives tab `ix` the name `name` (cleaned by
    /// [`crate::chrome::tab_rename::clean_title`]; `None` or an empty
    /// result clears it). Returns whether the label may have changed.
    pub fn set_user_name(&mut self, ix: usize, name: Option<&str>) -> bool {
        let name = name.and_then(crate::chrome::tab_rename::clean_title);
        match self.tabs.get_mut(ix) {
            Some(tab) if tab.user_name != name => {
                tab.user_name = name;
                true
            }
            _ => false,
        }
    }

    /// Tab `ix`'s title override, if any.
    pub fn title_override(&self, ix: usize) -> Option<&str> {
        self.tabs.get(ix)?.title_override.as_deref()
    }

    /// Sets tab `ix`'s user name and title override (a restored session).
    pub fn set_names(
        &mut self,
        ix: usize,
        user_name: Option<String>,
        title_override: Option<String>,
    ) {
        if let Some(tab) = self.tabs.get_mut(ix) {
            tab.user_name = user_name;
            tab.title_override = title_override;
        }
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

    /// Gives tab `ix` `badge`, keeping the more urgent of it and the one
    /// it has. Returns whether the badge changed. Selecting the tab
    /// clears it.
    pub fn set_badge(&mut self, ix: usize, badge: Badge) -> bool {
        match self.tabs.get_mut(ix) {
            Some(tab) if tab.badge.is_none_or(|old| old < badge) => {
                tab.badge = Some(badge);
                true
            }
            _ => false,
        }
    }

    /// Tab `ix`'s badge, if any.
    pub fn badge(&self, ix: usize) -> Option<Badge> {
        self.tabs.get(ix)?.badge
    }

    /// The dot tab `ix` shows: its panes' Claude activity (the monitor)
    /// and its badge, by [`tab_dot`].
    pub fn dot(&self, ix: usize, cx: &App) -> TabDot {
        let Some(tab) = self.tabs.get(ix) else {
            return TabDot::None;
        };
        let activity = ClaudeMonitor::global(cx).tab_activity_for(&tab.panes.ids());
        tab_dot(&activity, tab.badge)
    }

    /// The dot's tooltip: `<label> (<reason>)`, the reason cut at
    /// [`DOT_REASON_MAX`] characters; `None` without a reason.
    pub fn dot_tooltip(&self, ix: usize, cx: &App) -> Option<String> {
        let tab = self.tabs.get(ix)?;
        let reason = ClaudeMonitor::global(cx)
            .tab_activity_for(&tab.panes.ids())
            .reason?;
        let reason: String = reason.chars().take(DOT_REASON_MAX).collect();
        Some(format!("{} ({reason})", self.label(ix)))
    }

    /// Records the working folder of tab `ix`'s focused pane, which labels
    /// the tab when its program set no title. The caller redraws.
    pub fn set_cwd(&mut self, ix: usize, cwd: PathBuf) {
        if let Some(tab) = self.tabs.get_mut(ix) {
            let focused = tab.panes.active();
            tab.panes.set_polled_cwd(focused, cwd);
        }
    }

    /// What the status bar shows for tab `ix`: its focused pane's info.
    /// Panics when there is no such tab.
    pub fn pane_info(&self, ix: usize) -> PaneInfo {
        let panes = &self.tabs[ix].panes;
        self.pane_info_for(ix, panes.active())
            .expect("the focused pane is in its group")
    }

    /// What pane `pane` of tab `ix` shows in its head; `None` when there
    /// is no such tab or pane.
    pub fn pane_info_for(&self, ix: usize, pane: PaneId) -> Option<PaneInfo> {
        let panes = &self.tabs.get(ix)?.panes;
        let slot = panes.slot(pane)?;
        Some(PaneInfo {
            number: pane.0,
            shell: slot.shell.clone(),
            pid: slot.pid,
            cwd: panes.known_cwd(pane).cloned(),
        })
    }

    /// Reads the working folder of every pane of the tab in front from its
    /// shell and stores it. Hidden tabs are not read. Returns whether any
    /// changed.
    pub(crate) fn poll_cwd(&mut self, cx: &mut App) -> bool {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        let mut changed = Vec::new();
        for (id, slot) in tab.panes.slots_mut() {
            let Some(cwd) = slot.view.read(cx).pane().cwd() else {
                continue;
            };
            if slot.polled.as_ref() != Some(&cwd) {
                slot.polled = Some(cwd);
                changed.push(id);
            }
        }
        for id in &changed {
            push_link_cwd(&tab.panes, *id, cx);
        }
        !changed.is_empty()
    }

    /// The window's cwd poll: every [`CWD_POLL`] on the executor's clock,
    /// [`Self::poll_cwd`], redrawing only on a change. Ends with the
    /// window.
    pub(crate) fn start_cwd_poll(cx: &mut Context<KimboWindow>) -> Task<()> {
        cx.spawn(
            async move |this: WeakEntity<KimboWindow>, cx: &mut AsyncApp| loop {
                cx.background_executor().timer(CWD_POLL).await;
                let polled = this.update(cx, |this, cx| {
                    if this.tabs_mut().poll_cwd(cx) {
                        cx.notify();
                    }
                });
                if polled.is_err() {
                    break;
                }
            },
        )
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

    /// Tab `ix` is hidden and was hibernated after its last output.
    pub fn is_hibernated(&self, ix: usize) -> bool {
        self.tabs[ix].hidden.as_ref().is_some_and(|h| h.hibernated)
    }

    /// How long the last `hibernate()` of tab `ix` took (wall time, on the
    /// UI thread); `None` before its first.
    pub fn hibernate_took(&self, ix: usize) -> Option<Duration> {
        self.tabs[ix].hibernate_took
    }

    /// The live folder (from the OS) of the shell in tab `ix`'s focused
    /// pane, `None` when it cannot be read.
    pub fn live_cwd(&self, ix: usize, cx: &gpui::App) -> Option<PathBuf> {
        self.tabs.get(ix)?.panes.active_view().read(cx).pane().cwd()
    }

    /// The folder each tab's session entry saves, in tab order: the
    /// shell's live folder, else the folder the tab was opened in.
    pub fn session_cwds(&self, cx: &gpui::App) -> Vec<Option<PathBuf>> {
        (0..self.tabs.len())
            .map(|ix| {
                self.live_cwd(ix, cx)
                    .or_else(|| self.tabs[ix].opened_in.clone())
            })
            .collect()
    }

    /// Opens a tab after the others, in front, running the window's
    /// [`crate::TerminalLaunch`], coloured by `look`. On error (the shell
    /// could not start) nothing changes.
    pub fn new_tab(
        &mut self,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<()> {
        self.new_tab_at(None, look, window, cx)
    }

    /// [`Tabs::new_tab`] in `cwd` (`None`: the launch's default folder).
    pub fn new_tab_at(
        &mut self,
        cwd: Option<PathBuf>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<()> {
        self.new_tab_with_command(cwd, None, look, window, cx)
    }

    /// [`Tabs::new_tab_at`], its shell running `command` first (today's
    /// `createTab` with a command: a Claude fork's `claude agents`).
    pub fn new_tab_with_command(
        &mut self,
        cwd: Option<PathBuf>,
        command: Option<Vec<String>>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<()> {
        let (pane, font, shell) = spawn_pane_with(window, look, cx, cwd.clone(), None, command)?;
        self.shell_name = shell_name(shell.as_deref());
        let id = TabId(self.next_id);
        self.next_id += 1;
        let pane_id = PaneId::next();
        let shell = self.shell_name.clone();
        let slot = Self::make_slot(id, pane_id, pane, shell, &font, look, window, cx);
        self.tabs.push(Tab {
            id,
            panes: PaneGroup::new(pane_id, slot),
            title: None,
            opened_in: cwd,
            user_name: None,
            title_override: None,
            badge: None,
            bell_panes: Vec::new(),
            hidden: None,
            hibernate_took: None,
        });
        let ix = self.tabs.len() - 1;
        if ix == 0 {
            self.active = 0;
            self.focus_active(window, cx);
            cx.notify();
        } else {
            self.activate(ix, window, cx);
        }
        Ok(())
    }

    /// Opens a tab in front from a saved `entry`: its split tree with the
    /// saved directions and ratios, each leaf's shell in its saved folder
    /// ([`leaf_dir`]: missing or not a folder gives `home`), fed its saved
    /// scrollback from own `sessions/` ([`scrollback_file::read`], which
    /// checks size and CRC; a missing or damaged file gives a pane without
    /// it) then the restored separator ([`replay_bytes`]). The saved
    /// focused leaf is focused, and the tab keeps its user name, title
    /// override and saved name. Returns, per leaf whose file was read, the
    /// pane and that file's name and raw length (the session saver keeps
    /// naming it until the pane's next save). `budget` is the scrollback
    /// still allowed at this launch: each file read takes its length off,
    /// and a file that would pass it is not replayed, so a session that
    /// names many large files cannot hold the launch up. On error (a
    /// shell that does not start) nothing is added; the panes started so
    /// far end. `panes_left` is the panes this launch may still spawn
    /// ([`crate::session::restore::MAX_RESTORED_PANES`] in all): the tree
    /// keeps only its first `panes_left` leaves ([`keep_leaves`]), which
    /// are taken off it; with none left it is an error and nothing spawns.
    #[allow(clippy::too_many_arguments)]
    pub fn restore_tab(
        &mut self,
        entry: &crate::session::TabEntry,
        data: &crate::data::DataPaths,
        home: Option<&std::path::Path>,
        budget: &mut usize,
        panes_left: &mut usize,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<Vec<(PaneId, String, usize)>> {
        use crate::session::restore::{
            keep_leaves, leaf_dir, note_pane_cap, replay_bytes, RESTORED_SEPARATOR,
        };
        use crate::session::scrollback_file;
        use crate::session::ShapeNode;
        let saved_leaves = entry.tree.leaves().len();
        let Some(shape) = keep_leaves(&entry.tree, panes_left) else {
            note_pane_cap();
            anyhow::bail!("no pane left under the launch's pane cap");
        };
        if shape.leaves().len() < saved_leaves {
            note_pane_cap();
        }
        // The header's raw length is checked against the budget before
        // each file is read and decoded.
        let mut leaves = Vec::new();
        let mut files = Vec::new();
        for leaf in shape.leaves() {
            let ShapeNode::Leaf { cwd, scrollback } = leaf else {
                continue;
            };
            let raw = scrollback
                .as_deref()
                .filter(|_| *budget > 0)
                .and_then(|name| scrollback_file::read_within(data, name, *budget))
                .filter(|raw| raw.len() <= *budget);
            if let Some(raw) = &raw {
                *budget -= raw.len();
            }
            files.push(scrollback.clone().zip(raw.as_ref().map(Vec::len)));
            leaves.push((
                leaf_dir(cwd.as_deref(), home),
                replay_bytes(raw, RESTORED_SEPARATOR, None),
            ));
        }
        let built = self.build_tab(
            &shape,
            leaves,
            entry.focused_leaf,
            entry.name.clone(),
            entry.user_name.clone(),
            entry.title_override.clone(),
            look,
            window,
            cx,
        )?;
        let adopted = built
            .ids
            .iter()
            .zip(files)
            .filter_map(|(id, file)| file.map(|(name, len)| (*id, name, len)))
            .collect();
        let at = self.tabs.len();
        self.place(built.tab, at, window, cx);
        Ok(adopted)
    }

    /// Reopens `closed` at `min(index, len)`, in front: its split tree
    /// with the saved ratios, each leaf's shell in its folder ([`leaf_dir`]:
    /// gone gives `home`), fed its scrollback through the same safe path a
    /// restore takes ([`replay_bytes`] with the reopened separator and the
    /// Claude resume hint). The focused leaf is focused and the names come
    /// back. On error (a shell that does not start) nothing is added.
    pub fn insert_tab_at(
        &mut self,
        closed: &crate::session::closed::ClosedTab,
        index: usize,
        home: Option<&std::path::Path>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<()> {
        use crate::session::closed::REOPENED_SEPARATOR;
        use crate::session::restore::{leaf_dir, replay_bytes};
        let leaves = closed
            .leaves
            .iter()
            .map(|leaf| {
                let cwd = leaf.cwd.as_ref().map(|c| c.display().to_string());
                (
                    leaf_dir(cwd.as_deref(), home),
                    replay_bytes(
                        Some(leaf.scrollback.clone()),
                        REOPENED_SEPARATOR,
                        leaf.claude_resume.as_deref(),
                    ),
                )
            })
            .collect();
        let built = self.build_tab(
            &closed.shape,
            leaves,
            closed.focused_leaf,
            closed.name.clone(),
            closed.user_name.clone(),
            closed.title_override.clone(),
            look,
            window,
            cx,
        )?;
        let at = index.min(self.tabs.len());
        self.place(built.tab, at, window, cx);
        Ok(())
    }

    /// A tab built from `shape`, one pane per leaf (`leaves`: its folder
    /// and what its engine is fed first, in leaf order). Not yet in the
    /// row ([`Self::place`]). On error the panes started so far end.
    #[allow(clippy::too_many_arguments)]
    fn build_tab(
        &mut self,
        shape: &crate::session::ShapeNode,
        leaves: Vec<(Option<PathBuf>, Option<Vec<u8>>)>,
        focused_leaf: usize,
        name: Option<String>,
        user_name: Option<String>,
        title_override: Option<String>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<BuiltTab> {
        anyhow::ensure!(
            leaves.len() == shape.leaves().len(),
            "one pane per leaf of the tree"
        );
        let id = TabId(self.next_id);
        let mut spawned = Vec::new();
        let mut first_dir = None;
        let mut shell_label = None;
        for (i, (dir, preload)) in leaves.into_iter().enumerate() {
            if i == 0 {
                first_dir = dir.clone();
            }
            let (pane, font, shell) =
                spawn_pane_preloaded(window, look, cx, dir.clone(), None, preload, None)?;
            let pane_id = PaneId::next();
            let label = shell_name(shell.as_deref());
            shell_label.get_or_insert(label.clone());
            spawned.push((pane_id, pane, font, label, dir));
        }
        anyhow::ensure!(!spawned.is_empty(), "the tab has no pane");
        let ids: Vec<PaneId> = spawned.iter().map(|(id, ..)| *id).collect();
        let focused = ids[focused_leaf.min(ids.len() - 1)];
        let focused_dir = spawned
            .iter()
            .find(|(pid, ..)| *pid == focused)
            .and_then(|(.., dir)| dir.clone());
        let mut slots = std::collections::HashMap::new();
        for (pane_id, pane, font, label, _) in spawned {
            let slot = Self::make_slot(id, pane_id, pane, label, &font, look, window, cx);
            slots.insert(pane_id, slot);
        }
        let mut next = ids.iter().copied();
        let tree =
            crate::panes::PaneTree::from_shape(shape, |_| next.next().expect("one pane per leaf"));
        if let Some(label) = shell_label {
            self.shell_name = label;
        }
        self.next_id += 1;
        // The saved name labels the tab until a program sets a title,
        // unless it is just the focused folder's name (which the label
        // follows by itself as the shell moves).
        let folder = focused_dir
            .as_ref()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let title =
            name.filter(|n| !n.is_empty() && Some(n) != folder.as_ref() && *n != self.shell_name);
        Ok(BuiltTab {
            tab: Tab {
                id,
                panes: PaneGroup::restored(tree, slots, focused),
                title,
                opened_in: first_dir,
                user_name,
                title_override,
                badge: None,
                bell_panes: Vec::new(),
                hidden: None,
                hibernate_took: None,
            },
            ids,
        })
    }

    /// Puts a built tab at `at` (at most the end) and brings it to front.
    fn place(&mut self, tab: Tab, at: usize, window: &mut Window, cx: &mut Context<KimboWindow>) {
        let at = at.min(self.tabs.len());
        let first = self.tabs.is_empty();
        self.tabs.insert(at, tab);
        self.dim_unfocused(at, cx);
        if first {
            self.active = 0;
            self.focus_active(window, cx);
            cx.notify();
            return;
        }
        // The tab in front moved one place right.
        if at <= self.active {
            self.active += 1;
        }
        self.activate(at, window, cx);
    }

    /// The view and head data for a pane just spawned as `pane_id` in tab
    /// `tab`, running `shell` (its basename), subscribed to its events.
    #[allow(clippy::too_many_arguments)]
    fn make_slot(
        tab: TabId,
        pane_id: PaneId,
        pane: Pane,
        shell: String,
        font: &TerminalFont,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> PaneSlot {
        let pid = pane.pid();
        // The launch folder at once, as today's app shows it; the poll
        // follows later changes.
        let start_cwd = pane.start_cwd();
        let link_cwd = start_cwd.clone();
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(pane, look, font, window, cx);
            view.set_link_cwd(link_cwd);
            view
        });
        let events = cx.subscribe_in(&view, window, move |this, view, event, window, cx| {
            if let TerminalEvent::ContextMenu(at) = event {
                this.open_terminal_menu(view, *at, cx);
                return;
            }
            let window_active = window.is_window_active();
            this.tabs_mut()
                .on_terminal_event(tab, pane_id, event, window_active, cx);
            // The view forwards these only with shell integration on;
            // starts and ends need not pair up.
            if let TerminalEvent::Engine(EngineEvent::Command(command)) = event {
                this.on_command(pane_id, *command, cx);
            }
            if *event == TerminalEvent::PromptJumpUnavailable {
                this.on_prompt_jump_unavailable(window, cx);
            }
        });
        PaneSlot {
            view,
            shell,
            pid,
            osc7: None,
            polled: start_cwd,
            badge: None,
            flash: None,
            _events: events,
        }
    }

    /// Splits the focused pane of the tab in front in `direction`: it keeps
    /// the first half, a new pane (its own shell, started in the focused
    /// pane's folder at the grid its half will hold) takes the second and
    /// the focus. On error (no tab, or the shell could not start) nothing
    /// changes.
    pub fn split_active(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<PaneId> {
        let ix = self.active;
        let tab = self
            .tabs
            .get(ix)
            .ok_or_else(|| anyhow::anyhow!("no tab to split"))?;
        let target = tab.panes.active();
        let cwd = tab.panes.cwd(target, cx);
        let new = self.split_pane(ix, target, direction, cwd, None, window, cx)?;
        self.dim_unfocused(ix, cx);
        self.focus_active(window, cx);
        cx.notify();
        Ok(new)
    }

    /// The tab holding pane `pane`.
    pub fn tab_of_pane(&self, pane: PaneId) -> Option<usize> {
        self.tabs.iter().position(|t| t.panes.slot(pane).is_some())
    }

    /// Splits pane `pane` (in whichever tab holds it) in `direction`: a
    /// new pane in `cwd` running `command` first takes the second half,
    /// as today's `splitLeaf`. The focus stays where it was, and so do the
    /// tab in front and the keys. On error (no such pane, or the shell
    /// could not start) nothing changes.
    pub fn split_leaf_with_command(
        &mut self,
        pane: PaneId,
        direction: SplitDirection,
        cwd: Option<PathBuf>,
        command: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<PaneId> {
        let ix = self
            .tab_of_pane(pane)
            .ok_or_else(|| anyhow::anyhow!("no such pane"))?;
        let focused = self.tabs[ix].panes.active();
        let new = self.split_pane(ix, pane, direction, cwd, command, window, cx)?;
        self.tabs[ix].panes.focus(focused);
        self.dim_unfocused(ix, cx);
        cx.notify();
        Ok(new)
    }

    /// Puts a new pane (its own shell in `cwd`, running `command` first,
    /// at the grid its half will hold) in the second half of pane
    /// `target` of tab `ix`, split in `direction`; the group focuses it.
    #[allow(clippy::too_many_arguments)]
    fn split_pane(
        &mut self,
        ix: usize,
        target: PaneId,
        direction: SplitDirection,
        cwd: Option<PathBuf>,
        command: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<PaneId> {
        let tab = self
            .tabs
            .get(ix)
            .ok_or_else(|| anyhow::anyhow!("no tab to split"))?;
        let tab_id = tab.id;
        let grid = tab.panes.view(target).and_then(|view| {
            let view = view.read(cx);
            view.fits_bounds()
                .then(|| view.grid_area())
                .flatten()
                .map(|area| predicted_grid(area, view.cell_size(), direction))
        });
        let look = look::current(cx).clone();
        let (pane, font, shell) = spawn_pane_with(window, &look, cx, cwd, grid, command)?;
        let new = PaneId::next();
        let shell = shell_name(shell.as_deref());
        let slot = Self::make_slot(tab_id, new, pane, shell, &font, &look, window, cx);
        // A tab in the back (a Claude branch whose job ended after the
        // user moved on): the new pane is hidden like the rest of it, and
        // shows when the tab comes back.
        if ix != self.active {
            slot.view.update(cx, |view, cx| view.set_visible(false, cx));
        }
        let panes = &mut self.tabs[ix].panes;
        if !panes.split(target, direction, new, SplitId::next(), slot) {
            anyhow::bail!("the pane is not in its tab");
        }
        Ok(new)
    }

    /// Focuses pane `pane` of the tab in front: it takes the keys, its
    /// head the dot, and the title and status bar follow it. Writes
    /// nothing to any pane. An unknown pane does nothing.
    pub fn focus_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<KimboWindow>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if !tab.panes.focus(pane) {
            return;
        }
        self.clear_watched_bell(window.is_window_active());
        self.dim_unfocused(self.active, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Files dropped on pane `pane` of the tab in front: their quoted
    /// paths ([`crate::file_drop::join_paths_for_paste`]) are pasted into
    /// it (bracketed when its program asked; a refused paste rings the
    /// bell), and it takes focus. An unknown pane, or no path, does
    /// nothing (today's `drag-drop.ts`).
    pub fn drop_paths(
        &mut self,
        pane: PaneId,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) {
        if paths.is_empty() {
            return;
        }
        let Some(view) = self
            .tabs
            .get(self.active)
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
    pub fn set_split_ratio(
        &mut self,
        split: SplitId,
        ratio: f32,
        cx: &mut Context<KimboWindow>,
    ) -> bool {
        let Some(tab) = self.tabs.get_mut(self.active) else {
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
    /// in tree order, wrapping, as today's `focusDirection` does for every
    /// ⌘ arrow: ⌘↓ and ⌘→ forward, ⌘↑ and ⌘← back. One pane: nothing.
    pub fn focus_cycle(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) {
        let next = self
            .tabs
            .get(self.active)
            .and_then(|tab| tab.panes.cycle(forward));
        if let Some(next) = next {
            self.focus_pane(next, window, cx);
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
    /// [`KimboWindow::close_tab`] (that route saves the session before the
    /// last tab closes the window). Nothing happens for an unknown tab or
    /// pane. [`KimboWindow::request_close_pane`] is the route for ⌘W.
    pub fn close_pane(
        &mut self,
        tab: usize,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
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
        if was_focused && tab == self.active {
            self.focus_active(window, cx);
        }
        ClaudeMonitor::forget_pane(cx, pane);
        crate::claude::lineage::forget(cx, pane);
        cx.notify();
        drop(slot);
        false
    }

    /// Closes tab `ix` (its shells end). The last tab closes the window
    /// instead, through the same route as the red light.
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if ix >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            perform(WindowControl::Close, window, cx);
            return;
        }
        // Dropping the tab drops its views and so its panes, which ends
        // their shells' process trees.
        drop(self.take_tab(ix, window, cx));
    }

    /// Takes tab `ix` off the row (not the last one: `None`), with what
    /// reopening it needs. The tab after it (or before, at the end) comes
    /// to front when it was in front. Its panes live until the
    /// [`TakenTab`] is dropped.
    pub fn take_tab(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> Option<TakenTab> {
        if ix >= self.tabs.len() || self.tabs.len() == 1 {
            return None;
        }
        let (entry, _) = self.session_tab(ix, cx);
        let tab = self.tabs.remove(ix);
        // Its panes are gone for the Claude watchers (a reopen makes new
        // ones).
        for pane in tab.panes.ids() {
            ClaudeMonitor::forget_pane(cx, pane);
            crate::claude::lineage::forget(cx, pane);
        }
        if self.hovered == Some(tab.id) {
            self.hovered = None;
        }
        if ix < self.active {
            self.active -= 1;
        } else if ix == self.active {
            self.active = ix.min(self.tabs.len() - 1);
            self.show(self.active, cx);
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
    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if ix >= self.tabs.len() {
            return;
        }
        if ix != self.active {
            let old = self.active;
            if old < self.tabs.len() {
                self.hide(old, cx);
            }
            self.active = ix;
        }
        self.show(ix, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The tab after the one in front, wrapping.
    pub fn activate_next(&mut self, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if !self.tabs.is_empty() {
            self.activate((self.active + 1) % self.tabs.len(), window, cx);
        }
    }

    /// The tab before the one in front, wrapping.
    pub fn activate_prev(&mut self, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if !self.tabs.is_empty() {
            let len = self.tabs.len();
            self.activate((self.active + len - 1) % len, window, cx);
        }
    }

    /// Applies `f` to every pane's view (theme and opacity changes reach
    /// hidden tabs too).
    pub fn for_each_view(
        &self,
        cx: &mut Context<KimboWindow>,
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
        let len = self.tabs.len();
        if from >= len || to >= len || from == to {
            return false;
        }
        let active = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.index_of(active).unwrap_or(0);
        true
    }

    /// Tab `ix`'s identity. Panics when there is no such tab.
    pub fn id(&self, ix: usize) -> TabId {
        self.tabs[ix].id
    }

    /// Where tab `id` is now (`None` once it closed).
    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// Brings tab `ix`'s view back. A tab that was hidden has its cwd read
    /// at once: hidden tabs are not polled, so the folder may have changed
    /// meanwhile. A tab just opened keeps the folder `new_tab` gave it
    /// (its shell may not have changed to its launch folder yet).
    fn show(&mut self, ix: usize, cx: &mut Context<KimboWindow>) {
        let tab = &mut self.tabs[ix];
        let was_hidden = tab.hidden.take().is_some();
        tab.badge = None;
        tab.bell_panes.clear();
        for (_, slot) in tab.panes.slots_mut() {
            slot.view.update(cx, |view, cx| view.set_visible(true, cx));
            if was_hidden {
                if let Some(cwd) = slot.view.read(cx).pane().cwd() {
                    slot.polled = Some(cwd);
                }
            }
        }
        if was_hidden {
            for id in tab.panes.ids() {
                push_link_cwd(&tab.panes, id, cx);
            }
        }
    }

    fn hide(&mut self, ix: usize, cx: &mut Context<KimboWindow>) {
        let now = cx.background_executor().now();
        let tab = &mut self.tabs[ix];
        for (_, slot) in tab.panes.slots() {
            slot.view.update(cx, |view, cx| view.set_visible(false, cx));
        }
        tab.hidden = Some(Hidden {
            since: now,
            last_output: now,
            hibernated: false,
            timer: None,
        });
        let id = tab.id;
        self.arm(id, cx);
    }

    /// Draws every pane of tab `ix` but its focused one dimmed (see
    /// [`TerminalView::set_dimmed`]). Called whenever the tab's focused
    /// pane changes, so rendering never has to change a view.
    fn dim_unfocused(&self, ix: usize, cx: &mut Context<KimboWindow>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        let focused = tab.panes.active();
        for id in tab.panes.ids() {
            if let Some(view) = tab.panes.view(id) {
                view.update(cx, |view, cx| view.set_dimmed(id != focused, cx));
            }
        }
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if let Some(view) = self.active_view() {
            let focus = view.read(cx).focus_handle().clone();
            window.focus(&focus, cx);
        }
    }

    /// Starts the hibernation timer of hidden tab `id` if it has none. The
    /// timer sleeps until the deadline, which output may move later while
    /// it sleeps, so it checks again when it wakes.
    fn arm(&mut self, id: TabId, cx: &mut Context<KimboWindow>) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        let Some(hidden) = self.tabs[ix].hidden.as_mut() else {
            return;
        };
        if hidden.timer.is_some() {
            return;
        }
        let deadline = hidden.deadline();
        hidden.timer = Some(cx.spawn(
            async move |this: WeakEntity<KimboWindow>, cx: &mut AsyncApp| {
                let mut deadline = deadline;
                loop {
                    let now = cx.background_executor().now();
                    if now < deadline {
                        cx.background_executor().timer(deadline - now).await;
                    }
                    let next = this.update(cx, |this, cx| this.tabs_mut().hibernate_if_due(id, cx));
                    match next {
                        Ok(Some(later)) => deadline = later,
                        _ => break,
                    }
                }
            },
        ));
    }

    /// Hibernates hidden tab `id` if its deadline has passed. Returns the
    /// new deadline when output moved it.
    fn hibernate_if_due(&mut self, id: TabId, cx: &mut Context<KimboWindow>) -> Option<Instant> {
        let now = cx.background_executor().now();
        let ix = self.index_of(id)?;
        let tab = &mut self.tabs[ix];
        let hidden = tab.hidden.as_mut()?;
        let deadline = hidden.deadline();
        if now < deadline {
            return Some(deadline);
        }
        // The timer is the task running this: detached rather than dropped
        // (cancelled) from inside its own poll; its loop ends on `None`.
        if let Some(timer) = hidden.timer.take() {
            timer.detach();
        }
        hidden.hibernated = true;
        let started = Instant::now();
        let saved: usize = tab
            .panes
            .slots()
            .map(|(_, slot)| slot.view.read(cx).pane().engine().hibernate())
            .sum();
        let took = started.elapsed();
        tab.hibernate_took = Some(took);
        log::debug!("tab {}: hibernated in {took:?}, {saved} bytes saved", id.0);
        None
    }

    /// `window_active`: the window is the key window (a bell in its
    /// focused pane in front badges nothing).
    fn on_terminal_event(
        &mut self,
        id: TabId,
        pane: PaneId,
        event: &TerminalEvent,
        window_active: bool,
        cx: &mut Context<KimboWindow>,
    ) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        match event {
            TerminalEvent::Output => {
                let now = cx.background_executor().now();
                if let Some(hidden) = self.tabs[ix].hidden.as_mut() {
                    hidden.last_output = now;
                    hidden.hibernated = false;
                    self.arm(id, cx);
                }
            }
            // Ruling P1-6, as today's app: the pane stays, showing
            // "[Process exited]" (its view wrote it), until the user
            // closes it.
            TerminalEvent::Exited(code) => {
                log::debug!("tab {} pane {}: shell exited ({code:?})", id.0, pane.0);
            }
            TerminalEvent::Engine(EngineEvent::Bell) => {
                self.on_bell(id, ix, pane, window_active, cx)
            }
            TerminalEvent::Engine(event) => self.on_engine_event(ix, pane, event, cx),
            // For the find bar (Task 8); the tab has nothing to do.
            TerminalEvent::FindUpdated => {}
            // The window shows the hint (`KimboWindow::prompt_hint`).
            TerminalEvent::PromptJumpUnavailable => {}
            // The window opens the menu (`KimboWindow::open_terminal_menu`).
            TerminalEvent::ContextMenu(_) => {}
        }
    }

    /// Pane `pane` of tab `ix` (id `id`) rang the bell: it flashes for
    /// [`bell::FLASH`] with "Flash on bell" on (another bell restarts it,
    /// at most once per [`FLASH_REARM`]),
    /// beeps with "Play sound on bell" on ([`bell::beep`]), and its tab
    /// gets [`Badge::Bell`] unless the pane is the focused one of the tab
    /// in front of the key window. A bell gives no pane badge.
    fn on_bell(
        &mut self,
        id: TabId,
        ix: usize,
        pane: PaneId,
        window_active: bool,
        cx: &mut Context<KimboWindow>,
    ) {
        let prefs = &crate::settings::current(cx).prefs;
        let (visual, sound) = (prefs.bell_visual, prefs.bell_sound);
        let now = cx.background_executor().now();
        // A burst of bells re-arms the flash (a timer and a redraw) at
        // most once a frame.
        let armed_lately = self.tabs[ix]
            .panes
            .slot(pane)
            .and_then(|slot| slot.flash.as_ref())
            .is_some_and(|(until, _)| now < *until - bell::FLASH + FLASH_REARM);
        if visual && !armed_lately {
            let until = now + bell::FLASH;
            let timer = cx.spawn(
                async move |this: WeakEntity<KimboWindow>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(bell::FLASH).await;
                    let _ = this.update(cx, |this, cx| {
                        let tabs = this.tabs_mut();
                        let Some(ix) = tabs.index_of(id) else {
                            return;
                        };
                        let Some(slot) = tabs.tabs[ix].panes.slot_mut(pane) else {
                            return;
                        };
                        // Only this flash's own end: a later bell put
                        // its own deadline.
                        if slot.flash.as_ref().is_some_and(|(t, _)| *t == until) {
                            if let Some((_, timer)) = slot.flash.take() {
                                timer.detach();
                            }
                            cx.notify();
                        }
                    });
                },
            );
            if let Some(slot) = self.tabs[ix].panes.slot_mut(pane) {
                // Replacing the timer cancels the earlier flash's end.
                slot.flash = Some((until, timer));
            }
            cx.notify();
        }
        if sound {
            bell::beep(cx);
        }
        let tab = &self.tabs[ix];
        let watched = window_active && ix == self.active && tab.panes.active() == pane;
        if !watched {
            let tab = &mut self.tabs[ix];
            if !tab.bell_panes.contains(&pane) {
                tab.bell_panes.push(pane);
            }
            if self.set_badge(ix, Badge::Bell) {
                cx.notify();
            }
        }
    }

    /// Ruling P6C-11: the tab in front loses its [`Badge::Bell`] once the
    /// user watches a pane that rang, that is when it is the focused pane
    /// and `window_active` (the window is key). Selecting the tab is not
    /// needed: it is in front already. Gives whether the badge cleared.
    pub(crate) fn clear_watched_bell(&mut self, window_active: bool) -> bool {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        if !window_active
            || tab.badge != Some(Badge::Bell)
            || !tab.bell_panes.contains(&tab.panes.active())
        {
            return false;
        }
        tab.badge = None;
        tab.bell_panes.clear();
        true
    }

    fn on_engine_event(
        &mut self,
        ix: usize,
        pane: PaneId,
        event: &EngineEvent,
        cx: &mut Context<KimboWindow>,
    ) {
        let tab = &mut self.tabs[ix];
        match event {
            // Any pane's title labels the tab, the latest one winning.
            EngineEvent::Title(title) => {
                ClaudeMonitor::note_title(cx, pane, title);
                // Codex's spinner and Claude's glyphs say what the program
                // does (the dot shows it), not what the tab is.
                let title = classify_title(title).title;
                let title = (!title.is_empty()).then_some(title);
                if tab.title != title {
                    tab.title = title;
                    cx.notify();
                }
            }
            // `on_bell`.
            EngineEvent::Bell => {}
            EngineEvent::Clipboard { kind, data } => match kind {
                ClipboardKind::Standard => {
                    let text = String::from_utf8_lossy(data).into_owned();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                // macOS has one clipboard; a program writing the X11
                // selection or primary buffer does not replace it.
                ClipboardKind::Selection | ClipboardKind::Primary => {
                    log::debug!("clipboard write to {kind:?} ignored");
                }
            },
            EngineEvent::Notification { title, body } => {
                log::info!("notification from tab {}: {title}: {body}", tab.id.0);
            }
            // Where a pane split from this one starts, and what its head
            // shows.
            EngineEvent::Cwd(value) => {
                if let Some(path) = local_osc7_path(value) {
                    tab.panes.set_osc7_cwd(pane, path);
                    push_link_cwd(&tab.panes, pane, cx);
                    cx.notify();
                }
            }
            // The window sends these to its mascot (`spawn_view`).
            EngineEvent::Command(_) => {}
            // The view keeps these.
            EngineEvent::ColorsChanged
            | EngineEvent::RenderHold(_)
            | EngineEvent::InlineImage(_)
            | EngineEvent::ImagesCleared(_) => {}
        }
    }
}

/// Tells pane `id`'s view the folder its relative link paths resolve
/// against: the OSC 7 value, else the polled cwd.
fn push_link_cwd(panes: &PaneGroup, id: PaneId, cx: &mut App) {
    let cwd = panes.known_cwd(id).cloned();
    if let Some(view) = panes.view(id) {
        view.update(cx, |view, _| view.set_link_cwd(cwd));
    }
}

/// The last path component of the shell (`/bin/zsh` is `zsh`), from
/// `$SHELL` when the launch names none.
fn shell_name(shell: Option<&str>) -> String {
    let shell = shell
        .map(str::to_owned)
        .or_else(|| std::env::var("SHELL").ok())
        .unwrap_or_else(|| "/bin/zsh".into());
    std::path::Path::new(&shell)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or(shell)
}

#[cfg(test)]
mod tests {
    use crate::{open_main_window, TerminalLaunch};
    use gpui::{TestAppContext, VisualTestContext};
    use std::path::PathBuf;

    /// F12: the label is the program's title, else the basename of the
    /// cwd (read when the tab opens, then by the poll through `set_cwd`),
    /// else the shell's name.
    #[gpui::test]
    async fn label_prefers_title_then_cwd_basename_then_shell(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let home =
            std::env::temp_dir().join(format!("kimbo-next-unit-tabs-label-{}", std::process::id()));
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

        handle
            .update(&mut vcx, |root, _, _| {
                let panes = &mut root.tabs_mut().tabs[0].panes;
                let focused = panes.active();
                panes.slot_mut(focused).unwrap().polled = None;
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "sh", "no title, no cwd: the shell");

        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut()
                    .set_cwd(0, PathBuf::from("/Users/someone/demo-app"))
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "demo-app", "the cwd's basename");

        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut().set_cwd(0, PathBuf::from("/"))
            })
            .unwrap();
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
                root.tabs_mut().set_cwd(0, PathBuf::from("/tmp/project"));
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "project", "the cwd again once cleared");
        let _ = std::fs::remove_dir_all(&home);
    }
}
