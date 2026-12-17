//! Where the What's new bubble goes: next to the badge in its corner,
//! below it in a top corner and above it in a bottom one, on the badge's
//! side, its tail at the badge's centre. With the badge off the card takes
//! the badge's place and has no tail.

use gpui::{point, px, Pixels, Point, Size};
use kimbo_config::look::settings::Corner;

use crate::chrome::mascot::badge_origin;
use crate::look::metrics::{BADGE_HEIGHT, BADGE_MARGIN_X, BADGE_WIDTH};
use crate::ui::callout::TAIL_H;

/// The card's width, in a window wide enough.
pub const WIDTH: f32 = 352.0;
/// Between the badge and the card.
pub const GAP: f32 = 8.0;

/// Where the card goes: its left edge and its top, and where the tail
/// sits (`None` with the badge off).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub origin: Point<Pixels>,
    pub width: f32,
    /// The card is above the badge (a bottom corner): it is laid out from
    /// its bottom edge, at `origin.y`.
    pub above: bool,
    /// The tail's tip, in window coordinates.
    pub tail: Option<Point<Pixels>>,
}

/// Whether `corner` is a bottom one, where the bubble meets toasts at the
/// bottom of the window.
pub fn is_bottom(corner: Corner) -> bool {
    matches!(corner, Corner::BottomLeft | Corner::BottomRight)
}

/// The card's place in a window `viewport` big, the badge in `corner`,
/// drawn or not. `origin.y` is the card's top in a top corner and its
/// bottom in a bottom one.
pub fn placement(corner: Corner, mascot: bool, viewport: Size<Pixels>) -> Placement {
    let badge = badge_origin(corner, viewport);
    let width = WIDTH.min(f32::from(viewport.width) - 2.0 * BADGE_MARGIN_X);
    let left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
    let top = !is_bottom(corner);
    let x = if left {
        BADGE_MARGIN_X
    } else {
        f32::from(viewport.width) - BADGE_MARGIN_X - width
    };
    let (by, bh) = (f32::from(badge.y), BADGE_HEIGHT);
    let y = match (top, mascot) {
        (true, true) => by + bh + GAP,
        (true, false) => by,
        (false, true) => by - GAP,
        (false, false) => by + bh,
    };
    let tail = mascot.then(|| {
        let tip_y = if top {
            by + bh + GAP - TAIL_H
        } else {
            by - GAP + TAIL_H
        };
        point(badge.x + px(BADGE_WIDTH / 2.0), px(tip_y))
    });
    Placement {
        origin: point(px(x), px(y)),
        width,
        above: !top,
        tail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn at(corner: Corner, mascot: bool) -> Placement {
        placement(corner, mascot, size(px(1280.0), px(800.0)))
    }

    /// The card follows the badge: below it in a top corner, above it in
    /// a bottom one, on the badge's side, its tail at the badge's centre.
    #[test]
    fn the_card_sits_next_to_the_badge_in_every_corner() {
        // Badge (1208, 104) top right: the card's top 8 px under it.
        let p = at(Corner::TopRight, true);
        assert_eq!(
            p.origin,
            point(px(1280.0 - 16.0 - WIDTH), px(104.0 + 56.0 + 8.0))
        );
        assert!(!p.above);
        assert_eq!(p.tail, Some(point(px(1236.0), px(168.0 - TAIL_H))));
        // Badge (16, 701) bottom left: the card's bottom 8 px over it.
        let p = at(Corner::BottomLeft, true);
        assert_eq!(p.origin, point(px(16.0), px(701.0 - 8.0)));
        assert!(p.above);
        assert_eq!(p.tail, Some(point(px(44.0), px(693.0 + TAIL_H))));
        assert_eq!(at(Corner::TopLeft, true).origin.x, px(16.0));
        assert_eq!(
            at(Corner::BottomRight, true).origin.x,
            px(1280.0 - 16.0 - WIDTH)
        );
    }

    /// With the badge off the card takes its place: same corner, no tail.
    #[test]
    fn without_the_badge_the_card_takes_its_place() {
        let p = at(Corner::TopRight, false);
        assert_eq!(p.origin.y, px(104.0));
        assert_eq!(p.tail, None);
        let p = at(Corner::BottomRight, false);
        assert_eq!(
            p.origin.y,
            px(701.0 + 56.0),
            "its bottom where the badge's was"
        );
        assert_eq!(p.tail, None);
    }

    #[test]
    fn a_narrow_window_narrows_the_card() {
        let p = placement(Corner::TopRight, true, size(px(300.0), px(600.0)));
        assert_eq!(p.width, 300.0 - 32.0);
        assert_eq!(p.origin.x, px(16.0));
    }
}
