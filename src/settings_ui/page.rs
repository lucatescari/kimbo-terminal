//! The dialog's pages: their names, icons and descriptions.

use crate::look::Icon;

/// The nine pages, in the nav's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    General,
    Appearance,
    Font,
    Workspaces,
    Keybinds,
    Kimbo,
    ClaudeCode,
    Advanced,
    About,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 9] = [
        SettingsPage::General,
        SettingsPage::Appearance,
        SettingsPage::Font,
        SettingsPage::Workspaces,
        SettingsPage::Keybinds,
        SettingsPage::Kimbo,
        SettingsPage::ClaudeCode,
        SettingsPage::Advanced,
        SettingsPage::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::General => "General",
            SettingsPage::Appearance => "Appearance",
            SettingsPage::Font => "Font",
            SettingsPage::Workspaces => "Workspaces",
            SettingsPage::Keybinds => "Keybinds",
            SettingsPage::Kimbo => "Kimbo",
            SettingsPage::ClaudeCode => "Claude Code",
            SettingsPage::Advanced => "Advanced",
            SettingsPage::About => "About",
        }
    }

    /// The nav item's icon (the board's).
    pub fn icon(self) -> Icon {
        match self {
            SettingsPage::General => Icon::SlidersVertical,
            SettingsPage::Appearance => Icon::Theme,
            SettingsPage::Font => Icon::Type,
            SettingsPage::Workspaces => Icon::Layers,
            SettingsPage::Keybinds => Icon::Keyboard,
            SettingsPage::Kimbo => Icon::KimboTerminal,
            SettingsPage::ClaudeCode => Icon::Spark,
            SettingsPage::Advanced => Icon::Code,
            SettingsPage::About => Icon::InfoCircle,
        }
    }

    /// The page's heading (the label, except Kimbo's).
    pub fn title(self) -> &'static str {
        match self {
            SettingsPage::Kimbo => "Kimbo widget",
            other => other.label(),
        }
    }

    /// The line under the heading (About has none).
    pub fn description(self) -> Option<&'static str> {
        Some(match self {
            SettingsPage::General => "Window behaviour and startup preferences.",
            SettingsPage::Appearance => "Themes, window chrome and notifications.",
            SettingsPage::Font => "Controls the terminal font only.",
            SettingsPage::Workspaces => {
                "Group tabs by project. Auto-detection scans the directories below."
            }
            SettingsPage::Keybinds => {
                "Click any shortcut to rebind it. Every shortcut must include ⌘."
            }
            SettingsPage::Kimbo => {
                "The tiny helper overlay that reacts to your shell and surfaces agent activity."
            }
            SettingsPage::ClaudeCode => {
                "Surface session info from claude in the pane chrome while it's running. All data is local, read from ~/.claude/ or claude auth status."
            }
            SettingsPage::Advanced => {
                "Experimental flags and low-level behavior. Handle with care."
            }
            SettingsPage::About => return None,
        })
    }

    /// Words people search the page by that it does not show.
    pub(super) fn words(self) -> &'static [&'static str] {
        match self {
            SettingsPage::Appearance => &["look", "design"],
            SettingsPage::Font => &["text", "typeface"],
            SettingsPage::Workspaces => &["projects", "folders"],
            SettingsPage::Keybinds => &["keyboard", "shortcuts", "hotkeys"],
            SettingsPage::Kimbo => &["mascot"],
            SettingsPage::ClaudeCode => &["agent", "AI"],
            SettingsPage::About => &["version", "updates"],
            SettingsPage::General | SettingsPage::Advanced => &[],
        }
    }

    /// The parts of the description drawn in Geist Mono (Claude Code's
    /// `claude`, `~/.claude/` and `claude auth status`).
    pub fn description_code(self) -> &'static [&'static str] {
        match self {
            SettingsPage::ClaudeCode => &["claude auth status", "~/.claude/", "claude"],
            _ => &[],
        }
    }

    /// Test lookup key of the page's nav item.
    pub fn nav_selector(self) -> String {
        format!(
            "settings-nav-{}",
            self.label().to_lowercase().replace(' ', "-")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_in_order_with_labels_and_selectors() {
        let labels: Vec<&str> = SettingsPage::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(
            labels,
            [
                "General",
                "Appearance",
                "Font",
                "Workspaces",
                "Keybinds",
                "Kimbo",
                "Claude Code",
                "Advanced",
                "About"
            ]
        );
        assert_eq!(
            SettingsPage::ClaudeCode.nav_selector(),
            "settings-nav-claude-code"
        );
        assert_eq!(SettingsPage::Kimbo.title(), "Kimbo widget");
        assert_eq!(SettingsPage::About.description(), None);
    }
}
