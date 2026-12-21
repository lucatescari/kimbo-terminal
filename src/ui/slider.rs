//! The slider: a 160 x 4 track (`accent` up to the value, `active` after
//! it), a 16 px `surface` knob with a 1.5 px `accent` ring, and the value
//! in `mono` 12 `fg-2`, 36 wide, right aligned, 12 to the right.
//!
//! Press on the track or the knob (primary button) jumps there and drags;
//! `Changed` while the value moves, `Committed` on release. Left and Right
//! move one step (`Changed` and `Committed` each).

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    actions, canvas, div, px, App, Bounds, Context, Div, EventEmitter, FocusHandle, Focusable,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Render, Role,
    SharedString, Window,
};
use kimbo_config::look::GEIST_MONO;

use super::motion::{self, MotionState};
use super::{context, swallow_mouse, tab_moves, tokens, Probe};
use crate::look::metrics::{
    RADIUS_PILL, SLIDER_GAP, SLIDER_KNOB, SLIDER_KNOB_RING, SLIDER_TRACK, SLIDER_VALUE_WIDTH,
    SLIDER_WIDTH,
};
use crate::look::{current, Look, TokenKey};

pub const SLIDER_CONTEXT: &str = "Slider";

actions!(
    slider,
    [
        /// One step down (left).
        StepDown,
        /// One step up (right).
        StepUp,
    ]
);

pub(super) fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("left", StepDown, Some(SLIDER_CONTEXT)),
        KeyBinding::new("right", StepUp, Some(SLIDER_CONTEXT)),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SliderEvent {
    /// While dragging, and per key.
    Changed(f64),
    /// On release, and per key.
    Committed(f64),
}

/// A slider. Debug selectors `slider:<aria label>` and
/// `slider-track:<aria label>`.
pub struct Slider {
    focus: FocusHandle,
    aria_label: SharedString,
    min: f64,
    max: f64,
    step: f64,
    value: f64,
    format: fn(f64) -> String,
    /// The value when the drag began, while dragging.
    drag_from: Option<f64>,
    /// Where the track was last drawn, in window coordinates.
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The thumb's growth on hover and drag, the fill and the focus ring.
    motion: MotionState,
}

impl EventEmitter<SliderEvent> for Slider {}

impl Focusable for Slider {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Slider {
    pub fn new(
        aria_label: impl Into<SharedString>,
        min: f64,
        max: f64,
        step: f64,
        value: f64,
        format: fn(f64) -> String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut s = Slider {
            focus: cx.focus_handle().tab_stop(true),
            aria_label: aria_label.into(),
            min,
            max,
            step,
            value: min,
            format,
            drag_from: None,
            track: Rc::new(Cell::new(None)),
            motion: MotionState::new(),
        };
        s.value = s.snap(value);
        s
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    /// A drag is running.
    pub fn dragging(&self) -> bool {
        self.drag_from.is_some()
    }

    /// Ends a running drag without `Committed`, showing `value` (no
    /// event). No effect without a drag.
    pub fn cancel_drag(&mut self, value: f64, cx: &mut Context<Self>) {
        if self.drag_from.take().is_some() {
            self.set_value(value, cx);
        }
    }

    /// The value text it shows.
    pub fn shown(&self) -> String {
        (self.format)(self.value)
    }

    /// Shows `value` (no event).
    pub fn set_value(&mut self, value: f64, cx: &mut Context<Self>) {
        self.value = self.snap(value);
        cx.notify();
    }

    /// `v` clamped to the range and snapped to the step from `min`.
    fn snap(&self, v: f64) -> f64 {
        if !v.is_finite() {
            return self.min;
        }
        let v = v.clamp(self.min, self.max);
        if self.step <= 0.0 {
            return v;
        }
        let snapped = self.min + ((v - self.min) / self.step).round() * self.step;
        // Drop float noise (0.1 + 0.2) so values compare and save cleanly.
        let snapped = (snapped * 1e9).round() / 1e9;
        snapped.clamp(self.min, self.max)
    }

    fn fraction(&self) -> f32 {
        if self.max <= self.min {
            return 0.0;
        }
        ((self.value - self.min) / (self.max - self.min)) as f32
    }

    /// Moves to the value under window x `x`; `Changed` if it moved.
    fn move_to_x(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(track) = self.track.get() else {
            return;
        };
        let width = f32::from(track.size.width);
        if width <= 0.0 {
            return;
        }
        let frac = (f32::from(x - track.left()) / width).clamp(0.0, 1.0) as f64;
        let v = self.snap(self.min + frac * (self.max - self.min));
        if v != self.value {
            self.value = v;
            cx.emit(SliderEvent::Changed(v));
            cx.notify();
        }
    }

    fn start_drag(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        // The knob sits on the track: one press reaches both.
        if self.drag_from.is_some() {
            return;
        }
        self.drag_from = Some(self.value);
        self.move_to_x(event.position.x, cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(from) = self.drag_from.take() {
            if from != self.value {
                cx.emit(SliderEvent::Committed(self.value));
            }
            cx.notify();
        }
    }

    fn step_by(&mut self, steps: f64, cx: &mut Context<Self>) {
        let v = self.snap(self.value + steps * self.step);
        if v != self.value {
            self.value = v;
            cx.emit(SliderEvent::Changed(v));
            cx.emit(SliderEvent::Committed(v));
            cx.notify();
        }
    }
}

/// The thumb's size: at rest, hovered, or dragged.
pub fn slider_knob(hovered: bool, dragging: bool) -> f32 {
    if dragging {
        tokens::SLIDER_KNOB_DRAG
    } else if hovered {
        tokens::SLIDER_KNOB_HOVER
    } else {
        SLIDER_KNOB
    }
}

impl Slider {
    /// The thumb at `filled` along the track, `size` across, `ring` of the
    /// way into its focus ring.
    fn knob(&self, filled: f32, size: f32, ring: f32, look: &Look, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .top(px((SLIDER_KNOB - size) / 2.0))
            .left(px(filled - size / 2.0))
            .size(px(size))
            .rounded(px(RADIUS_PILL))
            .bg(look.color(TokenKey::Surface))
            .border(px(SLIDER_KNOB_RING))
            .border_color(look.color(TokenKey::Accent))
            .shadow(
                motion::focus_ring(look.color(TokenKey::Accent), ring)
                    .into_iter()
                    .chain([super::raised_shadow(look)])
                    .collect(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| this.start_drag(e, cx)),
            )
    }

    /// Measures the track and follows the window-wide drag: moves and the
    /// release anywhere, in the capture phase so no widget under the
    /// pointer keeps them, and kept from everything else while a drag runs.
    fn drag_canvas(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let cell = self.track.clone();
        let entity = cx.entity();
        canvas(
            move |bounds, _, _| cell.set(Some(bounds)),
            move |_, _, window, _| {
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if !phase.capture() || e.read(cx).drag_from.is_none() {
                        return;
                    }
                    if ev.pressed_button != Some(MouseButton::Left) {
                        e.update(cx, |s, cx| s.end_drag(cx));
                    } else {
                        e.update(cx, |s, cx| s.move_to_x(ev.position.x, cx));
                    }
                    cx.stop_propagation();
                });
                let e = entity;
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if !phase.capture()
                        || ev.button != MouseButton::Left
                        || e.read(cx).drag_from.is_none()
                    {
                        return;
                    }
                    e.update(cx, |s, cx| {
                        s.move_to_x(ev.position.x, cx);
                        s.end_drag(cx);
                    });
                    cx.stop_propagation();
                });
            },
        )
        .absolute()
        .size_full()
    }
}

impl Render for Slider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = current(cx).clone();
        let ring_on = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let dragging = self.drag_from.is_some();
        let target = SLIDER_WIDTH * self.fraction();
        let (filled, knob_size, ring) = {
            let hovered = self.motion.hovered;
            let mut f = self.motion.frame(window, cx);
            // The pointer drags the thumb 1:1; keys and clicks glide.
            let filled = if dragging {
                f.value(
                    "x",
                    target,
                    tokens::Spec {
                        duration: std::time::Duration::ZERO,
                        curve: tokens::Curve::Linear,
                    },
                )
            } else {
                f.value("x", target, tokens::GROW)
            };
            let size = f.value("size", slider_knob(hovered, dragging), tokens::GROW);
            let ring = f.toggle("ring", ring_on, tokens::FOCUS);
            f.finish(window);
            (filled, size, ring)
        };
        let label = self.aria_label.clone();
        let track_label = self.aria_label.clone();
        let track = div()
            .id("slider-track")
            .debug_selector({
                let track_label = track_label.clone();
                move || format!("slider-track:{track_label}")
            })
            .probe(format!("slider-track:{track_label}"))
            .relative()
            .flex_none()
            .w(px(SLIDER_WIDTH))
            .h(px(SLIDER_KNOB))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| this.start_drag(e, cx)),
            )
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.motion.hovered = *hovered;
                cx.notify();
            }))
            .child(self.drag_canvas(cx))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px((SLIDER_KNOB - SLIDER_TRACK) / 2.0))
                    .w(px(SLIDER_WIDTH))
                    .h(px(SLIDER_TRACK))
                    .rounded(px(RADIUS_PILL))
                    .bg(look.color(TokenKey::Active))
                    .child(
                        div()
                            .h_full()
                            .w(px(filled))
                            .rounded(px(RADIUS_PILL))
                            .bg(look.color(TokenKey::Accent)),
                    ),
            )
            .child(self.knob(filled, knob_size, ring, &look, cx));
        let track = super::cursor::set(
            track,
            super::cursor::control(false),
            format!("slider-track:{track_label}"),
            window,
        );
        let shown = (self.format)(self.value);
        let row = div()
            .id("slider")
            .debug_selector(move || format!("slider:{label}"))
            .role(Role::Slider)
            .aria_label(self.aria_label.clone())
            .aria_numeric_value(self.value)
            .aria_min_numeric_value(self.min)
            .aria_max_numeric_value(self.max)
            .aria_numeric_value_step(self.step)
            .aria_value(shown.clone())
            .track_focus(&self.focus)
            .key_context(context(SLIDER_CONTEXT))
            .on_action(cx.listener(|this, _: &StepDown, _, cx| this.step_by(-1.0, cx)))
            .on_action(cx.listener(|this, _: &StepUp, _, cx| this.step_by(1.0, cx)))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(SLIDER_GAP))
            .child(track)
            .child(
                div()
                    .flex_none()
                    .w(px(SLIDER_VALUE_WIDTH))
                    .flex()
                    .justify_end()
                    .font_family(GEIST_MONO)
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(look.color(TokenKey::Fg2))
                    .whitespace_nowrap()
                    .child(shown),
            );
        swallow_mouse(div().flex_none()).child(tab_moves(row))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{bounds, click_at, init};
    use super::*;
    use gpui::{point, Entity, Modifiers, TestAppContext};

    struct Host {
        slider: Entity<Slider>,
        events: Vec<SliderEvent>,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            // A second widget below the slider: a release over it must
            // still end the drag.
            div()
                .size_full()
                .p(px(40.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(self.slider.clone())
                .child(super::super::switch("below", false, false, "Below").on_toggle(|_, _, _| {}))
        }
    }

    fn host(cx: &mut TestAppContext) -> (Entity<Host>, &mut gpui::VisualTestContext) {
        init(cx);
        cx.add_window_view(|_, cx| {
            let slider = cx.new(|cx| Slider::new("Opacity", 0.0, 100.0, 1.0, 100.0, percent, cx));
            cx.subscribe(&slider, |h: &mut Host, _, e: &SliderEvent, _| {
                h.events.push(*e)
            })
            .detach();
            Host {
                slider,
                events: Vec::new(),
            }
        })
    }

    /// T7 review: a release over another widget (which keeps its mouse
    /// events from what is beneath) still ends the drag and commits.
    #[gpui::test]
    fn release_over_another_widget_commits(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        let track = bounds(vcx, "slider-track:Opacity");
        let below = bounds(vcx, "switch:Below");
        let y = track.center().y;
        let middle = point(track.left() + track.size.width / 2.0, y);
        vcx.simulate_mouse_down(middle, MouseButton::Left, Modifiers::none());
        let over = below.center();
        vcx.simulate_mouse_move(over, Some(MouseButton::Left), Modifiers::none());
        vcx.simulate_mouse_up(over, MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();
        let events = host.read_with(vcx, |h, _| h.events.clone());
        let s = host.read_with(vcx, |h, _| h.slider.clone());
        let value = s.read_with(vcx, |s, _| s.value());
        assert_ne!(value, 50.0, "the pointer moved the value");
        assert_eq!(
            events.last(),
            Some(&SliderEvent::Committed(value)),
            "{events:?}"
        );
        assert!(
            s.read_with(vcx, |s, _| s.drag_from.is_none()),
            "the drag ended"
        );
    }

    /// T7 review: a press on the knob (which sits on the track) starts one
    /// drag, so a press that moves the value commits on release.
    #[gpui::test]
    fn press_on_the_knob_commits(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        let track = bounds(vcx, "slider-track:Opacity");
        let at = point(track.right() - px(4.0), track.center().y);
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();
        let events = host.read_with(vcx, |h, _| h.events.clone());
        assert_eq!(
            events,
            [SliderEvent::Changed(98.0), SliderEvent::Committed(98.0)]
        );
    }

    fn percent(v: f64) -> String {
        format!("{v}%")
    }

    #[gpui::test]
    fn slider_drags_clicks_and_steps(cx: &mut TestAppContext) {
        init(cx);
        let (host, vcx) = cx.add_window_view(|_, cx| {
            let slider = cx.new(|cx| Slider::new("Opacity", 0.0, 100.0, 1.0, 100.0, percent, cx));
            cx.subscribe(&slider, |h: &mut Host, _, e: &SliderEvent, _| {
                h.events.push(*e)
            })
            .detach();
            Host {
                slider,
                events: Vec::new(),
            }
        });
        let track = bounds(vcx, "slider-track:Opacity");
        assert_eq!(track.size.width, px(SLIDER_WIDTH));
        let y = track.center().y;
        let knob = point(track.right(), y);
        let middle = point(track.left() + track.size.width / 2.0, y);

        vcx.simulate_mouse_down(knob, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_move(
            point(track.left() + px(120.0), y),
            Some(MouseButton::Left),
            Modifiers::none(),
        );
        vcx.simulate_mouse_move(middle, Some(MouseButton::Left), Modifiers::none());
        let during = host.read_with(vcx, |h, _| h.events.clone());
        assert_eq!(
            during,
            [SliderEvent::Changed(75.0), SliderEvent::Changed(50.0)]
        );
        vcx.simulate_mouse_up(middle, MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();
        let events = host.read_with(vcx, |h, _| h.events.clone());
        assert_eq!(events.last(), Some(&SliderEvent::Committed(50.0)));
        assert_eq!(events.len(), 3);

        vcx.simulate_keystrokes("left");
        let events = host.read_with(vcx, |h, _| h.events.clone());
        assert_eq!(
            events[3..],
            [SliderEvent::Changed(49.0), SliderEvent::Committed(49.0)]
        );

        click_at(vcx, point(track.left(), y));
        let events = host.read_with(vcx, |h, _| h.events.clone());
        assert_eq!(
            events[5..],
            [SliderEvent::Changed(0.0), SliderEvent::Committed(0.0)]
        );
        let s = host.read_with(vcx, |h, _| h.slider.clone());
        assert_eq!(s.read_with(vcx, |s, _| s.value()), 0.0);
    }
}
