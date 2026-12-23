//! Appearance: density, the app icon, the window (opacity), the cursor,
//! notifications and the themes (App icon, Pane border and Fit tabs are
//! new in Kimbo 2; Window and Cursor moved here from
//! General and Advanced). The mascot's skin is on the Kimbo page.
//!
//! Theme is the installed theme grid with its search and filter
//! ([`grid`]), then the community gallery, Create theme… and Import from
//! file ([`gallery`]).

mod gallery;
mod grid;

pub(super) use grid::{GRID_COLUMNS, GRID_GAP, PREVIEW_HEIGHT, PREVIEW_RADIUS};

use gpui::prelude::*;
use gpui::{App, Context, FocusHandle, Focusable, SharedString, Subscription, Window};

use super::PageBody;
use crate::look;
use crate::settings::model::{AppIcon, Density};
use crate::settings::{self, model::Settings};
use crate::settings_ui::index::Entry;
use crate::settings_ui::setting::{Group, Row, Section, Setting};
use crate::settings_ui::{SettingsPage, SettingsView};
use crate::themes::library::ThemeLibrary;
use crate::ui::{chips, switch, Select, SelectEvent, Slider, SliderEvent};
use gallery::Gallery;
use grid::{Grid, THEME};

const DENSITY: Setting = Setting::new("Density", "Affects padding and row heights in Settings.")
    .words(&["compact", "roomy", "spacing"]);
/// The Dock icon row (new in Kimbo 2).
const APP_ICON: Setting = Setting::new("App icon", APP_ICON_DESC).words(&["dock", "logo"]);
/// The App icon row's note.
pub(crate) const APP_ICON_DESC: &str =
    "Automatic follows your Mac's appearance. Light and Dark change the Dock icon while Kimbo is open.";
/// The single pane border switch (new in Kimbo 2).
const PANE_BORDER: Setting = Setting::new(
    "Border around a single pane",
    "Outlines the focused pane even when the tab has only one.",
)
.words(&["outline", "split", "focus"]);
/// The fitted tabs switch (new in Kimbo 2).
const FIT_TABS: Setting = Setting::new(
    "Fit tabs to their titles",
    "Makes each tab only as wide as its title needs, never wider than now.",
)
.words(&["width", "narrow"]);
/// The window opacity slider.
const OPACITY: Setting = Setting::new(
    "Background opacity",
    "Lower values make the window translucent.",
)
.words(&["transparency", "translucent", "blur"]);
const TRANSPARENT_BLACK: Setting = Setting::new(
    "Transparent black background",
    "CLI tools that print on black render against the window instead of solid dark blocks.",
)
.words(&["translucent", "opacity"]);
const CURSOR_STYLE: Setting =
    Setting::new("Cursor style", "").words(&["caret", "block", "bar", "underline"]);
const CURSOR_BLINK: Setting = Setting::new("Cursor blink", "").words(&["caret", "flash"]);
const POSITION: Setting = Setting::new(
    "Notification position",
    "Where notifications appear in the window.",
)
.words(&["toast", "top", "bottom"]);

const LOOK_GROUP: Group = Group::new(
    "Appearance",
    &[&DENSITY, &APP_ICON, &PANE_BORDER, &FIT_TABS],
);
const WINDOW_GROUP: Group = Group::new("Window", &[&OPACITY, &TRANSPARENT_BLACK]);
const CURSOR_GROUP: Group = Group::new("Cursor", &[&CURSOR_STYLE, &CURSOR_BLINK]);
const NOTIFICATIONS_GROUP: Group = Group::new("Notifications", &[&POSITION]);
const THEME_GROUP: Group = Group::new(THEME, &[]).holding(&[Setting::new(THEME, "").words(&[
    "dark mode",
    "light mode",
    "colours",
    "colors",
    "scheme",
])]);
const GALLERY_GROUP: Group =
    Group::new(gallery::GALLERY, &[]).holding(&[Setting::new(gallery::GALLERY, "").words(&[
        "download",
        "install",
        "more themes",
        "create",
        "import",
    ])]);

pub(super) const GROUPS: &[Group] = &[
    LOOK_GROUP,
    WINDOW_GROUP,
    CURSOR_GROUP,
    NOTIFICATIONS_GROUP,
    THEME_GROUP,
    GALLERY_GROUP,
];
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
                POSITION.title,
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
                OPACITY.title,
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

impl Appearance {
    /// Density, then what is new in Kimbo 2: the app icon, the pane border
    /// and fitted tabs.
    fn look_section(&self, current: &Settings) -> Section {
        let density = chips(
            "appearance-density",
            &[
                (Density::Compact, "Compact"),
                (Density::Comfortable, "Comfortable"),
                (Density::Roomy, "Roomy"),
            ],
            current.prefs.density,
        )
        .aria_label(DENSITY.title)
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
        .aria_label(APP_ICON.title)
        .on_select(|icon, _, cx| settings::update(cx, |s| s.prefs.app_icon = icon))
        .into_any_element();
        let pane_border = switch(
            "appearance-pane-border",
            current.prefs.pane_border_always,
            false,
            PANE_BORDER.title,
        )
        .track_focus(&self.pane_border_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.prefs.pane_border_always = on))
        .into_any_element();
        let fit_tabs = switch(
            "appearance-fit-tabs",
            current.prefs.tabs_fit_titles,
            false,
            FIT_TABS.title,
        )
        .track_focus(&self.fit_tabs_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.prefs.tabs_fit_titles = on))
        .into_any_element();
        Section::new(LOOK_GROUP).rows(vec![
            Row::new(&DENSITY, density),
            Row::new(&APP_ICON, app_icon),
            Row::new(&PANE_BORDER, pane_border),
            Row::new(&FIT_TABS, fit_tabs),
        ])
    }

    fn window_section(&self, current: &Settings) -> Section {
        let transparent_black = switch(
            "appearance-transparent-black",
            current.prefs.transparent_black_bg,
            false,
            TRANSPARENT_BLACK.title,
        )
        .track_focus(&self.transparent_black_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.prefs.transparent_black_bg = on))
        .into_any_element();
        Section::new(WINDOW_GROUP).rows(vec![
            Row::new(&OPACITY, self.opacity.clone()),
            Row::new(&TRANSPARENT_BLACK, transparent_black),
        ])
    }

    fn cursor_section(&self, current: &Settings) -> Section {
        let cursor_style = chips(
            "appearance-cursor-style",
            &[
                (Style::Block, "Block"),
                (Style::Underline, "Underline"),
                (Style::Bar, "Bar"),
            ],
            Style::of(&current.config.cursor.style),
        )
        .aria_label(CURSOR_STYLE.title)
        .on_select(|style, _, cx| {
            settings::update(cx, |s| s.config.cursor.style = style.stored().into())
        })
        .into_any_element();
        let cursor_blink = switch(
            "appearance-cursor-blink",
            current.config.cursor.blink,
            false,
            CURSOR_BLINK.title,
        )
        .track_focus(&self.cursor_blink_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.config.cursor.blink = on))
        .into_any_element();
        Section::new(CURSOR_GROUP).rows(vec![
            Row::new(&CURSOR_STYLE, cursor_style),
            Row::new(&CURSOR_BLINK, cursor_blink),
        ])
    }
}

/// The installed themes, which their section holds.
pub(super) fn themes(cx: &App) -> Vec<Entry> {
    ThemeLibrary::installed(cx)
        .iter()
        .map(|theme| Entry::within(SettingsPage::Appearance, THEME, theme.name.clone(), &[]))
        .collect()
}

impl PageBody for Appearance {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        let query = self.grid.query(cx);
        let mode = grid::mode(cx);
        let grid = self.grid.body(cx);
        let gallery = self.gallery.body(&query, mode, cx);
        vec![
            self.look_section(&current),
            self.window_section(&current),
            self.cursor_section(&current),
            Section::new(NOTIFICATIONS_GROUP)
                .rows(vec![Row::new(&POSITION, self.position.clone())]),
            Section::new(THEME_GROUP).body(grid),
            Section::new(GALLERY_GROUP).body(gallery),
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
            (PANE_BORDER.title.into(), self.pane_border_focus.clone()),
            (FIT_TABS.title.into(), self.fit_tabs_focus.clone()),
            (OPACITY.title.into(), self.opacity.focus_handle(cx)),
            (
                TRANSPARENT_BLACK.title.into(),
                self.transparent_black_focus.clone(),
            ),
            (CURSOR_BLINK.title.into(), self.cursor_blink_focus.clone()),
            (POSITION.title.into(), self.position.focus_handle(cx)),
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
            label if OPACITY.is(label) => Some(self.opacity.read(cx).shown()),
            THEME => Some(look::current(cx).theme.slug.clone()),
            label if POSITION.is(label) => {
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
