//! The Settings pages. Each draws its rows from the settings store; the
//! dialog draws the heading, the description and the row layout around
//! them.

pub(crate) mod about;
mod advanced;
pub(crate) mod appearance;
pub(crate) mod claude;
mod font;
mod general;
mod keybinds;
mod kimbo;

pub(crate) use appearance::active_pill;
mod workspaces;

pub use font::font_choices;

use gpui::{AnyElement, App, Context, FocusHandle, SharedString, Window};

use super::{SettingsPage, SettingsView};

/// One row: title, optional description, and the control at the right.
pub struct Row {
    pub title: SharedString,
    pub description: Option<SharedString>,
    /// Shown after the description in Geist Mono 12 (a path).
    pub code: Option<SharedString>,
    pub control: AnyElement,
}

/// A run of rows under an optional section label, with optional content
/// of its own (the theme cards) between the label and the rows.
pub struct Section {
    pub label: Option<SharedString>,
    pub body: Option<AnyElement>,
    pub rows: Vec<Row>,
    /// Content after the rows (the shell integration's code block).
    pub footer: Option<AnyElement>,
}

/// What a page holds: its controls (views that keep state, such as a
/// select) and the rows it draws from them.
pub trait PageBody {
    /// The page's sections, in order, drawn from the current settings.
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section>;

    /// The settings changed (in any window): stateful controls show the
    /// new values.
    fn sync(&mut self, _cx: &mut Context<SettingsView>) {}

    /// Called with the window just before [`PageBody::sections`], so a
    /// page can draw what depends on the focus.
    fn before_draw(&mut self, _window: &Window, _cx: &App) {}

    /// The page's focusable controls with their labels, in Tab order.
    fn controls(&self, _cx: &App) -> Vec<(SharedString, FocusHandle)> {
        Vec::new()
    }

    /// The page is going away (the dialog closes or shows another page):
    /// undo any preview a control left that was never committed.
    fn leave(&mut self, _cx: &mut App) {}

    /// The text the control labelled `label` shows (a test seam: the
    /// headless renderer has no text to read back).
    fn value_shown(&self, _label: &str, _cx: &App) -> Option<String> {
        None
    }
}

/// The body of `page`, its controls subscribed through `cx`.
pub fn build(
    page: SettingsPage,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Box<dyn PageBody> {
    match page {
        SettingsPage::General => Box::new(general::General::new(window, cx)),
        SettingsPage::Appearance => Box::new(appearance::Appearance::new(window, cx)),
        SettingsPage::Font => Box::new(font::Font::new(window, cx)),
        SettingsPage::Workspaces => Box::new(workspaces::Workspaces::new(window, cx)),
        SettingsPage::Keybinds => Box::new(keybinds::Keybinds::new(window, cx)),
        SettingsPage::Kimbo => Box::new(kimbo::Kimbo::new(window, cx)),
        SettingsPage::ClaudeCode => Box::new(claude::Claude::new(window, cx)),
        SettingsPage::Advanced => Box::new(advanced::Advanced::new(window, cx)),
        SettingsPage::About => Box::new(about::About::new(window, cx)),
    }
}
