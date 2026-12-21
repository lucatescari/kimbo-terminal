//! What the tab row, the pane heads and the status bar show about a tab
//! and a pane.

use std::path::PathBuf;

use kimbo_core::workspace::TabId;

use crate::claude::activity::{Activity, PaneActivity};
use crate::host::Badge;

/// One tab as the tab row draws it.
#[derive(Clone, Debug)]
pub struct TabInfo {
    pub id: TabId,
    pub label: String,
    pub dot: TabDot,
    pub dot_tooltip: Option<String>,
    pub active: bool,
    /// The pointer is over it.
    pub hovered: bool,
}

/// What a tab's dot slot shows, from its Claude activity and its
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

/// What the pane head and the status bar show about a pane.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneInfo {
    /// The pane's id ([`kimbo_core::panes::PaneId`]), process-wide from 1 (`pty<N>`). It
    /// stays when other panes or tabs close.
    pub number: u32,
    /// The basename of the program the pane started (`zsh`).
    pub shell: String,
    /// The shell's OS process id.
    pub pid: u32,
    /// The shell's working folder, once the poll has read it.
    pub cwd: Option<PathBuf>,
}
