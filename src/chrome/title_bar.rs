//! The self-drawn 44 px title bar: three traffic lights (grey at rest, the
//! macOS colours while the pointer is over them), the window title centred
//! on the window, and two icon buttons, with a native title bar's drag,
//! double-click, hover and focus behaviour.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    canvas, div, px, Action, App, ClickEvent, Context, Div, FontWeight, MouseButton,
    MouseDownEvent, Rgba, Role, SharedString, Stateful, Window,
};

use super::colors::{bar_background, brighten, light_color, light_ring, mix};
use super::geometry::{
    light_bounds, light_group_bounds, TrafficLight, HOVER_BRIGHTNESS, LIGHT_DIAMETER,
    TITLE_BAR_HEIGHT,
};
use super::glyphs::{glyph_color, glyph_path};
use super::{drag_press, hairline};
use crate::keys::keymap::with_chord;
use crate::look::metrics::{
    LINE, RADIUS_SM, TITLE_BAR_PAD_LEFT, TITLE_BAR_PAD_RIGHT, TITLE_BUTTON, TITLE_BUTTON_GAP,
    TITLE_TEXT_GAP,
};
use crate::look::ui::{icon_button, tooltip};
use crate::look::{text, Icon, Look, TokenKey};
use crate::{CloseWindow, MinimizeWindow, OpenSettings, SplitRight, ZoomWindow};
use kimbo_config::look::GEIST;

/// The title's right inset: the width the buttons and the bar's right
/// padding take, so the title is cut with an ellipsis before it reaches
/// the buttons.
pub const TITLE_INSET: f32 = TITLE_BAR_PAD_RIGHT + 2.0 * TITLE_BUTTON + TITLE_BUTTON_GAP;
/// The title's left inset: [`TITLE_INSET`] plus the difference of the
/// bar's paddings, so the title is centred in the padded box (16 px left,
/// 12 px right), as the boards' `1fr auto 1fr` grid centres it: 2 px right
/// of the window's centre.
pub const TITLE_INSET_LEFT: f32 = TITLE_INSET + TITLE_BAR_PAD_LEFT - TITLE_BAR_PAD_RIGHT;
/// The app's name at the start of the title (a literal, not the bundle
/// name).
pub const TITLE_APP: &str = "kimbo";

/// Glyph fade on group hover (`transition: opacity 0.12s`).
pub const GLYPH_FADE: Duration = Duration::from_millis(120);
/// Single-light brighten on hover (`transition: filter 0.1s`).
pub const LIGHT_HOVER_FADE: Duration = Duration::from_millis(100);

/// A linear 0..1 transition that can be retargeted mid-flight without a jump.
/// Time comes from gpui's executor clock, which tests can advance.
#[derive(Clone, Copy, Debug)]
struct Fade {
    from: f32,
    to: f32,
    started: Option<Instant>,
    duration: Duration,
}

impl Fade {
    fn settled(value: f32, duration: Duration) -> Self {
        Self {
            from: value,
            to: value,
            started: None,
            duration,
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        match self.started {
            None => 1.0,
            Some(start) => {
                let elapsed = now.saturating_duration_since(start).as_secs_f32();
                (elapsed / self.duration.as_secs_f32()).clamp(0.0, 1.0)
            }
        }
    }

    fn value_at(&self, now: Instant) -> f32 {
        self.from + (self.to - self.from) * self.progress(now)
    }

    fn is_running(&self, now: Instant) -> bool {
        self.progress(now) < 1.0
    }

    fn retarget(&mut self, to: f32, now: Instant) {
        if self.to == to {
            return;
        }
        self.from = self.value_at(now);
        self.to = to;
        self.started = Some(now);
    }
}

fn light_index(light: TrafficLight) -> usize {
    match light {
        TrafficLight::Close => 0,
        TrafficLight::Minimize => 1,
        TrafficLight::Zoom => 2,
    }
}

fn light_id(light: TrafficLight) -> &'static str {
    match light {
        TrafficLight::Close => "traffic-light-close",
        TrafficLight::Minimize => "traffic-light-minimize",
        TrafficLight::Zoom => "traffic-light-zoom",
    }
}

/// Test lookup key for a light's glyph box (`VisualTestContext::debug_bounds`).
pub fn glyph_selector(light: TrafficLight) -> &'static str {
    match light {
        TrafficLight::Close => "glyph-close",
        TrafficLight::Minimize => "glyph-minimize",
        TrafficLight::Zoom => "glyph-zoom",
    }
}

/// The name VoiceOver reads. Kimbo's lights replace AppKit's own buttons
/// (hidden), so they must carry the names those buttons had.
fn light_label(light: TrafficLight) -> &'static str {
    match light {
        TrafficLight::Close => "Close",
        TrafficLight::Minimize => "Minimize",
        TrafficLight::Zoom => "Zoom",
    }
}

fn light_action(light: TrafficLight) -> Box<dyn Action> {
    match light {
        TrafficLight::Close => Box::new(CloseWindow),
        TrafficLight::Minimize => Box::new(MinimizeWindow),
        TrafficLight::Zoom => Box::new(ZoomWindow),
    }
}

pub struct TitleBar {
    /// The look the bar was last given (the window pushes every change).
    look: Look,
    /// The active tab's name, shown after `kimbo /`.
    title: SharedString,
    focused: bool,
    group_hovered: bool,
    hovered_light: Option<TrafficLight>,
    glyph_fade: Fade,
    light_fades: [Fade; 3],
}

impl TitleBar {
    pub fn new(look: &Look, focused: bool) -> Self {
        Self {
            look: look.clone(),
            title: SharedString::default(),
            focused,
            group_hovered: false,
            hovered_light: None,
            glyph_fade: Fade::settled(0.0, GLYPH_FADE),
            light_fades: [Fade::settled(0.0, LIGHT_HOVER_FADE); 3],
        }
    }

    /// Takes the bar and light colours from `look` (the window pushes
    /// every change of the shared look here).
    pub fn set_look(&mut self, look: &Look, cx: &mut Context<Self>) {
        self.look = look.clone();
        cx.notify();
    }

    /// Shows `name` (the active tab's name) after `kimbo /`.
    pub fn set_title(&mut self, name: SharedString, cx: &mut Context<Self>) {
        if self.store_title(name) {
            cx.notify();
        }
    }

    /// Stores the title without asking for a frame: the window calls this
    /// while it renders, just before the bar itself is rendered.
    pub(crate) fn store_title(&mut self, name: SharedString) -> bool {
        if self.title == name {
            return false;
        }
        self.title = name;
        true
    }

    pub fn title(&self) -> &SharedString {
        &self.title
    }

    /// Losing focus also drops the hover state. Minimizing hides the window
    /// with the pointer still on the yellow light and no mouse-leave event,
    /// so without this the light would come back brightened. gpui's own
    /// hover tracking still thinks the light is hovered, so a pointer that
    /// really stays on a light through a focus round trip brightens it
    /// again only after leaving and re-entering it.
    pub fn set_focused(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.focused = focused;
        if !focused {
            self.group_hovered = false;
            self.hovered_light = None;
        }
        self.retarget(cx);
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn hovered_light(&self) -> Option<TrafficLight> {
        self.hovered_light
    }

    /// Whether the pointer is over the light group (and the window
    /// focused): the lights take their macOS colours and show glyphs.
    /// Unfocused windows hide them.
    pub fn glyphs_visible(&self) -> bool {
        self.focused && self.group_hovered
    }

    /// Glyph opacity on the frame drawn now, mid-fade included.
    pub fn glyph_opacity(&self, cx: &App) -> f32 {
        self.glyph_fade.value_at(cx.background_executor().now())
    }

    /// Bar background: the look's `chrome` at the window opacity.
    pub fn background(&self) -> Rgba {
        bar_background(&self.look)
    }

    /// The colour `light` settles on in the current state.
    pub fn light_fill(&self, light: TrafficLight) -> Rgba {
        let base = self.light_base(light);
        if self.hovered_light == Some(light) {
            brighten(base, HOVER_BRIGHTNESS)
        } else {
            base
        }
    }

    /// The inner ring every light has in the current state.
    pub fn light_ring(&self) -> Option<Rgba> {
        light_ring(self.focused, self.glyphs_visible(), &self.look)
    }

    /// The colour `light` is drawn with now, mid-fade included.
    pub fn light_fill_now(&self, light: TrafficLight, cx: &App) -> Rgba {
        self.light_fill_at(light, cx.background_executor().now())
    }

    fn light_base(&self, light: TrafficLight) -> Rgba {
        light_color(light, self.focused, self.glyphs_visible(), &self.look)
    }

    fn light_fill_at(&self, light: TrafficLight, now: Instant) -> Rgba {
        let base = self.light_base(light);
        let t = self.light_fades[light_index(light)].value_at(now);
        mix(base, brighten(base, HOVER_BRIGHTNESS), t)
    }

    fn set_group_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.group_hovered = hovered;
        self.retarget(cx);
    }

    fn set_light_hovered(&mut self, light: TrafficLight, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered_light = Some(light);
        } else if self.hovered_light == Some(light) {
            self.hovered_light = None;
        }
        self.retarget(cx);
    }

    fn retarget(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let glyphs = if self.glyphs_visible() { 1.0 } else { 0.0 };
        self.glyph_fade.retarget(glyphs, now);
        for light in TrafficLight::ALL {
            let lit = if self.hovered_light == Some(light) {
                1.0
            } else {
                0.0
            };
            self.light_fades[light_index(light)].retarget(lit, now);
        }
        cx.notify();
    }

    /// Mouse-down on the bar outside the light group and the buttons (they
    /// stop the press). See [`drag_press`]: the first press moves the
    /// window, the second of a double-click runs the user's double-click
    /// setting.
    fn bar_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        if light_group_bounds().contains(&event.position) {
            return;
        }
        drag_press(event.click_count, window, cx);
    }
}

impl TitleBar {
    /// One traffic light with its `ring` (colour and width) and its glyph
    /// at `glyph_opacity`.
    fn light(
        &self,
        light: TrafficLight,
        ring: Option<(Rgba, f32)>,
        glyph_opacity: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let group = light_group_bounds();
        let bounds = light_bounds(light);
        div()
            .id(light_id(light))
            .role(Role::Button)
            .aria_label(light_label(light))
            .absolute()
            .left(bounds.origin.x - group.origin.x)
            .top(px(0.0))
            .size(px(LIGHT_DIAMETER))
            .rounded_full()
            .bg(self.light_fill_at(light, now))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_light_hovered(light, *hovered, cx)
            }))
            // Only the first click of a multi-click acts, so a
            // double-click on zoom zooms once instead of twice.
            .on_click(move |event: &ClickEvent, window, cx| {
                if event.click_count() == 1 {
                    window.dispatch_action(light_action(light), cx);
                }
            })
            // The ring is an absolute overlay, not a border on the
            // light: a gpui border is part of taffy layout and would
            // inset the glyph box below, shifting every glyph.
            .when_some(ring, |el, (colour, width)| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_full()
                        .border(px(width))
                        .border_color(colour),
                )
            })
            .child(
                div()
                    .debug_selector(|| glyph_selector(light).into())
                    .size_full()
                    .opacity(glyph_opacity)
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, (), window, _| match glyph_path(light, bounds) {
                                Ok(path) => window.paint_path(path, glyph_color()),
                                // The shapes are fixed, so this means a gpui
                                // path builder change. Say so instead of
                                // drawing a light with no glyph in silence.
                                Err(error) => {
                                    log::warn!("{light:?} glyph not drawn: {error:#}")
                                }
                            },
                        )
                        .size_full(),
                    ),
            )
    }

    /// `Kimbo / <name>`.
    fn title_text(&self, window: &Window) -> Stateful<Div> {
        let look = &self.look;
        // Each part at its shaped width (`text::exact_width`); the name can
        // still shrink and truncate in a narrow window.
        let app_width = text::shaped_width(window, TITLE_APP, GEIST, 13.0, FontWeight::SEMIBOLD);
        let slash_width = text::shaped_width(window, "/", GEIST, 13.0, FontWeight::NORMAL);
        let name_width = text::shaped_width(window, &self.title, GEIST, 13.0, FontWeight::NORMAL);
        let name_width = text::whole_width(window, name_width);
        div()
            .id("title")
            .debug_selector(|| "title".into())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(TITLE_TEXT_GAP))
            .max_w_full()
            .overflow_hidden()
            .child(text::exact_width(
                text::desc(div())
                    .whitespace_nowrap()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.color(TokenKey::Fg))
                    .child(TITLE_APP),
                app_width,
            ))
            .child(text::exact_width(
                text::desc(div())
                    .whitespace_nowrap()
                    .text_color(look.color(TokenKey::Fg3))
                    .child("/"),
                slash_width,
            ))
            .child(
                div().flex_shrink_1().min_w_0().w(name_width).child(
                    text::desc(div())
                        .w_full()
                        .truncate()
                        .text_color(look.color(TokenKey::Fg2))
                        .child(self.title.clone()),
                ),
            )
    }
}

impl Render for TitleBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = cx.background_executor().now();
        if self.glyph_fade.is_running(now) || self.light_fades.iter().any(|f| f.is_running(now)) {
            window.request_animation_frame();
        }
        let group = light_group_bounds();
        let glyph_opacity = self.glyph_fade.value_at(now);
        // The 1 px `line-strong` ring of the grey lights; the 0.5 px macOS
        // rim of the coloured ones.
        let ring = self.light_ring().map(|colour| {
            let width = if self.glyphs_visible() { 0.5 } else { LINE };
            (colour, width)
        });

        let lights = TrafficLight::ALL.map(|light| self.light(light, ring, glyph_opacity, now, cx));

        let look = &self.look;
        let button = |id: &'static str, glyph: Icon, label: &'static str| {
            icon_button(look, id, glyph, TITLE_BUTTON, RADIUS_SM, label)
                .debug_selector(move || id.into())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        // Split pane splits the focused pane right (View > Split Right).
        let split = button("split-pane", Icon::Split, "Split pane")
            .tooltip(|_, cx| tooltip(with_chord(cx, "Split pane", &SplitRight).into(), cx))
            .on_click(|_, window, cx| window.dispatch_action(SplitRight.boxed_clone(), cx));
        // Settings (Kimbo > Settings…, ⌘,): shows or hides the dialog.
        let settings = button("settings", Icon::Settings, "Settings")
            .tooltip(|_, cx| tooltip(with_chord(cx, "Settings", &OpenSettings).into(), cx))
            .on_click(|_, window, cx| window.dispatch_action(OpenSettings.boxed_clone(), cx));

        div()
            .id("title-bar-rows")
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("title-bar")
                    .relative()
                    .w_full()
                    .h(px(TITLE_BAR_HEIGHT))
                    .bg(self.background())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.bar_mouse_down(event, window, cx)
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(TITLE_INSET_LEFT))
                            .right(px(TITLE_INSET))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(self.title_text(window)),
                    )
                    .child(
                        div()
                            .id("traffic-lights")
                            .absolute()
                            .left(group.origin.x)
                            .top(group.origin.y)
                            .w(group.size.width)
                            .h(group.size.height)
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                this.set_group_hovered(*hovered, cx)
                            }))
                            .children(lights),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(px(TITLE_BAR_PAD_RIGHT))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(TITLE_BUTTON_GAP))
                            .child(split)
                            .child(settings),
                    ),
            )
            .child(hairline(look))
    }
}
