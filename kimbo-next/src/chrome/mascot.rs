//! The Kimbo badge (spec 9, ruling 4): a static `>_<` text badge in the
//! corner the settings name, over the pane. It replaces today's PNG
//! mascot; moods shown as other faces come in phase 2.

use gpui::prelude::*;
use gpui::{div, point, px, AnyElement, FontWeight, Pixels, Point, Role, Size};
use kimbo_config::look::{Corner, MascotSettings, GEIST_MONO};

use crate::look::metrics::{
    BADGE_HEIGHT, BADGE_MARGIN_BOTTOM, BADGE_MARGIN_TOP, BADGE_MARGIN_X, BADGE_RADIUS, BADGE_TEXT,
    BADGE_WIDTH, LINE, PANE_TOP,
};
use crate::look::{Look, TokenKey};

/// The badge's face (moods come in phase 2).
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

/// The badge, positioned absolutely in the window's root; `None` when the
/// mascot is turned off.
pub fn badge(settings: &MascotSettings, look: &Look) -> Option<AnyElement> {
    if !settings.enabled {
        return None;
    }
    let [left, top, right, bottom] = insets(settings.corner);
    let el = div()
        .id("mascot-badge")
        .debug_selector(|| "mascot-badge".into())
        .role(Role::Image)
        .aria_label(LABEL)
        .absolute()
        .when_some(left, |el, v| el.left(px(v)))
        .when_some(top, |el, v| el.top(px(v)))
        .when_some(right, |el, v| el.right(px(v)))
        .when_some(bottom, |el, v| el.bottom(px(v)))
        .w(px(BADGE_WIDTH))
        .h(px(BADGE_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(BADGE_RADIUS))
        .bg(look.color(TokenKey::Surface))
        .border(px(LINE))
        .border_color(look.color(TokenKey::LineStrong))
        .font_family(GEIST_MONO)
        .text_size(px(BADGE_TEXT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(look.color(TokenKey::Fg))
        .child(FACE);
    Some(el.into_any_element())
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
