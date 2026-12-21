//! What a settings page is laid out with: rows, section labels, nav items
//! and the coming-soon tag.

use gpui::prelude::*;
use gpui::{div, px, App, Div, ElementId, FontWeight, Role, SharedString, Stateful, Window};
use kimbo_config::look::GEIST_MONO;

use super::Probe;
use super::{cursor, motion, tokens};
use crate::look::metrics::{
    COMING_SOON_GAP, COMING_SOON_HEIGHT, COMING_SOON_PAD_X, DISABLED_OPACITY, ICON_SIZE, LINE,
    NAV_ITEM_GAP, NAV_ITEM_PAD_X, RADIUS_PILL, RADIUS_ROW_TIGHT, SECTION_LABEL_MARGIN_BOTTOM,
    SETTINGS_ROW_DESC_MAX_WIDTH, SETTINGS_ROW_GAP, SETTINGS_ROW_STACKED_GAP, SETTINGS_ROW_TEXT_GAP,
};
use crate::look::ui::icon;
use crate::look::{current, text, Icon, TokenKey};
use crate::settings::model::Density;

/// The size of a row description's code part (Geist Mono).
const CODE_SIZE: f32 = 12.0;

/// A settings row's vertical padding: 10 / 14 / 18.
pub fn density_row_pad(d: Density) -> f32 {
    match d {
        Density::Compact => 10.0,
        Density::Comfortable => 14.0,
        Density::Roomy => 18.0,
    }
}

/// A nav item's height: 32 / 36 / 40.
pub fn density_nav_height(d: Density) -> f32 {
    match d {
        Density::Compact => 32.0,
        Density::Comfortable => 36.0,
        Density::Roomy => 40.0,
    }
}

/// A settings row: title (`body` `fg`) and an optional description
/// (`desc` `fg-2`, wrapping at [`SETTINGS_ROW_DESC_MAX_WIDTH`]) on the
/// left, `control` on the right, centred on the text, gap 24, a 1 px
/// `line` below unless `last`.
pub fn settings_row(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    control: impl IntoElement,
    last: bool,
    density: Density,
) -> Div {
    settings_row_code(title, description, None, control, last, density, false)
}

/// [`settings_row`] with `code` after the description, in Geist Mono 12
/// (`fg-2`): a path such as the detected shell. `stacked`: the control
/// sits under the text instead, at the left (a narrow Settings).
pub fn settings_row_code(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    code: Option<SharedString>,
    control: impl IntoElement,
    last: bool,
    density: Density,
    stacked: bool,
) -> Div {
    // No `cx` here: the colours come from children that read the look
    // when they are drawn.
    let pad = density_row_pad(density);
    let text = RowText {
        title: title.into(),
        description,
        code,
    };
    let control = div()
        .flex()
        .flex_none()
        .items_center()
        .child(control.into_any_element());
    let row = if stacked {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(SETTINGS_ROW_STACKED_GAP))
            .child(text)
            .child(control)
    } else {
        div()
            .flex()
            .items_center()
            .gap(px(SETTINGS_ROW_GAP))
            .child(text)
            .child(control)
    };
    row.py(px(pad))
        .when(!last, |el| el.child(RowLine))
        .relative()
}

/// The left column of a row: it takes what the control leaves, and its
/// description wraps inside it.
#[derive(IntoElement)]
struct RowText {
    title: SharedString,
    description: Option<SharedString>,
    code: Option<SharedString>,
}

impl RenderOnce for RowText {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = current(cx);
        // Word by word, so a code span after the text flows on with it
        // and every line breaks inside the column (one text run in a
        // flex row would keep its full width and run under the control).
        let mut words: Vec<gpui::AnyElement> = Vec::new();
        if let Some(d) = &self.description {
            for word in d.split_inclusive(' ') {
                words.push(
                    div()
                        .child(SharedString::from(word.to_string()))
                        .into_any_element(),
                );
            }
        }
        if let Some(c) = self.code {
            // A span wider than the whole column (a long path in a narrow
            // Settings) may shrink to it and wrap inside, instead of
            // running past the row. One that fits on a line of its own
            // still moves to the next line whole.
            words.push(
                div()
                    .min_w_0()
                    .font_family(GEIST_MONO)
                    .text_size(px(CODE_SIZE))
                    .child(c)
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .w_full()
            .gap(px(SETTINGS_ROW_TEXT_GAP))
            .child(
                text::body(div())
                    .text_color(look.color(TokenKey::Fg))
                    .child(self.title),
            )
            .when(!words.is_empty(), |el| {
                el.child(
                    text::desc(div())
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .max_w(px(SETTINGS_ROW_DESC_MAX_WIDTH))
                        .text_color(look.color(TokenKey::Fg2))
                        .children(words),
                )
            })
    }
}

/// The 1 px `line` along a row's bottom edge.
#[derive(IntoElement)]
struct RowLine;

impl RenderOnce for RowLine {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(LINE))
            .bg(current(cx).color(TokenKey::Line))
    }
}

/// A section label: 12 / 18, weight 500, `fg-3`, 4 above the rows.
pub fn section_label(label: impl Into<SharedString>) -> Div {
    div()
        .mb(px(SECTION_LABEL_MARGIN_BOTTOM))
        .child(SectionText(label.into()))
}

#[derive(IntoElement)]
struct SectionText(SharedString);

impl RenderOnce for SectionText {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        text::label(div())
            .font_weight(FontWeight::MEDIUM)
            .text_color(current(cx).color(TokenKey::Fg3))
            .child(self.0)
    }
}

/// A nav item: 16 px icon and `body` label, padding 0 10, gap 10, radius
/// 10, height by density; the current one has the `hover` fill and `fg`,
/// the others `fg-2`. A tab stop with `Role::Tab`; the caller adds
/// `on_click` (gpui runs it for Space and Enter too).
pub fn nav_item(
    id: impl Into<ElementId>,
    glyph: Icon,
    label: impl Into<SharedString>,
    current_page: bool,
    density: Density,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Tab)
        .aria_label(label.clone())
        .aria_selected(current_page)
        .tab_index(0)
        .flex()
        .flex_none()
        .h(px(density_nav_height(density)))
        .child(NavFace {
            glyph,
            label,
            current_page,
        })
}

/// What a nav item shows; reads the look when drawn.
#[derive(IntoElement)]
struct NavFace {
    glyph: Icon,
    label: SharedString,
    current_page: bool,
}

impl RenderOnce for NavFace {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ElementId::Name(format!("nav-face:{}", self.label).into());
        let state = motion::state(id.clone(), window, cx);
        let (hover, current_page) = state.update(cx, |m, cx| {
            let hovered = m.hovered;
            let mut f = m.frame(window, cx);
            let hover = f.toggle("hover", hovered, tokens::COLOUR);
            let current_page = f.toggle("current", self.current_page, tokens::COLOUR);
            f.finish(window);
            (hover, current_page)
        });
        let look = current(cx);
        let fg = motion::mix(
            look.color(TokenKey::Fg2),
            look.color(TokenKey::Fg),
            current_page,
        );
        let fill = motion::fade(look.color(TokenKey::Hover), hover.max(current_page));
        let el = text::body(div())
            .id(id)
            .flex()
            .flex_1()
            .items_center()
            .gap(px(NAV_ITEM_GAP))
            .px(px(NAV_ITEM_PAD_X))
            .rounded(px(RADIUS_ROW_TIGHT))
            .text_color(fg)
            .bg(fill)
            .child(icon(self.glyph, px(ICON_SIZE), fg));
        let name = format!("nav:{}", self.label);
        let el = cursor::set(el.child(self.label), cursor::control(false), name, window);
        el.on_hover({
            let state = state.downgrade();
            move |h, _, cx| {
                let h = *h;
                state
                    .update(cx, |m, cx| {
                        m.hovered = h;
                        cx.notify();
                    })
                    .ok();
            }
        })
    }
}

/// `control` dimmed to [`DISABLED_OPACITY`] with a `Coming soon` tag
/// beside it. The wrapper takes every press before the control sees it
/// (pass the control disabled too, so it is no tab stop either). Debug
/// selector `coming-soon`.
pub fn coming_soon<E: IntoElement>(control: E) -> Div {
    coming_soon_with(None, control)
}

/// [`coming_soon`] for the row titled `label`: the tag's debug selector
/// is `coming-soon:<label>`.
pub fn coming_soon_for<E: IntoElement>(label: impl Into<SharedString>, control: E) -> Div {
    coming_soon_with(Some(label.into()), control)
}

fn coming_soon_with<E: IntoElement>(label: Option<SharedString>, control: E) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(COMING_SOON_GAP))
        .child(ComingSoonTag(label))
        .child(
            div()
                .flex_none()
                .opacity(DISABLED_OPACITY)
                .capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .capture_any_mouse_up(|_, _, cx| cx.stop_propagation())
                .child(control),
        )
}

#[derive(IntoElement)]
struct ComingSoonTag(Option<SharedString>);

impl RenderOnce for ComingSoonTag {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = current(cx);
        let selector = match &self.0 {
            Some(label) => format!("coming-soon:{label}"),
            None => "coming-soon".into(),
        };
        text::label(div())
            .id("coming-soon")
            .debug_selector({
                let selector = selector.clone();
                move || selector
            })
            .probe_bordered(selector, LINE)
            .flex()
            .flex_none()
            .items_center()
            .h(px(COMING_SOON_HEIGHT))
            .px(px(COMING_SOON_PAD_X))
            .rounded(px(RADIUS_PILL))
            .border(px(LINE))
            .border_color(look.color(TokenKey::LineStrong))
            .text_color(look.color(TokenKey::Fg3))
            .whitespace_nowrap()
            .child("Coming soon")
    }
}
