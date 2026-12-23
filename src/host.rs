//! What the services need from the app's windows, without naming them.
//! The shell installs a [`WindowHost`] at init ([`install`]); until then
//! (or without one) every call here finds nothing and does nothing.

use gpui::{AnyWindowHandle, App, Global, Window};
use kimbo_core::attention::Need;
use kimbo_core::panes::PaneId;
use kimbo_core::reading::Target;
use kimbo_core::settings::SplitTarget;
use kimbo_core::showing::Refusal;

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

/// A pane of an open window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostPane {
    pub id: PaneId,
    /// Its shell's process id.
    pub pid: u32,
    /// It is in its window's tab in front.
    pub front: bool,
    /// What it raised and the user has not looked at since.
    pub unseen: Option<Need>,
}

/// The tab of a pane [`badge_pane`] marked, as a notification shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadgedPane {
    pub label: String,
    /// The last component of the pane's folder.
    pub folder: Option<String>,
    /// It has the focus, in the tab in front and under no dialog.
    pub in_front: bool,
}

/// The shell's answers. Each reads or acts on the open windows; a window
/// that is being updated right now is skipped.
#[derive(Clone, Copy)]
pub struct WindowHost {
    /// Every pane of every window, window by window, tab by tab.
    pub panes: fn(&App) -> Vec<HostPane>,
    /// The window holding a pane.
    pub pane_window: fn(&App, PaneId) -> Option<AnyWindowHandle>,
    /// Brings a pane forward: its tab, the focus, and its window to the
    /// front when the flag is set.
    pub focus_pane: fn(&mut App, PaneId, bool),
    /// Badges a pane in the given window: its tab when the tab is hidden,
    /// the pane when its tab is in front and another pane has the focus.
    pub badge_pane: fn(&mut App, AnyWindowHandle, PaneId, Need) -> Option<BadgedPane>,
    /// Runs a command beside a pane, as the target says; gives the window
    /// it opened in.
    pub open_lineage: fn(&mut App, PaneId, Vec<String>, SplitTarget) -> Option<AnyWindowHandle>,
    /// Shows a file beside a pane because a program asked for it, without
    /// giving it the keys or bringing anything to the front.
    pub show_file: fn(&mut App, PaneId, Target) -> Result<(), Refusal>,
    /// Ends every pane's process tree in every window.
    pub kill_all_panes: fn(&mut App),
    /// Opens Settings at About in the window, once its current update ends.
    pub open_about: fn(&mut Window, &mut App),
}

impl Global for WindowHost {}

/// Installs the shell's [`WindowHost`].
pub fn install(cx: &mut App, host: WindowHost) {
    cx.set_global(host);
}

fn get(cx: &App) -> Option<WindowHost> {
    cx.try_global::<WindowHost>().copied()
}

/// [`WindowHost::panes`]; none without a host.
pub fn panes(cx: &App) -> Vec<HostPane> {
    get(cx).map(|h| (h.panes)(cx)).unwrap_or_default()
}

/// [`WindowHost::pane_window`].
pub fn pane_window(cx: &App, pane: PaneId) -> Option<AnyWindowHandle> {
    get(cx).and_then(|h| (h.pane_window)(cx, pane))
}

/// [`WindowHost::focus_pane`].
pub fn focus_pane(cx: &mut App, pane: PaneId, activate: bool) {
    if let Some(h) = get(cx) {
        (h.focus_pane)(cx, pane, activate);
    }
}

/// [`WindowHost::badge_pane`]; `None` when the window is gone.
pub fn badge_pane(
    cx: &mut App,
    window: AnyWindowHandle,
    pane: PaneId,
    need: Need,
) -> Option<BadgedPane> {
    get(cx).and_then(|h| (h.badge_pane)(cx, window, pane, need))
}

/// [`WindowHost::open_lineage`].
pub fn open_lineage(
    cx: &mut App,
    pane: PaneId,
    command: Vec<String>,
    target: SplitTarget,
) -> Option<AnyWindowHandle> {
    get(cx).and_then(|h| (h.open_lineage)(cx, pane, command, target))
}

/// [`WindowHost::show_file`].
pub fn show_file(cx: &mut App, pane: PaneId, file: Target) -> Result<(), Refusal> {
    get(cx).map_or(Err(Refusal::NoPane), |h| (h.show_file)(cx, pane, file))
}

/// [`WindowHost::kill_all_panes`].
pub fn kill_all_panes(cx: &mut App) {
    if let Some(h) = get(cx) {
        (h.kill_all_panes)(cx);
    }
}

/// [`WindowHost::open_about`].
pub fn open_about(window: &mut Window, cx: &mut App) {
    if let Some(h) = get(cx) {
        (h.open_about)(window, cx);
    }
}
