//! Every action the user can rebind, with its label and default chord.

use gpui::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    App,
    Tabs,
    Panes,
    Nav,
    Edit,
}

impl Category {
    /// The settings heading.
    pub fn label(self) -> &'static str {
        match self {
            Category::App => "Application",
            Category::Tabs => "Tabs",
            Category::Panes => "Panes",
            Category::Nav => "Navigation",
            Category::Edit => "Editing",
        }
    }
}

pub struct ActionDef {
    pub id: &'static str,
    pub label: &'static str,
    pub category: Category,
    pub default_chord: &'static str,
    pub action: fn() -> Box<dyn Action>,
}

const fn def(
    id: &'static str,
    label: &'static str,
    category: Category,
    default_chord: &'static str,
    action: fn() -> Box<dyn Action>,
) -> ActionDef {
    ActionDef {
        id,
        label,
        category,
        default_chord,
        action,
    }
}

pub static ACTIONS: &[ActionDef] = &[
    def("new_window", "New window", Category::App, "cmd-n", || {
        Box::new(crate::NewWindow)
    }),
    def("new_tab", "New tab", Category::Tabs, "cmd-t", || {
        Box::new(crate::NewTab)
    }),
    def(
        "reopen_tab",
        "Reopen closed tab",
        Category::Tabs,
        "cmd-shift-t",
        || Box::new(crate::ReopenClosedTab),
    ),
    def(
        "close_tab",
        "Close tab",
        Category::Tabs,
        "cmd-shift-w",
        || Box::new(crate::CloseTab),
    ),
    def("next_tab", "Next tab", Category::Tabs, "cmd-]", || {
        Box::new(crate::NextTab)
    }),
    def("prev_tab", "Previous tab", Category::Tabs, "cmd-[", || {
        Box::new(crate::PrevTab)
    }),
    def(
        "waiting_agent",
        "Go to waiting agent",
        Category::Tabs,
        "cmd-j",
        || Box::new(crate::GoToWaitingAgent),
    ),
    def(
        "split_vertical",
        "Split right",
        Category::Panes,
        "cmd-d",
        || Box::new(crate::SplitRight),
    ),
    def(
        "split_horizontal",
        "Split down",
        Category::Panes,
        "cmd-shift-d",
        || Box::new(crate::SplitDown),
    ),
    def("close_pane", "Close pane", Category::Panes, "cmd-w", || {
        Box::new(crate::ClosePane)
    }),
    def(
        "focus_up",
        "Focus pane up",
        Category::Panes,
        "cmd-up",
        || Box::new(crate::FocusPaneUp),
    ),
    def(
        "focus_down",
        "Focus pane down",
        Category::Panes,
        "cmd-down",
        || Box::new(crate::FocusPaneDown),
    ),
    def(
        "focus_left",
        "Focus pane left",
        Category::Panes,
        "cmd-left",
        || Box::new(crate::FocusPaneLeft),
    ),
    def(
        "focus_right",
        "Focus pane right",
        Category::Panes,
        "cmd-right",
        || Box::new(crate::FocusPaneRight),
    ),
    def(
        "command_palette",
        "Command palette",
        Category::Nav,
        "cmd-k",
        || Box::new(crate::ToggleCommandPalette),
    ),
    def("projects", "Projects", Category::Nav, "cmd-o", || {
        Box::new(crate::ToggleProjects)
    }),
    def("settings", "Settings", Category::Nav, "cmd-,", || {
        Box::new(crate::OpenSettings)
    }),
    def("find", "Find in terminal", Category::Edit, "cmd-f", || {
        Box::new(crate::Find)
    }),
    def(
        "clear",
        "Clear terminal buffer",
        Category::Edit,
        "cmd-l",
        || Box::new(crate::ClearBuffer),
    ),
    def(
        "jump_prev_prompt",
        "Jump to previous prompt",
        Category::Nav,
        "cmd-shift-up",
        || Box::new(crate::JumpToPrevPrompt),
    ),
    def(
        "jump_next_prompt",
        "Jump to next prompt",
        Category::Nav,
        "cmd-shift-down",
        || Box::new(crate::JumpToNextPrompt),
    ),
    def("quit", "Quit", Category::App, "cmd-q", || {
        Box::new(crate::Quit)
    }),
];

pub fn find(id: &str) -> Option<&'static ActionDef> {
    ACTIONS.iter().find(|a| a.id == id)
}

/// The entry whose action is `action`, matched by its name.
pub fn for_action(action: &dyn Action) -> Option<&'static ActionDef> {
    let name = action.name();
    ACTIONS.iter().find(|a| (a.action)().name() == name)
}

/// Keys the user cannot bind: canonical chord and what it does.
pub static RESERVED: &[(&str, &str)] = &[
    ("cmd-1", "Switch to tab 1"),
    ("cmd-2", "Switch to tab 2"),
    ("cmd-3", "Switch to tab 3"),
    ("cmd-4", "Switch to tab 4"),
    ("cmd-5", "Switch to tab 5"),
    ("cmd-6", "Switch to tab 6"),
    ("cmd-7", "Switch to tab 7"),
    ("cmd-8", "Switch to tab 8"),
    ("cmd-9", "Switch to tab 9"),
    ("cmd-m", "Minimize"),
    ("cmd-ctrl-f", "Enter Full Screen"),
    ("cmd-c", "Copy"),
    ("cmd-v", "Paste"),
    ("cmd-a", "Select All"),
    ("cmd-+", "Bigger Text"),
    ("cmd-=", "Bigger Text"),
    ("cmd-0", "Actual Size"),
    ("cmd-g", "Next Match"),
    ("cmd-shift-g", "Previous Match"),
    ("cmd-h", "Hide Kimbo"),
    ("cmd-alt-h", "Hide Others"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Chord;

    const TABLE: [(&str, &str, Category, &str); 22] = [
        ("new_window", "New window", Category::App, "cmd-n"),
        ("new_tab", "New tab", Category::Tabs, "cmd-t"),
        (
            "reopen_tab",
            "Reopen closed tab",
            Category::Tabs,
            "cmd-shift-t",
        ),
        ("close_tab", "Close tab", Category::Tabs, "cmd-shift-w"),
        ("next_tab", "Next tab", Category::Tabs, "cmd-]"),
        ("prev_tab", "Previous tab", Category::Tabs, "cmd-["),
        (
            "waiting_agent",
            "Go to waiting agent",
            Category::Tabs,
            "cmd-j",
        ),
        ("split_vertical", "Split right", Category::Panes, "cmd-d"),
        (
            "split_horizontal",
            "Split down",
            Category::Panes,
            "cmd-shift-d",
        ),
        ("close_pane", "Close pane", Category::Panes, "cmd-w"),
        ("focus_up", "Focus pane up", Category::Panes, "cmd-up"),
        ("focus_down", "Focus pane down", Category::Panes, "cmd-down"),
        ("focus_left", "Focus pane left", Category::Panes, "cmd-left"),
        (
            "focus_right",
            "Focus pane right",
            Category::Panes,
            "cmd-right",
        ),
        ("command_palette", "Command palette", Category::Nav, "cmd-k"),
        ("projects", "Projects", Category::Nav, "cmd-o"),
        ("settings", "Settings", Category::Nav, "cmd-,"),
        ("find", "Find in terminal", Category::Edit, "cmd-f"),
        ("clear", "Clear terminal buffer", Category::Edit, "cmd-l"),
        (
            "jump_prev_prompt",
            "Jump to previous prompt",
            Category::Nav,
            "cmd-shift-up",
        ),
        (
            "jump_next_prompt",
            "Jump to next prompt",
            Category::Nav,
            "cmd-shift-down",
        ),
        ("quit", "Quit", Category::App, "cmd-q"),
    ];

    #[test]
    fn registry_matches_today() {
        assert_eq!(ACTIONS.len(), 22);
        for (def, (id, label, cat, chord)) in ACTIONS.iter().zip(TABLE) {
            assert_eq!(def.id, id);
            assert_eq!(def.label, label);
            assert_eq!(def.category, cat, "{id}");
            assert_eq!(def.default_chord, chord, "{id}");
        }
        let mut ids: Vec<_> = ACTIONS.iter().map(|a| a.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 22, "ids unique");
        let mut chords: Vec<_> = ACTIONS.iter().map(|a| a.default_chord).collect();
        chords.sort();
        chords.dedup();
        assert_eq!(chords.len(), 22, "chords unique");
        for a in ACTIONS {
            let c = Chord::parse(a.default_chord).unwrap();
            assert!(c.is_bindable(), "{}", a.id);
            assert!(
                !RESERVED.iter().any(|(r, _)| *r == c.canonical()),
                "{} is reserved",
                a.id
            );
        }
        assert_eq!(Category::Nav.label(), "Navigation");
        assert_eq!(Category::Edit.label(), "Editing");
        assert_eq!(Category::App.label(), "Application");
        assert_eq!(Category::Tabs.label(), "Tabs");
        assert_eq!(Category::Panes.label(), "Panes");
    }

    #[test]
    fn every_entry_builds_its_action() {
        let name = |id: &str| (find(id).unwrap().action)().name();
        assert_eq!(name("new_tab"), "kimbo::NewTab");
        assert_eq!(name("split_vertical"), "kimbo::SplitRight");
        assert_eq!(name("split_horizontal"), "kimbo::SplitDown");
        assert_eq!(name("focus_up"), "kimbo::FocusPaneUp");
        assert_eq!(name("command_palette"), "kimbo::ToggleCommandPalette");
        assert_eq!(name("projects"), "kimbo::ToggleProjects");
        assert_eq!(name("settings"), "kimbo::OpenSettings");
        assert_eq!(name("clear"), "kimbo::ClearBuffer");
        assert_eq!(name("quit"), "kimbo::Quit");
        for a in ACTIONS {
            assert!(for_action(&*(a.action)()).is_some(), "{}", a.id);
        }
        assert_eq!(
            for_action(&crate::SplitDown).unwrap().id,
            "split_horizontal"
        );
        assert!(for_action(&crate::Paste).is_none());
        assert!(find("nope").is_none());
    }

    #[test]
    fn reserved_lists_fixed_keys() {
        assert_eq!(
            RESERVED.len(),
            21,
            "9 tabs + 5 named keys + 3 text sizes + 2 match steps + 2 for hiding"
        );
        assert!(RESERVED.contains(&("cmd-h", "Hide Kimbo")));
        assert!(RESERVED.contains(&("cmd-alt-h", "Hide Others")));
        assert!(RESERVED.contains(&("cmd-m", "Minimize")));
        assert!(RESERVED.contains(&("cmd-ctrl-f", "Enter Full Screen")));
        assert!(RESERVED.contains(&("cmd-1", "Switch to tab 1")));
        for (c, _) in RESERVED {
            assert_eq!(Chord::parse(c).unwrap().canonical(), *c);
        }
    }
}
