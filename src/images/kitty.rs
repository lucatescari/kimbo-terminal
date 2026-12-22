//! Kitty graphics in a pane: the decoded pixels of the engine's images,
//! and where its placements are drawn.
//!
//! The engine keeps the images (bytes as sent, under its own byte limit)
//! and the placements; [`KittyImages`] keeps the decoded pixels of the
//! images a placement shows, keyed by image id and generation, so an image
//! is decoded once (on the background executor, never per frame) and again
//! only when the program sends a new one under its id. Decoded pixels are
//! held to [`MAX_KITTY_BYTES`] per pane, decodes in progress included. An
//! image on screen takes the room of ones that are not, least recently drawn
//! first; when the screen alone fills it, the rest wait for room.
//!
//! Two kinds of placement are drawn:
//!
//! - At a cell (`a=p`, `a=T`): on its anchor row's id, so it moves with the
//!   text and leaves with the row, sized by its `c` and `r` or the image's
//!   pixels, cropped to its source rectangle.
//! - Virtual (`U=1`), shown by Unicode placeholder cells (what Claude Code
//!   sends): each run of placeholder cells shows its part of the image,
//!   fitted into the placement's grid with its aspect ratio kept.

use std::sync::Arc;

use gpui::{point, px, size, Bounds, Pixels, Point, RenderImage, Size, Task};
use image::{imageops::FilterType, DynamicImage, Frame, RgbaImage};
use kimbo_vt::kitty::placeholder;
use kimbo_vt::kitty::{Format, KittyGraphics, KittyImage, KittyLocation, KittyPlacement};

use super::paint::{ImagePaint, MAX_PANE_IMAGE_BYTES};
use super::{DecodedImage, Refusal, MAX_EDGE};
use crate::engine::{RenderRow, RowId};

/// The most decoded bytes of kitty images one pane keeps (the same cap as
/// its inline images).
pub const MAX_KITTY_BYTES: usize = MAX_PANE_IMAGE_BYTES;

/// Decodes an engine image to BGRA pixels under the inline image caps
/// ([`super::decode_bytes`]: PNG of at most `MAX_BYTES`, pixel caps
/// checked on the header, scaled down to [`MAX_EDGE`]). Blocks: run it on
/// the background executor.
pub fn decode(img: &KittyImage) -> Result<DecodedImage, Refusal> {
    let bpp = match img.format {
        // f=100 is PNG only; another format's bytes are refused.
        Format::Png if img.data.starts_with(b"\x89PNG\r\n\x1a\n") => {
            return super::decode_bytes(&img.data);
        }
        Format::Png => return Err(Refusal::Unsupported),
        Format::Rgb => 3,
        Format::Rgba => 4,
    };
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 || img.data.len() != (w as usize) * (h as usize) * bpp {
        return Err(Refusal::Invalid);
    }
    // gpui draws BGRA; the scale-down below does not mind the order.
    let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
    for p in img.data.chunks_exact(bpp) {
        bgra.extend_from_slice(&[p[2], p[1], p[0], if bpp == 4 { p[3] } else { 255 }]);
    }
    let mut data = RgbaImage::from_raw(w, h, bgra).ok_or(Refusal::Invalid)?;
    if w.max(h) > MAX_EDGE {
        data = DynamicImage::ImageRgba8(data)
            .resize(MAX_EDGE, MAX_EDGE, FilterType::Triangle)
            .into_rgba8();
    }
    let px = (data.width(), data.height());
    Ok(DecodedImage {
        rgba: Arc::new(RenderImage::new([Frame::new(data)])),
        px,
    })
}

enum State {
    /// Wanted; the view has not started its decode yet.
    Wanted(Arc<KittyImage>),
    /// Held only so the decode runs: dropping a `Task` cancels it.
    Decoding(
        #[expect(
            dead_code,
            reason = "held only so the decode runs: dropping a Task cancels it"
        )]
        Task<()>,
    ),
    Ready(Arc<RenderImage>),
    /// The decode refused it: not tried again for this generation.
    Failed,
}

struct Entry {
    id: u32,
    generation: u64,
    state: State,
    /// Its decoded bytes, or while it decodes, what it will take. 0 while
    /// it waits.
    bytes: usize,
    /// The last frame it was on screen in, with pixels or not.
    drawn: u64,
}

/// A pane's kitty graphics: the engine's last snapshot and the decoded
/// pixels.
#[derive(Default)]
pub struct KittyImages {
    graphics: KittyGraphics,
    /// By image id and generation.
    entries: Vec<Entry>,
    /// Never over [`MAX_KITTY_BYTES`].
    bytes: usize,
    frame: u64,
    /// Pixels evicted since [`Self::take_dropped`].
    dropped: Vec<Arc<RenderImage>>,
}

/// Where the entry of image `id` at `generation` is, or belongs.
fn find(entries: &[Entry], id: u32, generation: u64) -> Result<usize, usize> {
    entries.binary_search_by_key(&(id, generation), |e| (e.id, e.generation))
}

/// The decoded size an image will take, scaled down as [`decode`] does.
fn expected_bytes(img: &KittyImage) -> usize {
    let (w, h) = (img.width.max(1) as f64, img.height.max(1) as f64);
    let k = (f64::from(MAX_EDGE) / w.max(h)).min(1.0);
    ((w * k).round().max(1.0) * (h * k).round().max(1.0) * 4.0) as usize
}

impl KittyImages {
    /// Nothing to draw and nothing held.
    pub fn is_empty(&self) -> bool {
        self.graphics.placements.is_empty() && self.entries.is_empty()
    }

    /// The generation of the snapshot in use (the engine's
    /// `kitty_generation` when it was taken).
    pub fn generation(&self) -> u64 {
        self.graphics.generation
    }

    /// Decoded (or reserved, while decoding) bytes held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The snapshot in use.
    pub fn graphics(&self) -> &KittyGraphics {
        &self.graphics
    }

    /// Takes a new snapshot. Pixels of images the engine no longer has (or
    /// has replaced) go; every image a placement shows is wanted. Returns
    /// the dropped pixels, for the atlas.
    pub fn update(&mut self, graphics: KittyGraphics) -> Vec<Arc<RenderImage>> {
        let mut dropped = Vec::new();
        let mut bytes = self.bytes;
        self.entries.retain_mut(|e| {
            let live = graphics
                .image(e.id)
                .is_some_and(|img| img.generation == e.generation);
            if !live {
                bytes -= e.bytes;
                if let State::Ready(img) = std::mem::replace(&mut e.state, State::Failed) {
                    dropped.push(img);
                }
            }
            live
        });
        self.bytes = bytes;
        self.graphics = graphics;
        let shown: Vec<Arc<KittyImage>> = self
            .graphics
            .placements
            .iter()
            .filter_map(|p| self.graphics.image(p.image_id).cloned())
            .collect();
        for img in shown {
            self.want(&img);
        }
        dropped
    }

    fn want(&mut self, img: &Arc<KittyImage>) {
        let Err(at) = find(&self.entries, img.id, img.generation) else {
            return;
        };
        let entry = Entry {
            id: img.id,
            generation: img.generation,
            state: State::Wanted(img.clone()),
            bytes: 0,
            drawn: self.frame,
        };
        self.entries.insert(at, entry);
    }

    /// Drops pixels not on screen in this frame, least recently drawn
    /// first, until `need` more bytes fit. Drops nothing when that would
    /// not be enough. Returns whether they fit.
    fn make_room(&mut self, need: usize) -> bool {
        let frame = self.frame;
        let off_screen = |e: &Entry| e.drawn < frame && e.bytes > 0;
        let on_screen: usize = self.bytes
            - self
                .entries
                .iter()
                .filter(|e| off_screen(e))
                .map(|e| e.bytes)
                .sum::<usize>();
        if on_screen + need > MAX_KITTY_BYTES {
            return false;
        }
        while self.bytes + need > MAX_KITTY_BYTES {
            let victim = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| off_screen(e))
                .min_by_key(|(_, e)| e.drawn)
                .map(|(i, _)| i);
            let Some(i) = victim else { return false };
            let e = self.entries.remove(i);
            self.bytes -= e.bytes;
            if let State::Ready(img) = e.state {
                self.dropped.push(img);
            }
        }
        true
    }

    /// The images to decode now, after [`Self::paints`] said what is on
    /// screen: those on screen that fit, for which pixels off screen make
    /// room, then others that fit as it is. The caller starts each and
    /// says so with [`Self::decoding`]; the rest wait for a later frame.
    pub fn take_wanted(&mut self) -> Vec<Arc<KittyImage>> {
        let (shown, hidden): (Vec<_>, Vec<_>) = self
            .entries
            .iter()
            .filter_map(|e| match &e.state {
                State::Wanted(img) => Some((e.drawn == self.frame, img.clone())),
                _ => None,
            })
            .partition(|(on_screen, _)| *on_screen);
        let mut start = Vec::new();
        let mut started = 0;
        for (on_screen, img) in shown.into_iter().chain(hidden) {
            let need = started + expected_bytes(&img);
            let fits = self.bytes + need <= MAX_KITTY_BYTES;
            if fits || (on_screen && self.make_room(need)) {
                started = need;
                start.push(img);
            }
        }
        start
    }

    /// The pixels [`Self::take_wanted`] evicted, for the atlas.
    pub fn take_dropped(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.dropped)
    }

    /// The decode of image `id` at `generation` runs in `task`.
    pub fn decoding(&mut self, id: u32, generation: u64, task: Task<()>) {
        let Ok(at) = find(&self.entries, id, generation) else {
            return;
        };
        let e = &mut self.entries[at];
        if let State::Wanted(img) = &e.state {
            e.bytes = expected_bytes(img);
            self.bytes += e.bytes;
        }
        e.state = State::Decoding(task);
    }

    /// The decode of image `id` at `generation` finished. `Err` hands the
    /// pixels back when the entry went meanwhile.
    pub fn decoded(
        &mut self,
        id: u32,
        generation: u64,
        result: Result<DecodedImage, Refusal>,
    ) -> Result<(), Arc<RenderImage>> {
        let Ok(at) = find(&self.entries, id, generation) else {
            return match result {
                Ok(d) => Err(d.rgba),
                Err(_) => Ok(()),
            };
        };
        let e = &mut self.entries[at];
        self.bytes -= e.bytes;
        match result {
            Ok(d) => {
                e.bytes = d.px.0 as usize * d.px.1 as usize * 4;
                e.state = State::Ready(d.rgba);
            }
            Err(refusal) => {
                log::debug!("kitty image {id} not drawn: {}", refusal.reason());
                e.bytes = 0;
                e.state = State::Failed;
            }
        }
        self.bytes += e.bytes;
        Ok(())
    }

    /// Removes everything. Returns the pixels.
    pub fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        self.graphics = KittyGraphics::default();
        self.bytes = 0;
        let mut pixels = self.take_dropped();
        pixels.extend(self.entries.drain(..).filter_map(|e| match e.state {
            State::Ready(img) => Some(img),
            _ => None,
        }));
        pixels
    }

    /// The placements on screen for this frame, lowest z first. `rows` are
    /// the screen's rows (for the placeholder cells); a placement on
    /// engine row `y` (from `locate`) is drawn from screen row
    /// `y + drawn_offset` of a grid at `origin` with cells of `cell`
    /// logical pixels, `cell_px` being the cell size the engine was told
    /// (which sizes placements). An image whose pixels are not ready is
    /// not drawn, and wanted again if they were evicted.
    pub fn paints(
        &mut self,
        rows: &[&RenderRow],
        locate: impl Fn(RowId) -> Option<isize>,
        drawn_offset: usize,
        origin: Point<Pixels>,
        cell: Size<Pixels>,
        cell_px: (u32, u32),
    ) -> Vec<ImagePaint> {
        self.frame += 1;
        let mut out: Vec<(i32, ImagePaint)> = Vec::new();
        let mut want = Vec::new();
        let geometry = Geometry {
            origin,
            cell,
            cell_px,
        };
        let mut ready = |img: &Arc<KittyImage>, entries: &mut Vec<Entry>, frame: u64| {
            let Ok(at) = find(entries, img.id, img.generation) else {
                want.push(img.clone());
                return None;
            };
            let e = &mut entries[at];
            e.drawn = frame;
            match &e.state {
                State::Ready(r) => Some(r.clone()),
                _ => None,
            }
        };

        let offset = isize::try_from(drawn_offset).unwrap_or(isize::MAX);
        let screen_rows = rows.len() as isize;
        for p in &self.graphics.placements {
            let KittyLocation::Pin { row, col } = p.location else {
                continue;
            };
            let Some(img) = self.graphics.image(p.image_id) else {
                continue;
            };
            let Some(y) = locate(row).map(|y| y.saturating_add(offset)) else {
                continue;
            };
            let (_, grid_rows) = p.grid_size(img, cell_px);
            if y.saturating_add(grid_rows.max(1) as isize) <= 0 || y >= screen_rows {
                continue;
            }
            let Some((bounds, clip)) = geometry.pin(p, img, y, col) else {
                continue;
            };
            if let Some(image) = ready(img, &mut self.entries, self.frame) {
                out.push((
                    p.z,
                    ImagePaint {
                        bounds,
                        image,
                        clip: Some(clip),
                    },
                ));
            }
        }

        if self.graphics.has_virtual() {
            for (y, row) in rows.iter().enumerate() {
                for run in placeholder::runs(&row.cells) {
                    let Some(p) = self
                        .graphics
                        .placeholder_target(run.image_id, run.placement_id)
                    else {
                        continue;
                    };
                    let Some(img) = self.graphics.image(p.image_id) else {
                        continue;
                    };
                    let (bounds, clip) = geometry.run(&run, p, img, y);
                    if let Some(image) = ready(img, &mut self.entries, self.frame) {
                        out.push((
                            p.z,
                            ImagePaint {
                                bounds,
                                image,
                                clip: Some(clip),
                            },
                        ));
                    }
                }
            }
        }

        for img in want {
            self.want(&img);
        }
        out.sort_by_key(|(z, _)| *z);
        out.into_iter().map(|(_, p)| p).collect()
    }
}

/// The grid a frame draws in.
struct Geometry {
    origin: Point<Pixels>,
    cell: Size<Pixels>,
    cell_px: (u32, u32),
}

impl Geometry {
    /// Logical pixels per engine pixel, on each axis.
    fn scale(&self) -> (f32, f32) {
        let k = |logical: Pixels, engine: u32| {
            if engine == 0 {
                1.0
            } else {
                f32::from(logical) / engine as f32
            }
        };
        (
            k(self.cell.width, self.cell_px.0),
            k(self.cell.height, self.cell_px.1),
        )
    }

    /// A placement at a cell, its top on screen row `y`: the whole image's
    /// bounds, placed so its source rectangle fills the drawn size, and
    /// the drawn rectangle to clip to.
    fn pin(
        &self,
        p: &KittyPlacement,
        img: &KittyImage,
        y: isize,
        col: u16,
    ) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let src = p.source_rect(img);
        if src.width == 0 || src.height == 0 {
            return None;
        }
        let (kx, ky) = self.scale();
        let (ox, oy) = p.cell_offset(self.cell_px);
        let (pw, ph) = p.pixel_size(img, self.cell_px);
        let at = point(
            self.origin.x + self.cell.width * f32::from(col) + px(ox as f32 * kx),
            self.origin.y + self.cell.height * y as f32 + px(oy as f32 * ky),
        );
        let drawn = size(px(pw as f32 * kx), px(ph as f32 * ky));
        let (sx, sy) = (
            f32::from(drawn.width) / src.width as f32,
            f32::from(drawn.height) / src.height as f32,
        );
        let bounds = Bounds::new(
            point(at.x - px(src.x as f32 * sx), at.y - px(src.y as f32 * sy)),
            size(px(img.width as f32 * sx), px(img.height as f32 * sy)),
        );
        Some((bounds, Bounds::new(at, drawn)))
    }

    /// A run of placeholder cells on screen row `y`: the whole fitted
    /// image's bounds and the run's cells to clip to.
    fn run(
        &self,
        run: &placeholder::PlaceholderRun,
        p: &KittyPlacement,
        img: &KittyImage,
        y: usize,
    ) -> (Bounds<Pixels>, Bounds<Pixels>) {
        let (cw, ch) = (f32::from(self.cell.width), f32::from(self.cell.height));
        let at = point(
            self.origin.x + px(cw * f32::from(run.col)),
            self.origin.y + px(ch * y as f32),
        );
        let (x, top, w, h) = placeholder::run_image_rect(run, p, img, (cw, ch));
        let bounds = Bounds::new(point(at.x + px(x), at.y + px(top)), size(px(w), px(h)));
        let clip = Bounds::new(at, size(px(cw * f32::from(run.width)), px(ch)));
        (bounds, clip)
    }
}

#[cfg(test)]
mod tests;
