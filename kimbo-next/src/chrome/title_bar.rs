//! The self-drawn 36 px title bar: three traffic lights, drag, double-click,
//! hover and focus state. Parity source: `src-ui/style.css` (`#title-bar`,
//! `.tl-btn`) and `src-ui/title-bar.ts` in the Tauri app.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    canvas, div, px, rgba, Action, App, ClickEvent, Context, MouseButton, MouseDownEvent, Rgba,
    Role, Window,
};
use kimbo_config::JsonResolvedTheme;

use super::colors::{bar_background, brighten, light_color, mix, theme_foreground};
use super::geometry::{
    light_bounds, light_group_bounds, TrafficLight, HOVER_BRIGHTNESS, LIGHT_DIAMETER,
    TITLE_BAR_HEIGHT,
};
use super::glyphs::{glyph_color, glyph_path};
use crate::controls::{perform, WindowControl};
use crate::{CloseWindow, MinimizeWindow, ZoomWindow};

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
    theme: JsonResolvedTheme,
    theme_fg: Rgba,
    opacity: f32,
    focused: bool,
    group_hovered: bool,
    hovered_light: Option<TrafficLight>,
    glyph_fade: Fade,
    light_fades: [Fade; 3],
}

impl TitleBar {
    pub fn new(theme: JsonResolvedTheme, opacity: f32, focused: bool) -> Self {
        Self {
            theme_fg: theme_foreground(&theme),
            theme,
            opacity,
            focused,
            group_hovered: false,
            hovered_light: None,
            glyph_fade: Fade::settled(0.0, GLYPH_FADE),
            light_fades: [Fade::settled(0.0, LIGHT_HOVER_FADE); 3],
        }
    }

    pub fn set_theme(&mut self, theme: JsonResolvedTheme, cx: &mut Context<Self>) {
        self.theme_fg = theme_foreground(&theme);
        self.theme = theme;
        cx.notify();
    }

    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.opacity = opacity;
        cx.notify();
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

    pub fn theme(&self) -> &JsonResolvedTheme {
        &self.theme
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn hovered_light(&self) -> Option<TrafficLight> {
        self.hovered_light
    }

    /// Whether glyphs are shown (or fading in): pointer over the light group
    /// and the window focused. Unfocused windows hide them, as in the Tauri
    /// app.
    pub fn glyphs_visible(&self) -> bool {
        self.focused && self.group_hovered
    }

    /// Glyph opacity on the frame drawn now, mid-fade included.
    pub fn glyph_opacity(&self, cx: &App) -> f32 {
        self.glyph_fade.value_at(cx.background_executor().now())
    }

    /// Bar background: the theme's title bar colour at the window opacity.
    pub fn background(&self) -> Rgba {
        bar_background(&self.theme, self.opacity)
    }

    /// The colour `light` settles on in the current state.
    pub fn light_fill(&self, light: TrafficLight) -> Rgba {
        let base = light_color(light, self.focused, self.theme_fg);
        if self.hovered_light == Some(light) {
            brighten(base, HOVER_BRIGHTNESS)
        } else {
            base
        }
    }

    /// The colour `light` is drawn with now, mid-fade included.
    pub fn light_fill_now(&self, light: TrafficLight, cx: &App) -> Rgba {
        self.light_fill_at(light, cx.background_executor().now())
    }

    fn light_fill_at(&self, light: TrafficLight, now: Instant) -> Rgba {
        let base = light_color(light, self.focused, self.theme_fg);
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

    /// Mouse-down on the bar outside the light group.
    ///
    /// Drag versus double-click: the first press (`click_count == 1`) starts
    /// a native window move. AppKit's drag loop returns at once when the
    /// mouse does not move, so a click still registers. The second press of
    /// a double-click (`click_count == 2`) runs the user's title bar
    /// double-click setting and does not start another move, which is what
    /// a native title bar does and what Tauri's drag region did
    /// (`detail === 2` toggles, otherwise `startDragging`). Later presses of
    /// a triple-click do nothing.
    fn bar_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        if light_group_bounds().contains(&event.position) {
            return;
        }
        match event.click_count {
            1 => perform(WindowControl::StartMove, window, cx),
            2 => perform(WindowControl::TitlebarDoubleClick, window, cx),
            _ => {}
        }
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

        let lights = TrafficLight::ALL.map(|light| {
            let bounds = light_bounds(light);
            let focused = self.focused;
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
                // The focused rim (CSS `box-shadow: inset 0 0 0 0.5px
                // rgba(0, 0, 0, 0.2)`) is an absolute overlay, not a border
                // on the light: a gpui border is part of taffy layout and
                // would inset the glyph box below, shifting every glyph.
                .when(focused, |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_full()
                            .border(px(0.5))
                            .border_color(rgba(0x00000033)),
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
        });

        div()
            .id("title-bar")
            .relative()
            .flex_none()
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
    }
}
