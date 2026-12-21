//! The command palette (⌘K): a per-window view over the window's content
//! with a query field, the mode chips, a ranked list and a footer.
//!
//! The palette never runs anything itself. It hands a gpui action (or a
//! project path, a tab index or a theme slug) back to its window through
//! [`PaletteEvent`]; the window closes it, gives the focus back to the
//! pane, and dispatches the action through the same handlers as the keys
//! and the menus.
//!
//! Focus: the query field holds the focus while the palette is open. A
//! command key (⌘T, ⌘D, ⌘W) still reaches the window's handlers, because
//! the palette is a child of the window's root; the handler moves the
//! focus to a terminal, the field loses it, and the palette asks to be
//! dismissed.

pub use crate::ui::field;
pub mod model;
pub mod projects;
pub mod themes;

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    actions, div, px, relative, Action, AnyElement, App, Context, Div, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, Hsla, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Role, ScrollEvent, ScrollHandle, SharedString, Stateful,
    Subscription, Task, Window,
};

use crate::keys::keymap::chord_for_action;
use crate::keys::Chord;
use crate::look::metrics::{
    palette_frame, CHIP_HEIGHT, CHIP_PAD_X, ICON_SIZE, KEY_CAP_HEIGHT_IN_CHIP, LINE, LIST_ROW_GAP,
    LIST_ROW_HEIGHT, LIST_ROW_PAD_X, PALETTE_CHIP_GAP, PALETTE_CHIP_KEYS_GAP,
    PALETTE_CHIP_KEYS_PAD_RIGHT, PALETTE_CHIP_ROW_PAD_BOTTOM, PALETTE_CHIP_ROW_PAD_X,
    PALETTE_FOOTER_GAP, PALETTE_FOOTER_HEIGHT, PALETTE_FOOTER_ITEM_GAP, PALETTE_FOOTER_PAD_X,
    PALETTE_GROUP_PAD_BOTTOM, PALETTE_GROUP_PAD_TOP, PALETTE_GROUP_PAD_TOP_FIRST,
    PALETTE_GROUP_PAD_X, PALETTE_INPUT_GAP, PALETTE_INPUT_PAD_BOTTOM, PALETTE_INPUT_PAD_LEFT,
    PALETTE_INPUT_PAD_RIGHT, PALETTE_INPUT_PAD_TOP, PALETTE_LIST_PAD, PALETTE_ROW_KEY_GAP,
    PALETTE_SEARCH_ICON, PALETTE_TOP, RADIUS_DIALOG, RADIUS_ROW,
};
use crate::look::ui::{floating_layer, icon, key_cap};
use crate::look::{self, text, Icon, Look, TokenKey};
use crate::ui::motion::{self, MotionState};
use crate::ui::{scrim, tokens, ModalMotion};
use crate::{
    SelectTab1, SelectTab2, SelectTab3, SelectTab4, SelectTab5, SelectTab6, SelectTab7, SelectTab8,
    SelectTab9, ToggleProjects,
};
use field::{QueryField, QueryFieldEvent};
use kimbo_core::workspace::TabId;
use model::{
    clamp_selection, commands, count_text, filter_projects, rank, score_command, tilde, CommandRun,
    PaletteCommand, PaletteMode, Project,
};
use projects::ProjectSource;
use themes::{base_word, filter_themes, theme_rows};

use crate::themes::library::InstalledTheme;

/// The key context the palette's bindings use ([`key_bindings`]).
pub const KEY_CONTEXT: &str = "CommandPalette";

/// The palette's keys, while its field has focus.
pub fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    vec![
        KeyBinding::new("up", SelectPrev, context),
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("escape", Dismiss, context),
        KeyBinding::new("tab", NextMode, context),
        KeyBinding::new("shift-tab", PrevMode, context),
    ]
}

actions!(
    palette,
    [
        /// The row above, no wrap (↑).
        SelectPrev,
        /// The row below, no wrap (↓).
        SelectNext,
        /// Run the selected row (↵).
        Confirm,
        /// Close from Commands, back to Commands from the other modes (esc).
        Dismiss,
        /// The next mode chip, wrapping (Tab).
        NextMode,
        /// The previous mode chip, wrapping (Shift+Tab).
        PrevMode,
    ]
);

/// What the palette asks its window to do.
pub enum PaletteEvent {
    /// Close the palette.
    Dismiss,
    /// Close the palette, then dispatch this action on the pane.
    Run(Box<dyn Action>),
    /// Close the palette and open a tab at this folder.
    OpenProject(PathBuf),
    /// Close the palette and bring this tab to the front (nothing more
    /// when it closed meanwhile).
    ActivateTab(TabId),
    /// Close the palette and make this theme the configured one (every
    /// window follows).
    ApplyTheme(String),
}

/// Projects mode while the scan runs.
const SCANNING_TEXT: &str = "Scanning workspaces…";
/// Projects mode when the scan found nothing (or there is no source).
const NO_PROJECTS_TEXT: &str = "No projects found. Add scan directories in Settings → Workspaces.";
/// Projects mode when projects exist but none matches the query.
const NO_MATCHING_PROJECTS_TEXT: &str = "No matching projects.";

/// The action that brings tab `ix` to the front with a key (⌘1 to ⌘9), for
/// the first nine tabs.
fn select_tab_action(ix: usize) -> Option<Box<dyn Action>> {
    Some(match ix {
        0 => Box::new(SelectTab1),
        1 => Box::new(SelectTab2),
        2 => Box::new(SelectTab3),
        3 => Box::new(SelectTab4),
        4 => Box::new(SelectTab5),
        5 => Box::new(SelectTab6),
        6 => Box::new(SelectTab7),
        7 => Box::new(SelectTab8),
        8 => Box::new(SelectTab9),
        _ => return None,
    })
}

/// Test lookup key of row `ix`.
pub fn row_selector(ix: usize) -> String {
    format!("palette-row-{ix}")
}

/// The command palette of one window.
pub struct CommandPalette {
    mode: PaletteMode,
    /// The focus handle of the pane commands run in (the window's own
    /// handle when it has no terminal).
    target: Option<FocusHandle>,
    /// The window's tabs (identity and label) when the palette opened.
    tabs: Vec<(TabId, String)>,
    field: Entity<QueryField>,
    commands: Vec<PaletteCommand>,
    /// The projects the scan found (`None` until it has run). Kept for the
    /// palette's life: entering Projects again shows them at once.
    projects: Option<Vec<Project>>,
    /// The home `~` stands for in the projects' paths.
    project_home: Option<PathBuf>,
    /// The project scan is running.
    loading: bool,
    /// The project scan; dropped with the palette, so a result arriving
    /// after the palette closed goes nowhere.
    _scan: Option<Task<()>>,
    /// The themes Themes mode lists, read when the mode is entered.
    themes: Vec<InstalledTheme>,
    /// The rows shown, in order: indices into `commands`, `projects`,
    /// `tabs` or `themes`, by mode.
    rows: Vec<usize>,
    /// The rows are the whole list under group labels (empty query).
    grouped: bool,
    selected: usize,
    scroll: ScrollHandle,
    /// Where the pointer was at the last mouse move over a row: a row
    /// moving under a still pointer (the list scrolled after a key) does
    /// not take the selection.
    last_pointer: Option<Point<Pixels>>,
    /// The dialog entering.
    modal: ModalMotion,
    /// The selected row's fill fading over from the row before: the
    /// row it left, and how many times the selection moved (the motion
    /// eases toward that count, so its fraction is the fade).
    row_motion: MotionState,
    fade_from: Option<usize>,
    shown_selected: usize,
    /// The rows the selection last moved among: a new list (another
    /// query, another mode) takes its selection at once.
    shown_rows: Vec<usize>,
    moves: u32,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaletteEvent> for CommandPalette {}

impl Focusable for CommandPalette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl CommandPalette {
    pub fn new(
        mode: PaletteMode,
        target: Option<FocusHandle>,
        tabs: Vec<(TabId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| QueryField::new(mode.placeholder().into(), cx));
        let changed = cx.subscribe(&field, |this: &mut Self, _, event, cx| match event {
            QueryFieldEvent::Changed => this.refilter(cx),
        });
        let field_focus = field.focus_handle(cx);
        // The focus leaving the palette (to a terminal, after a command
        // key) closes it. gpui also reports a focus out when the window
        // stops being key; the palette stays open then, and has
        // the keys again when the window comes back.
        let focus_out = cx.on_focus_out(&field_focus, window, |_, _, window, cx| {
            if window.is_window_active() {
                cx.emit(PaletteEvent::Dismiss)
            }
        });
        window.focus(&field_focus, cx);
        let mut this = CommandPalette {
            mode,
            target,
            tabs,
            field,
            commands: commands(),
            projects: None,
            project_home: None,
            loading: false,
            _scan: None,
            themes: Vec::new(),
            rows: Vec::new(),
            grouped: false,
            selected: 0,
            scroll: ScrollHandle::new(),
            last_pointer: None,
            modal: ModalMotion::new(),
            row_motion: MotionState::new(),
            fade_from: None,
            shown_selected: 0,
            shown_rows: Vec::new(),
            moves: 0,
            _subscriptions: vec![changed, focus_out],
        };
        if mode == PaletteMode::Projects {
            this.load_projects(cx);
        }
        if mode == PaletteMode::Themes {
            this.themes = theme_rows(cx);
        }
        this.refilter(cx);
        this
    }

    /// Starts the project scan the first time Projects mode is entered in
    /// this palette's life. The config is loaded and the folders scanned on
    /// the background executor; the result is kept, and shown if the
    /// palette is still in Projects mode when it arrives. Without a
    /// [`ProjectSource`] nothing is scanned.
    fn load_projects(&mut self, cx: &mut Context<Self>) {
        if self.projects.is_some() || self.loading {
            return;
        }
        let Some(source) = cx.try_global::<ProjectSource>().cloned() else {
            return;
        };
        self.project_home = Some(source.home.clone());
        self.loading = true;
        let config = ProjectSource::config_from(cx);
        let scan = cx.background_spawn(async move { source.scan_with(config.as_ref()) });
        self._scan = Some(cx.spawn(async move |this, cx| {
            let found = scan.await;
            // The palette is gone (closed): the result is dropped.
            this.update(cx, |this, cx| {
                this.loading = false;
                this.projects = Some(found);
                if this.mode == PaletteMode::Projects {
                    this.refilter(cx);
                }
            })
            .ok();
        }));
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// Row `row`'s path hint in Projects mode (`~` for the home), else
    /// `None`.
    pub fn detail(&self, row: usize) -> Option<String> {
        if self.mode != PaletteMode::Projects {
            return None;
        }
        let project = self.projects.as_ref()?.get(*self.rows.get(row)?)?;
        Some(tilde(&project.path, self.project_home.as_deref()))
    }

    pub fn mode(&self) -> PaletteMode {
        self.mode
    }

    /// Switches to `mode`: the query empties, the first row (in Themes the
    /// active theme) is selected and the field shows the mode's
    /// placeholder.
    pub fn set_mode(&mut self, mode: PaletteMode, _window: &mut Window, cx: &mut Context<Self>) {
        self.mode = mode;
        if mode == PaletteMode::Projects {
            self.load_projects(cx);
        }
        if mode == PaletteMode::Themes {
            self.themes = theme_rows(cx);
        }
        self.field.update(cx, |field, cx| {
            field.set_placeholder(mode.placeholder().into(), cx);
            field.set_text("", cx);
        });
        self.refilter(cx);
    }

    pub fn field(&self) -> &Entity<QueryField> {
        &self.field
    }

    /// The placeholder the query field shows.
    pub fn placeholder(&self, cx: &App) -> SharedString {
        self.field.read(cx).placeholder().clone()
    }

    pub fn query(&self, cx: &App) -> String {
        self.field.read(cx).text().to_string()
    }

    pub fn tab_labels(&self) -> Vec<String> {
        self.tabs.iter().map(|(_, label)| label.clone()).collect()
    }

    pub fn labels(&self) -> Vec<SharedString> {
        (0..self.rows.len()).map(|row| self.label_of(row)).collect()
    }

    /// The label of row `row` (which must exist).
    fn label_of(&self, row: usize) -> SharedString {
        let ix = self.rows[row];
        match self.mode {
            PaletteMode::Commands => self.commands[ix].label.clone(),
            PaletteMode::Projects => self.project(ix).name.clone().into(),
            PaletteMode::Tabs => self.tabs[ix].1.clone().into(),
            PaletteMode::Themes => self.themes[ix].name.clone().into(),
        }
    }

    fn project(&self, ix: usize) -> &Project {
        &self.projects.as_ref().expect("rows come from the scan")[ix]
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The footer's count of the rows shown.
    pub fn count_text(&self) -> String {
        count_text(self.mode, self.rows.len())
    }

    /// The text shown instead of rows when there are none.
    pub fn empty_text(&self) -> Option<&'static str> {
        if !self.rows.is_empty() {
            return None;
        }
        Some(match self.mode {
            PaletteMode::Commands => "No matching commands.",
            PaletteMode::Projects if self.loading => SCANNING_TEXT,
            PaletteMode::Projects => match &self.projects {
                Some(p) if !p.is_empty() => NO_MATCHING_PROJECTS_TEXT,
                _ => NO_PROJECTS_TEXT,
            },
            PaletteMode::Tabs => "No matching tabs.",
            PaletteMode::Themes => "No matching themes.",
        })
    }

    /// The live chord of command `command`'s action (Open project… shows
    /// the projects palette's chord).
    fn chord_of(command: &PaletteCommand, cx: &App) -> Option<Chord> {
        match &command.run {
            CommandRun::Action(make) => chord_for_action(cx, make().as_ref()),
            CommandRun::EnterMode(PaletteMode::Projects) => chord_for_action(cx, &ToggleProjects),
            CommandRun::EnterMode(_) => None,
        }
    }

    /// What command `command` shows on its right: one key cap per part of
    /// its live chord, else its text hint as one part.
    fn hint_of(command: &PaletteCommand, cx: &App) -> Vec<String> {
        match Self::chord_of(command, cx) {
            Some(chord) => chord.display_parts(),
            None => command
                .text_hint
                .map(|h| vec![h.to_string()])
                .unwrap_or_default(),
        }
    }

    /// The key caps row `row` shows, or its text hint as one part.
    pub fn hint_parts(&self, row: usize, cx: &App) -> Vec<String> {
        let Some(&ix) = self.rows.get(row) else {
            return Vec::new();
        };
        match self.mode {
            PaletteMode::Commands => Self::hint_of(&self.commands[ix], cx),
            PaletteMode::Projects => self.detail(row).into_iter().collect(),
            PaletteMode::Tabs => Self::tab_chord(ix, cx)
                .map(|c| c.display_parts())
                .unwrap_or_default(),
            PaletteMode::Themes => vec![base_word(self.themes[ix].base).to_string()],
        }
    }

    /// The live chord that brings tab `ix` to the front (⌘1 to ⌘9).
    fn tab_chord(ix: usize, cx: &App) -> Option<Chord> {
        select_tab_action(ix).and_then(|a| chord_for_action(cx, a.as_ref()))
    }

    /// Row `row` can run: its action has a handler on the way from the
    /// target pane up (or a global one). Mode switches always can.
    pub fn is_available(&self, row: usize, window: &Window, cx: &App) -> bool {
        let Some(&ix) = self.rows.get(row) else {
            return false;
        };
        if self.mode != PaletteMode::Commands {
            return true;
        }
        match &self.commands[ix].run {
            CommandRun::EnterMode(_) => true,
            CommandRun::Action(make) => {
                let action = make();
                match &self.target {
                    Some(target) => window.is_action_available_in(action.as_ref(), target, cx),
                    None => window.is_action_available(action.as_ref(), cx),
                }
            }
        }
    }

    /// Recomputes the rows for the query: an empty query lists every
    /// command under its group, unscored; any other query one
    /// ranked list. The first row is selected.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let q = self.field.read(cx).text().trim().to_lowercase();
        match self.mode {
            PaletteMode::Commands if q.is_empty() => {
                self.rows = (0..self.commands.len()).collect();
                self.grouped = true;
            }
            PaletteMode::Commands => {
                let scores: Vec<u32> = self
                    .commands
                    .iter()
                    .map(|c| {
                        let hint = match Self::chord_of(c, cx) {
                            Some(chord) => chord.display(),
                            None => c.text_hint.unwrap_or_default().to_string(),
                        };
                        score_command(&c.label, c.keywords, &hint, &q)
                    })
                    .collect();
                self.rows = rank(&scores);
                self.grouped = false;
            }
            PaletteMode::Projects => {
                self.rows = match (&self.projects, self.loading) {
                    (Some(projects), false) => filter_projects(projects, &q),
                    _ => Vec::new(),
                };
                self.grouped = false;
            }
            PaletteMode::Tabs => {
                let scores: Vec<u32> = self
                    .tabs
                    .iter()
                    .map(|(_, label)| score_command(label, &[], "", &q))
                    .collect();
                self.rows = rank(&scores);
                self.grouped = false;
            }
            PaletteMode::Themes => {
                self.rows = filter_themes(&self.themes, &q);
                self.grouped = false;
            }
        }
        // Themes with an empty query: the theme in use, as the mode opens.
        let active = look::current(cx).theme.slug.clone();
        self.selected = match self.mode {
            PaletteMode::Themes if q.is_empty() => self
                .rows
                .iter()
                .position(|&ix| self.themes[ix].slug == active)
                .unwrap_or(0),
            _ => 0,
        };
        let item = if self.rows.is_empty() {
            0
        } else {
            self.child_index(self.selected)
        };
        self.scroll.scroll_to_item(item);
        cx.notify();
    }

    /// The index among the list's children of row `row` (group labels sit
    /// between rows when grouped).
    fn child_index(&self, row: usize) -> usize {
        if !self.grouped {
            return row;
        }
        let mut labels = 0;
        let mut group = None;
        for &ix in &self.rows[..=row.min(self.rows.len().saturating_sub(1))] {
            let g = self.commands[ix].group;
            if group != Some(g) {
                labels += 1;
                group = Some(g);
            }
        }
        row + labels
    }

    fn select(&mut self, row: usize, cx: &mut Context<Self>) {
        if row != self.selected {
            self.selected = row;
            cx.notify();
        }
        if !self.rows.is_empty() {
            self.scroll.scroll_to_item(self.child_index(row));
        }
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        let row = clamp_selection(self.selected, self.rows.len(), -1);
        self.select(row, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let row = clamp_selection(self.selected, self.rows.len(), 1);
        self.select(row, cx);
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.run_row(self.selected, window, cx);
    }

    /// Runs row `row`: a mode switch stays open; an action without a
    /// handler plays the bell and stays open; any other action goes to the
    /// window.
    fn run_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&ix) = self.rows.get(row) else {
            return;
        };
        match self.mode {
            PaletteMode::Projects => {
                let path = self.project(ix).path.clone();
                cx.emit(PaletteEvent::OpenProject(path));
                return;
            }
            PaletteMode::Tabs => {
                cx.emit(PaletteEvent::ActivateTab(self.tabs[ix].0));
                return;
            }
            PaletteMode::Themes => {
                cx.emit(PaletteEvent::ApplyTheme(self.themes[ix].slug.clone()));
                return;
            }
            PaletteMode::Commands => {}
        }
        match &self.commands[ix].run {
            CommandRun::EnterMode(mode) => {
                let mode = *mode;
                self.set_mode(mode, window, cx);
            }
            CommandRun::Action(make) => {
                if !self.is_available(row, window, cx) {
                    window.play_system_bell();
                    return;
                }
                cx.emit(PaletteEvent::Run(make()));
            }
        }
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            PaletteMode::Commands => cx.emit(PaletteEvent::Dismiss),
            _ => self.set_mode(PaletteMode::Commands, window, cx),
        }
    }

    fn next_mode(&mut self, _: &NextMode, window: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(self.mode.next(), window, cx);
    }

    fn prev_mode(&mut self, _: &PrevMode, window: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(self.mode.prev(), window, cx);
    }

    fn hover_row(&mut self, row: usize, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.last_pointer == Some(event.position) {
            return;
        }
        self.last_pointer = Some(event.position);
        if self.selected != row {
            self.selected = row;
            cx.notify();
        }
    }

    fn input_row(&self, look: &Look, cx: &App) -> Div {
        let query = self.query(cx);
        div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(PALETTE_INPUT_GAP))
            .pt(px(PALETTE_INPUT_PAD_TOP))
            .pr(px(PALETTE_INPUT_PAD_RIGHT))
            .pb(px(PALETTE_INPUT_PAD_BOTTOM))
            .pl(px(PALETTE_INPUT_PAD_LEFT))
            .child(icon(
                Icon::Search,
                px(PALETTE_SEARCH_ICON),
                look.color(TokenKey::Fg2),
            ))
            .child(
                div()
                    .id("palette-field")
                    .debug_selector(|| "palette-field".into())
                    .role(Role::TextInput)
                    .aria_label("Search commands")
                    .aria_value(query)
                    .aria_placeholder(self.mode.placeholder())
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.field.clone()),
            )
            .child(key_cap("esc"))
    }

    fn chip(&self, mode: PaletteMode, look: &Look, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = mode == self.mode;
        let name = mode.chip_label();
        let selector = format!("palette-chip-{}", name.to_lowercase());
        let caps = match mode {
            PaletteMode::Projects => chord_for_action(cx, &ToggleProjects)
                .map(|c| c.display_parts())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let text_colour = if selected {
            look.color(TokenKey::OnAccent)
        } else {
            look.color(TokenKey::Fg2)
        };
        let label = text::desc(div())
            .whitespace_nowrap()
            .text_color(text_colour)
            .when(selected, |el| el.font_weight(FontWeight::MEDIUM))
            .child(name);
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Tab)
            .aria_label(name)
            .aria_selected(selected)
            .relative()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .h(px(CHIP_HEIGHT))
            .rounded_full()
            .pl(px(CHIP_PAD_X))
            .pr(px(if caps.is_empty() {
                CHIP_PAD_X
            } else {
                PALETTE_CHIP_KEYS_PAD_RIGHT
            }))
            .gap(px(PALETTE_CHIP_KEYS_GAP))
            .when(selected, |el| el.bg(look.color(TokenKey::Accent)))
            .child(label)
            .when(!caps.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(PALETTE_ROW_KEY_GAP))
                        .children(
                            caps.into_iter()
                                .map(|c| key_cap(c).height(KEY_CAP_HEIGHT_IN_CHIP)),
                        ),
                )
            })
            .when(!selected, |el| {
                el.child(ring(look.color(TokenKey::LineStrong)))
            })
            .cursor(crate::ui::cursor::control(false))
            .on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
    }

    fn chip_row(&self, look: &Look, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("palette-chips")
            .role(Role::TabList)
            .aria_label("Palette mode")
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(PALETTE_CHIP_GAP))
            .px(px(PALETTE_CHIP_ROW_PAD_X))
            .pb(px(PALETTE_CHIP_ROW_PAD_BOTTOM))
            .children(PaletteMode::ALL.map(|m| self.chip(m, look, cx)))
    }

    fn group_label(g: usize, label: &'static str, look: &Look) -> AnyElement {
        text::label(div())
            .debug_selector(move || format!("palette-group-{g}"))
            .flex_none()
            .pt(px(if g == 0 {
                PALETTE_GROUP_PAD_TOP_FIRST
            } else {
                PALETTE_GROUP_PAD_TOP
            }))
            .px(px(PALETTE_GROUP_PAD_X))
            .pb(px(PALETTE_GROUP_PAD_BOTTOM))
            .text_color(look.color(TokenKey::Fg3))
            .child(label)
            .into_any_element()
    }

    /// The key caps of `chord` for row `row`.
    fn chord_caps(row: usize, chord: Chord) -> AnyElement {
        div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(PALETTE_ROW_KEY_GAP))
            .children(
                chord
                    .display_parts()
                    .into_iter()
                    .enumerate()
                    .map(|(k, part)| {
                        div()
                            .debug_selector(move || format!("palette-row-{row}-key-{k}"))
                            .child(key_cap(part))
                    }),
            )
            .into_any_element()
    }

    /// A command row: its icon (dimmed without a handler), label and
    /// chord or text hint.
    fn command_row_parts(
        &self,
        row: usize,
        look: &Look,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Hsla, AnyElement) {
        let command = &self.commands[self.rows[row]];
        let available = self.is_available(row, window, cx);
        let (icon_colour, label_colour) = if available {
            (look.color(TokenKey::Fg2), look.color(TokenKey::Fg))
        } else {
            (look.color(TokenKey::Fg3), look.color(TokenKey::Fg3))
        };
        let hint: AnyElement = match Self::chord_of(command, cx) {
            Some(chord) => Self::chord_caps(row, chord),
            None => text::label(div())
                .flex_none()
                .text_color(look.color(TokenKey::Fg3))
                .children(command.text_hint)
                .into_any_element(),
        };
        (
            icon(command.icon, px(ICON_SIZE), icon_colour).into_any_element(),
            label_colour,
            hint,
        )
    }

    /// A project row: the folder icon, the name and the path (`~` for
    /// home) as a truncated hint.
    fn project_row_parts(&self, row: usize, look: &Look) -> (AnyElement, Hsla, AnyElement) {
        let path = self.detail(row).unwrap_or_default();
        let hint = text::label(div())
            .debug_selector(move || format!("palette-row-{row}-detail"))
            .flex_initial()
            .min_w_0()
            .max_w(relative(0.6))
            .truncate()
            .text_color(look.color(TokenKey::Fg3))
            .child(path)
            .into_any_element();
        (
            icon(Icon::Folder, px(ICON_SIZE), look.color(TokenKey::Fg2)).into_any_element(),
            look.color(TokenKey::Fg),
            hint,
        )
    }

    /// A tab row: the tab's number, its label and the key that brings it
    /// to the front (⌘1 to ⌘9).
    fn tab_row_parts(&self, row: usize, look: &Look, cx: &App) -> (AnyElement, Hsla, AnyElement) {
        let ix = self.rows[row];
        let number = text::mono_meta(div())
            .flex_none()
            .min_w(px(ICON_SIZE))
            .text_color(look.color(TokenKey::Fg3))
            .child((ix + 1).to_string())
            .into_any_element();
        let hint = match Self::tab_chord(ix, cx) {
            Some(chord) => Self::chord_caps(row, chord),
            None => div().flex_none().into_any_element(),
        };
        (number, look.color(TokenKey::Fg), hint)
    }

    /// A theme row: the swatch, the name, `Active` on the theme in use and
    /// `Dark` or `Light`.
    fn theme_row_parts(&self, row: usize, look: &Look) -> (AnyElement, Hsla, AnyElement) {
        let theme = &self.themes[self.rows[row]];
        let active = theme.slug == look.theme.slug;
        (
            themes::swatch(row, &theme.preview, look),
            look.color(TokenKey::Fg),
            themes::trailing(theme, active, look),
        )
    }

    fn row(
        &self,
        row: usize,
        look: &Look,
        fill: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = row == self.selected;
        let fill = if selected {
            fill
        } else if self.fade_from == Some(row) {
            1.0 - fill
        } else {
            0.0
        };
        let label = self.label_of(row);
        let (leading, label_colour, hint) = match self.mode {
            PaletteMode::Commands => self.command_row_parts(row, look, window, cx),
            PaletteMode::Projects => self.project_row_parts(row, look),
            PaletteMode::Tabs => self.tab_row_parts(row, look, cx),
            PaletteMode::Themes => self.theme_row_parts(row, look),
        };
        div()
            .id(("palette-row", row))
            .debug_selector(move || row_selector(row))
            .role(Role::ListBoxOption)
            .aria_label(label.clone())
            .aria_selected(selected)
            .aria_position_in_set(row + 1)
            .aria_size_of_set(self.rows.len())
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .h(px(LIST_ROW_HEIGHT))
            .px(px(LIST_ROW_PAD_X))
            .gap(px(LIST_ROW_GAP))
            .rounded(px(RADIUS_ROW))
            .when(fill > 0.0, |el| {
                el.bg(motion::fade(look.color(TokenKey::Hover), fill))
            })
            .child(leading)
            .child(
                text::body(div())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(label_colour)
                    .child(label),
            )
            .child(hint)
            .cursor(crate::ui::cursor::control(false))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.hover_row(row, event, cx)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = row;
                this.run_row(row, window, cx);
            }))
            .into_any_element()
    }

    /// How far the selected row's fill has faded in (the row it left
    /// fades out by as much).
    fn selection_fade(&mut self, window: &Window, cx: &App) -> f32 {
        if self.rows != self.shown_rows {
            self.shown_rows = self.rows.clone();
            self.fade_from = None;
            self.shown_selected = self.selected;
            self.row_motion.reset();
        } else if self.selected != self.shown_selected {
            self.fade_from = Some(self.shown_selected);
            self.shown_selected = self.selected;
            self.moves += 1;
        }
        let target = self.moves as f32;
        let mut f = self.row_motion.frame(window, cx);
        let at = f.value("moves", target, tokens::COLOUR);
        f.finish(window);
        // The fraction of the latest move done: 1 when at rest.
        (1.0 - (target - at)).clamp(0.0, 1.0)
    }

    fn list(
        &mut self,
        height: f32,
        look: &Look,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let fill = self.selection_fade(window, cx);
        let mut children: Vec<AnyElement> = Vec::with_capacity(self.rows.len() + 3);
        let mut group = None;
        let mut groups = 0;
        for row in 0..self.rows.len() {
            if self.grouped {
                let g = self.commands[self.rows[row]].group;
                if group != Some(g) {
                    children.push(Self::group_label(groups, g.label(), look));
                    groups += 1;
                    group = Some(g);
                }
            }
            children.push(self.row(row, look, fill, window, cx));
        }
        if let Some(empty) = self.empty_text() {
            children.push(
                text::label(div())
                    .px(px(LIST_ROW_PAD_X))
                    .py(px(PALETTE_GROUP_PAD_TOP))
                    .text_color(look.color(TokenKey::Fg3))
                    .child(empty)
                    .into_any_element(),
            );
        }
        div()
            .id("palette-list")
            .debug_selector(|| "palette-list".into())
            .role(Role::ListBox)
            .aria_label(self.mode.chip_label())
            .flex()
            .flex_none()
            .flex_col()
            .h(px(height))
            .p(px(PALETTE_LIST_PAD))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(children)
    }

    fn footer(&self, look: &Look) -> Div {
        let fg3 = look.color(TokenKey::Fg3);
        let item = |cap: &'static str, word: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(PALETTE_FOOTER_ITEM_GAP))
                .child(key_cap(cap))
                .child(text::label(div()).text_color(fg3).child(word))
        };
        div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .h(px(PALETTE_FOOTER_HEIGHT))
            .px(px(PALETTE_FOOTER_PAD_X))
            .gap(px(PALETTE_FOOTER_GAP))
            .border_t(px(LINE))
            .border_color(look.color(TokenKey::Line))
            .child(item("↑↓", "navigate"))
            .child(item("↵", "run"))
            .child(item("esc", self.mode.escape_label()))
            .child(div().flex_1())
            .child(
                text::mono_meta(div())
                    .whitespace_nowrap()
                    .text_color(fg3)
                    .child(self.count_text()),
            )
    }
}

/// A 1 px ring over its parent that takes no layout space (CSS
/// `box-shadow: inset 0 0 0 1px`).
fn ring(colour: Hsla) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded_full()
        .border(px(LINE))
        .border_color(colour)
}

impl Render for CommandPalette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = self.modal.presence(window, cx);
        let look = look::current(cx).clone();
        let viewport = window.viewport_size();
        let (left, width, list_height) =
            palette_frame(f32::from(viewport.width), f32::from(viewport.height));
        let input = self.input_row(&look, cx);
        let chips = self.chip_row(&look, cx);
        let list = self.list(list_height, &look, window, cx);
        let footer = self.footer(&look);
        let dialog = floating_layer(
            &look,
            div()
                .id("command-palette")
                .debug_selector(|| "command-palette".into())
                .role(Role::Dialog)
                .aria_label("Command palette")
                .key_context(KEY_CONTEXT)
                .on_action(cx.listener(Self::select_prev))
                .on_action(cx.listener(Self::select_next))
                .on_action(cx.listener(Self::confirm))
                .on_action(cx.listener(Self::dismiss))
                .on_action(cx.listener(Self::next_mode))
                .on_action(cx.listener(Self::prev_mode))
                .absolute()
                .left(px(left))
                // It rises into place as it fades in.
                .top(px(PALETTE_TOP + tokens::ENTER_RISE * (1.0 - presence)))
                .opacity(presence)
                .w(px(width))
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(px(RADIUS_DIALOG))
                .bg(look.color(TokenKey::Surface)),
        )
        // A press inside stays inside (the scrim would not close it, but
        // nothing under the dialog may see it either).
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        // Any press outside the dialog closes the palette.
        .on_mouse_down_out(
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.emit(PaletteEvent::Dismiss)),
        )
        .child(input)
        .child(chips)
        .child(div().flex_none().h(px(LINE)).bg(look.color(TokenKey::Line)))
        .child(list)
        .child(footer);
        // The scrim over the whole window: nothing under it (terminal,
        // title bar, tab row) sees the pointer while the palette is open.
        div()
            .id("palette-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(scrim(&look, presence))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
            // The terminal listens to every pointer move in the window (by
            // bounds, not hitbox); a program tracking motion (mode 1003)
            // must not see the pointer over the palette. Row hover runs
            // first: the rows sit above the scrim.
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .child(dialog)
    }
}
