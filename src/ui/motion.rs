//! The kit's motion: values that ease from one state to the next across
//! frames, and the one rule for when they may move.
//!
//! Motion runs only where it is seen. With reduced motion
//! (macOS's setting through gpui, or Kimbo's own), in a window that is not
//! in front or not shown, and on a component's first frame, every change
//! is instant and no frame is asked for. Time comes from gpui's executor
//! clock, which tests advance.
//!
//! Motion never holds input: a value in flight only changes how a
//! component is drawn, never whether it takes a click or a key.
//!
//! A component keeps its values in a [`MotionState`]: a view holds one as
//! a field, a stateless component asks the window for one keyed by its
//! element id ([`state`]). Each frame it calls [`MotionState::frame`],
//! asks each value for where it is ([`Frame::value`]) and ends with
//! [`Frame::finish`], which asks for the next frame while anything moves.

use std::time::{Duration, Instant};

use gpui::{point, px, App, BoxShadow, ElementId, Entity, Hsla, Rgba, Window};

use super::tokens::{Spec, FOCUS_RING_ALPHA, FOCUS_RING_WIDTH};

/// Kimbo's own reduced motion switch, on top of macOS's: tests set it to
/// skip animations.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReduceMotion(pub bool);

impl gpui::Global for ReduceMotion {}

/// Kimbo's own switch ([`ReduceMotion`]) is on, whatever macOS says.
pub fn forced(cx: &App) -> bool {
    cx.try_global::<ReduceMotion>().is_some_and(|r| r.0)
}

/// Reduced motion is on: macOS's setting (gpui's) or Kimbo's own.
pub fn reduced(cx: &App) -> bool {
    cx.reduce_motion() || forced(cx)
}

/// Motion may run in `window` now.
pub fn live(window: &Window, cx: &App) -> bool {
    !reduced(cx) && window.is_window_active() && window.is_visible()
}

/// A value on its way from one number to another, retargeted mid-way
/// without a jump.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Option<Instant>,
    spec: Spec,
}

impl Tween {
    /// At rest at `value`.
    pub fn at(value: f32, spec: Spec) -> Self {
        Tween {
            from: value,
            to: value,
            start: None,
            spec,
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        match self.start {
            None => 1.0,
            Some(start) => {
                let total = self.spec.duration.as_secs_f32();
                if total <= 0.0 {
                    return 1.0;
                }
                let elapsed = now.saturating_duration_since(start).as_secs_f32();
                (elapsed / total).clamp(0.0, 1.0)
            }
        }
    }

    /// Where it is at `now`.
    pub fn value(&self, now: Instant) -> f32 {
        self.from + (self.to - self.from) * self.spec.curve.apply(self.progress(now))
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    /// Still on its way at `now`.
    pub fn running(&self, now: Instant) -> bool {
        self.start.is_some() && self.progress(now) < 1.0
    }

    /// At rest at `value` now.
    pub fn snap(&mut self, value: f32) {
        self.from = value;
        self.to = value;
        self.start = None;
    }

    /// On its way to `to` from where it is at `now`; at `to` at once
    /// without `animate`. The same target again changes nothing.
    pub fn retarget(&mut self, to: f32, now: Instant, animate: bool) {
        if !animate {
            self.snap(to);
        } else if to != self.to {
            self.from = self.value(now);
            self.to = to;
            self.start = Some(now);
        }
    }

    /// Takes `spec` for its next move (a leaving overlay moves quicker
    /// than it came).
    pub fn set_spec(&mut self, spec: Spec) {
        self.spec = spec;
    }
}

/// The animated values of one component, and its pointer state, kept from
/// frame to frame.
#[derive(Default)]
pub struct MotionState {
    tweens: Vec<((&'static str, usize), Tween)>,
    /// It has been drawn before: from the second frame on, changes move.
    drawn: bool,
    /// The pointer is over it.
    pub hovered: bool,
    /// The primary button went down on it and is not up yet.
    pub pressed: bool,
}

impl MotionState {
    pub fn new() -> Self {
        Self::default()
    }

    /// This frame of the component, in `window` at the executor's now.
    pub fn frame<'a>(&'a mut self, window: &Window, cx: &App) -> Frame<'a> {
        let now = cx.background_executor().now();
        let animate = self.drawn && live(window, cx);
        self.drawn = true;
        Frame {
            state: self,
            now,
            animate,
            running: false,
        }
    }

    /// [`Self::frame`] for an overlay that enters: its values that start
    /// elsewhere ([`Frame::value_from`]) move on its first frame too.
    pub fn frame_entering<'a>(&'a mut self, window: &Window, cx: &App) -> Frame<'a> {
        let now = cx.background_executor().now();
        self.drawn = true;
        Frame {
            state: self,
            now,
            animate: live(window, cx),
            running: false,
        }
    }

    /// [`Self::frame`] with the clock and the rule given (unit tests);
    /// `entering` as [`Self::frame_entering`].
    pub fn frame_at(&mut self, now: Instant, live: bool, entering: bool) -> Frame<'_> {
        let animate = (self.drawn || entering) && live;
        self.drawn = true;
        Frame {
            state: self,
            now,
            animate,
            running: false,
        }
    }

    /// Forgets that it was drawn: the next frame is instant again (an
    /// overlay that closed and opens anew).
    pub fn reset(&mut self) {
        self.tweens.clear();
        self.drawn = false;
    }

    fn tween(&mut self, key: (&'static str, usize), start: f32, spec: Spec) -> &mut Tween {
        let ix = match self.tweens.iter().position(|(k, _)| *k == key) {
            Some(ix) => ix,
            None => {
                self.tweens.push((key, Tween::at(start, spec)));
                self.tweens.len() - 1
            }
        };
        &mut self.tweens[ix].1
    }
}

/// One frame's look at a [`MotionState`].
pub struct Frame<'a> {
    state: &'a mut MotionState,
    now: Instant,
    animate: bool,
    running: bool,
}

impl Frame<'_> {
    /// Value `key` heading for `target` the way `spec` says; it starts at
    /// `target` the first time it is asked for.
    pub fn value(&mut self, key: &'static str, target: f32, spec: Spec) -> f32 {
        self.value_from(key, target, target, spec)
    }

    /// [`Self::value`] that starts at `start` the first time (an overlay
    /// entering from 0): it moves on its first frame too, if motion may
    /// run.
    pub fn value_from(&mut self, key: &'static str, start: f32, target: f32, spec: Spec) -> f32 {
        self.indexed_from(key, 0, start, target, spec)
    }

    /// [`Self::value`] for the `ix`th of a run of like values (one per
    /// option of a list).
    pub fn indexed(&mut self, key: &'static str, ix: usize, target: f32, spec: Spec) -> f32 {
        self.indexed_from(key, ix, target, target, spec)
    }

    fn indexed_from(
        &mut self,
        key: &'static str,
        ix: usize,
        start: f32,
        target: f32,
        spec: Spec,
    ) -> f32 {
        let now = self.now;
        let animate = self.animate;
        let tween = self.state.tween((key, ix), start, spec);
        tween.set_spec(spec);
        tween.retarget(target, now, animate);
        self.running |= tween.running(now);
        tween.value(now)
    }

    /// 1.0 for `on`, 0.0 for off, eased: a state's weight in a blend.
    pub fn toggle(&mut self, key: &'static str, on: bool, spec: Spec) -> f32 {
        self.value(key, if on { 1.0 } else { 0.0 }, spec)
    }

    pub fn animates(&self) -> bool {
        self.animate
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// Asks `window` for another frame while something moves, and says
    /// whether it did.
    pub fn finish(self, window: &Window) -> bool {
        if self.running {
            window.request_animation_frame();
        }
        self.running
    }
}

/// The [`MotionState`] of the stateless component `id`, kept by the window
/// while the component is drawn in consecutive frames. Its changes redraw
/// the view it sits in.
pub fn state(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Entity<MotionState> {
    let id: ElementId = id.into();
    window.use_keyed_state(
        ElementId::Name(format!("kimbo-motion:{id}").into()),
        cx,
        |_, _| MotionState::new(),
    )
}

/// `a` blended toward `b` by `t` (0: `a`, 1: `b`), in straight RGBA.
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Rgba {
        r: lerp(a.r, b.r),
        g: lerp(a.g, b.g),
        b: lerp(a.b, b.b),
        a: lerp(a.a, b.a),
    }
    .into()
}

/// `c` with its alpha multiplied by `by`.
pub fn fade(mut c: Hsla, by: f32) -> Hsla {
    c.a *= by.clamp(0.0, 1.0);
    c
}

/// The keyboard focus ring in `accent`, `amount` (0 to 1) of the way in:
/// it grows out from the edge and fades in together.
pub fn focus_ring(accent: Hsla, amount: f32) -> Option<BoxShadow> {
    if amount <= 0.001 {
        return None;
    }
    Some(BoxShadow {
        color: fade(accent, FOCUS_RING_ALPHA * amount),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(FOCUS_RING_WIDTH * amount),
        inset: false,
    })
}

/// How long a [`Spec`] lasts, for timers that remove what played out.
pub fn duration(spec: Spec) -> Duration {
    spec.duration
}

#[cfg(test)]
mod tests {
    use super::super::tokens::{COLOUR, SLIDE};
    use super::*;

    #[test]
    fn first_frame_is_instant_then_changes_move() {
        let t0 = Instant::now();
        let mut s = MotionState::new();
        let mut f = s.frame_at(t0, true, false);
        assert_eq!(f.value("x", 10.0, SLIDE), 10.0);
        assert!(!f.running());
        // Second frame: a new target eases from where it was.
        let mut f = s.frame_at(t0, true, false);
        assert_eq!(f.value("x", 20.0, SLIDE), 10.0);
        assert!(f.running());
        let half = t0 + SLIDE.duration / 2;
        let mut f = s.frame_at(half, true, false);
        let mid = f.value("x", 20.0, SLIDE);
        assert!(mid > 15.0 && mid < 20.0, "the spring leads: {mid}");
        let end = t0 + SLIDE.duration;
        let mut f = s.frame_at(end, true, false);
        assert_eq!(f.value("x", 20.0, SLIDE), 20.0);
        assert!(!f.running());
    }

    #[test]
    fn without_live_motion_every_change_is_instant() {
        let t0 = Instant::now();
        let mut s = MotionState::new();
        s.frame_at(t0, false, false).value("x", 0.0, COLOUR);
        let mut f = s.frame_at(t0, false, false);
        assert_eq!(f.value("x", 1.0, COLOUR), 1.0);
        assert!(!f.running());
    }

    #[test]
    fn retarget_mid_way_has_no_jump() {
        let t0 = Instant::now();
        let mut t = Tween::at(0.0, SLIDE);
        t.retarget(100.0, t0, true);
        let mid = t0 + Duration::from_millis(50);
        let at = t.value(mid);
        t.retarget(0.0, mid, true);
        assert_eq!(t.value(mid), at, "turning back starts where it was");
        assert!(t.running(mid));
    }

    #[test]
    fn value_from_enters_on_its_first_frame() {
        let t0 = Instant::now();
        let mut s = MotionState::new();
        // A plain first frame is instant.
        assert_eq!(
            s.frame_at(t0, true, false)
                .value_from("o", 0.0, 1.0, COLOUR),
            1.0
        );
        s.reset();
        // An entering one starts at its start and moves.
        let mut f = s.frame_at(t0, true, true);
        assert_eq!(f.value_from("o", 0.0, 1.0, COLOUR), 0.0);
        assert!(f.running());
        s.reset();
        // Not live: instant even when entering.
        assert_eq!(
            s.frame_at(t0, false, true)
                .value_from("o", 0.0, 1.0, COLOUR),
            1.0
        );
    }

    #[test]
    fn mix_blends_in_rgba() {
        let a: Hsla = Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        }
        .into();
        let b: Hsla = Rgba {
            r: 1.0,
            g: 0.5,
            b: 0.0,
            a: 1.0,
        }
        .into();
        let m = Rgba::from(mix(a, b, 0.5));
        assert!(
            (m.r - 0.5).abs() < 0.01 && (m.g - 0.25).abs() < 0.01,
            "{m:?}"
        );
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert!(focus_ring(b, 0.0).is_none());
        let ring = focus_ring(b, 1.0).unwrap();
        assert_eq!(ring.spread_radius, px(FOCUS_RING_WIDTH));
    }
}
