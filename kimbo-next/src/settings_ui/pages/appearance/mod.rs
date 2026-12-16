//! Appearance: density, the app icon, notifications and the themes
//! (today's page, plus App icon, Pane border, Fit tabs and Glass tab bar,
//! Kimbo Next settings). The mascot's skin is on the Kimbo page.
//!
//! Theme is the installed theme grid with its search and filter
//! ([`grid`]), then the community gallery, Create theme… and Import from
//! file ([`gallery`]).

mod gallery;
mod grid;

pub(crate) use grid::active_pill;
pub(super) use grid::{GRID_COLUMNS, GRID_GAP, PREVIEW_HEIGHT, PREVIEW_RADIUS};

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, FocusHandle, Focusable, SharedString, Subscription, Window};

use super::{PageBody, Row, Section};
use crate::look;
use crate::look::widgets::{chips, switch, Select, SelectEvent};
use crate::settings::model::{AppIcon, Density};
use crate::settings::{self, model::Settings};
use crate::settings_ui::SettingsView;
use gallery::Gallery;
use grid::{Grid, THEME};

const DENSITY: &str = "Density";
/// The Dock icon row (a Kimbo Next setting).
pub const APP_ICON: &str = "App icon";
/// The App icon row's note, naming this build.
pub const APP_ICON_DESC: &str = if cfg!(feature = "crossover") {
    "Automatic follows your Mac's appearance. Light and Dark change the Dock icon while Kimbo is open."
} else {
    "Automatic follows your Mac's appearance. Light and Dark change the Dock icon while Kimbo Next is open."
};
/// The single pane border switch (a Kimbo Next setting).
pub const PANE_BORDER: &str = "Border around a single pane";
/// The fitted tabs switch (a Kimbo Next setting).
pub const FIT_TABS: &str = "Fit tabs to their titles";
/// The glass tab bar switch (a Kimbo Next setting).
pub const GLASS_BAR: &str = "Glass tab bar";
const POSITION: &str = "Notification position";
const POSITIONS: [(&str, &str); 2] = [("bottom", "Bottom"), ("top", "Top")];

pub(super) struct Appearance {
    position: gpui::Entity<Select>,
    pane_border_focus: FocusHandle,
    fit_tabs_focus: FocusHandle,
    glass_bar_focus: FocusHandle,
    grid: Grid,
    gallery: Gallery,
    _subscriptions: Vec<Subscription>,
}

fn position_of(settings: &Settings) -> SharedString {
    match settings.config.toast.position.as_str() {
        "top" => "top".into(),
        _ => "bottom".into(),
    }
}

impl Appearance {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let current = settings::current(cx).clone();
        let position = cx.new(|cx| {
            Select::new(
                POSITION,
                POSITIONS
                    .iter()
                    .map(|(v, l)| (SharedString::from(*v), SharedString::from(*l)))
                    .collect(),
                position_of(&current),
                cx,
            )
        });
        let subscriptions = vec![cx.subscribe(&position, |_, _, event: &SelectEvent, cx| {
            let SelectEvent::Changed(value) = event;
            if POSITIONS.iter().any(|(v, _)| *v == value.as_ref()) {
                let value = value.to_string();
                settings::update(cx, |s| s.config.toast.position = value);
            }
        })];
        Appearance {
            position,
            pane_border_focus: cx.focus_handle(),
            fit_tabs_focus: cx.focus_handle(),
            glass_bar_focus: cx.focus_handle(),
            grid: Grid::new(cx),
            gallery: Gallery::new(cx),
            _subscriptions: subscriptions,
        }
    }
}

fn row(title: &'static str, description: &'static str, control: AnyElement) -> Row {
    Row {
        title: title.into(),
        description: Some(description.into()),
        code: None,
        control,
    }
}

impl PageBody for Appearance {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        let query = self.grid.query(cx);
        let mode = grid::mode(cx);
        let grid = self.grid.body(cx);
        let gallery = self.gallery.body(&query, mode, cx);
        let density = chips(
            "appearance-density",
            &[
                (Density::Compact, "Compact"),
                (Density::Comfortable, "Comfortable"),
                (Density::Roomy, "Roomy"),
            ],
            current.prefs.density,
        )
        .aria_label(DENSITY)
        .on_select(|d, _, cx| settings::update(cx, |s| s.prefs.density = d))
        .into_any_element();
        let app_icon = chips(
            "appearance-app-icon",
            &[
                (AppIcon::Automatic, "Automatic"),
                (AppIcon::Light, "Light"),
                (AppIcon::Dark, "Dark"),
            ],
            current.prefs.app_icon,
        )
        .aria_label(APP_ICON)
        .on_select(|icon, _, cx| settings::update(cx, |s| s.prefs.app_icon = icon))
        .into_any_element();
        // Today's order: Appearance (density), Notifications, then the
        // theme grid, then the community gallery (with create and import).
        let pane_border = switch(
            "appearance-pane-border",
            current.prefs.pane_border_always,
            false,
            PANE_BORDER,
        )
        .track_focus(&self.pane_border_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.prefs.pane_border_always = on))
        .into_any_element();
        let fit_tabs = switch(
            "appearance-fit-tabs",
            current.prefs.tabs_fit_titles,
            false,
            FIT_TABS,
        )
        .track_focus(&self.fit_tabs_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.prefs.tabs_fit_titles = on))
        .into_any_element();
        let glass_bar = switch(
            "appearance-glass-bar",
            current.prefs.glass_tab_bar,
            false,
            GLASS_BAR,
        )
        .track_focus(&self.glass_bar_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.prefs.glass_tab_bar = on))
        .into_any_element();
        // App icon, the pane border, fitted tabs and the glass tab bar (not
        // in today's app) sit after Density.
        vec![
            Section {
                label: Some("Appearance".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(
                        DENSITY,
                        "Affects padding and row heights in Settings.",
                        density,
                    ),
                    row(APP_ICON, APP_ICON_DESC, app_icon),
                    row(
                        PANE_BORDER,
                        "Outlines the focused pane even when the tab has only one.",
                        pane_border,
                    ),
                    row(
                        FIT_TABS,
                        "Makes each tab only as wide as its title needs, never wider than now.",
                        fit_tabs,
                    ),
                    row(
                        GLASS_BAR,
                        "Lets a frosted view of what is behind the window show through the title bar and tabs.",
                        glass_bar,
                    ),
                ],
            },
            Section {
                label: Some("Notifications".into()),
                body: None,
                footer: None,
                rows: vec![row(
                    POSITION,
                    "Where notifications appear in the window.",
                    self.position.clone().into_any_element(),
                )],
            },
            Section {
                label: Some(THEME.into()),
                body: Some(grid),
                footer: None,
                rows: Vec::new(),
            },
            Section {
                label: Some(gallery::GALLERY.into()),
                body: Some(gallery),
                footer: None,
                rows: Vec::new(),
            },
        ]
    }

    fn before_draw(&mut self, window: &Window, _cx: &App) {
        self.grid.before_draw(window);
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let position = position_of(settings::current(cx));
        self.position.update(cx, |s, cx| s.set_value(position, cx));
        self.grid.sync(cx);
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        let mut out = vec![
            (PANE_BORDER.into(), self.pane_border_focus.clone()),
            (FIT_TABS.into(), self.fit_tabs_focus.clone()),
            (GLASS_BAR.into(), self.glass_bar_focus.clone()),
            (POSITION.into(), self.position.focus_handle(cx)),
        ];
        out.extend(self.grid.controls(cx));
        out.extend(self.gallery.controls());
        out
    }

    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            THEME => Some(look::current(cx).theme.slug.clone()),
            POSITION => {
                let value = self.position.read(cx).value();
                POSITIONS
                    .iter()
                    .find(|(v, _)| *v == value.as_ref())
                    .map(|(_, l)| l.to_string())
            }
            other => self
                .gallery
                .value_shown(other, cx)
                .or_else(|| self.grid.value_shown(other, cx)),
        }
    }
}
