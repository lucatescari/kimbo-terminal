//! Traffic light placement and the two chrome rows, from the design's
//! metrics (`look::metrics`, the only place the numbers live). Logical
//! pixels, origin at the top-left of the window.

use gpui::{point, px, size, Bounds, Pixels};

use crate::look::metrics;
pub use crate::look::metrics::{TAB_ROW_HEIGHT, TAB_ROW_TOP, TITLE_BAR_HEIGHT};

pub const LIGHT_DIAMETER: f32 = metrics::LIGHT_SIZE;
pub const LIGHT_GAP: f32 = metrics::LIGHT_GAP;
pub const LIGHTS_LEFT: f32 = metrics::LIGHT_FIRST_X;
pub const HOVER_BRIGHTNESS: f32 = 0.92;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrafficLight {
    Close,
    Minimize,
    Zoom,
}

impl TrafficLight {
    pub const ALL: [TrafficLight; 3] = [
        TrafficLight::Close,
        TrafficLight::Minimize,
        TrafficLight::Zoom,
    ];
}

pub fn light_bounds(light: TrafficLight) -> Bounds<Pixels> {
    let index = match light {
        TrafficLight::Close => 0.0,
        TrafficLight::Minimize => 1.0,
        TrafficLight::Zoom => 2.0,
    };
    Bounds::new(
        point(
            px(LIGHTS_LEFT + index * (LIGHT_DIAMETER + LIGHT_GAP)),
            px(metrics::LIGHT_CENTRE_Y - LIGHT_DIAMETER / 2.0),
        ),
        size(px(LIGHT_DIAMETER), px(LIGHT_DIAMETER)),
    )
}

pub fn light_group_bounds() -> Bounds<Pixels> {
    light_bounds(TrafficLight::Close).union(&light_bounds(TrafficLight::Zoom))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(p: Pixels) -> f32 {
        f32::from(p)
    }

    #[test]
    fn light_x_positions_match_the_boards() {
        let xs: Vec<f32> = TrafficLight::ALL
            .iter()
            .map(|l| f(light_bounds(*l).origin.x))
            .collect();
        assert_eq!(xs, vec![16.0, 36.0, 56.0]);
        for l in TrafficLight::ALL {
            let b = light_bounds(l);
            assert_eq!(f(b.size.width), 12.0);
            assert_eq!(f(b.size.height), 12.0);
        }
    }

    #[test]
    fn lights_centred_at_y_22() {
        for l in TrafficLight::ALL {
            assert_eq!(f(light_bounds(l).origin.y), 16.0);
            assert_eq!(f(light_bounds(l).center().y), 22.0);
        }
    }

    #[test]
    fn group_bounds_span_16_to_68() {
        let g = light_group_bounds();
        assert_eq!(f(g.origin.x), 16.0);
        assert_eq!(f(g.origin.x + g.size.width), 68.0);
        assert_eq!(f(g.origin.y), 16.0);
        assert_eq!(f(g.size.height), 12.0);
    }

    #[test]
    fn rows_are_44_tall_with_the_tab_row_at_45() {
        assert_eq!(TITLE_BAR_HEIGHT, 44.0);
        assert_eq!(TAB_ROW_TOP, 45.0);
        assert_eq!(TAB_ROW_HEIGHT, 44.0);
        assert_eq!(LIGHTS_LEFT, 16.0);
        assert_eq!(LIGHT_DIAMETER, 12.0);
        assert_eq!(LIGHT_GAP, 8.0);
    }
}
