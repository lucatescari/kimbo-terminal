//! Appearance: themes, window chrome and notifications (today's page).
//!
//! Theme is the installed theme grid with its search and filter
//! ([`grid`]), then the community gallery, Create theme… and Import from
//! file ([`gallery`]).

mod gallery;
mod grid;

pub(crate) use grid::active_pill;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, FocusHandle, Focusable, SharedString, Subscription, Window};

use super::{PageBody, Row, Section};
use crate::look::widgets::{chips, Select, SelectEvent};
use crate::look::{self};
use crate::settings::model::Density;
use crate::settings::{self, model::Settings};
use crate::settings_ui::SettingsView;
use gallery::Gallery;
use grid::{Grid, THEME};

const DENSITY: &str = "Density";
const POSITION: &str = "Notification position";
const POSITIONS: [(&str, &str); 2] = [("bottom", "Bottom"), ("top", "Top")];

pub(super) struct Appearance {
    position: gpui::Entity<Select>,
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
        // Today's order: Appearance (density), Notifications, then the
        // theme grid, then the community gallery (with create and import).
        vec![
            Section {
                label: Some("Appearance".into()),
                body: None,
                footer: None,
                rows: vec![row(
                    DENSITY,
                    "Affects padding and row heights in Settings.",
                    density,
                )],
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
        let mut out = vec![(POSITION.into(), self.position.focus_handle(cx))];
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
