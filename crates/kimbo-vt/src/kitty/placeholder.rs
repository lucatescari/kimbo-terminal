// Ported from Ghostty (MIT), src/terminal/kitty/graphics_unicode.zig at
// 573c4a2.

//! Unicode placeholders: a virtual placement (`U=1`) is drawn in cells
//! that hold U+10EEEE. The cell's foreground colour is the image id (its
//! low 24 bits; a third diacritic gives the high 8), its underline colour
//! the placement id, and its first two combining diacritics the image row
//! and column the cell shows. A cell that leaves out its row or column
//! continues the cell to its left.
//!
//! The renderer reads a row's cells into [`runs`] and draws each run with
//! [`run_image_rect`].

use crate::render::{CellText, RenderCell};
use crate::storage::cell::{Color, Style};

use super::{KittyImage, KittyPlacement};

/// The placeholder character.
pub const PLACEHOLDER: char = '\u{10EEEE}';

/// The diacritics that encode 0, 1, 2, ... (kitty's
/// `rowcolumn-diacritics.txt`), sorted.
pub const DIACRITICS: [char; 297] = [
    '\u{305}',
    '\u{30D}',
    '\u{30E}',
    '\u{310}',
    '\u{312}',
    '\u{33D}',
    '\u{33E}',
    '\u{33F}',
    '\u{346}',
    '\u{34A}',
    '\u{34B}',
    '\u{34C}',
    '\u{350}',
    '\u{351}',
    '\u{352}',
    '\u{357}',
    '\u{35B}',
    '\u{363}',
    '\u{364}',
    '\u{365}',
    '\u{366}',
    '\u{367}',
    '\u{368}',
    '\u{369}',
    '\u{36A}',
    '\u{36B}',
    '\u{36C}',
    '\u{36D}',
    '\u{36E}',
    '\u{36F}',
    '\u{483}',
    '\u{484}',
    '\u{485}',
    '\u{486}',
    '\u{487}',
    '\u{592}',
    '\u{593}',
    '\u{594}',
    '\u{595}',
    '\u{597}',
    '\u{598}',
    '\u{599}',
    '\u{59C}',
    '\u{59D}',
    '\u{59E}',
    '\u{59F}',
    '\u{5A0}',
    '\u{5A1}',
    '\u{5A8}',
    '\u{5A9}',
    '\u{5AB}',
    '\u{5AC}',
    '\u{5AF}',
    '\u{5C4}',
    '\u{610}',
    '\u{611}',
    '\u{612}',
    '\u{613}',
    '\u{614}',
    '\u{615}',
    '\u{616}',
    '\u{617}',
    '\u{657}',
    '\u{658}',
    '\u{659}',
    '\u{65A}',
    '\u{65B}',
    '\u{65D}',
    '\u{65E}',
    '\u{6D6}',
    '\u{6D7}',
    '\u{6D8}',
    '\u{6D9}',
    '\u{6DA}',
    '\u{6DB}',
    '\u{6DC}',
    '\u{6DF}',
    '\u{6E0}',
    '\u{6E1}',
    '\u{6E2}',
    '\u{6E4}',
    '\u{6E7}',
    '\u{6E8}',
    '\u{6EB}',
    '\u{6EC}',
    '\u{730}',
    '\u{732}',
    '\u{733}',
    '\u{735}',
    '\u{736}',
    '\u{73A}',
    '\u{73D}',
    '\u{73F}',
    '\u{740}',
    '\u{741}',
    '\u{743}',
    '\u{745}',
    '\u{747}',
    '\u{749}',
    '\u{74A}',
    '\u{7EB}',
    '\u{7EC}',
    '\u{7ED}',
    '\u{7EE}',
    '\u{7EF}',
    '\u{7F0}',
    '\u{7F1}',
    '\u{7F3}',
    '\u{816}',
    '\u{817}',
    '\u{818}',
    '\u{819}',
    '\u{81B}',
    '\u{81C}',
    '\u{81D}',
    '\u{81E}',
    '\u{81F}',
    '\u{820}',
    '\u{821}',
    '\u{822}',
    '\u{823}',
    '\u{825}',
    '\u{826}',
    '\u{827}',
    '\u{829}',
    '\u{82A}',
    '\u{82B}',
    '\u{82C}',
    '\u{82D}',
    '\u{951}',
    '\u{953}',
    '\u{954}',
    '\u{F82}',
    '\u{F83}',
    '\u{F86}',
    '\u{F87}',
    '\u{135D}',
    '\u{135E}',
    '\u{135F}',
    '\u{17DD}',
    '\u{193A}',
    '\u{1A17}',
    '\u{1A75}',
    '\u{1A76}',
    '\u{1A77}',
    '\u{1A78}',
    '\u{1A79}',
    '\u{1A7A}',
    '\u{1A7B}',
    '\u{1A7C}',
    '\u{1B6B}',
    '\u{1B6D}',
    '\u{1B6E}',
    '\u{1B6F}',
    '\u{1B70}',
    '\u{1B71}',
    '\u{1B72}',
    '\u{1B73}',
    '\u{1CD0}',
    '\u{1CD1}',
    '\u{1CD2}',
    '\u{1CDA}',
    '\u{1CDB}',
    '\u{1CE0}',
    '\u{1DC0}',
    '\u{1DC1}',
    '\u{1DC3}',
    '\u{1DC4}',
    '\u{1DC5}',
    '\u{1DC6}',
    '\u{1DC7}',
    '\u{1DC8}',
    '\u{1DC9}',
    '\u{1DCB}',
    '\u{1DCC}',
    '\u{1DD1}',
    '\u{1DD2}',
    '\u{1DD3}',
    '\u{1DD4}',
    '\u{1DD5}',
    '\u{1DD6}',
    '\u{1DD7}',
    '\u{1DD8}',
    '\u{1DD9}',
    '\u{1DDA}',
    '\u{1DDB}',
    '\u{1DDC}',
    '\u{1DDD}',
    '\u{1DDE}',
    '\u{1DDF}',
    '\u{1DE0}',
    '\u{1DE1}',
    '\u{1DE2}',
    '\u{1DE3}',
    '\u{1DE4}',
    '\u{1DE5}',
    '\u{1DE6}',
    '\u{1DFE}',
    '\u{20D0}',
    '\u{20D1}',
    '\u{20D4}',
    '\u{20D5}',
    '\u{20D6}',
    '\u{20D7}',
    '\u{20DB}',
    '\u{20DC}',
    '\u{20E1}',
    '\u{20E7}',
    '\u{20E9}',
    '\u{20F0}',
    '\u{2CEF}',
    '\u{2CF0}',
    '\u{2CF1}',
    '\u{2DE0}',
    '\u{2DE1}',
    '\u{2DE2}',
    '\u{2DE3}',
    '\u{2DE4}',
    '\u{2DE5}',
    '\u{2DE6}',
    '\u{2DE7}',
    '\u{2DE8}',
    '\u{2DE9}',
    '\u{2DEA}',
    '\u{2DEB}',
    '\u{2DEC}',
    '\u{2DED}',
    '\u{2DEE}',
    '\u{2DEF}',
    '\u{2DF0}',
    '\u{2DF1}',
    '\u{2DF2}',
    '\u{2DF3}',
    '\u{2DF4}',
    '\u{2DF5}',
    '\u{2DF6}',
    '\u{2DF7}',
    '\u{2DF8}',
    '\u{2DF9}',
    '\u{2DFA}',
    '\u{2DFB}',
    '\u{2DFC}',
    '\u{2DFD}',
    '\u{2DFE}',
    '\u{2DFF}',
    '\u{A66F}',
    '\u{A67C}',
    '\u{A67D}',
    '\u{A6F0}',
    '\u{A6F1}',
    '\u{A8E0}',
    '\u{A8E1}',
    '\u{A8E2}',
    '\u{A8E3}',
    '\u{A8E4}',
    '\u{A8E5}',
    '\u{A8E6}',
    '\u{A8E7}',
    '\u{A8E8}',
    '\u{A8E9}',
    '\u{A8EA}',
    '\u{A8EB}',
    '\u{A8EC}',
    '\u{A8ED}',
    '\u{A8EE}',
    '\u{A8EF}',
    '\u{A8F0}',
    '\u{A8F1}',
    '\u{AAB0}',
    '\u{AAB2}',
    '\u{AAB3}',
    '\u{AAB7}',
    '\u{AAB8}',
    '\u{AABE}',
    '\u{AABF}',
    '\u{AAC1}',
    '\u{FE20}',
    '\u{FE21}',
    '\u{FE22}',
    '\u{FE23}',
    '\u{FE24}',
    '\u{FE25}',
    '\u{FE26}',
    '\u{10A0F}',
    '\u{10A38}',
    '\u{1D185}',
    '\u{1D186}',
    '\u{1D187}',
    '\u{1D188}',
    '\u{1D189}',
    '\u{1D1AA}',
    '\u{1D1AB}',
    '\u{1D1AC}',
    '\u{1D1AD}',
    '\u{1D242}',
    '\u{1D243}',
    '\u{1D244}',
];

/// The number a diacritic encodes.
pub fn diacritic_index(c: char) -> Option<u32> {
    DIACRITICS.binary_search(&c).ok().map(|i| i as u32)
}

/// The image id or placement id a colour encodes (Ghostty's
/// `colorToId`): a palette index, or the 24 bits of an RGB colour.
fn color_to_id(c: Color) -> u32 {
    match c {
        Color::Default => 0,
        Color::Palette(i) => u32::from(i),
        Color::Rgb(r, g, b) => u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b),
    }
}

/// What one placeholder cell says (Ghostty's `IncompletePlacement`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    image_id_low: u32,
    image_id_high: Option<u32>,
    placement_id: u32,
    row: Option<u32>,
    col: Option<u32>,
}

impl Cell {
    /// `None` for a cell that is not a placeholder.
    fn read(text: &CellText, style: &Style) -> Option<Cell> {
        let mut chars = match text {
            CellText::Char(c) if *c == PLACEHOLDER => "".chars(),
            CellText::Cluster(s) if s.starts_with(PLACEHOLDER) => {
                s[PLACEHOLDER.len_utf8()..].chars()
            }
            _ => return None,
        };
        // An invalid diacritic counts as absent, as in kitty; more than
        // three are ignored.
        let row = chars.next().and_then(diacritic_index);
        let col = chars.next().and_then(diacritic_index);
        let high = chars
            .next()
            .and_then(diacritic_index)
            .filter(|h| *h <= u32::from(u8::MAX));
        Some(Cell {
            image_id_low: color_to_id(style.fg),
            image_id_high: high,
            placement_id: color_to_id(style.underline_color),
            row,
            col,
        })
    }
}

/// A run of placeholder cells in one row that show consecutive columns of
/// one image row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceholderRun {
    /// The screen column of its first cell.
    pub col: u16,
    /// How many cells.
    pub width: u16,
    pub image_id: u32,
    /// 0 for none: the image's preferred virtual placement.
    pub placement_id: u32,
    /// The image row and the image column of its first cell, in cells of
    /// the placement's grid.
    pub image_row: u32,
    pub image_col: u32,
}

/// The placeholder runs of a row (Ghostty's run building in its render
/// state). A run starts at a placeholder cell (a missing row or column is
/// 0 there) and takes in each next cell that continues it: same image and
/// placement, same row or none, the next column or none.
pub fn runs(cells: &[RenderCell]) -> Vec<PlaceholderRun> {
    let mut out = Vec::new();
    let mut current: Option<(PlaceholderRun, Option<u32>)> = None;
    for (x, cell) in cells.iter().enumerate() {
        let Some(c) = Cell::read(&cell.text, &cell.style) else {
            out.extend(current.take().map(|(run, _)| run));
            continue;
        };
        if let Some((run, high)) = current.as_mut() {
            let fits = (run.image_id & 0xFF_FFFF) == c.image_id_low
                && run.placement_id == c.placement_id
                && c.row.is_none_or(|r| r == run.image_row)
                && c.col
                    .is_none_or(|col| col == run.image_col + u32::from(run.width))
                && (c.image_id_high.is_none() || c.image_id_high == *high);
            if fits {
                run.width += 1;
                continue;
            }
            out.push(*run);
        }
        let high = c.image_id_high;
        current = Some((
            PlaceholderRun {
                col: x as u16,
                width: 1,
                image_id: c.image_id_low | high.unwrap_or(0) << 24,
                placement_id: c.placement_id,
                image_row: c.row.unwrap_or(0),
                image_col: c.col.unwrap_or(0),
            },
            high,
        ));
    }
    out.extend(current.map(|(run, _)| run));
    out
}

/// The cells the placement's grid has (Ghostty's `grid`): its `c` and `r`,
/// or enough cells for the whole image at its own size.
pub fn placement_grid(p: &KittyPlacement, image: &KittyImage, cell: (f32, f32)) -> (u32, u32) {
    let fit = |px: u32, c: f32| {
        if c <= 0.0 {
            1
        } else {
            (f64::from(px) / f64::from(c)).ceil().max(1.0) as u32
        }
    };
    let cols = if p.columns > 0 {
        p.columns
    } else {
        fit(image.width, cell.0)
    };
    let rows = if p.rows > 0 {
        p.rows
    } else {
        fit(image.height, cell.1)
    };
    (cols, rows)
}

/// Where the whole image is drawn for a run, `(x, y, width, height)` in
/// pixels from the top left of the run's first cell (Ghostty's
/// `renderPlacement`): the image fits the placement's grid with its aspect
/// ratio kept, centred, and the run shows its part of that grid. Draw it
/// clipped to the run's cells.
pub fn run_image_rect(
    run: &PlaceholderRun,
    p: &KittyPlacement,
    image: &KittyImage,
    cell: (f32, f32),
) -> (f32, f32, f32, f32) {
    let (cols, rows) = placement_grid(p, image, cell);
    let (box_w, box_h) = (cols as f32 * cell.0, rows as f32 * cell.1);
    let (iw, ih) = (image.width.max(1) as f32, image.height.max(1) as f32);
    let (scale, x_off, y_off) = if iw * box_h > ih * box_w {
        let s = box_w / iw;
        (s, 0.0, (box_h - ih * s) / 2.0)
    } else {
        let s = box_h / ih;
        (s, (box_w - iw * s) / 2.0, 0.0)
    };
    (
        x_off - run.image_col as f32 * cell.0,
        y_off - run.image_row as f32 * cell.1,
        iw * scale,
        ih * scale,
    )
}
