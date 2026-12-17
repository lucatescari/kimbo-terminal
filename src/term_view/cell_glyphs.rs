//! Characters drawn as shapes instead of font glyphs: block elements
//! (U+2580 to U+259F), the solid box-drawing lines and rounded corners
//! (U+2500 to U+257F, without the dashed and double ones) and the
//! powerline arrows, half circles and solid corner triangles (U+E0B0 to
//! U+E0BE, without the thin corner triangles).
//!
//! A font draws these inside its own ascent and descent, at fractional
//! positions, so with a line height above 1.0 they leave gaps between
//! rows, and at a cell width that is not a whole number of device pixels
//! neighbouring blocks show a seam where their antialiased edges meet.
//! Powerline segments then show a fringe where a separator meets the
//! background of the cell before it. iTerm2 and Ghostty draw these
//! characters themselves; so does Kimbo: every shape here is computed in
//! device pixels from the cell rounded to the pixel grid
//! ([`device_cell`]), so it meets its neighbours and the cell
//! backgrounds edge to edge.

use gpui::{fill, point, px, Bounds, ContentMask, Hsla, PathBuilder, Pixels, Window};

/// One shape, in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// A filled rectangle at `alpha` times the glyph colour.
    Rect {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        alpha: f32,
    },
    /// A filled polygon.
    Fill(Vec<(f32, f32)>),
    /// An open polyline stroked `width` wide.
    Stroke { points: Vec<(f32, f32)>, width: f32 },
}

/// A cell on the device pixel grid: left, top, right, bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeviceCell {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// `v` logical pixels on the device pixel grid at `scale`.
pub fn snap(v: Pixels, scale: f32) -> f32 {
    (f32::from(v) * scale).round()
}

/// `bounds` with its edges rounded to whole device pixels. Two
/// neighbouring cells share their rounded edge, so they meet without a
/// seam.
pub fn device_cell(bounds: Bounds<Pixels>, scale: f32) -> DeviceCell {
    let br = bounds.bottom_right();
    DeviceCell {
        x0: snap(bounds.origin.x, scale),
        y0: snap(bounds.origin.y, scale),
        x1: snap(br.x, scale),
        y1: snap(br.y, scale),
    }
}

/// `bounds` with its edges on whole device pixels, in logical pixels.
pub fn snap_bounds(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let c = device_cell(bounds, scale);
    to_logical(c.x0, c.y0, c.x1, c.y1, scale)
}

fn to_logical(x0: f32, y0: f32, x1: f32, y1: f32, scale: f32) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(px(x0 / scale), px(y0 / scale)),
        point(px(x1 / scale), px(y1 / scale)),
    )
}

/// Whether `c` is drawn here rather than by the font.
pub fn is_drawn(c: char) -> bool {
    matches!(c, '\u{2580}'..='\u{259F}')
        || box_arms(c).is_some()
        || matches!(c, '\u{256D}'..='\u{2570}')
        || matches!(
            c,
            '\u{E0B0}'..='\u{E0B7}' | '\u{E0B8}' | '\u{E0BA}' | '\u{E0BC}' | '\u{E0BE}'
        )
}

/// The weight of one arm of a box-drawing character.
const NONE: u8 = 0;
const LIGHT: u8 = 1;
const HEAVY: u8 = 2;

/// The arms of a solid box-drawing character: up, right, down, left.
fn box_arms(c: char) -> Option<[u8; 4]> {
    const L: u8 = LIGHT;
    const H: u8 = HEAVY;
    const N: u8 = NONE;
    let arms = match c {
        '\u{2500}' => [N, L, N, L],
        '\u{2501}' => [N, H, N, H],
        '\u{2502}' => [L, N, L, N],
        '\u{2503}' => [H, N, H, N],
        '\u{250C}' => [N, L, L, N],
        '\u{250D}' => [N, H, L, N],
        '\u{250E}' => [N, L, H, N],
        '\u{250F}' => [N, H, H, N],
        '\u{2510}' => [N, N, L, L],
        '\u{2511}' => [N, N, L, H],
        '\u{2512}' => [N, N, H, L],
        '\u{2513}' => [N, N, H, H],
        '\u{2514}' => [L, L, N, N],
        '\u{2515}' => [L, H, N, N],
        '\u{2516}' => [H, L, N, N],
        '\u{2517}' => [H, H, N, N],
        '\u{2518}' => [L, N, N, L],
        '\u{2519}' => [L, N, N, H],
        '\u{251A}' => [H, N, N, L],
        '\u{251B}' => [H, N, N, H],
        '\u{251C}' => [L, L, L, N],
        '\u{251D}' => [L, H, L, N],
        '\u{251E}' => [H, L, L, N],
        '\u{251F}' => [L, L, H, N],
        '\u{2520}' => [H, L, H, N],
        '\u{2521}' => [H, H, L, N],
        '\u{2522}' => [L, H, H, N],
        '\u{2523}' => [H, H, H, N],
        '\u{2524}' => [L, N, L, L],
        '\u{2525}' => [L, N, L, H],
        '\u{2526}' => [H, N, L, L],
        '\u{2527}' => [L, N, H, L],
        '\u{2528}' => [H, N, H, L],
        '\u{2529}' => [H, N, L, H],
        '\u{252A}' => [L, N, H, H],
        '\u{252B}' => [H, N, H, H],
        '\u{252C}' => [N, L, L, L],
        '\u{252D}' => [N, L, L, H],
        '\u{252E}' => [N, H, L, L],
        '\u{252F}' => [N, H, L, H],
        '\u{2530}' => [N, L, H, L],
        '\u{2531}' => [N, L, H, H],
        '\u{2532}' => [N, H, H, L],
        '\u{2533}' => [N, H, H, H],
        '\u{2534}' => [L, L, N, L],
        '\u{2535}' => [L, L, N, H],
        '\u{2536}' => [L, H, N, L],
        '\u{2537}' => [L, H, N, H],
        '\u{2538}' => [H, L, N, L],
        '\u{2539}' => [H, L, N, H],
        '\u{253A}' => [H, H, N, L],
        '\u{253B}' => [H, H, N, H],
        '\u{253C}' => [L, L, L, L],
        '\u{253D}' => [L, L, L, H],
        '\u{253E}' => [L, H, L, L],
        '\u{253F}' => [L, H, L, H],
        '\u{2540}' => [H, L, L, L],
        '\u{2541}' => [L, L, H, L],
        '\u{2542}' => [H, L, H, L],
        '\u{2543}' => [H, L, L, H],
        '\u{2544}' => [H, H, L, L],
        '\u{2545}' => [L, L, H, H],
        '\u{2546}' => [L, H, H, L],
        '\u{2547}' => [H, H, L, H],
        '\u{2548}' => [L, H, H, H],
        '\u{2549}' => [H, L, H, H],
        '\u{254A}' => [H, H, H, L],
        '\u{254B}' => [H, H, H, H],
        '\u{2574}' => [N, N, N, L],
        '\u{2575}' => [L, N, N, N],
        '\u{2576}' => [N, L, N, N],
        '\u{2577}' => [N, N, L, N],
        '\u{2578}' => [N, N, N, H],
        '\u{2579}' => [H, N, N, N],
        '\u{257A}' => [N, H, N, N],
        '\u{257B}' => [N, N, H, N],
        '\u{257C}' => [N, H, N, L],
        '\u{257D}' => [L, N, H, N],
        '\u{257E}' => [N, L, N, H],
        '\u{257F}' => [H, N, L, N],
        _ => return None,
    };
    Some(arms)
}

/// The light line's thickness in device pixels at `scale`: one logical
/// pixel, at least one device pixel. A heavy line is twice that.
pub fn light_thickness(scale: f32) -> f32 {
    scale.round().max(1.0)
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Shape {
    Shape::Rect {
        x0,
        y0,
        x1,
        y1,
        alpha: 1.0,
    }
}

/// The shapes that draw `c` in `cell`, with light lines `light` device
/// pixels thick. Empty for a character not drawn here.
pub fn shapes(c: char, cell: DeviceCell, light: f32) -> Vec<Shape> {
    let DeviceCell { x0, y0, x1, y1 } = cell;
    let (w, h) = (x1 - x0, y1 - y0);
    // A fraction of the cell, on the device pixel grid.
    let x = |f: f32| x0 + (w * f).round();
    let y = |f: f32| y0 + (h * f).round();
    let block = |fx0: f32, fy0: f32, fx1: f32, fy1: f32| rect(x(fx0), y(fy0), x(fx1), y(fy1));
    let shade = |alpha: f32| Shape::Rect {
        x0,
        y0,
        x1,
        y1,
        alpha,
    };
    let eighth = |n: u32| n as f32 / 8.0;
    match c {
        '\u{2580}' => vec![block(0.0, 0.0, 1.0, 0.5)],
        '\u{2581}'..='\u{2588}' => {
            let n = c as u32 - 0x2580;
            vec![block(0.0, 1.0 - eighth(n), 1.0, 1.0)]
        }
        '\u{2589}'..='\u{258F}' => {
            let n = 8 - (c as u32 - 0x2588);
            vec![block(0.0, 0.0, eighth(n), 1.0)]
        }
        '\u{2590}' => vec![block(0.5, 0.0, 1.0, 1.0)],
        '\u{2591}' => vec![shade(0.25)],
        '\u{2592}' => vec![shade(0.5)],
        '\u{2593}' => vec![shade(0.75)],
        '\u{2594}' => vec![block(0.0, 0.0, 1.0, eighth(1))],
        '\u{2595}' => vec![block(eighth(7), 0.0, 1.0, 1.0)],
        '\u{2596}'..='\u{259F}' => {
            // Upper left, upper right, lower left, lower right.
            let [ul, ur, ll, lr] = match c {
                '\u{2596}' => [false, false, true, false],
                '\u{2597}' => [false, false, false, true],
                '\u{2598}' => [true, false, false, false],
                '\u{2599}' => [true, false, true, true],
                '\u{259A}' => [true, false, false, true],
                '\u{259B}' => [true, true, true, false],
                '\u{259C}' => [true, true, false, true],
                '\u{259D}' => [false, true, false, false],
                '\u{259E}' => [false, true, true, false],
                _ => [false, true, true, true],
            };
            let mut out = Vec::new();
            if ul {
                out.push(block(0.0, 0.0, 0.5, 0.5));
            }
            if ur {
                out.push(block(0.5, 0.0, 1.0, 0.5));
            }
            if ll {
                out.push(block(0.0, 0.5, 0.5, 1.0));
            }
            if lr {
                out.push(block(0.5, 0.5, 1.0, 1.0));
            }
            out
        }
        '\u{256D}'..='\u{2570}' => rounded_corner(c, cell, light),
        '\u{E0B0}'..='\u{E0BE}' => powerline(c, cell, light),
        _ => match box_arms(c) {
            Some(arms) => box_lines(arms, cell, light),
            None => Vec::new(),
        },
    }
}

/// Where a line `thickness` thick is centred in `[start, end)`: its first
/// device pixel.
fn centred(start: f32, end: f32, thickness: f32) -> f32 {
    start + ((end - start - thickness) / 2.0).floor()
}

/// A solid box-drawing character: a centre box where the lines cross,
/// as wide as the vertical line and as tall as the horizontal one, and
/// each arm from its edge of the cell to that box. No pixel is painted
/// twice, so a translucent colour (a dimmed pane) stays even.
fn box_lines(arms: [u8; 4], cell: DeviceCell, light: f32) -> Vec<Shape> {
    let DeviceCell { x0, y0, x1, y1 } = cell;
    let thick = |weight: u8| match weight {
        HEAVY => light * 2.0,
        LIGHT => light,
        _ => 0.0,
    };
    let [up, right, down, left] = arms.map(thick);
    let (v, hz) = (up.max(down), left.max(right));
    // The centre box: a lone line's own thickness both ways.
    let bw = if v > 0.0 { v } else { hz };
    let bh = if hz > 0.0 { hz } else { v };
    let (bx, by) = (centred(x0, x1, bw), centred(y0, y1, bh));
    let vx = |t: f32| centred(x0, x1, t);
    let hy = |t: f32| centred(y0, y1, t);
    let mut out = vec![rect(bx, by, bx + bw, by + bh)];
    if up > 0.0 {
        out.push(rect(vx(up), y0, vx(up) + up, by));
    }
    if down > 0.0 {
        out.push(rect(vx(down), by + bh, vx(down) + down, y1));
    }
    if left > 0.0 {
        out.push(rect(x0, hy(left), bx, hy(left) + left));
    }
    if right > 0.0 {
        out.push(rect(bx + bw, hy(right), x1, hy(right) + right));
    }
    out
}

/// Points along the quarter ellipse around `(cx, cy)` from angle `from` to
/// `to` (radians, y down).
fn arc(cx: f32, cy: f32, rx: f32, ry: f32, from: f32, to: f32, out: &mut Vec<(f32, f32)>) {
    const STEPS: usize = 24;
    for i in 0..=STEPS {
        let t = from + (to - from) * i as f32 / STEPS as f32;
        out.push((cx + rx * t.cos(), cy + ry * t.sin()));
    }
}

/// ╭ ╮ ╯ ╰: a light line from the middle of one edge, round the corner,
/// to the middle of the other, as a stroke centred on the light lines'
/// centres so it meets ─ and │ exactly.
fn rounded_corner(c: char, cell: DeviceCell, light: f32) -> Vec<Shape> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let DeviceCell { x0, y0, x1, y1 } = cell;
    let cx = centred(x0, x1, light) + light / 2.0;
    let cy = centred(y0, y1, light) + light / 2.0;
    let r = ((x1 - x0).min(y1 - y0) / 2.0).max(light);
    let mut points = Vec::new();
    match c {
        // ╭ down and right: from the right edge to the bottom edge.
        '\u{256D}' => {
            points.push((x1, cy));
            arc(cx + r, cy + r, r, r, -FRAC_PI_2, -PI, &mut points);
            points.push((cx, y1));
        }
        // ╮ down and left.
        '\u{256E}' => {
            points.push((x0, cy));
            arc(cx - r, cy + r, r, r, -FRAC_PI_2, 0.0, &mut points);
            points.push((cx, y1));
        }
        // ╯ up and left.
        '\u{256F}' => {
            points.push((x0, cy));
            arc(cx - r, cy - r, r, r, FRAC_PI_2, 0.0, &mut points);
            points.push((cx, y0));
        }
        // ╰ up and right.
        _ => {
            points.push((x1, cy));
            arc(cx + r, cy - r, r, r, FRAC_PI_2, PI, &mut points);
            points.push((cx, y0));
        }
    }
    vec![Shape::Stroke {
        points,
        width: light,
    }]
}

/// The powerline separators: the solid and thin arrows, the half circles
/// and the solid corner triangles, each spanning the whole cell.
fn powerline(c: char, cell: DeviceCell, light: f32) -> Vec<Shape> {
    use std::f32::consts::FRAC_PI_2;
    let DeviceCell { x0, y0, x1, y1 } = cell;
    let (w, h) = (x1 - x0, y1 - y0);
    let cy = y0 + h / 2.0;
    let stroke = |points: Vec<(f32, f32)>| Shape::Stroke {
        points,
        width: light,
    };
    match c {
        '\u{E0B0}' => vec![Shape::Fill(vec![(x0, y0), (x1, cy), (x0, y1)])],
        '\u{E0B1}' => vec![stroke(vec![(x0, y0), (x1, cy), (x0, y1)])],
        '\u{E0B2}' => vec![Shape::Fill(vec![(x1, y0), (x0, cy), (x1, y1)])],
        '\u{E0B3}' => vec![stroke(vec![(x1, y0), (x0, cy), (x1, y1)])],
        // Right half circle, its flat side on the left edge.
        '\u{E0B4}' | '\u{E0B5}' => {
            let mut points = Vec::new();
            arc(x0, cy, w, h / 2.0, -FRAC_PI_2, FRAC_PI_2, &mut points);
            if c == '\u{E0B4}' {
                vec![Shape::Fill(points)]
            } else {
                vec![stroke(points)]
            }
        }
        // Left half circle, its flat side on the right edge.
        '\u{E0B6}' | '\u{E0B7}' => {
            let mut points = Vec::new();
            arc(
                x1,
                cy,
                w,
                h / 2.0,
                -FRAC_PI_2,
                -3.0 * FRAC_PI_2,
                &mut points,
            );
            if c == '\u{E0B6}' {
                vec![Shape::Fill(points)]
            } else {
                vec![stroke(points)]
            }
        }
        '\u{E0B8}' => vec![Shape::Fill(vec![(x0, y0), (x1, y1), (x0, y1)])],
        '\u{E0BA}' => vec![Shape::Fill(vec![(x1, y0), (x1, y1), (x0, y1)])],
        '\u{E0BC}' => vec![Shape::Fill(vec![(x0, y0), (x1, y0), (x0, y1)])],
        '\u{E0BE}' => vec![Shape::Fill(vec![(x0, y0), (x1, y0), (x1, y1)])],
        _ => Vec::new(),
    }
}

/// Paints `c` in the cell at `bounds` in `color`, clipped to the cell.
pub fn paint(c: char, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let cell = device_cell(bounds, scale);
    let clip = to_logical(cell.x0, cell.y0, cell.x1, cell.y1, scale);
    let to_point = |(x, y): (f32, f32)| point(px(x / scale), px(y / scale));
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        for shape in shapes(c, cell, light_thickness(scale)) {
            match shape {
                Shape::Rect {
                    x0,
                    y0,
                    x1,
                    y1,
                    alpha,
                } => {
                    let mut color = color;
                    color.a *= alpha;
                    window.paint_quad(fill(to_logical(x0, y0, x1, y1, scale), color));
                }
                Shape::Fill(points) => {
                    let mut builder = PathBuilder::fill();
                    let points: Vec<_> = points.into_iter().map(to_point).collect();
                    builder.add_polygon(&points, true);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color);
                    }
                }
                Shape::Stroke { points, width } => {
                    let mut builder = PathBuilder::stroke(px(width / scale));
                    let mut points = points.into_iter().map(to_point);
                    if let Some(first) = points.next() {
                        builder.move_to(first);
                        for p in points {
                            builder.line_to(p);
                        }
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16 x 42 device pixel cell at (30, 84): the shape of Geist Mono
    /// 13 at line height 1.6 on a 2x display, rounded.
    const CELL: DeviceCell = DeviceCell {
        x0: 30.0,
        y0: 84.0,
        x1: 46.0,
        y1: 126.0,
    };

    fn rects(c: char) -> Vec<(f32, f32, f32, f32)> {
        shapes(c, CELL, 2.0)
            .into_iter()
            .map(|s| match s {
                Shape::Rect { x0, y0, x1, y1, .. } => (x0, y0, x1, y1),
                other => panic!("{c:?} drew {other:?}, not a rectangle"),
            })
            .collect()
    }

    #[test]
    fn snapping_shares_edges_between_neighbours() {
        let w = px(7.8);
        let a = Bounds::new(point(px(14.0), px(0.0)), gpui::size(w, px(21.0)));
        let b = Bounds::new(point(px(14.0) + w, px(0.0)), gpui::size(w, px(21.0)));
        let (a, b) = (device_cell(a, 2.0), device_cell(b, 2.0));
        assert_eq!(a.x1, b.x0);
        assert_eq!(a.x1, (2.0f32 * (14.0 + 7.8)).round());
    }

    #[test]
    fn full_block_is_the_whole_cell() {
        assert_eq!(rects('█'), vec![(30.0, 84.0, 46.0, 126.0)]);
    }

    #[test]
    fn halves_eighths_and_quadrants() {
        assert_eq!(rects('▀'), vec![(30.0, 84.0, 46.0, 105.0)]);
        assert_eq!(rects('▄'), vec![(30.0, 105.0, 46.0, 126.0)]);
        assert_eq!(rects('▌'), vec![(30.0, 84.0, 38.0, 126.0)]);
        assert_eq!(rects('▐'), vec![(38.0, 84.0, 46.0, 126.0)]);
        // ▁ one eighth from the bottom, ▉ seven eighths from the left.
        assert_eq!(rects('▁'), vec![(30.0, 121.0, 46.0, 126.0)]);
        assert_eq!(rects('▉'), vec![(30.0, 84.0, 44.0, 126.0)]);
        // ▛ upper left, upper right, lower left.
        assert_eq!(
            rects('▛'),
            vec![
                (30.0, 84.0, 38.0, 105.0),
                (38.0, 84.0, 46.0, 105.0),
                (30.0, 105.0, 38.0, 126.0),
            ]
        );
        assert_eq!(rects('▗'), vec![(38.0, 105.0, 46.0, 126.0)]);
    }

    #[test]
    fn shades_are_the_whole_cell_translucent() {
        let alphas: Vec<f32> = ['░', '▒', '▓']
            .into_iter()
            .flat_map(|c| shapes(c, CELL, 2.0))
            .map(|s| match s {
                Shape::Rect { alpha, .. } => alpha,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(alphas, vec![0.25, 0.5, 0.75]);
    }

    #[test]
    fn box_lines_cross_at_the_centre_and_reach_the_edges() {
        // Every pixel a line covers, counted: each must be painted once.
        fn coverage(c: char) -> std::collections::BTreeMap<(i32, i32), u32> {
            let mut out = std::collections::BTreeMap::new();
            for (x0, y0, x1, y1) in rects(c) {
                for y in y0 as i32..y1 as i32 {
                    for x in x0 as i32..x1 as i32 {
                        *out.entry((x, y)).or_insert(0) += 1;
                    }
                }
            }
            out
        }
        let column = |x0: i32, x1: i32| {
            (84..126)
                .flat_map(move |y| (x0..x1).map(move |x| (x, y)))
                .collect::<std::collections::BTreeSet<_>>()
        };
        let row = |y0: i32, y1: i32| {
            (y0..y1)
                .flat_map(|y| (30..46).map(move |x| (x, y)))
                .collect::<std::collections::BTreeSet<_>>()
        };
        for c in ['│', '─', '┼', '┌', '┃', '╋', '┝', '╽'] {
            assert!(coverage(c).values().all(|n| *n == 1), "{c:?} overlaps");
        }
        let keys = |c| {
            coverage(c)
                .into_keys()
                .collect::<std::collections::BTreeSet<_>>()
        };
        // │ runs the full height, two pixels wide, centred; ─ the full
        // width; ┼ is both; ┃ is twice as thick.
        assert_eq!(keys('│'), column(37, 39));
        assert_eq!(keys('─'), row(104, 106));
        let cross: std::collections::BTreeSet<_> =
            column(37, 39).union(&row(104, 106)).copied().collect();
        assert_eq!(keys('┼'), cross);
        assert_eq!(keys('┃'), column(36, 40));
        // ┌: from the centre box right and down, nothing up or left.
        let corner = keys('┌');
        assert!(
            corner.contains(&(37, 104))
                && corner.contains(&(45, 105))
                && corner.contains(&(38, 125))
        );
        assert!(!corner.contains(&(37, 103)) && !corner.contains(&(36, 104)));
    }

    #[test]
    fn solid_separator_spans_the_cell() {
        assert_eq!(
            shapes('\u{E0B0}', CELL, 2.0),
            vec![Shape::Fill(vec![
                (30.0, 84.0),
                (46.0, 105.0),
                (30.0, 126.0)
            ])]
        );
        assert_eq!(
            shapes('\u{E0B2}', CELL, 2.0),
            vec![Shape::Fill(vec![
                (46.0, 84.0),
                (30.0, 105.0),
                (46.0, 126.0)
            ])]
        );
    }

    #[test]
    fn half_circles_touch_their_flat_edge_top_and_bottom() {
        for (c, flat) in [('\u{E0B4}', 30.0), ('\u{E0B6}', 46.0)] {
            let Shape::Fill(points) = &shapes(c, CELL, 2.0)[0] else {
                panic!("{c:?} is not filled");
            };
            let first = points[0];
            let last = *points.last().expect("points");
            assert!((first.0 - flat).abs() < 0.01 && (first.1 - 84.0).abs() < 0.01);
            assert!((last.0 - flat).abs() < 0.01 && (last.1 - 126.0).abs() < 0.01);
        }
    }

    #[test]
    fn drawn_set() {
        for c in [
            '█', '▛', '░', '─', '┃', '╭', '\u{E0B0}', '\u{E0B6}', '\u{E0BC}',
        ] {
            assert!(is_drawn(c), "{c:?}");
        }
        // Dashed and double lines, and other Nerd Font icons, stay with
        // the font.
        for c in ['┄', '═', '║', 'a', '\u{E0A0}', '\u{E0B9}', '\u{F015}'] {
            assert!(!is_drawn(c), "{c:?}");
        }
    }
}
