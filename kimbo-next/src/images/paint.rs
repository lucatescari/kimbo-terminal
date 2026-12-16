//! The inline images one pane keeps, and where they are drawn.
//!
//! An image is held on its anchor row's id ([`RowId`]), so it moves with
//! the text as output scrolls and leaves when the row leaves the
//! scrollback (the view prunes it then and drops its atlas texture). A pane
//! keeps at most [`MAX_PANE_IMAGES`] images and [`MAX_PANE_IMAGE_BYTES`]
//! of decoded pixels, the oldest dropped first; an image still decoding
//! counts at the size it measured, so a flood of decodes is bounded too.

use std::collections::VecDeque;
use std::sync::Arc;

use gpui::{point, size, Bounds, Pixels, Point, RenderImage, Size, Task};

use crate::engine::RowId;

/// The most images one pane keeps (plan 6, Task 24).
pub const MAX_PANE_IMAGES: usize = 64;
/// The most decoded RGBA bytes one pane keeps: four 4096 px square images.
pub const MAX_PANE_IMAGE_BYTES: usize = 256 * 1024 * 1024;

/// One image placed in a pane.
pub struct PlacedImage {
    /// The engine's token for it (unique per terminal).
    pub token: u64,
    /// Its top row.
    pub anchor: RowId,
    /// Its left column.
    pub col: u16,
    /// Its size in cells (columns, rows).
    pub cells: (u16, u16),
    /// Its size in pixels, as measured or decoded.
    pub px: (u32, u32),
    /// The aspect ratio is kept inside the cells.
    pub preserve_aspect: bool,
    /// The pixels, once decoded.
    pub image: Option<Arc<RenderImage>>,
    /// The decode in flight; dropping it cancels a decode not started.
    pub decoding: Option<Task<()>>,
    /// The base64 bytes the decode holds until it finishes.
    pub reserve: usize,
}

impl PlacedImage {
    /// What it counts against the byte cap: its RGBA pixels, or while
    /// not decoded yet, the larger of those and the base64 data the decode
    /// holds.
    fn bytes(&self) -> usize {
        let rgba = rgba_bytes(self.px);
        if self.image.is_some() {
            rgba
        } else {
            rgba.max(self.reserve)
        }
    }
}

fn rgba_bytes(px: (u32, u32)) -> usize {
    (px.0 as usize)
        .saturating_mul(px.1 as usize)
        .saturating_mul(4)
}

/// An image to draw this frame: its bounds in window coordinates.
#[derive(Clone)]
pub struct ImagePaint {
    pub bounds: Bounds<Pixels>,
    pub image: Arc<RenderImage>,
    /// Only this part is drawn (besides the grid's clip): a kitty
    /// placement's source rectangle or a placeholder run's cells.
    pub clip: Option<Bounds<Pixels>>,
}

impl std::fmt::Debug for ImagePaint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImagePaint")
            .field("bounds", &self.bounds)
            .field("image", &self.image.id)
            .field("clip", &self.clip)
            .finish()
    }
}

/// A pane's images, oldest first.
#[derive(Default)]
pub struct PaneImages {
    placed: VecDeque<PlacedImage>,
    bytes: usize,
}

impl PaneImages {
    pub fn is_empty(&self) -> bool {
        self.placed.is_empty()
    }

    /// Decoded (or reserved, while decoding) RGBA bytes held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Anchor, column and cells of every image, oldest first.
    pub fn list(&self) -> Vec<(RowId, u16, (u16, u16))> {
        self.placed
            .iter()
            .map(|p| (p.anchor, p.col, p.cells))
            .collect()
    }

    /// Adds an image, then drops the oldest until the pane is within its
    /// caps (the newest always stays). Returns the dropped pixels, for the
    /// atlas.
    pub fn place(&mut self, image: PlacedImage) -> Vec<Arc<RenderImage>> {
        self.bytes += image.bytes();
        self.placed.push_back(image);
        let mut dropped = Vec::new();
        while self.placed.len() > 1
            && (self.placed.len() > MAX_PANE_IMAGES || self.bytes > MAX_PANE_IMAGE_BYTES)
        {
            if let Some(old) = self.placed.pop_front() {
                self.bytes -= old.bytes();
                dropped.extend(old.image);
            }
        }
        dropped
    }

    /// The decode of `token` finished. `Err` hands the pixels back when the
    /// image was dropped meanwhile (the caller drops them from the atlas).
    pub fn decoded(
        &mut self,
        token: u64,
        image: Arc<RenderImage>,
        px: (u32, u32),
    ) -> Result<(), Arc<RenderImage>> {
        let Some(placed) = self.placed.iter_mut().find(|p| p.token == token) else {
            return Err(image);
        };
        self.bytes -= placed.bytes();
        placed.px = px;
        placed.image = Some(image);
        placed.decoding = None;
        self.bytes += placed.bytes();
        Ok(())
    }

    /// Removes `token` (its decode failed, or its rows were cleared).
    /// `None` when it was not there; else its pixels, if decoded, for the
    /// atlas.
    pub fn take(&mut self, token: u64) -> Option<Option<Arc<RenderImage>>> {
        let at = self.placed.iter().position(|p| p.token == token)?;
        let old = self.placed.remove(at)?;
        self.bytes -= old.bytes();
        Some(old.image)
    }

    /// Keeps the images whose anchor `keep` accepts. Returns the dropped
    /// pixels.
    pub fn retain(&mut self, mut keep: impl FnMut(RowId) -> bool) -> Vec<Arc<RenderImage>> {
        let mut dropped = Vec::new();
        let mut bytes = self.bytes;
        self.placed.retain_mut(|p| {
            if keep(p.anchor) {
                return true;
            }
            bytes -= p.bytes();
            dropped.extend(p.image.take());
            false
        });
        self.bytes = bytes;
        dropped
    }

    /// Removes every image. Returns their pixels.
    pub fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        self.retain(|_| false)
    }

    /// The decoded images on screen: an image whose anchor is engine row
    /// `y` (from `locate`) is drawn from screen row `y + drawn_offset` of a
    /// `rows` high grid at `origin` with cells of `cell`. Images partly
    /// above or below the screen are included (the painter clips them).
    pub fn paints(
        &self,
        locate: impl Fn(RowId) -> Option<isize>,
        drawn_offset: usize,
        rows: u16,
        origin: Point<Pixels>,
        cell: Size<Pixels>,
    ) -> Vec<ImagePaint> {
        let offset = isize::try_from(drawn_offset).unwrap_or(isize::MAX);
        self.placed
            .iter()
            .filter_map(|p| {
                let image = p.image.clone()?;
                let screen = locate(p.anchor)?.saturating_add(offset);
                let bottom = screen.saturating_add(p.cells.1 as isize);
                if bottom <= 0 || screen >= rows as isize {
                    return None;
                }
                Some(ImagePaint {
                    bounds: image_bounds(p, screen, origin, cell),
                    image,
                    clip: None,
                })
            })
            .collect()
    }
}

/// Where `p` is drawn with its top on screen row `screen`: inside its
/// cells from the top left, scaled to fit them with its aspect ratio kept
/// (or filling them for `preserveAspectRatio=0`).
fn image_bounds(
    p: &PlacedImage,
    screen: isize,
    origin: Point<Pixels>,
    cell: Size<Pixels>,
) -> Bounds<Pixels> {
    let at = point(
        origin.x + cell.width * f32::from(p.col),
        origin.y + cell.height * screen as f32,
    );
    let boxed = size(
        cell.width * f32::from(p.cells.0),
        cell.height * f32::from(p.cells.1),
    );
    if !p.preserve_aspect {
        return Bounds::new(at, boxed);
    }
    let (w, h) = (p.px.0.max(1) as f32, p.px.1.max(1) as f32);
    let scale = (f32::from(boxed.width) / w).min(f32::from(boxed.height) / h);
    Bounds::new(at, size(gpui::px(w * scale), gpui::px(h * scale)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;
    use image::{Frame, RgbaImage};

    fn render(w: u32, h: u32) -> Arc<RenderImage> {
        Arc::new(RenderImage::new([Frame::new(RgbaImage::new(w, h))]))
    }

    fn placed(token: u64, px: (u32, u32), decoded: bool) -> PlacedImage {
        PlacedImage {
            token,
            anchor: RowId(token),
            col: 0,
            cells: (2, 1),
            px,
            preserve_aspect: true,
            image: decoded.then(|| render(1, 1)),
            decoding: None,
            reserve: 0,
        }
    }

    #[test]
    fn count_cap_drops_the_oldest() {
        let mut images = PaneImages::default();
        let mut dropped = 0;
        for t in 1..=(MAX_PANE_IMAGES as u64 + 3) {
            dropped += images.place(placed(t, (1, 1), true)).len();
        }
        assert_eq!(dropped, 3, "three atlas images handed back");
        let list = images.list();
        assert_eq!(list.len(), MAX_PANE_IMAGES);
        assert_eq!(list[0].0, RowId(4), "the oldest three went");
        assert_eq!(images.bytes(), MAX_PANE_IMAGES * 4);
    }

    #[test]
    fn byte_cap_drops_the_oldest_and_counts_decodes_in_flight() {
        let mut images = PaneImages::default();
        // 4096 px squares are 64 MiB each: four fit, a fifth evicts one.
        for t in 1..=4 {
            assert!(images.place(placed(t, (4096, 4096), false)).is_empty());
        }
        assert_eq!(images.bytes(), MAX_PANE_IMAGE_BYTES);
        images.place(placed(5, (4096, 4096), false));
        assert_eq!(images.list().len(), 4);
        assert_eq!(images.list()[0].0, RowId(2));
        assert_eq!(images.bytes(), MAX_PANE_IMAGE_BYTES);
    }

    #[test]
    fn decoded_after_eviction_hands_the_pixels_back() {
        let mut images = PaneImages::default();
        images.place(placed(1, (10, 10), false));
        assert!(images.decoded(1, render(10, 10), (10, 10)).is_ok());
        assert!(images.take(1).is_some_and(|image| image.is_some()));
        assert_eq!(images.bytes(), 0);
        assert!(images.decoded(1, render(10, 10), (10, 10)).is_err());
    }

    #[test]
    fn a_decode_in_flight_reserves_its_base64_until_done() {
        let mut images = PaneImages::default();
        let mut p = placed(1, (10, 10), false);
        p.reserve = 1000;
        images.place(p);
        assert_eq!(images.bytes(), 1000, "the base64 is larger than 400 RGBA");
        assert!(images.decoded(1, render(10, 10), (10, 10)).is_ok());
        assert_eq!(images.bytes(), 400, "decoded: its pixels only");
        let mut p = placed(2, (100, 100), false);
        p.reserve = 1000;
        images.place(p);
        assert_eq!(images.bytes(), 400 + 40_000, "RGBA larger than the base64");
        assert!(images.take(2).is_some());
        assert_eq!(images.bytes(), 400);
    }

    #[test]
    fn retain_frees_bytes_and_returns_pixels() {
        let mut images = PaneImages::default();
        images.place(placed(1, (10, 10), true));
        images.place(placed(2, (10, 10), false));
        let dropped = images.retain(|id| id == RowId(2));
        assert_eq!(dropped.len(), 1);
        assert_eq!(images.bytes(), 400);
        assert_eq!(images.clear().len(), 0, "the pending one has no pixels");
        assert_eq!(images.bytes(), 0);
    }

    #[test]
    fn paints_follow_the_row_and_skip_off_screen() {
        let mut images = PaneImages::default();
        let mut p = placed(1, (20, 10), true);
        p.col = 3;
        p.cells = (4, 2);
        images.place(p);
        let cell = size(px(10.0), px(20.0));
        let origin = point(px(100.0), px(50.0));
        let at = |y: isize, offset: usize| {
            images
                .paints(|_| Some(y), offset, 10, origin, cell)
                .first()
                .map(|p| p.bounds)
        };
        // 40 x 40 box, a 2:1 image fits as 40 x 20.
        assert_eq!(
            at(2, 0),
            Some(Bounds::new(
                point(px(130.0), px(90.0)),
                size(px(40.0), px(20.0))
            ))
        );
        assert_eq!(at(-1, 0).map(|b| b.origin.y), Some(px(30.0)), "half above");
        assert_eq!(at(-2, 0), None, "wholly above the screen");
        assert_eq!(
            at(-2, 2).map(|b| b.origin.y),
            Some(px(50.0)),
            "scrolled back"
        );
        assert_eq!(at(10, 0), None, "below the screen");
        assert!(images.paints(|_| None, 0, 10, origin, cell).is_empty());
    }
}
