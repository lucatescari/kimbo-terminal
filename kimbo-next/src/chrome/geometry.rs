//! Traffic light placement, matching the Tauri title bar. Logical pixels,
//! origin at the top-left of the window.

use gpui::{point, px, size, Bounds, Pixels};

pub const TITLE_BAR_HEIGHT: f32 = 36.0;
pub const LIGHT_DIAMETER: f32 = 12.0;
pub const LIGHT_GAP: f32 = 8.0;
pub const LIGHTS_LEFT: f32 = 12.0;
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
            px((TITLE_BAR_HEIGHT - LIGHT_DIAMETER) / 2.0),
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
    fn light_x_positions_match_tauri() {
        let xs: Vec<f32> = TrafficLight::ALL
            .iter()
            .map(|l| f(light_bounds(*l).origin.x))
            .collect();
        assert_eq!(xs, vec![12.0, 32.0, 52.0]);
        for l in TrafficLight::ALL {
            let b = light_bounds(l);
            assert_eq!(f(b.size.width), 12.0);
            assert_eq!(f(b.size.height), 12.0);
        }
    }

    #[test]
    fn lights_vertically_centred() {
        for l in TrafficLight::ALL {
            assert_eq!(
                f(light_bounds(l).origin.y),
                (TITLE_BAR_HEIGHT - LIGHT_DIAMETER) / 2.0
            );
            assert_eq!(f(light_bounds(l).origin.y), 12.0);
        }
    }

    #[test]
    fn group_bounds_span_12_to_64() {
        let g = light_group_bounds();
        assert_eq!(f(g.origin.x), 12.0);
        assert_eq!(f(g.origin.x + g.size.width), 64.0);
        assert_eq!(f(g.origin.y), 12.0);
        assert_eq!(f(g.size.height), 12.0);
    }
}
