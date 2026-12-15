//! Font: the terminal font only (the chrome is always Geist).
//!
//! Family, size and line height, ligatures, and a preview drawn in the
//! configured font. Every control applies live to every pane in every
//! window and saves (the settings store's apply step).

use gpui::prelude::*;
use gpui::{div, px, AnyElement, App, Context, Entity, FocusHandle, Focusable, SharedString};
use gpui::{Hsla, Subscription, Window};
use kimbo_config::look::{GEIST_MONO, JETBRAINS_MONO};

use super::{PageBody, Row, Section};
use crate::look::fonts::installed_families;
use crate::look::metrics::{LINE, RADIUS_CARD};
use crate::look::widgets::{switch, NumberField, NumberFieldEvent, Select, SelectEvent};
use crate::look::{self, TokenKey};
use crate::settings::model::{FONT_SIZE, LINE_HEIGHT};
use crate::settings::{self, model::Settings};
use crate::settings_ui::SettingsView;
use crate::term_view::font::{cell_font, choose_family};

const FAMILY: &str = "Terminal font";
const SIZE: &str = "Size";
const LINE_HEIGHT_LABEL: &str = "Line height";
const LIGATURES: &str = "Enable ligatures";

/// Today's list after Geist Mono, offered when installed or bundled.
const TODAYS_FAMILIES: [&str; 12] = [
    "JetBrains Mono",
    "Fira Code",
    "Cascadia Code",
    "Source Code Pro",
    "Hack",
    "IBM Plex Mono",
    "Ubuntu Mono",
    "SF Mono",
    "Menlo",
    "Monaco",
    "Consolas",
    "Courier New",
];

const PREVIEW_PAD_Y: f32 = 12.0;
const PREVIEW_PAD_X: f32 = 14.0;

/// The family select's choices: Geist Mono, then today's twelve that are
/// installed or bundled (`JetBrains Mono` is bundled), then `current`
/// when it is none of those (today shows a custom family too).
pub fn font_choices(installed: &[String], current: &str) -> Vec<String> {
    let has = |family: &str| installed.iter().any(|name| name == family);
    let mut out = vec![GEIST_MONO.to_string()];
    for family in TODAYS_FAMILIES {
        let bundled = family == JETBRAINS_MONO;
        if bundled || has(family) {
            out.push(family.to_string());
        }
    }
    if !current.is_empty() && !out.iter().any(|f| f == current) {
        out.push(current.to_string());
    }
    out
}

fn family_options(cx: &App, current: &str) -> Vec<(SharedString, SharedString)> {
    font_choices(&installed_families(cx), current)
        .into_iter()
        .map(|f| {
            let f = SharedString::from(f);
            (f.clone(), f)
        })
        .collect()
}

pub(super) struct Font {
    family: Entity<Select>,
    size: Entity<NumberField>,
    line_height: Entity<NumberField>,
    ligatures_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Font {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let font = settings::current(cx).config.font.clone();
        let options = family_options(cx, &font.family);
        let family = cx.new(|cx| Select::new(FAMILY, options, font.family.clone().into(), cx));
        let (min, max, step) = FONT_SIZE;
        let size = cx.new(|cx| NumberField::new(SIZE, min, max, step, font.size, 1, cx));
        let (min, max, step) = LINE_HEIGHT;
        let line_height = cx
            .new(|cx| NumberField::new(LINE_HEIGHT_LABEL, min, max, step, font.line_height, 2, cx));
        let subscriptions = vec![
            cx.subscribe(&family, |_, _, event: &SelectEvent, cx| {
                let SelectEvent::Changed(value) = event;
                let value = value.to_string();
                settings::update(cx, |s| s.config.font.family = value);
            }),
            cx.subscribe(&size, |_, _, event: &NumberFieldEvent, cx| {
                let NumberFieldEvent::Committed(v) = *event;
                settings::update(cx, |s| s.config.font.size = v);
            }),
            cx.subscribe(&line_height, |_, _, event: &NumberFieldEvent, cx| {
                let NumberFieldEvent::Committed(v) = *event;
                settings::update(cx, |s| s.config.font.line_height = v);
            }),
        ];
        Font {
            family,
            size,
            line_height,
            ligatures_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }
}

/// Today's five preview lines in the configured font, size, line height
/// and ligatures, on the theme's own background.
fn preview(settings: &Settings, cx: &App) -> AnyElement {
    let look = look::current(cx);
    let f = &settings.config.font;
    let family = choose_family(&installed_families(cx), &f.family);
    let font = cell_font(&family, false, false, f.ligatures);
    // The theme's own background, not the window's opacity.
    let bg = Hsla {
        a: 1.0,
        ..look.color(TokenKey::Bg)
    };
    let line = |text: &'static str, color: Hsla| div().text_color(color).child(text);
    let fg = look.color(TokenKey::Fg);
    div()
        .id("font-preview")
        .debug_selector(|| "font-preview".into())
        .flex()
        .flex_col()
        .py(px(PREVIEW_PAD_Y))
        .px(px(PREVIEW_PAD_X))
        .rounded(px(RADIUS_CARD))
        .border(px(LINE))
        .border_color(look.color(TokenKey::LineStrong))
        .bg(bg)
        .font(font)
        .text_size(px(f.size as f32))
        .line_height(px((f.size * f.line_height) as f32))
        .whitespace_nowrap()
        .overflow_hidden()
        .child(line("luca (fix/cmd-w) ~/kimbo $ npm test", fg))
        .child(line("const greet = (name) => `hello, ${name}`;", fg))
        .child(line("  ✓ 321 tests passed", look.color(TokenKey::Green)))
        .child(line("  ✗ 0 failed · 0 skipped", look.color(TokenKey::Red)))
        .child(line(
            "  abc ABC 0123456789 === !== && || -> =>",
            look.color(TokenKey::Fg3),
        ))
        .into_any_element()
}

fn row(title: &'static str, description: Option<&'static str>, control: AnyElement) -> Row {
    Row {
        title: title.into(),
        description: description.map(Into::into),
        code: None,
        control,
    }
}

impl PageBody for Font {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        let ligatures = switch(
            "font-ligatures",
            current.config.font.ligatures,
            false,
            LIGATURES,
        )
        .track_focus(&self.ligatures_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.config.font.ligatures = on))
        .into_any_element();
        vec![
            Section {
                label: Some("Family".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(FAMILY, None, self.family.clone().into_any_element()),
                    row(
                        SIZE,
                        Some("12–20px works well on retina displays."),
                        self.size.clone().into_any_element(),
                    ),
                    row(
                        LINE_HEIGHT_LABEL,
                        None,
                        self.line_height.clone().into_any_element(),
                    ),
                ],
            },
            Section {
                label: Some("Rendering".into()),
                body: None,
                footer: None,
                rows: vec![row(
                    LIGATURES,
                    Some("Renders →, =>, ≠, etc. as glyphs."),
                    ligatures,
                )],
            },
            Section {
                label: Some("Preview".into()),
                body: Some(preview(&current, cx)),
                footer: None,
                rows: Vec::new(),
            },
        ]
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let font = settings::current(cx).config.font.clone();
        let options = family_options(cx, &font.family);
        self.family.update(cx, |s, cx| {
            s.set_options(options, cx);
            s.set_value(font.family.clone().into(), cx);
        });
        self.size.update(cx, |n, cx| n.set_value(font.size, cx));
        self.line_height
            .update(cx, |n, cx| n.set_value(font.line_height, cx));
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        vec![
            (FAMILY.into(), self.family.focus_handle(cx)),
            (SIZE.into(), self.size.focus_handle(cx)),
            (LINE_HEIGHT_LABEL.into(), self.line_height.focus_handle(cx)),
            (LIGATURES.into(), self.ligatures_focus.clone()),
        ]
    }

    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            FAMILY => Some(self.family.read(cx).value().to_string()),
            SIZE => Some(self.size.read(cx).text(cx)),
            LINE_HEIGHT_LABEL => Some(self.line_height.read(cx).text(cx)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::fonts::JETBRAINS_NERD_FAMILY;

    #[test]
    fn font_choices_follow_todays_list() {
        let installed: Vec<String> = ["Menlo", "Monaco", "Geist Mono", JETBRAINS_NERD_FAMILY]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            font_choices(&installed, "Iosevka"),
            ["Geist Mono", "JetBrains Mono", "Menlo", "Monaco", "Iosevka"]
        );
        assert_eq!(
            font_choices(&installed, "Menlo"),
            ["Geist Mono", "JetBrains Mono", "Menlo", "Monaco"],
            "a listed family is not added twice"
        );
    }
}
