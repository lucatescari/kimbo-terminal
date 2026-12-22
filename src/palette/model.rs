//! The palette's pure model: the commands, their ranking, the project
//! ranking, counts, modes and paths. Nothing
//! here touches gpui state or the disk; the view (`palette/mod.rs`) reads
//! live chords and hands the result back to the window.
//!
//! The palette keeps no usage history (no recent or most used order),
//! so nothing here is stored.

use kimbo_core::workspace::TabId;
use std::path::{Path, PathBuf};

use gpui::{Action, SharedString};

use crate::look::icons::Icon;
use crate::APP_NAME;

/// What the palette lists: its chips, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteMode {
    Commands,
    Projects,
    Tabs,
    Themes,
}

impl PaletteMode {
    pub const ALL: [PaletteMode; 4] = [
        PaletteMode::Commands,
        PaletteMode::Projects,
        PaletteMode::Tabs,
        PaletteMode::Themes,
    ];

    pub fn chip_label(self) -> &'static str {
        match self {
            PaletteMode::Commands => "Commands",
            PaletteMode::Projects => "Projects",
            PaletteMode::Tabs => "Tabs",
            PaletteMode::Themes => "Themes",
        }
    }

    /// The query field's placeholder in this mode.
    pub fn placeholder(self) -> &'static str {
        match self {
            PaletteMode::Commands => "Run a command, open a project, switch theme…",
            PaletteMode::Projects => "Search a project…",
            PaletteMode::Tabs => "Search open tabs…",
            PaletteMode::Themes => "Switch theme…",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }

    /// The chip after this one (Tab), wrapping.
    pub fn next(self) -> PaletteMode {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    /// The chip before this one (Shift+Tab), wrapping.
    pub fn prev(self) -> PaletteMode {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// The footer's word after `esc`: Escape closes the palette from
    /// Commands and goes back to Commands from the other modes.
    pub fn escape_label(self) -> &'static str {
        match self {
            PaletteMode::Commands => "close",
            PaletteMode::Projects | PaletteMode::Tabs | PaletteMode::Themes => "back",
        }
    }
}

/// The group a command is listed under when the query is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandGroup {
    PanesAndTabs,
    Kimbo,
    Terminal,
}

impl CommandGroup {
    /// The group label.
    pub fn label(self) -> &'static str {
        match self {
            CommandGroup::PanesAndTabs => "Panes and tabs",
            CommandGroup::Kimbo => "Kimbo",
            CommandGroup::Terminal => "Terminal",
        }
    }
}

/// What choosing a command does.
pub enum CommandRun {
    /// Dispatch this action on the window, as its key and menu item do.
    Action(fn() -> Box<dyn Action>),
    /// Stay open and switch the palette to this mode.
    EnterMode(PaletteMode),
}

/// One row of the Commands list.
pub struct PaletteCommand {
    /// The command's stable id.
    pub id: &'static str,
    pub label: SharedString,
    pub icon: Icon,
    pub group: CommandGroup,
    /// Extra words a query matches (score 60).
    pub keywords: &'static [&'static str],
    /// Shown on the right when the command's action has no chord.
    pub text_hint: Option<&'static str>,
    pub run: CommandRun,
}

fn cmd(
    id: &'static str,
    label: impl Into<SharedString>,
    icon: Icon,
    group: CommandGroup,
    keywords: &'static [&'static str],
    text_hint: Option<&'static str>,
    run: CommandRun,
) -> PaletteCommand {
    PaletteCommand {
        id,
        label: label.into(),
        icon,
        group,
        keywords,
        text_hint,
        run,
    }
}

fn action(make: fn() -> Box<dyn Action>) -> CommandRun {
    CommandRun::Action(make)
}

/// The commands, in their groups and order.
pub fn commands() -> Vec<PaletteCommand> {
    let mut all = pane_and_tab_commands();
    all.extend(agent_commands());
    all.extend(kimbo_commands());
    all.extend(terminal_commands());
    all
}

fn pane_and_tab_commands() -> Vec<PaletteCommand> {
    vec![
        cmd(
            "new-tab",
            "New tab",
            Icon::Plus,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            action(|| Box::new(crate::NewTab)),
        ),
        cmd(
            "split-right",
            "Split pane right",
            Icon::Split,
            CommandGroup::PanesAndTabs,
            &["vertical"],
            None,
            action(|| Box::new(crate::SplitRight)),
        ),
        cmd(
            "split-down",
            "Split pane down",
            Icon::SplitDown,
            CommandGroup::PanesAndTabs,
            &["horizontal"],
            None,
            action(|| Box::new(crate::SplitDown)),
        ),
        cmd(
            "new-window",
            "New window",
            Icon::Plus,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            action(|| Box::new(crate::NewWindow)),
        ),
        cmd(
            "close-pane",
            "Close pane",
            Icon::Close,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            action(|| Box::new(crate::ClosePane)),
        ),
        cmd(
            "focus-prev-pane",
            "Focus previous pane",
            Icon::ChevronLeft,
            CommandGroup::PanesAndTabs,
            &["left", "up", "switch"],
            None,
            action(|| Box::new(crate::FocusPaneLeft)),
        ),
        cmd(
            "focus-next-pane",
            "Focus next pane",
            Icon::ChevronRight,
            CommandGroup::PanesAndTabs,
            &["right", "down", "switch"],
            None,
            action(|| Box::new(crate::FocusPaneRight)),
        ),
        cmd(
            "close-tab",
            "Close tab",
            Icon::Close,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            action(|| Box::new(crate::CloseTab)),
        ),
        cmd(
            "reopen-tab",
            "Reopen closed tab",
            Icon::Layers,
            CommandGroup::PanesAndTabs,
            &["undo", "restore"],
            None,
            action(|| Box::new(crate::ReopenClosedTab)),
        ),
        cmd(
            "next-tab",
            "Next tab",
            Icon::ChevronRight,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            action(|| Box::new(crate::NextTab)),
        ),
        cmd(
            "prev-tab",
            "Previous tab",
            Icon::ChevronLeft,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            action(|| Box::new(crate::PrevTab)),
        ),
    ]
}

/// Listed under "Panes and tabs" too.
fn agent_commands() -> Vec<PaletteCommand> {
    vec![
        cmd(
            "waiting-agent",
            "Go to waiting agent",
            Icon::Spark,
            CommandGroup::PanesAndTabs,
            &["next", "jump", "claude", "blocked", "done"],
            None,
            action(|| Box::new(crate::GoToWaitingAgent)),
        ),
        cmd(
            "resume-claude",
            "Resume Claude in this pane",
            Icon::Spark,
            CommandGroup::PanesAndTabs,
            &["continue", "restore"],
            None,
            action(|| Box::new(crate::ResumeClaude)),
        ),
        cmd(
            "resume-all-claude",
            "Resume all Claude sessions",
            Icon::Spark,
            CommandGroup::PanesAndTabs,
            &["continue", "restore"],
            None,
            action(|| Box::new(crate::ResumeAllClaude)),
        ),
    ]
}

fn kimbo_commands() -> Vec<PaletteCommand> {
    const SETTINGS: Option<&str> = Some("Settings");
    vec![
        cmd(
            "settings",
            "Open settings",
            Icon::Sliders,
            CommandGroup::Kimbo,
            &[],
            None,
            action(|| Box::new(crate::OpenSettings)),
        ),
        cmd(
            "theme",
            "Change theme…",
            Icon::Theme,
            CommandGroup::Kimbo,
            &["appearance"],
            Some("Themes"),
            CommandRun::EnterMode(PaletteMode::Themes),
        ),
        cmd(
            "font",
            "Change font…",
            Icon::Type,
            CommandGroup::Kimbo,
            &[],
            SETTINGS,
            action(|| Box::new(crate::OpenSettingsFont)),
        ),
        cmd(
            "keybinds",
            "Edit keybinds…",
            Icon::Keyboard,
            CommandGroup::Kimbo,
            &[],
            SETTINGS,
            action(|| Box::new(crate::OpenSettingsKeybinds)),
        ),
        cmd(
            "workspace",
            "Open project…",
            Icon::Folder,
            CommandGroup::Kimbo,
            &[
                "workspace",
                "project",
                "launcher",
                "directory",
                "repo",
                "git",
            ],
            None,
            CommandRun::EnterMode(PaletteMode::Projects),
        ),
        cmd(
            "quit",
            format!("Quit {APP_NAME}"),
            Icon::Close,
            CommandGroup::Kimbo,
            &[],
            None,
            action(|| Box::new(crate::Quit)),
        ),
    ]
}

fn terminal_commands() -> Vec<PaletteCommand> {
    vec![
        cmd(
            "clear",
            "Clear terminal buffer",
            Icon::Terminal,
            CommandGroup::Terminal,
            &[],
            None,
            action(|| Box::new(crate::ClearBuffer)),
        ),
        cmd(
            "find",
            "Find in terminal",
            Icon::Search,
            CommandGroup::Terminal,
            &[],
            None,
            action(|| Box::new(crate::Find)),
        ),
        cmd(
            "prev-prompt",
            "Jump to previous prompt",
            Icon::ArrowUp,
            CommandGroup::Terminal,
            &["scroll"],
            None,
            action(|| Box::new(crate::JumpToPrevPrompt)),
        ),
        cmd(
            "next-prompt",
            "Jump to next prompt",
            Icon::ArrowDown,
            CommandGroup::Terminal,
            &["scroll"],
            None,
            action(|| Box::new(crate::JumpToNextPrompt)),
        ),
        cmd(
            "copy",
            "Copy selection",
            Icon::Copy,
            CommandGroup::Terminal,
            &[],
            None,
            action(|| Box::new(crate::Copy)),
        ),
    ]
}

/// Whether every char of `q` appears in `text` in order.
fn is_subsequence(q: &str, text: &str) -> bool {
    let mut want = q.chars().peekable();
    for ch in text.chars() {
        if want.peek() == Some(&ch) {
            want.next();
        }
    }
    want.peek().is_none()
}

/// The command score for query `q` (trimmed and lower-cased by the
/// caller): the label contains `q` (100 if it starts with it, else 80), a
/// keyword contains it (60), the hint contains it (40), `q` is a
/// subsequence of the label (20), else 0. `hint` is the row's live chord
/// display or its text hint. Inputs are compared lower-cased.
pub fn score_command(label: &str, keywords: &[&str], hint: &str, q: &str) -> u32 {
    let label = label.to_lowercase();
    if label.contains(q) {
        return if label.starts_with(q) { 100 } else { 80 };
    }
    if keywords.iter().any(|k| k.to_lowercase().contains(q)) {
        return 60;
    }
    if hint.to_lowercase().contains(q) {
        return 40;
    }
    if is_subsequence(q, &label) {
        return 20;
    }
    0
}

/// The indices of `scores` above 0, best first; equal scores keep their
/// input order.
pub fn rank(scores: &[u32]) -> Vec<usize> {
    let mut hits: Vec<usize> = (0..scores.len()).filter(|&i| scores[i] > 0).collect();
    hits.sort_by(|&a, &b| scores[b].cmp(&scores[a]));
    hits
}

/// A project the Projects mode lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub path: PathBuf,
}

/// The most projects listed at once.
const MAX_PROJECTS: usize = 50;

/// The project score for query `q` (trimmed and lower-cased): the name
/// is `q` (120), starts with it (100), contains it (80), the path contains
/// it (50), `q` is a subsequence of the name (25), else 0. Inputs are
/// compared lower-cased.
pub fn score_project(name: &str, path: &str, q: &str) -> u32 {
    let name = name.to_lowercase();
    if name == q {
        return 120;
    }
    if name.starts_with(q) {
        return 100;
    }
    if name.contains(q) {
        return 80;
    }
    if path.to_lowercase().contains(q) {
        return 50;
    }
    if is_subsequence(q, &name) {
        return 25;
    }
    0
}

/// The projects to list for query `q`: with an empty query the first 50 in
/// order, else the ranked matches, at most 50.
pub fn filter_projects(projects: &[Project], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return (0..projects.len().min(MAX_PROJECTS)).collect();
    }
    let scores: Vec<u32> = projects
        .iter()
        .map(|p| score_project(&p.name, &p.path.to_string_lossy(), &q))
        .collect();
    let mut hits = rank(&scores);
    hits.truncate(MAX_PROJECTS);
    hits
}

/// An open tab in the Tabs list.
#[derive(Clone, Debug)]
pub struct OpenTab {
    pub id: TabId,
    pub label: String,
    /// What its programs do, when there is something to say.
    pub status: Option<String>,
}

/// The footer's count: `1 result` or `N results` in Commands, with `tab` in
/// Tabs and `theme` in Themes.
pub fn count_text(mode: PaletteMode, n: usize) -> String {
    let noun = match mode {
        PaletteMode::Commands => "result",
        PaletteMode::Projects => "project",
        PaletteMode::Tabs => "tab",
        PaletteMode::Themes => "theme",
    };
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// The selection after moving `delta` rows in a list `len` long: clamped
/// to the ends, no wrap; 0 for an empty list.
pub fn clamp_selection(selected: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    selected.saturating_add_signed(delta).min(len - 1)
}

/// `path` for display, with `home` shown as `~` when it is a whole
/// component prefix (`/Users/a/p` is `~/p`, `/Users/ab` stays).
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    if let Some(rest) = home.and_then(|h| path.strip_prefix(h).ok()) {
        if rest.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{for_action, Chord};

    /// The hint a row shows with no rebinds: the default chord of its
    /// action (`ToggleProjects` for Open project), else its text hint.
    fn default_hint(c: &PaletteCommand) -> String {
        let def = match &c.run {
            CommandRun::Action(make) => for_action(make().as_ref()),
            CommandRun::EnterMode(PaletteMode::Projects) => crate::keys::find("projects"),
            CommandRun::EnterMode(_) => None,
        };
        match def {
            Some(d) => Chord::parse(d.default_chord).unwrap().display(),
            None => c.text_hint.unwrap_or("").to_string(),
        }
    }

    fn ranked_labels(q: &str) -> Vec<String> {
        let cmds = commands();
        let scores: Vec<u32> = cmds
            .iter()
            .map(|c| {
                score_command(
                    &c.label.to_lowercase(),
                    c.keywords,
                    &default_hint(c).to_lowercase(),
                    q,
                )
            })
            .collect();
        rank(&scores)
            .into_iter()
            .map(|i| cmds[i].label.to_string())
            .collect()
    }

    /// id, label, icon, group, keywords, text hint, what it runs.
    type Row = (
        &'static str,
        &'static str,
        Icon,
        CommandGroup,
        &'static [&'static str],
        Option<&'static str>,
        &'static str,
    );

    const PANE_AND_TAB_ROWS: &[Row] = &[
        (
            "new-tab",
            "New tab",
            Icon::Plus,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            "kimbo::NewTab",
        ),
        (
            "split-right",
            "Split pane right",
            Icon::Split,
            CommandGroup::PanesAndTabs,
            &["vertical"],
            None,
            "kimbo::SplitRight",
        ),
        (
            "split-down",
            "Split pane down",
            Icon::SplitDown,
            CommandGroup::PanesAndTabs,
            &["horizontal"],
            None,
            "kimbo::SplitDown",
        ),
        (
            "new-window",
            "New window",
            Icon::Plus,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            "kimbo::NewWindow",
        ),
        (
            "close-pane",
            "Close pane",
            Icon::Close,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            "kimbo::ClosePane",
        ),
        (
            "focus-prev-pane",
            "Focus previous pane",
            Icon::ChevronLeft,
            CommandGroup::PanesAndTabs,
            &["left", "up", "switch"],
            None,
            "kimbo::FocusPaneLeft",
        ),
        (
            "focus-next-pane",
            "Focus next pane",
            Icon::ChevronRight,
            CommandGroup::PanesAndTabs,
            &["right", "down", "switch"],
            None,
            "kimbo::FocusPaneRight",
        ),
        (
            "close-tab",
            "Close tab",
            Icon::Close,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            "kimbo::CloseTab",
        ),
        (
            "reopen-tab",
            "Reopen closed tab",
            Icon::Layers,
            CommandGroup::PanesAndTabs,
            &["undo", "restore"],
            None,
            "kimbo::ReopenClosedTab",
        ),
        (
            "next-tab",
            "Next tab",
            Icon::ChevronRight,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            "kimbo::NextTab",
        ),
        (
            "prev-tab",
            "Previous tab",
            Icon::ChevronLeft,
            CommandGroup::PanesAndTabs,
            &[],
            None,
            "kimbo::PrevTab",
        ),
        (
            "waiting-agent",
            "Go to waiting agent",
            Icon::Spark,
            CommandGroup::PanesAndTabs,
            &["next", "jump", "claude", "blocked", "done"],
            None,
            "kimbo::GoToWaitingAgent",
        ),
        (
            "resume-claude",
            "Resume Claude in this pane",
            Icon::Spark,
            CommandGroup::PanesAndTabs,
            &["continue", "restore"],
            None,
            "kimbo::ResumeClaude",
        ),
        (
            "resume-all-claude",
            "Resume all Claude sessions",
            Icon::Spark,
            CommandGroup::PanesAndTabs,
            &["continue", "restore"],
            None,
            "kimbo::ResumeAllClaude",
        ),
    ];

    const KIMBO_ROWS: &[Row] = &[
        (
            "settings",
            "Open settings",
            Icon::Sliders,
            CommandGroup::Kimbo,
            &[],
            None,
            "kimbo::OpenSettings",
        ),
        (
            "theme",
            "Change theme…",
            Icon::Theme,
            CommandGroup::Kimbo,
            &["appearance"],
            Some("Themes"),
            "mode:Themes",
        ),
        (
            "font",
            "Change font…",
            Icon::Type,
            CommandGroup::Kimbo,
            &[],
            Some("Settings"),
            "kimbo::OpenSettingsFont",
        ),
        (
            "keybinds",
            "Edit keybinds…",
            Icon::Keyboard,
            CommandGroup::Kimbo,
            &[],
            Some("Settings"),
            "kimbo::OpenSettingsKeybinds",
        ),
        (
            "workspace",
            "Open project…",
            Icon::Folder,
            CommandGroup::Kimbo,
            &[
                "workspace",
                "project",
                "launcher",
                "directory",
                "repo",
                "git",
            ],
            None,
            "mode:Projects",
        ),
        (
            "quit",
            "Quit {APP_NAME}",
            Icon::Close,
            CommandGroup::Kimbo,
            &[],
            None,
            "kimbo::Quit",
        ),
    ];

    const TERMINAL_ROWS: &[Row] = &[
        (
            "clear",
            "Clear terminal buffer",
            Icon::Terminal,
            CommandGroup::Terminal,
            &[],
            None,
            "kimbo::ClearBuffer",
        ),
        (
            "find",
            "Find in terminal",
            Icon::Search,
            CommandGroup::Terminal,
            &[],
            None,
            "kimbo::Find",
        ),
        (
            "prev-prompt",
            "Jump to previous prompt",
            Icon::ArrowUp,
            CommandGroup::Terminal,
            &["scroll"],
            None,
            "kimbo::JumpToPrevPrompt",
        ),
        (
            "next-prompt",
            "Jump to next prompt",
            Icon::ArrowDown,
            CommandGroup::Terminal,
            &["scroll"],
            None,
            "kimbo::JumpToNextPrompt",
        ),
        (
            "copy",
            "Copy selection",
            Icon::Copy,
            CommandGroup::Terminal,
            &[],
            None,
            "kimbo::Copy",
        ),
    ];

    #[test]
    fn commands_match_today() {
        use CommandGroup::*;
        let want = [PANE_AND_TAB_ROWS, KIMBO_ROWS, TERMINAL_ROWS].concat();
        assert_eq!(want.len(), 25);
        let got = commands();
        assert_eq!(got.len(), 25);
        for (c, (id, label, icon, group, keywords, hint, run)) in got.iter().zip(want) {
            let label = label.replace("{APP_NAME}", APP_NAME);
            assert_eq!(c.id, id);
            assert_eq!(c.label.as_ref(), label, "{id}");
            assert_eq!(c.icon, icon, "{id}");
            assert_eq!(c.group, group, "{id}");
            assert_eq!(c.keywords, keywords, "{id}");
            assert_eq!(c.text_hint, hint, "{id}");
            let ran = match &c.run {
                CommandRun::Action(make) => make().name().to_string(),
                CommandRun::EnterMode(m) => format!("mode:{m:?}"),
            };
            assert_eq!(ran, run, "{id}");
        }
        let mut ids: Vec<_> = got.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 25, "ids are unique");
        assert_eq!(PanesAndTabs.label(), "Panes and tabs");
        assert_eq!(Kimbo.label(), "Kimbo");
        assert_eq!(Terminal.label(), "Terminal");
    }

    /// Rebindable actions the palette leaves out, and why.
    const NOT_IN_PALETTE: &[(&str, &str)] = &[
        ("command_palette", "it is the palette"),
        ("focus_up", "the same as Focus previous pane"),
        ("focus_down", "the same as Focus next pane"),
    ];

    /// Someone who does not know a shortcut finds its command in the
    /// palette: a new entry in the key registry goes there too, or on
    /// [`NOT_IN_PALETTE`] with its reason.
    #[test]
    fn every_rebindable_action_is_in_the_palette() {
        let reachable: Vec<&str> = commands()
            .iter()
            .filter_map(|c| match &c.run {
                CommandRun::Action(make) => for_action(make().as_ref()).map(|def| def.id),
                CommandRun::EnterMode(PaletteMode::Projects) => Some("projects"),
                CommandRun::EnterMode(_) => None,
            })
            .collect();
        let left_out: Vec<&str> = crate::keys::ACTIONS
            .iter()
            .map(|def| def.id)
            .filter(|id| !reachable.contains(id))
            .collect();
        let explained: Vec<&str> = NOT_IN_PALETTE.iter().map(|(id, _)| *id).collect();
        let forgotten: Vec<_> = left_out
            .iter()
            .filter(|id| !explained.contains(id))
            .collect();
        assert!(forgotten.is_empty(), "not in the palette: {forgotten:?}");
        let stale: Vec<_> = explained
            .iter()
            .filter(|id| !left_out.contains(id))
            .collect();
        assert!(stale.is_empty(), "in the palette or gone: {stale:?}");
    }

    #[test]
    fn score_matches_today() {
        assert_eq!(score_command("new tab", &[], "⌘t", "new"), 100);
        assert_eq!(score_command("new tab", &[], "⌘t", "tab"), 80);
        let kw: &[&str] = &["vertical"];
        assert_eq!(score_command("split pane right", kw, "⌘d", "vertical"), 60);
        assert_eq!(score_command("split pane right", kw, "⌘d", "⌘d"), 40);
        assert_eq!(score_command("split pane right", kw, "⌘d", "spr"), 20);
        assert_eq!(score_command("split pane right", kw, "⌘d", "zzz"), 0);
    }

    #[test]
    fn ranking_is_stable() {
        assert_eq!(
            ranked_labels("tab"),
            [
                "New tab",
                "Close tab",
                "Reopen closed tab",
                "Next tab",
                "Previous tab",
                "Clear terminal buffer"
            ]
        );
        assert_eq!(
            ranked_labels("close"),
            ["Close pane", "Close tab", "Reopen closed tab"]
        );
        assert_eq!(rank(&[0, 20, 80, 20, 100, 0]), [4, 2, 1, 3]);
        assert!(rank(&[]).is_empty());
    }

    #[test]
    fn project_scores_match_today() {
        let (name, path) = ("kimbo-terminal", "/u/Projects/kimbo-terminal");
        let p = path.to_lowercase();
        assert_eq!(score_project(name, &p, "kimbo-terminal"), 120);
        assert_eq!(score_project(name, &p, "kimbo"), 100);
        assert_eq!(score_project(name, &p, "term"), 80);
        assert_eq!(score_project(name, &p, "projects"), 50);
        assert_eq!(score_project(name, &p, "kt"), 25);
        assert_eq!(score_project(name, &p, "zz"), 0);

        let projects: Vec<Project> = (0..60)
            .map(|i| Project {
                name: format!("proj-{i:02}"),
                path: PathBuf::from(format!("/u/code/proj-{i:02}")),
            })
            .collect();
        assert_eq!(filter_projects(&projects, ""), (0..50).collect::<Vec<_>>());
        assert_eq!(filter_projects(&projects, "proj").len(), 50);
        // Ranked: names starting with the query (100) in order, then the
        // ones that hold it only as a subsequence (25), in order.
        let hits = filter_projects(&projects, "proj-1");
        assert_eq!(
            hits,
            [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 1, 21, 31, 41, 51]
        );
        assert_eq!(filter_projects(&projects, "proj-07"), [7]);
        // Mixed case in the name still matches a lower-cased query.
        let upper = [Project {
            name: "Kimbo".into(),
            path: PathBuf::from("/u/Kimbo"),
        }];
        assert_eq!(filter_projects(&upper, "kim"), [0]);
    }

    #[test]
    fn counts_and_selection() {
        assert_eq!(count_text(PaletteMode::Commands, 1), "1 result");
        assert_eq!(count_text(PaletteMode::Commands, 16), "16 results");
        assert_eq!(count_text(PaletteMode::Projects, 0), "0 projects");
        assert_eq!(count_text(PaletteMode::Projects, 1), "1 project");
        assert_eq!(count_text(PaletteMode::Tabs, 2), "2 tabs");
        assert_eq!(count_text(PaletteMode::Tabs, 1), "1 tab");
        assert_eq!(count_text(PaletteMode::Themes, 1), "1 theme");
        assert_eq!(count_text(PaletteMode::Themes, 4), "4 themes");
        assert_eq!(clamp_selection(0, 5, -1), 0);
        assert_eq!(clamp_selection(4, 5, 1), 4);
        assert_eq!(clamp_selection(2, 5, 1), 3);
        assert_eq!(clamp_selection(3, 0, 1), 0);
        assert_eq!(clamp_selection(9, 5, 0), 4);
    }

    #[test]
    fn modes_cycle_and_label() {
        use PaletteMode::*;
        assert_eq!(PaletteMode::ALL, [Commands, Projects, Tabs, Themes]);
        assert_eq!(Commands.next(), Projects);
        assert_eq!(Projects.next(), Tabs);
        assert_eq!(Tabs.next(), Themes);
        assert_eq!(Themes.next(), Commands);
        assert_eq!(Commands.prev(), Themes);
        assert_eq!(Tabs.prev(), Projects);
        assert_eq!(
            Commands.placeholder(),
            "Run a command, open a project, switch theme…"
        );
        assert_eq!(Themes.placeholder(), "Switch theme…");
        assert_eq!(Themes.chip_label(), "Themes");
        assert_eq!(Themes.escape_label(), "back");
        assert_eq!(Projects.placeholder(), "Search a project…");
        assert_eq!(Tabs.placeholder(), "Search open tabs…");
        assert_eq!(Commands.chip_label(), "Commands");
        assert_eq!(Projects.chip_label(), "Projects");
        assert_eq!(Tabs.chip_label(), "Tabs");
        assert_eq!(Commands.escape_label(), "close");
        assert_eq!(Projects.escape_label(), "back");
        assert_eq!(Tabs.escape_label(), "back");
    }

    #[test]
    fn tilde_abbreviates_only_whole_components() {
        let home = Path::new("/Users/a");
        assert_eq!(tilde(Path::new("/Users/a/p"), Some(home)), "~/p");
        assert_eq!(tilde(Path::new("/Users/a"), Some(home)), "~");
        assert_eq!(tilde(Path::new("/Users/ab/p"), Some(home)), "/Users/ab/p");
        assert_eq!(tilde(Path::new("/Users/a/p"), None), "/Users/a/p");
    }
}
