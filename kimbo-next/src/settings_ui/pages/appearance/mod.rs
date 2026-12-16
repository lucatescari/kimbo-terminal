//! Appearance: density, the app icon, notifications, the mascot's skin
//! and the themes (today's page, plus App icon and Choose your Kimbo,
//! Kimbo Next settings).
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
use crate::look::widgets::{chips, selectable_card, Select, SelectEvent};
use crate::look::{self, TokenKey};
use crate::mascot::skin;
use crate::mascot::Picture;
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
const POSITION: &str = "Notification position";
const POSITIONS: [(&str, &str); 2] = [("bottom", "Bottom"), ("top", "Top")];
/// The skin picker's section (a Kimbo Next setting).
pub const SKIN_SECTION: &str = "Choose your Kimbo";
/// A skin card's picture box (the mascot contained in it).
const SKIN_PICTURE: (f32, f32) = (96.0, 83.0);

pub(super) struct Appearance {
    position: gpui::Entity<Select>,
    /// One focus handle per skin card, in [`skin::all`]'s order.
    skin_focus: Vec<FocusHandle>,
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
            skin_focus: skin::all().iter().map(|_| cx.focus_handle()).collect(),
            grid: Grid::new(cx),
            gallery: Gallery::new(cx),
            _subscriptions: subscriptions,
        }
    }
}

/// The skin cards: the kit's selectable card, as the theme cards (same
/// grid, ring, badge and motion), each skin's normal picture as its media
/// and its name as its title. Picking saves `kimboSkin`, and the mascot in
/// every window takes it on its next frame.
fn skin_cards(selected: &str, focus: &[FocusHandle], cx: &App) -> AnyElement {
    let look = look::current(cx).clone();
    let selected = skin::skin(selected).id;
    gpui::div()
        .id("skin-cards")
        .role(gpui::Role::RadioGroup)
        .aria_label(SKIN_SECTION)
        .grid()
        .grid_cols(grid::GRID_COLUMNS)
        .gap(gpui::px(grid::GRID_GAP))
        .children(skin::all().into_iter().zip(focus).map(|(s, focus)| {
            let id = s.id;
            selectable_card(format!("skin-card:{id}"), s.name, s.name)
                .selected(id == selected, format!("skin-active:{id}"))
                .media(
                    gpui::div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(gpui::px(grid::PREVIEW_HEIGHT))
                        .rounded_t(gpui::px(grid::PREVIEW_RADIUS))
                        .bg(look.color(TokenKey::Raised))
                        .border_b(gpui::px(crate::look::metrics::LINE))
                        .border_color(look.color(TokenKey::Line))
                        .child(
                            gpui::img(s.path(Picture::Normal))
                                .w(gpui::px(SKIN_PICTURE.0))
                                .h(gpui::px(SKIN_PICTURE.1))
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .track_focus(focus)
                .on_pick(move |_, cx| settings::update(cx, |st| st.prefs.kimbo_skin = id.into()))
        }))
        .into_any_element()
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
        while self.skin_focus.len() < skin::all().len() {
            self.skin_focus.push(cx.focus_handle());
        }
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
        // Choose your Kimbo (not in today's app) sits before the themes,
        // App icon (not in today's app either) after Density.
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
                label: Some(SKIN_SECTION.into()),
                body: Some(skin_cards(&current.prefs.kimbo_skin, &self.skin_focus, cx)),
                footer: None,
                rows: Vec::new(),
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
        out.extend(
            skin::all()
                .into_iter()
                .zip(&self.skin_focus)
                .map(|(s, f)| (SharedString::from(s.name), f.clone())),
        );
        out.extend(self.grid.controls(cx));
        out.extend(self.gallery.controls());
        out
    }

    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            THEME => Some(look::current(cx).theme.slug.clone()),
            SKIN_SECTION => Some(
                skin::skin(&settings::current(cx).prefs.kimbo_skin)
                    .name
                    .into(),
            ),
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
