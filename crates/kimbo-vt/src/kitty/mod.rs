// Ported from Ghostty (MIT), src/terminal/kitty/graphics_*.zig at 573c4a2.

//! The kitty graphics protocol (`ESC _ G ... ESC \`): images a program
//! transmits and places, kept per screen as Ghostty keeps them.
//!
//! What is supported, which is what Claude Code and `kitten icat` use:
//! transmit (`a=t`, `a=T`) as direct data, chunked with `m=1`, or read
//! from a file (`t=f`, `t=t`, see `file`), in PNG (`f=100`), RGB (`f=24`) or RGBA
//! (`f=32`); placements at the cursor (`a=p`, `a=T`) with cell sizing,
//! source rectangles and pixel offsets; virtual placements (`U=1`) drawn
//! through Unicode placeholder cells (see [`placeholder`]); deletes
//! (`a=d`); and queries (`a=q`) with the replies Ghostty sends. Not
//! supported: shared memory (`t=s`), zlib compression (`o=z`), relative
//! placements (`P=`) and animation; each is answered with an error.
//!
//! The engine never decodes pixels: a PNG is stored as sent (its size is
//! read from its header) and the app decodes it off the UI thread. A
//! screen keeps at most [`STORAGE_LIMIT`] bytes of image data; past that
//! the oldest images go first, those with no placement before those with
//! one (Ghostty's eviction order). It also keeps at most [`MAX_IMAGES`]
//! images and [`MAX_PLACEMENTS`] placements, the newest.
//!
//! Direct placements sit on the row the cursor was on ([`RowId`]), so they
//! move with the text and leave with it. Virtual placements are not on the
//! grid at all: the placeholder cells are text, so they scroll, reflow and
//! clear as text does, and the renderer looks the image up when it draws
//! them.

pub(crate) mod command;
pub(crate) mod file;
pub mod placeholder;
pub(crate) mod storage;

use std::sync::Arc;

use crate::storage::row::RowId;

pub use command::Format;

/// The most bytes of image data one screen keeps. Ghostty's default is
/// 320 MB; Kimbo keeps less, since its panes also hold decoded copies.
pub const STORAGE_LIMIT: usize = 64 * 1024 * 1024;

/// The most images one screen keeps, however small they are.
pub const MAX_IMAGES: usize = 1024;

/// The most placements one screen keeps, virtual ones included.
pub const MAX_PLACEMENTS: usize = 2048;

/// The most bytes one image may hold: a 2048 px square RGBA image (what
/// Claude Code sends at most), and more than any PNG Kimbo decodes
/// (`links::preview::MAX_BYTES` in the app is 10 MiB).
pub const MAX_IMAGE_BYTES: usize = 2048 * 2048 * 4;

/// The most bytes image files (`t=f`, `t=t`) give in one feed of program
/// output: a program can name files much faster than they are read, and the
/// window waits for the engine meanwhile. Several of the largest images fit.
pub const FILE_BYTES_PER_FEED: usize = 64 * 1024 * 1024;

/// The longest edge of an image, in pixels (Ghostty's `max_dimension`).
pub const MAX_DIMENSION: u32 = 10_000;

/// The most bytes one graphics APC may carry (control data and base64
/// payload), as an OSC 1337 image (`osc::MAX_IMAGE_OSC`).
pub const MAX_APC_BYTES: usize = crate::osc::MAX_IMAGE_OSC;

/// A transmitted image. The data is shared: a snapshot costs a reference.
#[derive(Debug, PartialEq, Eq)]
pub struct KittyImage {
    pub id: u32,
    /// The image number (`I=`) it was sent with, 0 for none.
    pub number: u32,
    /// Size in pixels.
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// The bytes: a whole PNG file, or `width * height` RGB or RGBA
    /// pixels.
    pub data: Arc<[u8]>,
    /// Changes every time an image is stored, even under the same id with
    /// the same bytes, so a renderer's decoded copy can tell it is stale.
    pub generation: u64,
}

/// Where a placement is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KittyLocation {
    /// At a cell: the top row's id and the left column.
    Pin { row: RowId, col: u16 },
    /// A virtual placement (`U=1`): drawn where placeholder cells name it.
    Virtual,
}

/// One placement of an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KittyPlacement {
    pub image_id: u32,
    /// The placement id the program gave (`p=`), 0 for none.
    pub placement_id: u32,
    pub location: KittyLocation,
    /// Pixels from the top left of the first cell (within that cell).
    pub x_offset: u32,
    pub y_offset: u32,
    /// The source rectangle, in image pixels; 0 width or height is the
    /// rest of the image.
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
    /// Size in cells; 0 is from the image.
    pub columns: u32,
    pub rows: u32,
    pub z: i32,
}

/// A rectangle in image pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl KittyPlacement {
    /// The source rectangle intersected with the image (Ghostty's
    /// `sourceRect`).
    pub fn source_rect(&self, image: &KittyImage) -> SourceRect {
        let x = self.source_x.min(image.width);
        let y = self.source_y.min(image.height);
        let pick =
            |want: u32, all: u32, from: u32| if want > 0 { want } else { all }.min(all - from);
        SourceRect {
            x,
            y,
            width: pick(self.source_width, image.width, x),
            height: pick(self.source_height, image.height, y),
        }
    }

    /// The offset within the first cell, clamped to it (Ghostty's
    /// `cellOffset`). `cell` is the cell size in pixels.
    pub fn cell_offset(&self, cell: (u32, u32)) -> (u32, u32) {
        let clamp = |v: u32, c: u32| if c > 0 { v.min(c - 1) } else { 0 };
        (clamp(self.x_offset, cell.0), clamp(self.y_offset, cell.1))
    }

    /// The size the placement is drawn at, in pixels (Ghostty's
    /// `pixelSize`): both of `c` and `r` fill those cells; one of them
    /// keeps the source's aspect ratio; neither is the source's own size.
    pub fn pixel_size(&self, image: &KittyImage, cell: (u32, u32)) -> (u32, u32) {
        let src = self.source_rect(image);
        let (w, h) = (src.width, src.height);
        let (ox, oy) = self.cell_offset(cell);
        let scale = |v: u32, num: u32, den: u32| -> u32 {
            if den == 0 {
                return 0;
            }
            let r = (u64::from(v) * u64::from(num) + u64::from(den) / 2) / u64::from(den);
            u32::try_from(r).unwrap_or(u32::MAX)
        };
        match (self.columns, self.rows) {
            (0, 0) => (w, h),
            (c, r) if c > 0 && r > 0 => (
                cell.0.saturating_mul(c).saturating_sub(ox),
                cell.1.saturating_mul(r).saturating_sub(oy),
            ),
            (c, 0) => {
                let cw = cell.0.saturating_mul(c).saturating_sub(ox);
                (cw, scale(cw, h, w))
            }
            (_, r) => {
                let ch = cell.1.saturating_mul(r).saturating_sub(oy);
                (scale(ch, w, h), ch)
            }
        }
    }

    /// The cells the placement covers, `(columns, rows)` (Ghostty's
    /// `gridSize`). A cell size of 0 covers nothing it does not name.
    pub fn grid_size(&self, image: &KittyImage, cell: (u32, u32)) -> (u32, u32) {
        if self.columns > 0 && self.rows > 0 {
            return (self.columns, self.rows);
        }
        let (w, h) = self.pixel_size(image, cell);
        let (ox, oy) = self.cell_offset(cell);
        let cells = |px: u32, off: u32, c: u32| {
            if c == 0 {
                0
            } else {
                px.saturating_add(off).div_ceil(c)
            }
        };
        (cells(w, ox, cell.0), cells(h, oy, cell.1))
    }
}

/// The images and placements of the active screen, as a renderer reads
/// them ([`crate::Terminal::kitty_graphics`]).
#[derive(Clone, Debug, Default)]
pub struct KittyGraphics {
    /// Changes whenever an image or a placement does.
    pub generation: u64,
    /// By id.
    pub images: Vec<Arc<KittyImage>>,
    pub placements: Vec<KittyPlacement>,
    virtuals: Vec<VirtualKey>,
}

/// A virtual placement by image: `(image id, no placement id, placement
/// id, index in the placements)`, so an image's preferred one sorts first.
type VirtualKey = (u32, bool, u32, usize);

impl KittyGraphics {
    pub(crate) fn new(
        generation: u64,
        images: Vec<Arc<KittyImage>>,
        placements: Vec<KittyPlacement>,
    ) -> Self {
        let mut virtuals: Vec<VirtualKey> = placements
            .iter()
            .enumerate()
            .filter(|(_, p)| p.location == KittyLocation::Virtual)
            .map(|(at, p)| (p.image_id, p.placement_id == 0, p.placement_id, at))
            .collect();
        virtuals.sort_unstable();
        KittyGraphics {
            generation,
            images,
            placements,
            virtuals,
        }
    }

    /// Whether any placement is a virtual one.
    pub fn has_virtual(&self) -> bool {
        !self.virtuals.is_empty()
    }

    pub fn image(&self, id: u32) -> Option<&Arc<KittyImage>> {
        self.images
            .binary_search_by_key(&id, |i| i.id)
            .ok()
            .map(|at| &self.images[at])
    }

    /// The virtual placement placeholder cells of `image_id` with
    /// placement id `placement_id` show (Ghostty's `placeholderTarget`):
    /// that placement, or with placement id 0 the image's preferred one
    /// (a program-given id over none, the lower id first). A lookup, not
    /// a scan: the renderer asks for every run of placeholder cells.
    pub fn placeholder_target(&self, image_id: u32, placement_id: u32) -> Option<&KittyPlacement> {
        let first = (image_id, false, placement_id, 0);
        let at = self.virtuals.partition_point(|key| *key < first);
        let (image, _, placement, index) = *self.virtuals.get(at)?;
        if image != image_id || (placement_id > 0 && placement != placement_id) {
            return None;
        }
        self.placements.get(index)
    }
}
