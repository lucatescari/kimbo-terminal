//! Today's mascot animations (`src-ui/kimbo.css`), keyframe by keyframe:
//! the body's per-mood loop, the overlay glyphs' float paths and the
//! bubble's pop. Pure functions of time; [`super::view`] draws them.
//!
//! CSS eases each keyframe segment with the animation's timing function,
//! and a property missing from a keyframe is interpolated between the
//! keyframes that name it. Transform lists of different lengths are padded
//! with identity functions, so each component (translate, scale, rotate)
//! moves on its own. All of that is reproduced here.

use std::time::Duration;

use super::Mood;

/// A CSS `cubic-bezier` timing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ease(pub f32, pub f32, pub f32, pub f32);

impl Ease {
    pub const LINEAR: Ease = Ease(0.0, 0.0, 1.0, 1.0);
    /// CSS `ease`.
    pub const EASE: Ease = Ease(0.25, 0.1, 0.25, 1.0);
    pub const IN: Ease = Ease(0.42, 0.0, 1.0, 1.0);
    pub const OUT: Ease = Ease(0.0, 0.0, 0.58, 1.0);
    pub const IN_OUT: Ease = Ease(0.42, 0.0, 0.58, 1.0);

    /// The eased progress at `x` (0 to 1).
    pub fn at(self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if self == Ease::LINEAR || x == 0.0 || x == 1.0 {
            return x;
        }
        let Ease(x1, y1, x2, y2) = self;
        let bez = |t: f32, a: f32, b: f32| {
            let u = 1.0 - t;
            3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
        };
        // Bisection on x(t): monotonic for x1, x2 in 0..1.
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        let mut t = x;
        for _ in 0..32 {
            let v = bez(t, x1, x2);
            if (v - x).abs() < 1e-6 {
                break;
            }
            if v < x {
                lo = t;
            } else {
                hi = t;
            }
            t = (lo + hi) / 2.0;
        }
        bez(t, y1, y2)
    }
}

/// A 2D transform as CSS composes today's keyframes: translate, then
/// rotate, then scale, about the element's centre. Lengths in px, the
/// angle in degrees (positive turns clockwise).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub tx: f32,
    pub ty: f32,
    pub sx: f32,
    pub sy: f32,
    pub rot: f32,
}

impl Transform {
    pub const IDENTITY: Transform = Transform {
        tx: 0.0,
        ty: 0.0,
        sx: 1.0,
        sy: 1.0,
        rot: 0.0,
    };

    const fn new(tx: f32, ty: f32, sx: f32, sy: f32, rot: f32) -> Self {
        Transform {
            tx,
            ty,
            sx,
            sy,
            rot,
        }
    }

    fn lerp(a: Transform, b: Transform, p: f32) -> Transform {
        let l = |x: f32, y: f32| x + (y - x) * p;
        Transform {
            tx: l(a.tx, b.tx),
            ty: l(a.ty, b.ty),
            sx: l(a.sx, b.sx),
            sy: l(a.sy, b.sy),
            rot: l(a.rot, b.rot),
        }
    }

    /// Where the point `p` (relative to the element's centre) lands.
    pub fn apply(self, p: (f32, f32)) -> (f32, f32) {
        let (s, c) = self.rot.to_radians().sin_cos();
        let (x, y) = (p.0 * self.sx, p.1 * self.sy);
        (x * c - y * s + self.tx, x * s + y * c + self.ty)
    }
}

/// Interpolates keyframes `(offset, value)` (offsets 0 to 1, sorted, first
/// at 0 and last at 1) at progress `t`, each segment eased by `ease`.
fn track<T: Copy>(keys: &[(f32, T)], t: f32, ease: Ease, lerp: fn(T, T, f32) -> T) -> T {
    let t = t.clamp(0.0, 1.0);
    for w in keys.windows(2) {
        let ((a, va), (b, vb)) = (w[0], w[1]);
        if t <= b {
            let local = if b > a { (t - a) / (b - a) } else { 1.0 };
            return lerp(va, vb, ease.at(local));
        }
    }
    keys[keys.len() - 1].1
}

fn lerp_f(a: f32, b: f32, p: f32) -> f32 {
    a + (b - a) * p
}

/// One mood's body animation.
#[derive(Clone, Copy, Debug)]
pub struct BodyMotion {
    /// The CSS keyframes' name, for the record.
    pub name: &'static str,
    pub length: Duration,
    pub ease: Ease,
    keys: &'static [(f32, Transform)],
}

impl BodyMotion {
    /// The pose at progress `t` (0 to 1) of one loop.
    pub fn pose(&self, t: f32) -> Transform {
        track(self.keys, t, self.ease, Transform::lerp)
    }
}

const T0: Transform = Transform::IDENTITY;

/// `kimbo-breathe 3s ease-in-out`: up 1.5 px and 5 % larger halfway.
const BREATHE: [(f32, Transform); 3] = [
    (0.0, T0),
    (0.5, Transform::new(0.0, -1.5, 1.05, 1.05, 0.0)),
    (1.0, T0),
];
/// `kimbo-bounce 1.2s ease-out`.
const BOUNCE: [(f32, Transform); 4] = [
    (0.0, T0),
    (0.3, Transform::new(0.0, -12.0, 1.0, 1.0, 0.0)),
    (0.6, Transform::new(0.0, 0.0, 1.05, 0.95, 0.0)),
    (1.0, T0),
];
/// `kimbo-wiggle 1.6s ease-in-out`.
const WIGGLE: [(f32, Transform); 4] = [
    (0.0, T0),
    (0.25, Transform::new(0.0, 0.0, 1.0, 1.0, -4.0)),
    (0.75, Transform::new(0.0, 0.0, 1.0, 1.0, 4.0)),
    (1.0, T0),
];
/// `kimbo-droop 1.8s ease-in-out`.
const DROOP: [(f32, Transform); 3] = [
    (0.0, Transform::new(0.0, 2.0, 1.0, 1.0, -3.0)),
    (0.5, Transform::new(0.0, 4.0, 1.0, 1.0, -5.0)),
    (1.0, Transform::new(0.0, 2.0, 1.0, 1.0, -3.0)),
];
/// `kimbo-sway 4s ease-in-out`.
const SWAY: [(f32, Transform); 3] = [
    (0.0, Transform::new(0.0, 0.0, 1.0, 1.0, -2.0)),
    (0.5, Transform::new(0.0, 0.0, 1.0, 1.0, 2.0)),
    (1.0, Transform::new(0.0, 0.0, 1.0, 1.0, -2.0)),
];
/// `kimbo-focus 1.5s ease-in-out`.
const FOCUS: [(f32, Transform); 3] = [
    (0.0, T0),
    (0.5, Transform::new(0.0, -1.0, 1.03, 1.03, 0.0)),
    (1.0, T0),
];
/// `kimbo-hop 1.1s ease-out`.
const HOP: [(f32, Transform); 5] = [
    (0.0, T0),
    (0.3, Transform::new(0.0, -10.0, 1.0, 1.0, -8.0)),
    (0.6, Transform::new(0.0, 0.0, 1.0, 1.0, 6.0)),
    (0.8, Transform::new(0.0, -4.0, 1.0, 1.0, -2.0)),
    (1.0, T0),
];
/// `kimbo-tilt 2.2s ease-in-out`.
const TILT: [(f32, Transform); 3] = [
    (0.0, T0),
    (0.5, Transform::new(0.0, 0.0, 1.0, 1.0, -12.0)),
    (1.0, T0),
];
/// `kimbo-shake 1.2s ease-in-out`.
const SHAKE: [(f32, Transform); 4] = [
    (0.0, T0),
    (0.2, Transform::new(0.0, 0.0, 1.0, 1.0, -10.0)),
    (0.6, Transform::new(0.0, 0.0, 1.0, 1.0, 10.0)),
    (1.0, T0),
];

/// `mood`'s body animation (today's `.kimbo.mood-*` rules).
pub fn body(mood: Mood) -> BodyMotion {
    let m = |name, ms, ease, keys| BodyMotion {
        name,
        length: Duration::from_millis(ms),
        ease,
        keys,
    };
    match mood {
        Mood::Idle => m("breathe", 3000, Ease::IN_OUT, &BREATHE),
        Mood::Happy => m("bounce", 1200, Ease::OUT, &BOUNCE),
        Mood::Love => m("wiggle", 1600, Ease::IN_OUT, &WIGGLE),
        Mood::Sad => m("droop", 1800, Ease::IN_OUT, &DROOP),
        Mood::Sleepy => m("sway", 4000, Ease::IN_OUT, &SWAY),
        Mood::Focused => m("focus", 1500, Ease::IN_OUT, &FOCUS),
        Mood::Excited => m("hop", 1100, Ease::OUT, &HOP),
        Mood::Curious => m("tilt", 2200, Ease::IN_OUT, &TILT),
        Mood::Wave => m("shake", 1200, Ease::IN_OUT, &SHAKE),
    }
}

/// The overlay glyphs (today's `OverlayKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayKind {
    Heart,
    Drop,
    Zzz,
    SparkleA,
    SparkleB,
    Question,
    Wave,
}

/// Which edge of the badge places an overlay horizontally.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Across {
    /// The glyph's left edge at the badge's centre (`left: 50%`).
    FromCentre,
    /// The glyph's right edge this far from the badge's right edge.
    Right(f32),
}

/// An overlay's place, look and float path (`.kimbo-overlay.<kind>`).
#[derive(Clone, Copy, Debug)]
pub struct OverlaySpec {
    pub glyph: &'static str,
    /// Its top edge, from the badge's top.
    pub top: f32,
    pub across: Across,
    pub font_size: f32,
    pub bold: bool,
    /// The keyframes translate by half the glyph's width to the left
    /// (`translate(-50%, ..)`).
    pub centred: bool,
    pub length: Duration,
    pub delay: Duration,
    pub ease: Ease,
    opacity: &'static [(f32, f32)],
    transform: &'static [(f32, Transform)],
}

/// An overlay at one moment: offset and scale (about the glyph's centre)
/// and opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayPose {
    pub transform: Transform,
    pub opacity: f32,
}

impl OverlaySpec {
    /// The pose `elapsed` after the overlay appeared (the animation loops;
    /// before its delay the glyph is the class's own style: transparent).
    pub fn pose(&self, elapsed: Duration) -> OverlayPose {
        let Some(running) = elapsed.checked_sub(self.delay) else {
            return OverlayPose {
                transform: Transform::IDENTITY,
                opacity: 0.0,
            };
        };
        let len = self.length.as_secs_f32();
        let t = (running.as_secs_f32() % len) / len;
        OverlayPose {
            transform: track(self.transform, t, self.ease, Transform::lerp),
            opacity: track(self.opacity, t, self.ease, lerp_f),
        }
    }

    /// The pose drawn when the badge does not move (reduced motion, an
    /// inactive window): the glyph where it starts, fully shown, at its
    /// own size.
    pub fn resting(&self) -> OverlayPose {
        OverlayPose {
            transform: Transform::IDENTITY,
            opacity: 1.0,
        }
    }
}

const FLOAT_OPACITY: [(f32, f32); 3] = [(0.0, 0.0), (0.2, 1.0), (1.0, 0.0)];
/// `kimbo-float-heart`: up 40 px, 0.6 to 1.2 times its size (its
/// `translate(-50%, ..)` is [`OverlaySpec::centred`]).
const FLOAT: [(f32, Transform); 2] = [
    (0.0, Transform::new(0.0, 0.0, 0.6, 0.6, 0.0)),
    (1.0, Transform::new(0.0, -40.0, 1.2, 1.2, 0.0)),
];
const SPARKLE_OPACITY: [(f32, f32); 3] = [(0.0, 0.0), (0.4, 1.0), (1.0, 0.0)];
const SPARKLE_A: [(f32, Transform); 2] = [
    (0.0, Transform::new(0.0, 0.0, 0.4, 0.4, 0.0)),
    (1.0, Transform::new(-18.0, -22.0, 1.0, 1.0, 0.0)),
];
const SPARKLE_B: [(f32, Transform); 2] = [
    (0.0, Transform::new(0.0, 0.0, 0.4, 0.4, 0.0)),
    (1.0, Transform::new(20.0, -18.0, 1.0, 1.0, 0.0)),
];
const DROP_FALL: [(f32, Transform); 2] = [
    (0.0, Transform::new(0.0, -8.0, 1.0, 0.8, 0.0)),
    (1.0, Transform::new(0.0, 12.0, 1.0, 1.2, 0.0)),
];
const ZZZ_OPACITY: [(f32, f32); 3] = [(0.0, 0.0), (0.3, 1.0), (1.0, 0.0)];
const ZZZ: [(f32, Transform); 2] = [
    (0.0, Transform::new(0.0, 0.0, 0.6, 0.6, 0.0)),
    (1.0, Transform::new(16.0, -20.0, 1.3, 1.3, 0.0)),
];

impl OverlayKind {
    pub fn spec(self) -> OverlaySpec {
        let s =
            |glyph, top, across, font_size, centred, ms, ease, opacity, transform| OverlaySpec {
                glyph,
                top,
                across,
                font_size,
                bold: false,
                centred,
                length: Duration::from_millis(ms),
                delay: Duration::ZERO,
                ease,
                opacity,
                transform,
            };
        let (out, centre) = (Ease::OUT, Across::FromCentre);
        match self {
            OverlayKind::Heart => s(
                "\u{2764}\u{FE0F}",
                -6.0,
                centre,
                18.0,
                true,
                1800,
                out,
                &FLOAT_OPACITY,
                &FLOAT,
            ),
            OverlayKind::Drop => s(
                "\u{1F4A7}",
                8.0,
                Across::Right(14.0),
                20.0,
                false,
                1600,
                Ease::IN,
                &FLOAT_OPACITY,
                &DROP_FALL,
            ),
            OverlayKind::Zzz => s(
                "z",
                4.0,
                Across::Right(4.0),
                14.0,
                false,
                2200,
                out,
                &ZZZ_OPACITY,
                &ZZZ,
            ),
            OverlayKind::SparkleA => s(
                "\u{2728}",
                10.0,
                centre,
                18.0,
                false,
                1600,
                out,
                &SPARKLE_OPACITY,
                &SPARKLE_A,
            ),
            OverlayKind::SparkleB => OverlaySpec {
                delay: Duration::from_millis(400),
                ..s(
                    "\u{2728}",
                    10.0,
                    centre,
                    18.0,
                    false,
                    1600,
                    out,
                    &SPARKLE_OPACITY,
                    &SPARKLE_B,
                )
            },
            OverlayKind::Question => OverlaySpec {
                bold: true,
                ..s(
                    "?",
                    -2.0,
                    Across::Right(8.0),
                    18.0,
                    true,
                    1800,
                    out,
                    &FLOAT_OPACITY,
                    &FLOAT,
                )
            },
            OverlayKind::Wave => s(
                "\u{1F44B}",
                -4.0,
                centre,
                18.0,
                true,
                2000,
                out,
                &FLOAT_OPACITY,
                &FLOAT,
            ),
        }
    }
}

/// How long a bubble's pop runs (`kimbo-bubble-pop 2.4s ease-out
/// forwards`); it is removed at 2.5 s.
pub const BUBBLE_POP: Duration = Duration::from_millis(2400);
const BUBBLE_OPACITY: [(f32, f32); 4] = [(0.0, 0.0), (0.15, 1.0), (0.85, 1.0), (1.0, 0.0)];
/// The pop's `translateY` (its 85 % keyframe names no transform).
const BUBBLE_RISE: [(f32, f32); 3] = [(0.0, 4.0), (0.15, 0.0), (1.0, -4.0)];

/// The bubble `elapsed` after it appeared: its vertical offset and
/// opacity (held at the end, `forwards`).
pub fn bubble_pose(elapsed: Duration) -> (f32, f32) {
    let t = elapsed.as_secs_f32() / BUBBLE_POP.as_secs_f32();
    (
        track(&BUBBLE_RISE, t, Ease::OUT, lerp_f),
        track(&BUBBLE_OPACITY, t, Ease::OUT, lerp_f),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    const ALL: [Mood; 9] = [
        Mood::Idle,
        Mood::Sleepy,
        Mood::Focused,
        Mood::Curious,
        Mood::Happy,
        Mood::Excited,
        Mood::Love,
        Mood::Sad,
        Mood::Wave,
    ];

    #[test]
    fn eases_match_css() {
        // Known values of CSS's curves.
        assert!(close(Ease::IN_OUT.at(0.5), 0.5));
        // ease-in and ease-out mirror each other; ease-in at 0.5 is 0.3153.
        assert!((Ease::IN.at(0.5) - 0.3153).abs() < 2e-3);
        assert!(close(Ease::OUT.at(0.5) + Ease::IN.at(0.5), 1.0));
        assert!((Ease::EASE.at(0.5) - 0.8024).abs() < 2e-3);
        assert!(close(Ease::OUT.at(0.0), 0.0) && close(Ease::OUT.at(1.0), 1.0));
    }

    #[test]
    fn body_keyframes_follow_kimbo_css() {
        let b = body(Mood::Idle);
        assert_eq!((b.name, b.length), ("breathe", Duration::from_millis(3000)));
        let mid = b.pose(0.5);
        assert!(close(mid.ty, -1.5) && close(mid.sx, 1.05) && close(mid.sy, 1.05));
        assert_eq!(b.pose(0.0), Transform::IDENTITY);

        let b = body(Mood::Happy);
        assert_eq!((b.name, b.length), ("bounce", Duration::from_millis(1200)));
        assert!(close(b.pose(0.3).ty, -12.0));
        let squash = b.pose(0.6);
        assert!(close(squash.sx, 1.05) && close(squash.sy, 0.95) && close(squash.ty, 0.0));
        // Eased out within the first segment: past the linear point.
        assert!(b.pose(0.15).ty < -6.0);

        assert!(close(body(Mood::Love).pose(0.25).rot, -4.0));
        assert!(close(body(Mood::Love).pose(0.75).rot, 4.0));
        let droop = body(Mood::Sad);
        assert!(close(droop.pose(0.0).ty, 2.0) && close(droop.pose(0.0).rot, -3.0));
        assert!(close(droop.pose(0.5).ty, 4.0) && close(droop.pose(0.5).rot, -5.0));
        assert!(close(body(Mood::Sleepy).pose(0.0).rot, -2.0));
        assert!(close(body(Mood::Sleepy).pose(0.5).rot, 2.0));
        let f = body(Mood::Focused).pose(0.5);
        assert!(close(f.ty, -1.0) && close(f.sx, 1.03));
        let hop = body(Mood::Excited);
        assert!(close(hop.pose(0.3).ty, -10.0) && close(hop.pose(0.3).rot, -8.0));
        assert!(close(hop.pose(0.6).rot, 6.0));
        assert!(close(hop.pose(0.8).ty, -4.0) && close(hop.pose(0.8).rot, -2.0));
        assert!(close(body(Mood::Curious).pose(0.5).rot, -12.0));
        assert!(close(body(Mood::Wave).pose(0.2).rot, -10.0));
        assert!(close(body(Mood::Wave).pose(0.6).rot, 10.0));

        let lengths: Vec<u64> = ALL
            .iter()
            .map(|m| body(*m).length.as_millis() as u64)
            .collect();
        assert_eq!(
            lengths,
            [3000, 4000, 1500, 2200, 1200, 1100, 1600, 1800, 1200]
        );
        for m in ALL {
            let b = body(m);
            assert_eq!(b.pose(0.0), b.pose(1.0), "{m:?} loops seamlessly");
            assert_ne!(b.pose(0.0), b.pose(0.4), "{m:?} moves");
        }
    }

    #[test]
    fn overlays_follow_kimbo_css() {
        let heart = OverlayKind::Heart.spec();
        assert_eq!(heart.length, Duration::from_millis(1800));
        let start = heart.pose(Duration::ZERO);
        assert!(close(start.opacity, 0.0) && close(start.transform.sx, 0.6));
        assert!(close(heart.pose(Duration::from_millis(360)).opacity, 1.0));
        let end = heart.pose(Duration::from_millis(1799));
        assert!(end.transform.ty < -39.0 && end.transform.sx > 1.19);

        let drop = OverlayKind::Drop.spec();
        assert_eq!((drop.top, drop.across), (8.0, Across::Right(14.0)));
        assert!(close(drop.pose(Duration::ZERO).transform.ty, -8.0));
        assert!(close(drop.pose(Duration::ZERO).transform.sy, 0.8));
        assert!(close(drop.pose(Duration::ZERO).transform.sx, 1.0));

        let b = OverlayKind::SparkleB.spec();
        assert!(close(b.pose(Duration::from_millis(300)).opacity, 0.0));
        assert!(b.pose(Duration::from_millis(900)).opacity > 0.5);
        let z = OverlayKind::Zzz.spec();
        assert_eq!((z.glyph, z.font_size), ("z", 14.0));
        assert!(OverlayKind::Question.spec().bold);
    }

    #[test]
    fn bubble_pops() {
        let (dy, a) = bubble_pose(Duration::ZERO);
        assert!(close(dy, 4.0) && close(a, 0.0));
        let (dy, a) = bubble_pose(Duration::from_millis(360));
        assert!(close(dy, 0.0) && close(a, 1.0));
        assert!(close(bubble_pose(Duration::from_millis(2040)).1, 1.0));
        let (dy, a) = bubble_pose(Duration::from_millis(2450));
        assert!(close(dy, -4.0) && close(a, 0.0));
    }

    #[test]
    fn transform_apply_rotates_clockwise() {
        let t = Transform {
            rot: 90.0,
            ..Transform::IDENTITY
        };
        let (x, y) = t.apply((1.0, 0.0));
        assert!(close(x, 0.0) && close(y, 1.0), "right turns to down");
    }
}
