//! The window chrome of spec 9: the title bar, the tab row, the pane head,
//! the status bar and the Kimbo badge, their geometry and colour logic, and
//! the traffic light glyph paths.

pub mod colors;
pub mod geometry;
pub mod glyphs;
pub mod mascot;
pub mod pane_head;
pub mod scrollbar;
pub mod status_bar;
pub mod tab_motion;
pub mod tab_rename;
pub mod tab_row;
pub mod terminal_menu;
mod title_bar;

use gpui::prelude::*;
use gpui::{div, px, App, Div, Window};

pub use colors::{
    bar_background, bar_divider, bar_edge, brighten, glass_view_tint, light_color, light_ring, mix,
    tab_fill, tab_ring, theme_foreground, GLASS_FILL, GLASS_NATIVE_FILL, GLASS_TINT,
    GLASS_VIEW_TINT,
};
pub use geometry::{
    light_bounds, light_group_bounds, TrafficLight, HOVER_BRIGHTNESS, LIGHTS_LEFT, LIGHT_DIAMETER,
    LIGHT_GAP, TAB_ROW_HEIGHT, TAB_ROW_TOP, TITLE_BAR_HEIGHT,
};
pub use tab_row::tab_row;
pub use title_bar::{
    glyph_selector, TitleBar, GLYPH_FADE, LIGHT_HOVER_FADE, TITLE_APP, TITLE_INSET,
    TITLE_INSET_LEFT,
};

use crate::controls::{perform, WindowControl};
use crate::look::metrics::LINE;
use crate::look::{Look, TokenKey};

/// A press on empty title bar or tab row space.
///
/// Drag versus double-click: the first press (`click_count == 1`) starts
/// a native window move. AppKit's drag loop returns at once when the
/// mouse does not move, so a click still registers. The second press of
/// a double-click (`click_count == 2`) runs the user's title bar
/// double-click setting and does not start another move, which is what
/// a native title bar does and what Tauri's drag region did
/// (`detail === 2` toggles, otherwise `startDragging`). Later presses of
/// a triple-click do nothing.
pub(crate) fn drag_press(click_count: usize, window: &mut Window, cx: &mut App) {
    match click_count {
        1 => perform(WindowControl::StartMove, window, cx),
        2 => perform(WindowControl::TitlebarDoubleClick, window, cx),
        _ => {}
    }
}

/// The 1 px line under a bar row (title bar, tab row): `line` over the
/// bar's background ([`colors::bar_background`]), so it follows the glass
/// tab bar; `line` is `None` for no line.
pub(crate) fn bar_hairline(look: &Look, line: Option<gpui::Rgba>) -> Div {
    div()
        .flex_none()
        .w_full()
        .h(px(LINE))
        .bg(colors::bar_background(look))
        .when_some(line, |el, line| el.child(div().size_full().bg(line)))
}

/// The 1 px `line` under a chrome row: `line` over `chrome`, as the boards
/// composite it.
pub(crate) fn hairline(look: &Look) -> Div {
    div()
        .flex_none()
        .w_full()
        .h(px(LINE))
        .bg(look.color(TokenKey::Chrome))
        .child(div().size_full().bg(look.color(TokenKey::Line)))
}
