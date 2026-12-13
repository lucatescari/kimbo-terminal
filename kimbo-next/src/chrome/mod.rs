//! Title bar chrome: pure geometry and colour logic, no GPUI windows.

pub mod colors;
pub mod geometry;

pub use colors::{bar_background, brighten, light_color};
pub use geometry::{
    light_bounds, light_group_bounds, TrafficLight, HOVER_BRIGHTNESS, LIGHTS_LEFT, LIGHT_DIAMETER,
    LIGHT_GAP, TITLE_BAR_HEIGHT,
};
