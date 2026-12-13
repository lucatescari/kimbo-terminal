//! Title bar chrome: geometry and colour logic, glyph paths and the
//! `TitleBar` view.

pub mod colors;
pub mod geometry;
pub mod glyphs;
mod title_bar;

pub use colors::{bar_background, brighten, light_color, mix, theme_foreground};
pub use geometry::{
    light_bounds, light_group_bounds, TrafficLight, HOVER_BRIGHTNESS, LIGHTS_LEFT, LIGHT_DIAMETER,
    LIGHT_GAP, TITLE_BAR_HEIGHT,
};
pub use title_bar::{glyph_selector, TitleBar, GLYPH_FADE, LIGHT_HOVER_FADE};
