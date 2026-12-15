//! The pane's auto-hiding scrollbar (Global Constraints, plan 6): a 6 px
//! thumb inset 2 px from the pane's right edge, inside the terminal's
//! right padding, so it never covers text or takes a column. `fg` at
//! 24 % (36 % hovered), radius 3, at least 24 px tall, no track. It fades
//! in on a scroll or on output that moves a scrolled back viewport, and
//! fades out [`SCROLLBAR_IDLE_HIDE`] after the last, over
//! [`SCROLLBAR_FADE`].

use std::time::{Duration, Instant};

use gpui::{Bounds, Hsla, Pixels};

/// Idle time after the last scroll before the thumb fades out.
pub const SCROLLBAR_IDLE_HIDE: Duration = Duration::from_millis(800);
/// The fade in and the fade out.
pub const SCROLLBAR_FADE: Duration = Duration::from_millis(150);
/// The thumb's width.
pub const SCROLLBAR_WIDTH: f32 = 6.0;
/// The gap between the thumb and the pane's right edge (and the track's
/// ends).
pub const SCROLLBAR_INSET: f32 = 2.0;
/// The thumb's corner radius.
pub const SCROLLBAR_RADIUS: f32 = 3.0;
/// The shortest thumb.
pub const SCROLLBAR_MIN_THUMB: f32 = 24.0;
/// The thumb's `fg` alpha at rest and hovered.
pub const THUMB_ALPHA: f32 = 0.24;
pub const THUMB_HOVER_ALPHA: f32 = 0.36;
/// The strip from the pane's right edge that takes the scrollbar's mouse
/// input while it shows: the thumb, its inset and 2 px of slack, all in
/// the terminal's 14 px right padding (never over a cell).
pub const SCROLLBAR_HIT_WIDTH: f32 = 10.0;

/// The thumb in a track: its top from the track's top, and its height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarGeometry {
    pub top: f32,
    pub height: f32,
}

/// The scrollbar as drawn in one frame, in window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarPaint {
    /// The track the thumb runs in (not drawn).
    pub track: Bounds<Pixels>,
    pub thumb: Bounds<Pixels>,
    /// `fg` at the thumb's alpha, times the fade and a dimmed pane's
    /// alpha.
    pub color: Hsla,
    /// The strip that takes the scrollbar's mouse input.
    pub hit: Bounds<Pixels>,
}

/// The thumb for a `viewport_rows` high screen over `history_rows` of
/// history, scrolled `offset_from_bottom` rows back, in a `track_px` high
/// track: as tall as the screen's share of the buffer, at least `min_px`
/// (24 per the look), at the bottom when not scrolled and at the top when
/// scrolled to the oldest row. `None` without history.
pub fn thumb(
    viewport_rows: usize,
    history_rows: usize,
    offset_from_bottom: usize,
    track_px: f32,
    min_px: f32,
) -> Option<ScrollbarGeometry> {
    if history_rows == 0 || viewport_rows == 0 || track_px.is_nan() || track_px <= 0.0 {
        return None;
    }
    let total = (viewport_rows + history_rows) as f32;
    let height = (track_px * viewport_rows as f32 / total)
        .max(min_px)
        .min(track_px);
    let back = offset_from_bottom.min(history_rows) as f32 / history_rows as f32;
    let top = (track_px - height) * (1.0 - back);
    Some(ScrollbarGeometry { top, height })
}

/// The offset from the bottom that puts a `height` px thumb's top at
/// `top` in a `track_px` track over `history_rows` of history: the
/// inverse of [`thumb`], for a drag. Clamped to the track.
pub fn offset_for_top(top: f32, height: f32, track_px: f32, history_rows: usize) -> usize {
    let span = track_px - height;
    if span.is_nan() || span <= 0.0 || !top.is_finite() {
        return 0;
    }
    let back = 1.0 - (top / span).clamp(0.0, 1.0);
    // `as` saturates; `back` is within 0..=1.
    (back * history_rows as f32).round() as usize
}

/// The scrollbar's fade: shown at `shown`, last poked at `last`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fade {
    pub shown: Instant,
    pub last: Instant,
}

impl Fade {
    pub fn new(now: Instant) -> Self {
        Fade {
            shown: now,
            last: now,
        }
    }

    /// Another scroll: it stays (a fading out thumb comes back at once,
    /// from where its fade had got to).
    pub fn poke(&mut self, now: Instant) {
        if self.alpha(now) <= 0.0 {
            self.shown = now;
        } else if now.saturating_duration_since(self.last) > SCROLLBAR_IDLE_HIDE {
            // Mid fade out: start the fade in at the same opacity.
            let a = self.alpha(now);
            // Checked: an `Instant` that early cannot underflow and panic.
            self.shown = now.checked_sub(SCROLLBAR_FADE.mul_f32(a)).unwrap_or(now);
        }
        self.last = now;
    }

    /// The thumb's opacity factor at `now`, 0 to 1.
    pub fn alpha(&self, now: Instant) -> f32 {
        let fade = SCROLLBAR_FADE.as_secs_f32();
        let shown = now.saturating_duration_since(self.shown).as_secs_f32();
        let idle = now.saturating_duration_since(self.last);
        let fade_in = (shown / fade).min(1.0);
        let fade_out = match idle.checked_sub(SCROLLBAR_IDLE_HIDE) {
            None => 1.0,
            Some(past) => (1.0 - past.as_secs_f32() / fade).max(0.0),
        };
        fade_in * fade_out
    }

    /// Faded out for good.
    pub fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) >= SCROLLBAR_IDLE_HIDE + SCROLLBAR_FADE
    }

    /// Fading in or out at `now` (draw every frame), as opposed to resting.
    pub fn animating(&self, now: Instant) -> bool {
        let idle = now.saturating_duration_since(self.last);
        now.saturating_duration_since(self.shown) < SCROLLBAR_FADE
            || (idle >= SCROLLBAR_IDLE_HIDE && !self.done(now))
    }

    /// When the fade out starts.
    pub fn hide_at(&self) -> Instant {
        self.last + SCROLLBAR_IDLE_HIDE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn thumb_geometry() {
        // 24 rows of 1000: 11.52 px of 480 clamps to 24, at the bottom.
        let g = thumb(24, 976, 0, 480.0, 24.0).expect("history");
        assert!(close(g.height, 24.0) && close(g.top, 456.0), "{g:?}");
        let g = thumb(24, 976, 976, 480.0, 24.0).expect("history");
        assert!(close(g.top, 0.0), "scrolled to the top: {g:?}");
        // Half way back, without the clamp: 100 of 200 rows.
        let g = thumb(100, 100, 50, 400.0, 24.0).expect("history");
        assert!(close(g.height, 200.0) && close(g.top, 100.0), "{g:?}");
        assert_eq!(thumb(24, 0, 0, 480.0, 24.0), None, "no history");
    }

    #[test]
    fn offset_for_top_inverts_thumb() {
        assert_eq!(offset_for_top(0.0, 24.0, 480.0, 976), 976);
        assert_eq!(offset_for_top(-50.0, 24.0, 480.0, 976), 976, "clamped");
        assert_eq!(offset_for_top(456.0, 24.0, 480.0, 976), 0);
        let g = thumb(100, 100, 30, 400.0, 24.0).unwrap();
        assert_eq!(offset_for_top(g.top, g.height, 400.0, 100), 30);
    }

    #[test]
    fn fade_in_rest_and_out() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut f = Fade::new(t0);
        assert!(close(f.alpha(t0), 0.0) && f.animating(t0));
        assert!(close(f.alpha(ms(75)), 0.5));
        assert!(close(f.alpha(ms(500)), 1.0) && !f.animating(ms(500)));
        assert!(close(f.alpha(ms(875)), 0.5) && f.animating(ms(875)));
        assert!(close(f.alpha(ms(950)), 0.0) && f.done(ms(950)));
        // A scroll mid fade out comes back from the same opacity.
        f = Fade::new(t0);
        f.poke(ms(875));
        assert!(close(f.alpha(ms(875)), 0.5));
        assert!(close(f.alpha(ms(950)), 1.0));
        assert_eq!(f.hide_at(), ms(875 + 800));
    }
}
