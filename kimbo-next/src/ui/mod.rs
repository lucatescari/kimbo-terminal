//! The Kimbo UI kit: one source of truth for tokens ([`tokens`]) and
//! motion ([`motion`]), and the reusable components every screen draws
//! with: buttons, the switch, the segmented control, the select and its
//! listbox, the slider, the number field, menus, dialog and toast frames,
//! cards and the pieces a settings page is laid out with (rows, section
//! labels, nav items, the coming-soon tag). `crate::look::widgets` is the
//! same module under its older name.
//!
//! Every component reads the current [`Look`](crate::look::Look) when
//! drawn, so every theme works. Every interactive one is a tab stop,
//! labelled for VoiceOver, and usable from the keyboard: its key bindings
//! sit in [`key_bindings`], under the [`WIDGET_CONTEXT`] plus one context
//! per widget. No widget lets a mouse event through to what is drawn
//! beneath it (the terminal listens on the window, not on a hitbox, so an
//! occluding hitbox alone is not enough).
//!
//! Every state change moves (hover, press, focus, selection, open and
//! close) as [`tokens`] says, and only where [`motion::live`] allows: never
//! with reduced motion, in a window in the back or hidden, or on a
//! component's first frame. Motion never holds input.

pub mod motion;
pub mod number;
pub mod probe;
pub mod select;
pub mod slider;
pub mod tokens;

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    actions, div, px, App, ClickEvent, Div, ElementId, FocusHandle, FontWeight, KeyBinding,
    KeyContext, MouseButton, NavigationDirection, Role, SharedString, Stateful, Toggled, Window,
};

pub use number::{NumberField, NumberFieldEvent};
pub use probe::Probe;
pub use select::{Select, SelectEvent};
pub use slider::{Slider, SliderEvent};

use crate::look::metrics::{
    BUTTON_HEIGHTS, BUTTON_PADS_X, CHIP_GAP, CHIP_HEIGHT, CHIP_PAD_X, COMING_SOON_GAP,
    COMING_SOON_HEIGHT, COMING_SOON_PAD_X, DISABLED_OPACITY, ICON_SIZE, LINE, NAV_ITEM_GAP,
    NAV_ITEM_PAD_X, RADIUS_PILL, RADIUS_ROW_TIGHT, SECTION_LABEL_MARGIN_BOTTOM, SETTINGS_ROW_GAP,
    SETTINGS_ROW_TEXT_GAP, SWITCH_HEIGHT, SWITCH_INSET, SWITCH_KNOB, SWITCH_WIDTH,
};
use crate::look::ui::icon;
use crate::look::{current, text, Icon, TokenKey};
use crate::settings::model::Density;
use kimbo_config::look::GEIST_MONO;

/// The key context every widget has, for Tab and Shift-Tab.
pub const WIDGET_CONTEXT: &str = "KimboWidget";
/// The size of a row description's code part (Geist Mono).
const CODE_SIZE: f32 = 12.0;
pub const SWITCH_CONTEXT: &str = "Switch";
pub const BUTTON_CONTEXT: &str = "Button";
pub const CHIPS_CONTEXT: &str = "Chips";

actions!(
    widgets,
    [
        /// Focus the next tab stop.
        FocusNext,
        /// Focus the previous tab stop.
        FocusPrev,
        /// Flip a switch (space, enter).
        Toggle,
        /// Press a button (space, enter).
        Press,
        /// The chip before the selected one (left).
        ChipPrev,
        /// The chip after the selected one (right).
        ChipNext,
    ]
);

/// The widgets' key bindings, each under its widget's context (so the
/// terminal and the palette never see them).
pub fn key_bindings() -> Vec<KeyBinding> {
    let mut b = vec![
        KeyBinding::new("tab", FocusNext, Some(WIDGET_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrev, Some(WIDGET_CONTEXT)),
        KeyBinding::new("space", Toggle, Some(SWITCH_CONTEXT)),
        KeyBinding::new("enter", Toggle, Some(SWITCH_CONTEXT)),
        KeyBinding::new("space", Press, Some(BUTTON_CONTEXT)),
        KeyBinding::new("enter", Press, Some(BUTTON_CONTEXT)),
        KeyBinding::new("left", ChipPrev, Some(CHIPS_CONTEXT)),
        KeyBinding::new("right", ChipNext, Some(CHIPS_CONTEXT)),
    ];
    b.extend(select::key_bindings());
    b.extend(slider::key_bindings());
    b.extend(number::key_bindings());
    b
}

/// `el` keeps every press, release and move inside its bounds to itself:
/// what is drawn beneath (the terminal) never sees one that lands on a
/// widget. Put it on a wrapper *around* the focusable element, so the
/// element's own focus-on-press still runs. The wheel goes on to the
/// scrolling page the widget sits on; the page's host (the Settings
/// dialog) keeps it from the terminal.
pub(crate) fn swallow_mouse<E: InteractiveElement>(el: E) -> E {
    let mut el = el
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .on_mouse_move(|_, _, cx| cx.stop_propagation());
    for button in [
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
        MouseButton::Navigate(NavigationDirection::Back),
        MouseButton::Navigate(NavigationDirection::Forward),
    ] {
        el = el.on_mouse_up(button, |_, _, cx| cx.stop_propagation());
    }
    el
}

/// Tab and Shift-Tab on a focusable widget element.
pub(crate) fn tab_moves<E: InteractiveElement>(el: E) -> E {
    el.on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
        .on_action(|_: &FocusPrev, window, cx| window.focus_prev(cx))
}

/// The key context of a widget: [`WIDGET_CONTEXT`] plus its own.
pub(crate) fn context(own: &str) -> KeyContext {
    KeyContext::parse(&format!("{WIDGET_CONTEXT} {own}")).expect("widget contexts parse")
}

type BoolHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

// ---- Switch ----------------------------------------------------------------

/// A 36 x 20 switch. Click, Space or Enter flips it; a disabled one does
/// nothing and is no tab stop. Debug selector `switch:<aria label>`.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    disabled: bool,
    aria_label: SharedString,
    on_toggle: Option<BoolHandler>,
    focus: Option<FocusHandle>,
}

pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    disabled: bool,
    aria_label: impl Into<SharedString>,
) -> Switch {
    Switch {
        id: id.into(),
        on,
        disabled,
        aria_label: aria_label.into(),
        on_toggle: None,
        focus: None,
    }
}

impl Switch {
    /// Tracks `handle` (made a tab stop), so its owner can focus the
    /// switch and tell whether it has the keys.
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// Called with the new state.
    pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = current(cx);
        let (track, knob, knob_left) = if self.on {
            (
                TokenKey::Accent,
                TokenKey::OnAccent,
                SWITCH_WIDTH - SWITCH_KNOB - SWITCH_INSET,
            )
        } else {
            (TokenKey::Active, TokenKey::Fg3, SWITCH_INSET)
        };
        let label = self.aria_label.clone();
        let knob_label = self.aria_label.clone();
        let mut el = div()
            .id(self.id)
            .debug_selector({
                let label = label.clone();
                move || format!("switch:{label}")
            })
            .probe(format!("switch:{label}"))
            .role(Role::Switch)
            .aria_label(self.aria_label)
            .aria_toggled(if self.on {
                Toggled::True
            } else {
                Toggled::False
            })
            .relative()
            .flex_none()
            .w(px(SWITCH_WIDTH))
            .h(px(SWITCH_HEIGHT))
            .rounded(px(RADIUS_PILL))
            .bg(look.color(track))
            .child(
                div()
                    .absolute()
                    .top(px(SWITCH_INSET))
                    .left(px(knob_left))
                    .debug_selector(move || format!("switch-knob:{knob_label}"))
                    .size(px(SWITCH_KNOB))
                    .rounded(px(RADIUS_PILL))
                    .bg(look.color(knob)),
            );
        if !self.disabled {
            let on = self.on;
            if let Some(handle) = &self.focus {
                // gpui gives a tracked handle no tab stop of its own.
                el = el.track_focus(&handle.clone().tab_stop(true));
            }
            el = tab_moves(el.tab_index(0).key_context(context(SWITCH_CONTEXT)));
            if let Some(f) = self.on_toggle {
                let g = f.clone();
                el = el
                    .on_action(move |_: &Toggle, window, cx| f(!on, window, cx))
                    .on_click(move |event: &ClickEvent, window, cx| {
                        // Keys arrive as `Toggle` (key down); gpui's own
                        // key-up click would flip it a second time.
                        if !event.is_keyboard() {
                            g(!on, window, cx)
                        }
                    });
            }
        }
        swallow_mouse(div().flex_none()).child(el)
    }
}

// ---- Button ----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// `accent` fill, `on-accent` text, weight 500.
    Primary,
    /// 1 px `line-strong` ring, `fg` text.
    Secondary,
    /// No ring, `fg-2` text, `hover` fill on hover.
    Ghost,
    /// Secondary with `red` text.
    Danger,
}

/// A pill button. Click, Space or Enter presses it. Debug selector
/// `button:<label>`.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    kind: ButtonKind,
    height: f32,
    disabled: bool,
    leading_icon: Option<Icon>,
    on_click: Option<ClickHandler>,
    focus: Option<FocusHandle>,
    pad_x: Option<f32>,
    text_color: Option<TokenKey>,
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    height: f32,
) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        kind,
        height,
        disabled: false,
        leading_icon: None,
        on_click: None,
        focus: None,
        pad_x: None,
        text_color: None,
    }
}

impl Button {
    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Drawn at [`DISABLED_OPACITY`], ignores clicks and keys, no tab stop.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn leading_icon(mut self, glyph: Icon) -> Self {
        self.leading_icon = Some(glyph);
        self
    }

    /// Tracks `handle` (made a tab stop), so its owner can focus the
    /// button and tell whether it has the keys.
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// Horizontal padding other than the height's own.
    pub fn pad_x(mut self, pad: f32) -> Self {
        self.pad_x = Some(pad);
        self
    }

    /// Label colour other than the kind's own.
    pub fn text_color(mut self, token: TokenKey) -> Self {
        self.text_color = Some(token);
        self
    }
}

/// The horizontal padding of a button `height` high (the board's three
/// sizes; 16 otherwise).
fn button_pad(height: f32) -> f32 {
    BUTTON_HEIGHTS
        .iter()
        .position(|h| *h == height)
        .map_or(BUTTON_PADS_X[1], |i| BUTTON_PADS_X[i])
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = current(cx);
        let hover = look.color(TokenKey::Hover);
        let (fg, bg, ring) = match self.kind {
            ButtonKind::Primary => (TokenKey::OnAccent, Some(TokenKey::Accent), false),
            ButtonKind::Secondary => (TokenKey::Fg, None, true),
            ButtonKind::Ghost => (TokenKey::Fg2, None, false),
            ButtonKind::Danger => (TokenKey::Red, None, true),
        };
        let fg = look.color(self.text_color.unwrap_or(fg));
        let label = self.label.clone();
        let mut el = text::desc(div())
            .id(self.id)
            .debug_selector(move || format!("button:{label}"))
            .role(Role::Button)
            .aria_label(self.label.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .h(px(self.height))
            .px(px(self.pad_x.unwrap_or_else(|| button_pad(self.height))))
            .rounded(px(RADIUS_PILL))
            .text_color(fg)
            .whitespace_nowrap()
            .when(self.kind == ButtonKind::Primary, |el| {
                el.font_weight(FontWeight::MEDIUM)
            })
            .when_some(bg, |el, bg| el.bg(look.color(bg)))
            .when(ring, |el| {
                el.border(px(LINE))
                    .border_color(look.color(TokenKey::LineStrong))
            })
            .when_some(self.leading_icon, |el, glyph| {
                el.child(icon(glyph, px(ICON_SIZE), fg))
            })
            .child(self.label);
        if self.disabled {
            el = el.opacity(DISABLED_OPACITY);
        } else {
            if let Some(handle) = &self.focus {
                // gpui gives a tracked handle no tab stop of its own.
                el = el.track_focus(&handle.clone().tab_stop(true));
            }
            el = tab_moves(el.tab_index(0).key_context(context(BUTTON_CONTEXT)))
                .when(self.kind != ButtonKind::Primary, |el| {
                    el.hover(move |s| s.bg(hover))
                });
            if let Some(f) = self.on_click {
                let g = f.clone();
                el = el
                    .on_action(move |_: &Press, window, cx| f(window, cx))
                    .on_click(move |event: &ClickEvent, window, cx| {
                        if !event.is_keyboard() {
                            g(window, cx)
                        }
                    });
            }
        }
        swallow_mouse(div().flex_none()).child(el)
    }
}

// ---- Chips -----------------------------------------------------------------

type SelectHandler<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// A row of chips, one of them selected (`Role::RadioGroup`). Click a
/// chip, or Left and Right while the row has focus. Debug selectors
/// `chips:<id>` and `chip:<label>`.
#[derive(IntoElement)]
pub struct Chips<T: Copy + PartialEq + 'static> {
    id: ElementId,
    /// What VoiceOver calls the group (the id until set).
    label: Option<SharedString>,
    options: Vec<(T, &'static str)>,
    selected: T,
    on_select: Option<SelectHandler<T>>,
    disabled: bool,
}

pub fn chips<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: &[(T, &'static str)],
    selected: T,
) -> Chips<T> {
    Chips {
        id: id.into(),
        label: None,
        options: options.to_vec(),
        selected,
        on_select: None,
        disabled: false,
    }
}

impl<T: Copy + PartialEq + 'static> Chips<T> {
    /// The group's VoiceOver label (normally the row's title).
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn on_select(mut self, f: impl Fn(T, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    /// Shows the selection only: no tab stop, keys and clicks do nothing
    /// (pair it with [`coming_soon`] for the dimming and the tag).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl<T: Copy + PartialEq + 'static> RenderOnce for Chips<T> {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = current(cx);
        let at = self.options.iter().position(|(v, _)| *v == self.selected);
        let id = self.id.clone();
        let mut row = div()
            .id(self.id.clone())
            .debug_selector(move || format!("chips:{id}"))
            .role(Role::RadioGroup)
            .aria_label(
                self.label
                    .clone()
                    .unwrap_or_else(|| self.id.to_string().into()),
            )
            .flex()
            .flex_none()
            .items_center()
            .gap(px(CHIP_GAP));
        let on_select = self.on_select.clone().filter(|_| !self.disabled);
        if !self.disabled {
            row = tab_moves(row.tab_index(0).key_context(context(CHIPS_CONTEXT)));
        }
        if let Some(f) = on_select.clone() {
            let opts = self.options.clone();
            let step = move |delta: isize, window: &mut Window, cx: &mut App| {
                let Some(at) = at else { return };
                let next = (at as isize + delta).clamp(0, opts.len() as isize - 1) as usize;
                if next != at {
                    f(opts[next].0, window, cx);
                }
            };
            let step = Rc::new(step);
            let back = step.clone();
            row = row
                .on_action(move |_: &ChipPrev, window, cx| back(-1, window, cx))
                .on_action(move |_: &ChipNext, window, cx| step(1, window, cx));
        }
        for (ix, (value, label)) in self.options.iter().copied().enumerate() {
            let selected = value == self.selected;
            let (fg, bg) = if selected {
                (TokenKey::OnAccent, Some(TokenKey::Accent))
            } else {
                (TokenKey::Fg, None)
            };
            let hover = look.color(TokenKey::Hover);
            let mut chip = text::desc(div())
                .id(ElementId::NamedInteger("chip".into(), ix as u64))
                .debug_selector(move || format!("chip:{label}"))
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_selected(selected)
                .flex()
                .flex_none()
                .items_center()
                .h(px(CHIP_HEIGHT))
                .px(px(CHIP_PAD_X))
                .rounded(px(RADIUS_PILL))
                .text_color(look.color(fg))
                .whitespace_nowrap()
                .when_some(bg, |el, bg| el.bg(look.color(bg)))
                .when(!selected, |el| {
                    el.border(px(LINE))
                        .border_color(look.color(TokenKey::LineStrong))
                        .hover(move |s| s.bg(hover))
                })
                .child(label);
            if let Some(f) = on_select.clone() {
                chip = chip.on_click(move |event: &ClickEvent, window, cx| {
                    if !event.is_keyboard() && !selected {
                        f(value, window, cx)
                    }
                });
            }
            row = row.child(chip);
        }
        swallow_mouse(div().flex_none()).child(row)
    }
}

// ---- Layout pieces ---------------------------------------------------------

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
/// (`desc` `fg-2`) on the left, `control` on the right, gap 24, a 1 px
/// `line` below unless `last`.
pub fn settings_row(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    control: impl IntoElement,
    last: bool,
    density: Density,
) -> Div {
    settings_row_code(title, description, None, control, last, density)
}

/// [`settings_row`] with `code` after the description, in Geist Mono 12
/// (`fg-2`): a path such as the detected shell.
pub fn settings_row_code(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    code: Option<SharedString>,
    control: impl IntoElement,
    last: bool,
    density: Density,
) -> Div {
    // No `cx` here: the colours come from children that read the look
    // when they are drawn.
    let pad = density_row_pad(density);
    div()
        .flex()
        .items_center()
        .gap(px(SETTINGS_ROW_GAP))
        .py(px(pad))
        .child(RowText {
            title: title.into(),
            description,
            code,
        })
        .child(div().flex_none().child(control.into_any_element()))
        .when(!last, |el| el.child(RowLine))
        .relative()
}

/// The left column of a row.
#[derive(IntoElement)]
struct RowText {
    title: SharedString,
    description: Option<SharedString>,
    code: Option<SharedString>,
}

impl RenderOnce for RowText {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = current(cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(SETTINGS_ROW_TEXT_GAP))
            .child(
                text::body(div())
                    .text_color(look.color(TokenKey::Fg))
                    .child(self.title),
            )
            .when(self.description.is_some() || self.code.is_some(), |el| {
                el.child(
                    text::desc(div())
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .text_color(look.color(TokenKey::Fg2))
                        .when_some(self.description, |el, d| el.child(d))
                        .when_some(self.code, |el, c| {
                            el.child(
                                div()
                                    .font_family(GEIST_MONO)
                                    .text_size(px(CODE_SIZE))
                                    .child(c),
                            )
                        }),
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
        .group(NAV_GROUP)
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

const NAV_GROUP: &str = "kimbo-nav-item";

/// What a nav item shows; reads the look when drawn.
#[derive(IntoElement)]
struct NavFace {
    glyph: Icon,
    label: SharedString,
    current_page: bool,
}

impl RenderOnce for NavFace {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = current(cx);
        let fg = look.color(if self.current_page {
            TokenKey::Fg
        } else {
            TokenKey::Fg2
        });
        let hover = look.color(TokenKey::Hover);
        text::body(div())
            .flex()
            .flex_1()
            .items_center()
            .gap(px(NAV_ITEM_GAP))
            .px(px(NAV_ITEM_PAD_X))
            .rounded(px(RADIUS_ROW_TIGHT))
            .text_color(fg)
            .group_hover(NAV_GROUP, move |s| s.bg(hover))
            .when(self.current_page, |el| el.bg(hover))
            .child(icon(self.glyph, px(ICON_SIZE), fg))
            .child(self.label)
    }
}

/// `control` dimmed to [`DISABLED_OPACITY`] with today's `Coming soon` tag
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

#[cfg(test)]
pub(crate) mod test_support {
    use gpui::{point, Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext};

    /// The look and today's whole keymap (the widget bindings included).
    pub fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::look::init(cx);
            crate::keys::keymap::init(cx);
        });
    }

    pub fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
        vcx.run_until_parked();
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        vcx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} was not drawn"))
    }

    pub fn click_at(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();
    }

    pub fn click(vcx: &mut VisualTestContext, selector: &'static str) {
        let b = bounds(vcx, selector);
        click_at(vcx, b.center());
    }

    pub fn far_away() -> gpui::Point<Pixels> {
        point(gpui::px(5.0), gpui::px(5.0))
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{click, init};
    use super::*;
    use gpui::{Context, Entity, Render, TestAppContext, VisualTestContext};

    struct SwitchHost {
        on: bool,
        disabled: bool,
        calls: Vec<bool>,
    }

    impl Render for SwitchHost {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let host = cx.entity().downgrade();
            div().size_full().p(px(20.0)).child(
                switch("sw", self.on, self.disabled, "Show welcome").on_toggle(
                    move |new, _, cx| {
                        let _ = host.update(cx, |h, cx| {
                            h.calls.push(new);
                            h.on = new;
                            cx.notify();
                        });
                    },
                ),
            )
        }
    }

    fn calls(host: &Entity<SwitchHost>, vcx: &mut VisualTestContext) -> Vec<bool> {
        host.read_with(vcx, |h, _| h.calls.clone())
    }

    #[gpui::test]
    fn switch_toggles_by_click_space_and_enter(cx: &mut TestAppContext) {
        init(cx);
        let (host, vcx) = cx.add_window_view(|_, _| SwitchHost {
            on: false,
            disabled: false,
            calls: Vec::new(),
        });
        click(vcx, "switch:Show welcome");
        assert_eq!(calls(&host, vcx), [true]);
        vcx.simulate_keystrokes("space");
        assert_eq!(calls(&host, vcx), [true, false]);
        vcx.simulate_keystrokes("enter");
        assert_eq!(calls(&host, vcx), [true, false, true]);

        host.update(vcx, |h, cx| {
            h.disabled = true;
            cx.notify();
        });
        click(vcx, "switch:Show welcome");
        vcx.simulate_keystrokes("space enter");
        assert_eq!(
            calls(&host, vcx),
            [true, false, true],
            "a disabled switch ignores clicks and keys"
        );
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Shape {
        Block,
        Underline,
        Bar,
    }

    struct ChipsHost {
        selected: Shape,
        calls: usize,
    }

    impl Render for ChipsHost {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let host = cx.entity().downgrade();
            div().size_full().p(px(20.0)).child(
                chips(
                    "cursor",
                    &[
                        (Shape::Block, "Block"),
                        (Shape::Underline, "Underline"),
                        (Shape::Bar, "Bar"),
                    ],
                    self.selected,
                )
                .on_select(move |v, _, cx| {
                    let _ = host.update(cx, |h, cx| {
                        h.selected = v;
                        h.calls += 1;
                        cx.notify();
                    });
                }),
            )
        }
    }

    #[gpui::test]
    fn chips_select_by_click_and_arrows(cx: &mut TestAppContext) {
        init(cx);
        let (host, vcx) = cx.add_window_view(|_, _| ChipsHost {
            selected: Shape::Block,
            calls: 0,
        });
        let state = |vcx: &mut VisualTestContext| host.read_with(vcx, |h, _| (h.selected, h.calls));
        click(vcx, "chip:Bar");
        assert_eq!(state(vcx), (Shape::Bar, 1));
        vcx.simulate_keystrokes("left");
        assert_eq!(state(vcx), (Shape::Underline, 2));
        vcx.simulate_keystrokes("left");
        assert_eq!(state(vcx), (Shape::Block, 3));
        vcx.simulate_keystrokes("left");
        assert_eq!(state(vcx), (Shape::Block, 3), "left at the first stays");
        vcx.simulate_keystrokes("right");
        assert_eq!(state(vcx), (Shape::Underline, 4));
    }

    /// Stands for the terminal: it listens on the window, behind
    /// everything, as `TerminalView` does.
    struct LeakHost {
        presses: Rc<std::cell::Cell<usize>>,
        select: Entity<Select>,
        slider: Entity<Slider>,
        number: Entity<NumberField>,
    }

    impl Render for LeakHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let presses = self.presses.clone();
            div()
                .size_full()
                .relative()
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let p = presses.clone();
                            window.on_mouse_event(move |_: &gpui::MouseDownEvent, phase, _, _| {
                                if phase.bubble() {
                                    p.set(p.get() + 1)
                                }
                            });
                            let p = presses.clone();
                            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, _| {
                                if phase.bubble() {
                                    p.set(p.get() + 1)
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(switch("sw", true, false, "Bell").on_toggle(|_, _, _| {}))
                        .child(chips("c", &[(1, "One"), (2, "Two")], 1).on_select(|_, _, _| {}))
                        .child(
                            button("b", "Reset", ButtonKind::Secondary, 32.0).on_click(|_, _| {}),
                        )
                        .child(self.select.clone())
                        .child(self.slider.clone())
                        .child(self.number.clone()),
                )
        }
    }

    #[gpui::test]
    fn no_widget_lets_the_mouse_through(cx: &mut TestAppContext) {
        use super::test_support::{bounds, click_at};
        init(cx);
        let presses = Rc::new(std::cell::Cell::new(0));
        let p = presses.clone();
        let (_host, vcx) = cx.add_window_view(move |_, cx| LeakHost {
            presses: p,
            select: cx.new(|cx| {
                Select::new(
                    "Shell",
                    vec![("zsh".into(), "zsh".into()), ("bash".into(), "bash".into())],
                    "zsh".into(),
                    cx,
                )
            }),
            slider: cx
                .new(|cx| Slider::new("Opacity", 0.0, 100.0, 1.0, 50.0, |v| format!("{v}%"), cx)),
            number: cx.new(|cx| NumberField::new("Size", 8.0, 40.0, 0.5, 12.5, 1, cx)),
        });
        for sel in [
            "switch:Bell",
            "chip:Two",
            "button:Reset",
            "slider-track:Opacity",
            "number:Size",
            "select:Shell",
        ] {
            click(vcx, sel);
            assert_eq!(presses.get(), 0, "{sel} let a press through");
        }
        // The listbox is open now: a press on an option stays there too.
        let lb = bounds(vcx, "listbox:Shell");
        click_at(vcx, lb.center());
        assert_eq!(presses.get(), 0, "the listbox let a press through");
        // The back and forward buttons stay on the widget too.
        let sw = bounds(vcx, "switch:Bell").center();
        for dir in [
            gpui::NavigationDirection::Back,
            gpui::NavigationDirection::Forward,
        ] {
            vcx.simulate_mouse_down(sw, MouseButton::Navigate(dir), gpui::Modifiers::none());
            vcx.simulate_mouse_up(sw, MouseButton::Navigate(dir), gpui::Modifiers::none());
            vcx.run_until_parked();
            assert_eq!(presses.get(), 0, "{dir:?} let a press through");
        }
        // The probe works: a press on nothing reaches it.
        click_at(vcx, gpui::point(px(700.0), px(500.0)));
        assert_eq!(presses.get(), 2);
    }

    struct ScrollHost {
        scroll: gpui::ScrollHandle,
    }

    impl Render for ScrollHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                div()
                    .id("page")
                    .h(px(200.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .p(px(20.0))
                            .child(switch("sw", true, false, "Bell").on_toggle(|_, _, _| {})),
                    )
                    .child(div().h(px(1000.0))),
            )
        }
    }

    /// T7 review: the wheel over a control scrolls the page it sits on.
    #[gpui::test]
    fn scroll_over_a_widget_scrolls_its_page(cx: &mut TestAppContext) {
        use super::test_support::bounds;
        init(cx);
        let (host, vcx) = cx.add_window_view(|_, _| ScrollHost {
            scroll: gpui::ScrollHandle::new(),
        });
        let at = bounds(vcx, "switch:Bell").center();
        vcx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-60.0))),
            ..Default::default()
        });
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        let offset = host.read_with(vcx, |h, _| h.scroll.offset());
        assert_eq!(offset.y, px(-60.0), "the page scrolled");
    }

    #[test]
    fn density_values() {
        let pads: Vec<f32> = Density::ALL.iter().map(|d| density_row_pad(*d)).collect();
        assert_eq!(pads, [10.0, 14.0, 18.0]);
        let navs: Vec<f32> = Density::ALL
            .iter()
            .map(|d| density_nav_height(*d))
            .collect();
        assert_eq!(navs, [32.0, 36.0, 40.0]);
    }
}
