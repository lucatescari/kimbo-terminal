//! Appearance: themes, window chrome and notifications (today's page).
//!
//! Theme shows a card for Kimbo Dark and Kimbo Light, plus the active
//! theme when it is neither, so the theme in use is always visible. The
//! other installed and community themes, search, the All / Dark / Light
//! filter, Import from file and Create theme come with block 5.

use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    Hsla, Rgba, Role, SharedString, Subscription, Window,
};
use kimbo_config::look::{builtin, LookTheme, GEIST_MONO};

use super::{PageBody, Row, Section};
use crate::look::metrics::{LINE, RADIUS_CARD, RADIUS_PILL};
use crate::look::widgets::{
    chips, context, swallow_mouse, tab_moves, Press, Probe, Select, SelectEvent, BUTTON_CONTEXT,
};
use crate::look::{self, text, Color, Look, TokenKey};
use crate::settings::model::Density;
use crate::settings::{self, model::Settings};
use crate::settings_ui::SettingsView;

const THEME: &str = "Theme";
const DENSITY: &str = "Density";
const POSITION: &str = "Notification position";
const POSITIONS: [(&str, &str); 2] = [("bottom", "Bottom"), ("top", "Top")];

// The board's theme card.
const GRID_COLUMNS: u16 = 3;
const GRID_GAP: f32 = 12.0;
const PREVIEW_HEIGHT: f32 = 112.0;
const PREVIEW_PAD_Y: f32 = 12.0;
const PREVIEW_PAD_X: f32 = 14.0;
const PREVIEW_TEXT: f32 = 11.0;
const PREVIEW_LINE_HEIGHT: f32 = 18.0;
const DOT: f32 = 7.0;
/// My call: the board does not give the dots' spacing.
const DOT_GAP: f32 = 6.0;
const DOTS_MARGIN_BOTTOM: f32 = 10.0;
const DOT_ALPHA: f32 = 0.25;
const BLOCK_W: f32 = 6.0;
const BLOCK_H: f32 = 12.0;
const META_PAD_TOP: f32 = 10.0;
const META_PAD_X: f32 = 14.0;
const META_PAD_BOTTOM: f32 = 12.0;
const META_GAP: f32 = 2.0;
const NAME_SIZE: f32 = 14.0;
const NAME_GAP: f32 = 8.0;
const BY_SIZE: f32 = 12.0;
const PILL_HEIGHT: f32 = 18.0;
const PILL_PAD_X: f32 = 7.0;
const PILL_TEXT: f32 = 11.0;
const RING_SELECTED: f32 = 1.5;

pub(super) struct Appearance {
    position: Entity<Select>,
    /// One tab stop per card, by slug (kept while the page lives).
    card_focus: HashMap<String, FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

/// The theme cards, in order: Kimbo Dark, Kimbo Light, then the active
/// theme when it is neither. The active theme is drawn as loaded.
fn cards(look: &Look) -> Vec<LookTheme> {
    let active = &look.theme;
    let mut out: Vec<LookTheme> = ["kimbo-dark", "kimbo-light"]
        .iter()
        .filter_map(|slug| {
            if active.slug == *slug {
                Some(active.clone())
            } else {
                builtin(slug)
            }
        })
        .collect();
    if !out.iter().any(|t| t.slug == active.slug) {
        out.push(active.clone());
    }
    out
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
            card_focus: HashMap::new(),
            _subscriptions: subscriptions,
        }
    }

    fn focus_for(&mut self, slug: &str, cx: &mut Context<SettingsView>) -> FocusHandle {
        self.card_focus
            .entry(slug.to_string())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }
}

fn color(c: Color) -> Hsla {
    Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: f32::from(c.a) / 255.0,
    }
    .into()
}

/// `@author · vversion`, or the part there is; `None` with neither.
fn by_line(theme: &LookTheme) -> Option<String> {
    match (theme.author.is_empty(), theme.version.is_empty()) {
        (false, false) => Some(format!("@{} · v{}", theme.author, theme.version)),
        (false, true) => Some(format!("@{}", theme.author)),
        (true, false) => Some(format!("v{}", theme.version)),
        (true, true) => None,
    }
}

/// The card's preview: the theme's own colours (never the window
/// opacity), a prompt, a command and its output.
fn preview(theme: &LookTheme, look: &Look) -> impl IntoElement {
    let t = &theme.tokens;
    let tok = |k: TokenKey| color(t.get(k));
    let fg = tok(TokenKey::Fg);
    let dot = || {
        div().size(px(DOT)).rounded(px(RADIUS_PILL)).bg(Hsla {
            a: fg.a * DOT_ALPHA,
            ..fg
        })
    };
    let span = |s: &'static str, c: Hsla| div().text_color(c).child(s);
    div()
        .flex()
        .flex_col()
        .h(px(PREVIEW_HEIGHT))
        .py(px(PREVIEW_PAD_Y))
        .px(px(PREVIEW_PAD_X))
        .bg(tok(TokenKey::Bg))
        .border_b(px(LINE))
        .border_color(look.color(TokenKey::Line))
        .font_family(GEIST_MONO)
        .text_size(px(PREVIEW_TEXT))
        .line_height(px(PREVIEW_LINE_HEIGHT))
        .text_color(fg)
        .whitespace_nowrap()
        .overflow_hidden()
        .child(
            div()
                .flex()
                .gap(px(DOT_GAP))
                .mb(px(DOTS_MARGIN_BOTTOM))
                .child(dot())
                .child(dot())
                .child(dot()),
        )
        .child(
            div()
                .flex()
                .child(span("~/kimbo", tok(TokenKey::Blue)))
                .child(span(" ❯ npm run dev", fg)),
        )
        .child(
            div()
                .flex()
                .child(span("✓", tok(TokenKey::Green)))
                .child(span(" ready in ", fg))
                .child(span("184 ms", tok(TokenKey::Yellow))),
        )
        .child(
            div().flex().items_center().child(span("❯ ", fg)).child(
                div()
                    .w(px(BLOCK_W))
                    .h(px(BLOCK_H))
                    .bg(tok(TokenKey::Cursor)),
            ),
        )
}

/// The `Active` pill.
fn active_pill(slug: &str, look: &Look) -> impl IntoElement {
    let selector = format!("theme-active:{slug}");
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .h(px(PILL_HEIGHT))
        .px(px(PILL_PAD_X))
        .rounded(px(RADIUS_PILL))
        .bg(look.color(TokenKey::Accent))
        .text_color(look.color(TokenKey::OnAccent))
        .text_size(px(PILL_TEXT))
        .line_height(px(PILL_HEIGHT))
        .child("Active")
}

/// Makes `slug` the configured theme (applied live in every window).
fn pick(slug: &str, cx: &mut App) {
    let slug = slug.to_string();
    settings::update(cx, |s| s.config.theme.name = slug);
}

fn card(theme: &LookTheme, selected: bool, focus: &FocusHandle, look: &Look) -> AnyElement {
    let slug = theme.slug.clone();
    let selector = format!("theme-card-{slug}");
    let (on_press, on_click) = (slug.clone(), slug.clone());
    let ring = if selected {
        (RING_SELECTED, look.color(TokenKey::Fg))
    } else {
        (LINE, look.color(TokenKey::LineStrong))
    };
    let mut name = div().flex().items_center().gap(px(NAME_GAP)).child(
        text::body(div())
            .text_size(px(NAME_SIZE))
            .font_weight(FontWeight::MEDIUM)
            .text_color(look.color(TokenKey::Fg))
            .child(theme.name.clone()),
    );
    if selected {
        name = name.child(active_pill(&slug, look));
    }
    let el = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector({
            let selector = selector.clone();
            move || selector
        })
        .probe(selector)
        .role(Role::RadioButton)
        .aria_label(SharedString::from(theme.name.clone()))
        .aria_selected(selected)
        .track_focus(focus)
        .tab_index(0)
        .key_context(context(BUTTON_CONTEXT))
        .relative()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(RADIUS_CARD))
        .overflow_hidden()
        .bg(look.color(TokenKey::Surface))
        .cursor_pointer()
        .child(preview(theme, look))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(META_GAP))
                .pt(px(META_PAD_TOP))
                .px(px(META_PAD_X))
                .pb(px(META_PAD_BOTTOM))
                .child(name)
                .when_some(by_line(theme), |el, by| {
                    el.child(
                        text::desc(div())
                            .text_size(px(BY_SIZE))
                            .text_color(look.color(TokenKey::Fg3))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(by),
                    )
                }),
        )
        // The ring over the card, so the preview does not cover it.
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(RADIUS_CARD))
                .border(px(ring.0))
                .border_color(ring.1),
        )
        .on_action(move |_: &Press, _, cx| pick(&on_press, cx))
        .on_click(move |event: &ClickEvent, _, cx| {
            if !event.is_keyboard() {
                pick(&on_click, cx)
            }
        });
    swallow_mouse(div().min_w_0())
        .child(tab_moves(el))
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
        let look = look::current(cx).clone();
        let themes = cards(&look);
        let grid: Vec<AnyElement> = themes
            .iter()
            .map(|t| {
                let focus = self.focus_for(&t.slug, cx);
                card(t, t.slug == look.theme.slug, &focus, &look)
            })
            .collect();
        let grid = div()
            .id("appearance-themes")
            .role(Role::RadioGroup)
            .aria_label(THEME)
            .grid()
            .grid_cols(GRID_COLUMNS)
            .gap(px(GRID_GAP))
            .children(grid)
            .into_any_element();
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
        vec![
            Section {
                label: Some(THEME.into()),
                body: Some(grid),
                footer: None,
                rows: Vec::new(),
            },
            Section {
                label: Some("Window chrome".into()),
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
        ]
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let position = position_of(settings::current(cx));
        self.position.update(cx, |s, cx| s.set_value(position, cx));
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        let mut out: Vec<(SharedString, FocusHandle)> = cards(look::current(cx))
            .into_iter()
            .filter_map(|t| {
                self.card_focus
                    .get(&t.slug)
                    .map(|f| (SharedString::from(t.name), f.clone()))
            })
            .collect();
        out.push((POSITION.into(), self.position.focus_handle(cx)));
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
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_add_the_active_theme_when_not_built_in() {
        let mut look = Look::builtin_default();
        let slugs = |l: &Look| cards(l).into_iter().map(|t| t.slug).collect::<Vec<_>>();
        assert_eq!(slugs(&look), ["kimbo-dark", "kimbo-light"]);
        look.theme.slug = "ocean".into();
        assert_eq!(slugs(&look), ["kimbo-dark", "kimbo-light", "ocean"]);
    }

    #[test]
    fn by_line_shows_what_there_is() {
        let mut t = builtin("kimbo-dark").unwrap();
        t.author = "a".into();
        t.version = "1.0".into();
        assert_eq!(by_line(&t).as_deref(), Some("@a · v1.0"));
        t.version.clear();
        assert_eq!(by_line(&t).as_deref(), Some("@a"));
        t.author.clear();
        assert_eq!(by_line(&t), None);
    }
}
