//! Appearance: density, the app icon, the window (opacity), the cursor,
//! notifications and the themes (today's page, plus App icon, Pane border
//! and Fit tabs, Kimbo Next settings; Window and Cursor moved here from
//! General and Advanced). The mascot's skin is on the Kimbo page.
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
use crate::look::widgets::{chips, switch, Select, SelectEvent, Slider, SliderEvent};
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
/// The window opacity slider.
const OPACITY: &str = "Background opacity";
const TRANSPARENT_BLACK: &str = "Transparent black background";
const CURSOR_STYLE: &str = "Cursor style";
const CURSOR_BLINK: &str = "Cursor blink";
const POSITION: &str = "Notification position";
const POSITIONS: [(&str, &str); 2] = [("bottom", "Bottom"), ("top", "Top")];

/// The cursor styles, as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Block,
    Underline,
    Bar,
}

impl Style {
    fn of(stored: &str) -> Style {
        match stored {
            "underline" => Style::Underline,
            "bar" => Style::Bar,
            _ => Style::Block,
        }
    }

    fn stored(self) -> &'static str {
        match self {
            Style::Block => "block",
            Style::Underline => "underline",
            Style::Bar => "bar",
        }
    }
}

fn percent(v: f64) -> String {
    format!("{v}%")
}

pub(super) struct Appearance {
    position: gpui::Entity<Select>,
    opacity: gpui::Entity<Slider>,
    transparent_black_focus: FocusHandle,
    cursor_blink_focus: FocusHandle,
    pane_border_focus: FocusHandle,
    fit_tabs_focus: FocusHandle,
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
        let opacity = cx.new(|cx| {
            Slider::new(
                OPACITY,
                0.0,
                100.0,
                1.0,
                f64::from(current.prefs.background_opacity),
                percent,
                cx,
            )
        });
        let subscriptions = vec![
            cx.subscribe(&position, |_, _, event: &SelectEvent, cx| {
                let SelectEvent::Changed(value) = event;
                if POSITIONS.iter().any(|(v, _)| *v == value.as_ref()) {
                    let value = value.to_string();
                    settings::update(cx, |s| s.config.toast.position = value);
                }
            }),
            // Live on every move (the shared look, every window), saved
            // once on release.
            cx.subscribe(&opacity, |_, _, event: &SliderEvent, cx| match *event {
                SliderEvent::Changed(v) => look::set_opacity(cx, (v / 100.0) as f32),
                SliderEvent::Committed(v) => {
                    settings::update(cx, |s| s.prefs.background_opacity = v.round() as u8)
                }
            }),
        ];
        Appearance {
            position,
            opacity,
            transparent_black_focus: cx.focus_handle(),
            cursor_blink_focus: cx.focus_handle(),
            pane_border_focus: cx.focus_handle(),
            fit_tabs_focus: cx.focus_handle(),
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
        let transparent_black = switch(
            "appearance-transparent-black",
            current.prefs.transparent_black_bg,
            false,
            TRANSPARENT_BLACK,
        )
        .track_focus(&self.transparent_black_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.prefs.transparent_black_bg = on))
        .into_any_element();
        let cursor_style = chips(
            "appearance-cursor-style",
            &[
                (Style::Block, "Block"),
                (Style::Underline, "Underline"),
                (Style::Bar, "Bar"),
            ],
            Style::of(&current.config.cursor.style),
        )
        .aria_label(CURSOR_STYLE)
        .on_select(|style, _, cx| {
            settings::update(cx, |s| s.config.cursor.style = style.stored().into())
        })
        .into_any_element();
        let cursor_blink = switch(
            "appearance-cursor-blink",
            current.config.cursor.blink,
            false,
            CURSOR_BLINK,
        )
        .track_focus(&self.cursor_blink_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.config.cursor.blink = on))
        .into_any_element();
        // App icon, the pane border and fitted tabs (not in today's app)
        // sit after Density.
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
                ],
            },
            Section {
                label: Some("Window".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(
                        OPACITY,
                        "Lower values make the window translucent.",
                        self.opacity.clone().into_any_element(),
                    ),
                    row(
                        TRANSPARENT_BLACK,
                        "CLI tools that print on black render against the window instead of solid dark blocks.",
                        transparent_black,
                    ),
                ],
            },
            Section {
                label: Some("Cursor".into()),
                body: None,
                footer: None,
                rows: vec![
                    Row {
                        title: CURSOR_STYLE.into(),
                        description: None,
                        code: None,
                        control: cursor_style,
                    },
                    Row {
                        title: CURSOR_BLINK.into(),
                        description: None,
                        code: None,
                        control: cursor_blink,
                    },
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
        // A running drag keeps the value under the pointer.
        let opacity = f64::from(settings::current(cx).prefs.background_opacity);
        self.opacity.update(cx, |s, cx| {
            if !s.dragging() {
                s.set_value(opacity, cx)
            }
        });
        self.grid.sync(cx);
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        let mut out = vec![
            (PANE_BORDER.into(), self.pane_border_focus.clone()),
            (FIT_TABS.into(), self.fit_tabs_focus.clone()),
            (OPACITY.into(), self.opacity.focus_handle(cx)),
            (
                TRANSPARENT_BLACK.into(),
                self.transparent_black_focus.clone(),
            ),
            (CURSOR_BLINK.into(), self.cursor_blink_focus.clone()),
            (POSITION.into(), self.position.focus_handle(cx)),
        ];
        out.extend(self.grid.controls(cx));
        out.extend(self.gallery.controls());
        out
    }

    fn leave(&mut self, cx: &mut App) {
        // A drag cut short (no release) previewed an opacity that was
        // never saved: the saved one comes back in every window.
        if !self.opacity.read(cx).dragging() {
            return;
        }
        let saved = settings::current(cx).prefs.background_opacity;
        self.opacity
            .update(cx, |s, cx| s.cancel_drag(f64::from(saved), cx));
        look::set_opacity(cx, f32::from(saved) / 100.0);
    }

    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            OPACITY => Some(self.opacity.read(cx).shown()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_styles_round_trip() {
        for style in [Style::Block, Style::Underline, Style::Bar] {
            assert_eq!(Style::of(style.stored()), style);
        }
        assert_eq!(Style::of("nonsense"), Style::Block);
    }
}
