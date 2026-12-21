//! What a tab shows of itself: its name, badge, dot and pane details.

use super::Tabs;
use crate::chrome::tab_info::{tab_dot, PaneInfo, TabDot, TabInfo};
use crate::claude::monitor::ClaudeMonitor;
use crate::host::Badge;
use crate::panes::PaneId;
use gpui::App;

/// A dot tooltip's reason is cut to this many characters.
pub const DOT_REASON_MAX: usize = 120;

impl Tabs {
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
    pub(super) fn auto_label(&self, ix: usize) -> String {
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
    /// [`kimbo_core::names::clean_title`]; `None` or an empty
    /// result clears it). Returns whether the label may have changed.
    pub fn set_user_name(&mut self, ix: usize, name: Option<&str>) -> bool {
        let name = name.and_then(kimbo_core::names::clean_title);
        match self.tabs.get_mut(ix) {
            Some(tab) if tab.user_name != name => {
                tab.user_name = name;
                true
            }
            _ => false,
        }
    }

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

    /// Every tab as the tab row draws it, in order.
    pub fn row(&self, cx: &App) -> Vec<TabInfo> {
        (0..self.len())
            .map(|ix| TabInfo {
                id: self.id(ix),
                label: self.label(ix),
                dot: self.dot(ix, cx),
                dot_tooltip: self.dot_tooltip(ix, cx),
                active: ix == self.active(),
                hovered: self.is_hovered(ix),
            })
            .collect()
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
}
