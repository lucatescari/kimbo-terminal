//! The Kimbo badge's place (spec 9, ruling 4): a text badge in the corner
//! the settings name, over the pane. It replaces today's PNG mascot; the
//! face follows the mood ([`crate::mascot::view`] draws it).

use gpui::{point, px, Pixels, Point, Size};
use kimbo_config::look::Corner;

use crate::look::metrics::{
    BADGE_HEIGHT, BADGE_MARGIN_BOTTOM, BADGE_MARGIN_TOP, BADGE_MARGIN_X, BADGE_WIDTH, PANE_TOP,
};

/// The badge's resting face (the idle mood's).
pub const FACE: &str = ">_<";
/// What VoiceOver reads for the badge.
pub const LABEL: &str = "Kimbo";

/// The badge's distance from the window's edges in `corner`: (left, top,
/// right, bottom), each `None` when that edge does not place it. The
/// bottom corners sit 40 px up (12 above the status bar), the top ones
/// 12 px under the tab row.
fn insets(corner: Corner) -> [Option<f32>; 4] {
    let top = Some(PANE_TOP + BADGE_MARGIN_TOP);
    let bottom = Some(BADGE_MARGIN_BOTTOM);
    let side = Some(BADGE_MARGIN_X);
    match corner {
        Corner::BottomRight => [None, None, side, bottom],
        Corner::BottomLeft => [side, None, None, bottom],
        Corner::TopRight => [None, top, side, None],
        Corner::TopLeft => [side, top, None, None],
    }
}

/// The badge's top left corner in a window of `window` size.
pub fn badge_origin(corner: Corner, window: Size<Pixels>) -> Point<Pixels> {
    let [left, top, right, bottom] = insets(corner);
    let x = left.unwrap_or_else(|| f32::from(window.width) - right.unwrap_or(0.0) - BADGE_WIDTH);
    let y = top.unwrap_or_else(|| f32::from(window.height) - bottom.unwrap_or(0.0) - BADGE_HEIGHT);
    point(px(x), px(y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn corner_positions() {
        let window = size(px(1280.0), px(800.0));
        let at = |corner| {
            let p = badge_origin(corner, window);
            (f32::from(p.x), f32::from(p.y))
        };
        assert_eq!(at(Corner::BottomRight), (1216.0, 722.0));
        assert_eq!(at(Corner::BottomLeft), (16.0, 722.0));
        assert_eq!(at(Corner::TopRight), (1216.0, 102.0));
        assert_eq!(at(Corner::TopLeft), (16.0, 102.0));
    }
}
