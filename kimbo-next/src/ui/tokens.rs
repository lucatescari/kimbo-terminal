//! The Kimbo UI kit's tokens: the one place a component takes a spacing,
//! a radius, a duration, a curve, an elevation or its focus ring from.
//!
//! Sizes that the design boards fix for one component (a switch's 36 x 20
//! track, the palette's 640 px width) stay in [`crate::look::metrics`];
//! this module re-exports the shared ones and adds the scale and motion
//! the kit draws with. Colours are never here: every component takes them
//! from the theme's tokens ([`crate::look::TokenKey`]) when it is drawn,
//! so every theme, light and dark, works.
//!
//! The motion follows Kimbo's own timings (today's `src-ui` CSS:
//! 120 ms colour fades, 150 ms switch, 200 ms toast) and takes its
//! curves from Bitforge UI's foundations: a critically damped spring
//! for things that travel (no overshoot), Material's standard curve for
//! colour, and the soft ease out for overlays that enter.

use std::time::Duration;

pub use crate::look::metrics::{
    DISABLED_OPACITY, LINE, RADIUS_CARD, RADIUS_DIALOG, RADIUS_KBD, RADIUS_PILL, RADIUS_POPOVER,
    RADIUS_ROW, RADIUS_ROW_TIGHT, RADIUS_SM,
};

// ---- Spacing ---------------------------------------------------------------

/// The spacing scale, on a 4 px grid. Two things that sit the same way
/// apart anywhere in Kimbo use the same step.
pub mod space {
    /// Hairline gaps: a key cap's chord, a row's title to description.
    pub const XXS: f32 = 2.0;
    /// Inside a control: a listbox's padding, an icon to its label in a
    /// chip.
    pub const XS: f32 = 4.0;
    /// Between controls in a group: chips, buttons in a row, icon to text.
    pub const SM: f32 = 8.0;
    /// A control's side padding, the gap between toast parts.
    pub const MD: f32 = 12.0;
    /// A card's padding, a popover's distance from the window's edge.
    pub const LG: f32 = 16.0;
    /// The gap before a row's control, a section's description to rows.
    pub const XL: f32 = 24.0;
    /// Between sections of a page, a dialog's padding.
    pub const XXL: f32 = 28.0;
    /// A page's top padding.
    pub const XXXL: f32 = 32.0;
    /// A page's side padding.
    pub const PAGE_X: f32 = 40.0;
}

// ---- Motion ----------------------------------------------------------------

/// Hover and press fills, text colour: today's `transition: 0.12s`.
pub const DURATION_FAST: Duration = Duration::from_millis(120);
/// A switch's knob and track, a segmented pill, a slider's thumb: 200 ms
/// (Bitforge's `duration-base`, a touch slower than today's 150 ms so the
/// spring reads).
pub const DURATION_BASE: Duration = Duration::from_millis(200);
/// An overlay entering (listbox, menu, dialog, toast): Bitforge's
/// `animate-enter`.
pub const DURATION_ENTER: Duration = Duration::from_millis(200);
/// An overlay leaving: quicker than it came (Bitforge's `animate-exit`).
pub const DURATION_EXIT: Duration = Duration::from_millis(120);
/// A focus ring growing in.
pub const DURATION_FOCUS: Duration = Duration::from_millis(140);

/// How a value travels from where it was to where it goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// Straight.
    Linear,
    /// A CSS `cubic-bezier(x1, y1, x2, y2)`.
    Bezier(f32, f32, f32, f32),
    /// A critically damped spring, normalised to land exactly at the end
    /// of the duration: it starts fast and settles without overshoot.
    /// The number is its stiffness over the duration (higher settles
    /// sooner).
    Spring(f32),
}

/// CSS `ease`, today's default for colour.
pub const EASE: Curve = Curve::Bezier(0.25, 0.1, 0.25, 1.0);
/// CSS `ease-out`.
pub const EASE_OUT: Curve = Curve::Bezier(0.0, 0.0, 0.58, 1.0);
/// CSS `ease-in`, for things leaving.
pub const EASE_IN: Curve = Curve::Bezier(0.42, 0.0, 1.0, 1.0);
/// Material's standard curve (Bitforge's `ease-md`): colour cross-fades.
pub const EASE_STANDARD: Curve = Curve::Bezier(0.2, 0.0, 0.0, 1.0);
/// Bitforge's `ease-out-soft`: overlays entering.
pub const EASE_OUT_SOFT: Curve = Curve::Bezier(0.23, 1.0, 0.32, 1.0);
/// Bitforge's `ease-spring`: a knob or a pill sliding.
pub const SPRING: Curve = Curve::Spring(8.0);

impl Curve {
    /// The eased progress (0 to 1) at `t` (0 to 1) of the way; 0 before
    /// the start, 1 after the end.
    pub fn apply(self, t: f32) -> f32 {
        if t.is_nan() || t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        match self {
            Curve::Linear => t,
            Curve::Bezier(x1, y1, x2, y2) => cubic_bezier(x1, y1, x2, y2, t),
            Curve::Spring(omega) => {
                let at = |t: f32| 1.0 - (1.0 + omega * t) * (-omega * t).exp();
                at(t) / at(1.0)
            }
        }
    }
}

/// The y of a CSS cubic Bézier (from (0, 0) to (1, 1)) at `x`.
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let curve = |a: f32, b: f32, s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    // x grows with s for every CSS curve (x1, x2 in 0..1): bisect.
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        if curve(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    curve(y1, y2, (lo + hi) / 2.0)
}

/// A duration and a curve: how one kind of change moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub duration: Duration,
    pub curve: Curve,
}

/// Fills and text colours on hover, press and selection.
pub const COLOUR: Spec = Spec {
    duration: DURATION_FAST,
    curve: EASE_STANDARD,
};
/// A switch's track colour (it fades with its knob).
pub const TRACK: Spec = Spec {
    duration: DURATION_BASE,
    curve: EASE_STANDARD,
};
/// A knob, a pill or a highlight that travels.
pub const SLIDE: Spec = Spec {
    duration: DURATION_BASE,
    curve: SPRING,
};
/// A thumb growing on hover or drag, a knob's press squish.
pub const GROW: Spec = Spec {
    duration: DURATION_FAST,
    curve: EASE_OUT,
};
/// An overlay coming in.
pub const ENTER: Spec = Spec {
    duration: DURATION_ENTER,
    curve: EASE_OUT_SOFT,
};
/// An overlay going.
pub const EXIT: Spec = Spec {
    duration: DURATION_EXIT,
    curve: EASE_IN,
};
/// A focus ring.
pub const FOCUS: Spec = Spec {
    duration: DURATION_FOCUS,
    curve: EASE_OUT,
};

/// How far an overlay rises as it enters (Bitforge's 4 px; Kimbo's
/// toasts keep today's 12).
pub const ENTER_RISE: f32 = 4.0;
/// A dialog's card rises a little further (today's `rise-in`: 8 px).
pub const DIALOG_RISE: f32 = 8.0;
/// Where an entering popover's size starts, as a share of its full size
/// (it opens from its anchor).
pub const ENTER_SCALE: f32 = 0.96;

// ---- Elevation -------------------------------------------------------------

/// The kit's layers, lowest first. Floating layers take the board's edge
/// and shadow ([`crate::look::ui::floating_layer`]); a raised part inside
/// a control (a switch's knob, a segmented pill) takes a small lift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevation {
    /// Flat on its surface.
    Flat,
    /// A knob or a pill: [`RAISED_SHADOW`].
    Raised,
    /// Popovers, toasts and dialogs: [`FLOATING_SHADOWS`].
    Floating,
}

/// One shadow layer: pure black at `alpha`, `offset_y` down, `blur`
/// wide, no spread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    pub offset_y: f32,
    pub blur: f32,
    pub alpha: f32,
}

/// [`Elevation::Raised`]: `0 1px 2px` black at 0.3.
pub const RAISED_SHADOW: ShadowLayer = ShadowLayer {
    offset_y: 1.0,
    blur: 2.0,
    alpha: 0.3,
};

/// [`Elevation::Floating`]: a tight shadow under the edge and a soft one
/// with a moderate blur. One huge blur (the board's `0 24px 64px`) spread
/// its fall-off over so many pixels that on a dark background each 8-bit
/// level showed as a band; these fall off within about 30 px.
pub const FLOATING_SHADOWS: [ShadowLayer; 2] = [
    RAISED_SHADOW,
    ShadowLayer {
        offset_y: 8.0,
        blur: 24.0,
        alpha: 0.3,
    },
];

impl ShadowLayer {
    pub fn shadow(self) -> gpui::BoxShadow {
        gpui::BoxShadow {
            color: gpui::Hsla {
                h: 0.0,
                s: 0.0,
                l: 0.0,
                a: self.alpha,
            },
            offset: gpui::point(gpui::px(0.0), gpui::px(self.offset_y)),
            blur_radius: gpui::px(self.blur),
            spread_radius: gpui::px(0.0),
            inset: false,
        }
    }
}

// ---- Focus ring -------------------------------------------------------------

/// The keyboard focus ring: `accent` at this alpha, this wide, outside the
/// control's edge (Bitforge's 3 px halo at 35 %). Only for keyboard focus,
/// as today's `:focus-visible`.
pub const FOCUS_RING_WIDTH: f32 = 3.0;
pub const FOCUS_RING_ALPHA: f32 = 0.35;

// ---- Component motion sizes ----------------------------------------------

/// A switch's knob stretches this much toward its travel while pressed.
pub const SWITCH_KNOB_STRETCH: f32 = 4.0;
/// A slider's thumb: its size at rest is `SLIDER_KNOB`; hovered and
/// dragged it grows to these.
pub const SLIDER_KNOB_HOVER: f32 = 18.0;
pub const SLIDER_KNOB_DRAG: f32 = 20.0;
/// A segmented control's inset around its sliding pill.
pub const SEGMENTED_INSET: f32 = 2.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.002
    }

    #[test]
    fn every_curve_starts_at_0_and_ends_at_1() {
        for curve in [
            Curve::Linear,
            EASE,
            EASE_OUT,
            EASE_IN,
            EASE_STANDARD,
            EASE_OUT_SOFT,
            SPRING,
        ] {
            assert_eq!(curve.apply(0.0), 0.0, "{curve:?}");
            assert_eq!(curve.apply(1.0), 1.0, "{curve:?}");
            assert_eq!(curve.apply(-1.0), 0.0, "{curve:?}");
            assert_eq!(curve.apply(2.0), 1.0, "{curve:?}");
            assert_eq!(curve.apply(f32::NAN), 0.0, "{curve:?}");
        }
    }

    #[test]
    fn curves_never_go_back_and_never_overshoot() {
        for curve in [
            EASE,
            EASE_OUT,
            EASE_IN,
            EASE_STANDARD,
            EASE_OUT_SOFT,
            SPRING,
        ] {
            let mut last = 0.0;
            for i in 1..=100 {
                let v = curve.apply(i as f32 / 100.0);
                assert!(v >= last - 1e-5, "{curve:?} went back at {i}");
                assert!(v <= 1.0 + 1e-5, "{curve:?} overshot at {i}: {v}");
                last = v;
            }
        }
    }

    #[test]
    fn known_points_of_the_css_curves() {
        // CSS `ease` at half time is about 0.8024.
        assert!(close(EASE.apply(0.5), 0.8024), "{}", EASE.apply(0.5));
        // `ease-out` at half time is about 0.6862 (symmetric to ease-in).
        assert!(close(EASE_OUT.apply(0.5), 0.6862));
        assert!(close(EASE_IN.apply(0.5), 1.0 - 0.6862));
        assert!(close(Curve::Linear.apply(0.3), 0.3));
    }

    #[test]
    fn the_spring_leads_and_the_soft_ease_leads_more() {
        // Things that travel move most of the way early, then settle.
        assert!(SPRING.apply(0.25) > 0.5, "{}", SPRING.apply(0.25));
        assert!(SPRING.apply(0.5) > 0.9);
        assert!(EASE_OUT_SOFT.apply(0.25) > SPRING.apply(0.1));
        // Exits start slow.
        assert!(EASE_IN.apply(0.25) < 0.15);
    }

    #[test]
    fn spacing_is_on_the_4_px_grid() {
        for s in [
            space::XS,
            space::SM,
            space::MD,
            space::LG,
            space::XL,
            space::XXL,
            space::XXXL,
            space::PAGE_X,
        ] {
            assert_eq!(s % 4.0, 0.0, "{s}");
        }
        assert!(DURATION_EXIT < DURATION_ENTER, "exits are quicker");
    }
}
