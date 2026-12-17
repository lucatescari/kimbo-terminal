//! Traffic light glyphs (close ×, minimize −, zoom arrows) as gpui paths.
//! Shapes copy the Tauri app's SVGs (`src-ui/title-bar.ts`), which use a
//! 12 x 12 viewBox, the same size as a light, so one SVG unit is one logical
//! pixel.

use gpui::{
    point, px, rgba, Bounds, LineCap, LineJoin, Path, PathBuilder, PathStyle, Pixels, Point,
    Result, Rgba, StrokeOptions,
};

use super::geometry::TrafficLight;

/// Glyph colour: rgba(0, 0, 0, 0.55).
pub fn glyph_color() -> Rgba {
    rgba(0x0000008c)
}

/// Stroke width of the close and minimize glyphs, logical pixels.
pub const GLYPH_STROKE_WIDTH: f32 = 1.2;

/// How a glyph is drawn, in light-local SVG units (0..12).
#[derive(Clone, Debug, PartialEq)]
pub enum GlyphShape {
    /// Line segments stroked with round caps.
    Lines(Vec<[(f32, f32); 2]>),
    /// Closed polygons, filled, no stroke (keeps the zoom gap crisp).
    Fills(Vec<Vec<(f32, f32)>>),
}

pub fn glyph_shape(light: TrafficLight) -> GlyphShape {
    match light {
        TrafficLight::Close => {
            GlyphShape::Lines(vec![[(3.5, 3.5), (8.5, 8.5)], [(8.5, 3.5), (3.5, 8.5)]])
        }
        TrafficLight::Minimize => GlyphShape::Lines(vec![[(3.0, 6.0), (9.0, 6.0)]]),
        TrafficLight::Zoom => GlyphShape::Fills(vec![
            vec![(3.0, 3.0), (7.7, 3.0), (3.0, 7.7)],
            vec![(9.0, 9.0), (4.3, 9.0), (9.0, 4.3)],
        ]),
    }
}

/// The glyph for `light` placed in `bounds` (the light's 12 x 12 box).
pub fn glyph_path(light: TrafficLight, bounds: Bounds<Pixels>) -> Result<Path> {
    let at = |(x, y): (f32, f32)| -> Point<Pixels> {
        point(bounds.origin.x + px(x), bounds.origin.y + px(y))
    };
    match glyph_shape(light) {
        GlyphShape::Lines(lines) => {
            let mut builder = PathBuilder::stroke(px(GLYPH_STROKE_WIDTH)).with_style(
                PathStyle::Stroke(StrokeOptions {
                    line_width: GLYPH_STROKE_WIDTH,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                }),
            );
            for [a, b] in lines {
                builder.move_to(at(a));
                builder.line_to(at(b));
            }
            builder.build()
        }
        GlyphShape::Fills(polygons) => {
            let mut builder = PathBuilder::fill();
            for polygon in polygons {
                let points: Vec<Point<Pixels>> = polygon.into_iter().map(at).collect();
                builder.add_polygon(&points, true);
            }
            builder.build()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn every_glyph_builds() {
        let b = Bounds::new(point(px(12.0), px(12.0)), size(px(12.0), px(12.0)));
        for light in TrafficLight::ALL {
            glyph_path(light, b).expect("glyph path builds");
        }
    }

    #[test]
    fn glyph_colour_is_black_at_55_percent() {
        let c = glyph_color();
        assert_eq!((c.r, c.g, c.b), (0.0, 0.0, 0.0));
        assert!((c.a - 0.55).abs() < 0.003, "alpha {}", c.a);
    }

    #[test]
    fn glyphs_stay_inside_the_light() {
        for light in TrafficLight::ALL {
            let points: Vec<(f32, f32)> = match glyph_shape(light) {
                GlyphShape::Lines(l) => l.into_iter().flatten().collect(),
                GlyphShape::Fills(p) => p.into_iter().flatten().collect(),
            };
            for (x, y) in points {
                assert!((0.0..=12.0).contains(&x) && (0.0..=12.0).contains(&y));
            }
        }
    }
}
