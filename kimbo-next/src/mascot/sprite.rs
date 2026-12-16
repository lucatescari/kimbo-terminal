//! Kimbo's picture as today draws it (`src-ui/kimbo.css`): one of three
//! PNGs contained in a 56 x 56 box, under a drop shadow, dimmed for sad and
//! sleepy, moved by the mood's CSS transform.
//!
//! gpui draws images untransformed, so the transform is applied here, on
//! the CPU: the PNG is decoded once (with the `image` crate the inline
//! images already use), drawn into its box with the filter and the shadow
//! at the window's scale (a "base", cached), and each frame resamples the
//! base through the pose's translate, rotate and scale into a small image
//! gpui paints. As in CSS, the filter (shadow included) is applied before
//! the transform, so the shadow turns with the picture.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{AssetSource as _, RenderImage};
use image::{Frame, RgbaImage};

use super::motion::Transform;
use super::Mood;
use crate::look::icons::KimboAssets;

/// The box the picture is contained in (today's `.kimbo` 56 x 56).
pub const BOX: f32 = 56.0;
/// The PNGs' size in pixels.
pub const PNG_SIZE: (u32, u32) = (673, 581);
/// Room around the box that a drawn frame covers: the shadow and the
/// motion (the bounce rises 12 px, the tilt turns 12 degrees).
pub const ROOM: f32 = 32.0;
/// Room around the box in a base: the drag shadow's blur (12 px) and
/// offset (4 px) fade out well inside it.
const SHADOW_ROOM: f32 = 24.0;

/// One of today's three expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Picture {
    /// `kimbo_normal.png`: idle, sleepy, focused and sad.
    Normal,
    /// `kimbo_happy.png`: happy, love and excited.
    Happy,
    /// `kimbo_surprised.png`: wave and curious.
    Surprised,
}

impl Picture {
    pub const ALL: [Picture; 3] = [Picture::Normal, Picture::Happy, Picture::Surprised];

    pub fn for_mood(mood: Mood) -> Picture {
        match mood {
            Mood::Idle | Mood::Sleepy | Mood::Focused | Mood::Sad => Picture::Normal,
            Mood::Happy | Mood::Love | Mood::Excited => Picture::Happy,
            Mood::Wave | Mood::Curious => Picture::Surprised,
        }
    }

    /// The asset path [`KimboAssets`] serves it at, in the Classic skin.
    pub fn path(self) -> &'static str {
        super::skin::skin(super::skin::DEFAULT_SKIN).path(self)
    }
}

/// Today's per-mood CSS filter: `saturate()` then `brightness()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filter {
    pub saturate: f32,
    pub brightness: f32,
}

impl Filter {
    pub const NONE: Filter = Filter {
        saturate: 1.0,
        brightness: 1.0,
    };
    /// `.mood-sad`: `saturate(0.7) brightness(0.9)`.
    pub const SAD: Filter = Filter {
        saturate: 0.7,
        brightness: 0.9,
    };
    /// `.mood-sleepy`: `brightness(0.85)`.
    pub const SLEEPY: Filter = Filter {
        saturate: 1.0,
        brightness: 0.85,
    };

    pub fn for_mood(mood: Mood) -> Filter {
        match mood {
            Mood::Sad => Filter::SAD,
            Mood::Sleepy => Filter::SLEEPY,
            _ => Filter::NONE,
        }
    }

    /// The colour `c` (premultiplied, 0 to 1) through the filter (CSS's
    /// `saturate` matrix, in sRGB as CSS filter functions are).
    fn apply(self, c: [f32; 4]) -> [f32; 4] {
        if self == Filter::NONE {
            return c;
        }
        let s = self.saturate;
        let [r, g, b, a] = c;
        let r2 = (0.213 + 0.787 * s) * r + (0.715 - 0.715 * s) * g + (0.072 - 0.072 * s) * b;
        let g2 = (0.213 - 0.213 * s) * r + (0.715 + 0.285 * s) * g + (0.072 - 0.072 * s) * b;
        let b2 = (0.213 - 0.213 * s) * r + (0.715 - 0.715 * s) * g + (0.072 + 0.928 * s) * b;
        let k = self.brightness;
        let clamp = |v: f32| (v * k).clamp(0.0, a);
        [clamp(r2), clamp(g2), clamp(b2), a]
    }
}

/// A CSS `drop-shadow(0 <dy> <blur> rgba(0, 0, 0, <alpha>))`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub dy: f32,
    pub blur: f32,
    pub alpha: f32,
}

impl Shadow {
    /// `.kimbo`: `drop-shadow(0 2px 6px rgba(0,0,0,0.4))`.
    pub const REST: Shadow = Shadow {
        dy: 2.0,
        blur: 6.0,
        alpha: 0.4,
    };
    /// `.kimbo.dragging`: `drop-shadow(0 4px 12px rgba(0,0,0,0.6))`.
    pub const DRAG: Shadow = Shadow {
        dy: 4.0,
        blur: 12.0,
        alpha: 0.6,
    };
}

/// What a frame shows before its transform: the picture, its filter and
/// its shadow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dress {
    /// The skin's index in [`super::skin::all`].
    pub skin: usize,
    pub picture: Picture,
    pub filter: Filter,
    pub shadow: Shadow,
}

impl Dress {
    /// In the default skin.
    pub fn new(mood: Mood, dragging: bool) -> Dress {
        Dress {
            skin: super::skin::index_of(super::skin::DEFAULT_SKIN),
            picture: Picture::for_mood(mood),
            filter: Filter::for_mood(mood),
            shadow: if dragging { Shadow::DRAG } else { Shadow::REST },
        }
    }

    /// In the skin `id` names (the default for an unknown id).
    pub fn in_skin(self, id: &str) -> Dress {
        Dress {
            skin: super::skin::index_of(id),
            ..self
        }
    }

    /// The asset path of its picture.
    pub fn path(self) -> &'static str {
        super::skin::at(self.skin).path(self.picture)
    }

    fn key(self, scale: f32) -> BaseKey {
        let q = |v: f32| (v * 1000.0).round() as i32;
        BaseKey(
            self.path(),
            [
                q(self.filter.saturate),
                q(self.filter.brightness),
                q(self.shadow.dy),
                q(self.shadow.blur),
                q(self.shadow.alpha),
                q(scale),
            ],
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BaseKey(&'static str, [i32; 6]);

/// Premultiplied RGBA, 0 to 1.
type Px = [f32; 4];

/// A decoded PNG, premultiplied.
struct Decoded {
    w: usize,
    h: usize,
    px: Vec<Px>,
}

fn decoded(path: &'static str) -> &'static Decoded {
    static ALL: OnceLock<Mutex<HashMap<&'static str, &'static Decoded>>> = OnceLock::new();
    let all = ALL.get_or_init(Default::default);
    if let Some(d) = all.lock().ok().and_then(|a| a.get(path).copied()) {
        return d;
    }
    let bytes = KimboAssets
        .load(path)
        .ok()
        .flatten()
        .expect("the mascot PNGs are bundled");
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .expect("the bundled mascot PNG decodes")
        .into_rgba8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let px = img
        .pixels()
        .map(|p| {
            let a = f32::from(p.0[3]) / 255.0;
            let c = |v: u8| f32::from(v) / 255.0 * a;
            [c(p.0[0]), c(p.0[1]), c(p.0[2]), a]
        })
        .collect();
    // Decoded once per picture for the life of the app (a few skins).
    let d: &'static Decoded = Box::leak(Box::new(Decoded { w, h, px }));
    if let Ok(mut a) = all.lock() {
        a.insert(path, d);
    }
    d
}

/// A dressed picture in its box at one scale, before any transform.
struct Base {
    /// Its side, in device pixels (a square).
    n: usize,
    px: Vec<Px>,
}

impl Base {
    /// The bilinear sample at `(x, y)` (device pixels, pixel centres at
    /// half steps); transparent outside.
    fn sample(&self, x: f32, y: f32) -> Px {
        let (x, y) = (x - 0.5, y - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let n = self.n as isize;
        let at = |xi: isize, yi: isize| -> Px {
            if xi < 0 || yi < 0 || xi >= n || yi >= n {
                [0.0; 4]
            } else {
                self.px[(yi * n + xi) as usize]
            }
        };
        let (a, b, c, d) = (
            at(x0, y0),
            at(x0 + 1, y0),
            at(x0, y0 + 1),
            at(x0 + 1, y0 + 1),
        );
        let mut out = [0.0; 4];
        for i in 0..4 {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            out[i] = top + (bottom - top) * fy;
        }
        out
    }
}

/// Where the contained picture lies in its box: (x, y, width, height) in
/// points from the box's top left (`background-size: contain`, centred).
pub fn contained_rect() -> (f32, f32, f32, f32) {
    contained_in_box(PNG_SIZE.0 as f32, PNG_SIZE.1 as f32)
}

/// [`contained_rect`] for a picture `w` x `h` (a skin's PNGs may have
/// their own size).
pub fn contained_in_box(w: f32, h: f32) -> (f32, f32, f32, f32) {
    if w >= h {
        let height = BOX * h / w;
        (0.0, (BOX - height) / 2.0, BOX, height)
    } else {
        let width = BOX * w / h;
        ((BOX - width) / 2.0, 0.0, width, BOX)
    }
}

/// Area-averages `src` into a `w` x `h` image (the browser's high
/// quality downscale, closely enough).
fn resample(src: &Decoded, w: usize, h: usize) -> Vec<Px> {
    // Per output index: (first source index, weights).
    fn spans(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
        let ratio = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let (a, b) = (i as f32 * ratio, (i + 1) as f32 * ratio);
                let first = a.floor() as usize;
                let last = (b.ceil() as usize).min(from);
                let weights = (first..last)
                    .map(|s| ((s + 1) as f32).min(b) - (s as f32).max(a))
                    .map(|wgt| wgt / ratio)
                    .collect();
                (first, weights)
            })
            .collect()
    }
    let xs = spans(src.w, w);
    let ys = spans(src.h, h);
    let mut rows = vec![[0.0f32; 4]; w * src.h];
    for y in 0..src.h {
        let line = &src.px[y * src.w..(y + 1) * src.w];
        for (x, (first, weights)) in xs.iter().enumerate() {
            let mut acc = [0.0f32; 4];
            for (k, wgt) in weights.iter().enumerate() {
                let p = line[first + k];
                for i in 0..4 {
                    acc[i] += p[i] * wgt;
                }
            }
            rows[y * w + x] = acc;
        }
    }
    let mut out = vec![[0.0f32; 4]; w * h];
    for (y, (first, weights)) in ys.iter().enumerate() {
        for x in 0..w {
            let mut acc = [0.0f32; 4];
            for (k, wgt) in weights.iter().enumerate() {
                let p = rows[(first + k) * w + x];
                for i in 0..4 {
                    acc[i] += p[i] * wgt;
                }
            }
            out[y * w + x] = acc;
        }
    }
    out
}

/// A Gaussian blur (standard deviation `sigma` pixels) of the `n` x `n`
/// plane `a`, separable.
fn blur(a: &[f32], n: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return a.to_vec();
    }
    let r = (sigma * 3.0).ceil() as isize;
    let mut kernel: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= sum);
    let pass = |src: &[f32], horizontal: bool| {
        let mut out = vec![0.0f32; n * n];
        for y in 0..n {
            for x in 0..n {
                let mut acc = 0.0;
                for (k, w) in kernel.iter().enumerate() {
                    let o = k as isize - r;
                    let (sx, sy) = if horizontal {
                        (x as isize + o, y as isize)
                    } else {
                        (x as isize, y as isize + o)
                    };
                    if sx >= 0 && sy >= 0 && (sx as usize) < n && (sy as usize) < n {
                        acc += src[sy as usize * n + sx as usize] * w;
                    }
                }
                out[y * n + x] = acc;
            }
        }
        out
    };
    pass(&pass(a, true), false)
}

fn build_base(dress: Dress, scale: f32) -> Base {
    let n = ((BOX + 2.0 * SHADOW_ROOM) * scale).round() as usize;
    let source = decoded(dress.path());
    let (left, top, width, height) = contained_in_box(source.w as f32, source.h as f32);
    let (rw, rh) = (
        (width * scale).round() as usize,
        (height * scale).round() as usize,
    );
    let (x0, y0) = (
        ((SHADOW_ROOM + left) * scale).round() as usize,
        ((SHADOW_ROOM + top) * scale).round() as usize,
    );
    let picture = resample(source, rw, rh);
    let mut img = vec![[0.0f32; 4]; n * n];
    for y in 0..rh {
        for x in 0..rw {
            img[(y0 + y) * n + x0 + x] = dress.filter.apply(picture[y * rw + x]);
        }
    }
    // The shadow: the alpha, blurred (CSS's blur radius is twice the
    // standard deviation), moved down, in black at the shadow's alpha.
    let alpha: Vec<f32> = img.iter().map(|p| p[3]).collect();
    let blurred = blur(&alpha, n, dress.shadow.blur / 2.0 * scale);
    let dy = dress.shadow.dy * scale;
    let (dy0, fy) = (dy.floor() as isize, dy - dy.floor());
    let at = |x: usize, y: isize| -> f32 {
        if y < 0 || y as usize >= n {
            0.0
        } else {
            blurred[y as usize * n + x]
        }
    };
    let mut px = Vec::with_capacity(n * n);
    for y in 0..n {
        for x in 0..n {
            let sy = y as isize - dy0;
            let shade = at(x, sy) * (1.0 - fy) + at(x, sy - 1) * fy;
            let shadow_a = (shade * dress.shadow.alpha).clamp(0.0, 1.0);
            let p = img[y * n + x];
            let under = 1.0 - p[3];
            px.push([p[0], p[1], p[2], p[3] + shadow_a * under]);
        }
    }
    Base { n, px }
}

fn base(dress: Dress, scale: f32) -> Arc<Base> {
    static CACHE: OnceLock<Mutex<HashMap<BaseKey, Arc<Base>>>> = OnceLock::new();
    let key = dress.key(scale);
    let cache = CACHE.get_or_init(Default::default);
    if let Some(b) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return b;
    }
    let b = Arc::new(build_base(dress, scale));
    if let Ok(mut c) = cache.lock() {
        c.insert(key, b.clone());
    }
    b
}

/// A frame: `dress` (blended from `from` at `mix`, 0 to 1, while a filter
/// transition runs) moved by `pose`, at `scale` device pixels per point.
/// Covers the box and [`ROOM`] around it: `(BOX + 2 * ROOM) * scale`
/// pixels square. Straight BGRA, as gpui draws images.
pub fn frame(dress: Dress, from: Option<(Dress, f32)>, pose: Transform, scale: f32) -> RgbaImage {
    let to = base(dress, scale);
    let from = from.map(|(d, mix)| (base(d, scale), mix.clamp(0.0, 1.0)));
    let m = ((BOX + 2.0 * ROOM) * scale).round() as u32;
    let mut out = RgbaImage::new(m, m);
    let cf = (ROOM + BOX / 2.0) * scale;
    let cb = (SHADOW_ROOM + BOX / 2.0) * scale;
    let (sin, cos) = (-pose.rot).to_radians().sin_cos();
    let (tx, ty) = (pose.tx * scale, pose.ty * scale);
    let (sx, sy) = (pose.sx.max(1e-3), pose.sy.max(1e-3));
    for (i, j, p) in out.enumerate_pixels_mut() {
        // Back from the frame to the base: untranslate, unrotate, unscale.
        let (qx, qy) = (i as f32 + 0.5 - cf - tx, j as f32 + 0.5 - cf - ty);
        let (rx, ry) = (qx * cos - qy * sin, qx * sin + qy * cos);
        let (u, v) = (rx / sx + cb, ry / sy + cb);
        let mut c = to.sample(u, v);
        if let Some((b, mix)) = &from {
            let f = b.sample(u, v);
            for k in 0..4 {
                c[k] = f[k] + (c[k] - f[k]) * mix;
            }
        }
        let a = c[3];
        if a <= 0.0 {
            continue;
        }
        let un = |v: f32| ((v / a).clamp(0.0, 1.0) * 255.0).round() as u8;
        // gpui draws BGRA.
        p.0 = [
            un(c[2]),
            un(c[1]),
            un(c[0]),
            (a.clamp(0.0, 1.0) * 255.0).round() as u8,
        ];
    }
    out
}

/// [`frame`] as an image gpui can paint.
pub fn render_image(
    dress: Dress,
    from: Option<(Dress, f32)>,
    pose: Transform,
    scale: f32,
) -> Arc<RenderImage> {
    Arc::new(RenderImage::new([Frame::new(frame(
        dress, from, pose, scale,
    ))]))
}

/// [`frame`] as straight RGBA (for screenshots and tests).
pub fn frame_rgba(dress: Dress, pose: Transform, scale: f32) -> RgbaImage {
    let mut img = frame(dress, None, pose, scale);
    for p in img.pixels_mut() {
        p.0.swap(0, 2);
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest(mood: Mood) -> Dress {
        Dress::new(mood, false)
    }

    /// The frame's pixel at point `(x, y)` from the box's top left, RGBA.
    fn at(img: &RgbaImage, scale: f32, x: f32, y: f32) -> [u8; 4] {
        let p = img.get_pixel(((ROOM + x) * scale) as u32, ((ROOM + y) * scale) as u32);
        [p.0[2], p.0[1], p.0[0], p.0[3]]
    }

    /// The yellow light of the picture's title bar, in points from the
    /// box's top left.
    fn yellow_light() -> (f32, f32) {
        let (_, top, w, h) = contained_rect();
        (
            162.0 / PNG_SIZE.0 as f32 * w,
            top + 88.0 / PNG_SIZE.1 as f32 * h,
        )
    }

    #[test]
    fn every_picture_is_bundled_and_decodes() {
        for p in Picture::ALL {
            let d = decoded(p.path());
            assert_eq!((d.w as u32, d.h as u32), PNG_SIZE, "{p:?}");
        }
        assert_eq!(Picture::for_mood(Mood::Idle), Picture::Normal);
        assert_eq!(Picture::for_mood(Mood::Sad), Picture::Normal);
        assert_eq!(Picture::for_mood(Mood::Love), Picture::Happy);
        assert_eq!(Picture::for_mood(Mood::Curious), Picture::Surprised);
    }

    #[test]
    fn the_picture_is_contained_with_its_shadow() {
        let scale = 2.0;
        let img = frame(rest(Mood::Idle), None, Transform::IDENTITY, scale);
        assert_eq!(img.width(), ((BOX + 2.0 * ROOM) * scale) as u32);
        let (x, y) = yellow_light();
        let [r, g, b, a] = at(&img, scale, x, y);
        assert!(
            r > 200 && g > 150 && b < 120 && a > 240,
            "yellow light: {r} {g} {b} {a}"
        );
        // Contained: above and below the picture is no picture, only the
        // shadow's faint edge.
        let (_, top, _, h) = contained_rect();
        assert!(at(&img, scale, 28.0, top - 2.5)[3] < 100);
        // The shadow: under the picture's bottom edge, dark and partly
        // transparent; far away nothing.
        let [r, _, _, a] = at(&img, scale, 28.0, top + h + 1.5);
        assert!(r < 10 && a > 20 && a < 160, "shadow below: {r} {a}");
        assert_eq!(at(&img, scale, -ROOM + 1.0, -ROOM + 1.0)[3], 0);
    }

    #[test]
    fn moods_change_the_picture_and_the_filter() {
        let scale = 2.0;
        let idle = frame(rest(Mood::Idle), None, Transform::IDENTITY, scale);
        let happy = frame(rest(Mood::Happy), None, Transform::IDENTITY, scale);
        let sad = frame(rest(Mood::Sad), None, Transform::IDENTITY, scale);
        let differ = |a: &RgbaImage, b: &RgbaImage| {
            a.pixels()
                .zip(b.pixels())
                .filter(|(p, q)| p.0.iter().zip(q.0.iter()).any(|(x, y)| x.abs_diff(*y) > 40))
                .count()
        };
        assert!(differ(&idle, &happy) > 200, "happy shows another picture");
        let (x, y) = yellow_light();
        let bright = at(&idle, scale, x, y);
        let dim = at(&sad, scale, x, y);
        assert!(
            dim[0] < bright[0] && dim[1] < bright[1],
            "sad dims {bright:?} {dim:?}"
        );
    }

    #[test]
    fn the_pose_moves_and_turns_the_picture() {
        let scale = 2.0;
        let (x, y) = yellow_light();
        let up = Transform {
            ty: -12.0,
            ..Transform::IDENTITY
        };
        let img = frame(rest(Mood::Idle), None, up, scale);
        assert!(at(&img, scale, x, y - 12.0)[0] > 200, "moved up 12 px");
        let turned = Transform {
            rot: -12.0,
            ..Transform::IDENTITY
        };
        let img = frame(rest(Mood::Idle), None, turned, scale);
        let (dx, dy) = turned.apply((x - 28.0, y - 28.0));
        let p = at(&img, scale, 28.0 + dx, 28.0 + dy);
        assert!(
            p[0] > 200 && p[1] > 150 && p[2] < 120,
            "turned light: {p:?}"
        );
    }

    #[test]
    fn dragging_deepens_the_shadow() {
        let scale = 2.0;
        let (_, top, _, h) = contained_rect();
        let rest = frame(
            Dress::new(Mood::Idle, false),
            None,
            Transform::IDENTITY,
            scale,
        );
        let drag = frame(
            Dress::new(Mood::Idle, true),
            None,
            Transform::IDENTITY,
            scale,
        );
        let below = |img: &RgbaImage| at(img, scale, 28.0, top + h + 5.0)[3];
        assert!(below(&drag) > below(&rest) + 10);
    }
}
