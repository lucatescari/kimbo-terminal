//! The window against the design boards: a 1280 x 800 window
//! set up like board-00 (Kimbo Dark) and board-05 (Kimbo Light), drawn on
//! the real Metal renderer at 2x, box-downsampled to 1x and compared with
//! measures taken from the boards:
//!
//! - `flat`: run-length rows of the board where no pixel within 2 px
//!   differs from its neighbours by more than 3 levels. Every pixel of a
//!   run must be within 1 level per channel.
//! - `edges`: the hairline rows, the light centres, the title buttons and
//!   the active tab. Within 1 px. The boards' text badge gave way to the
//!   mascot picture: its three title bar lights are checked at their
//!   places instead (`picture_lights`).
//! - `text`: per text line (title, tab labels, pane head, the 22 terminal
//!   rows, the status bar's right text) the ink box against the line's own
//!   ground, within 1 px on every side, and the ink mass, from 10 % lighter
//!   to 45 % heavier than the board's (see `TEXT_MASS_BAND`). The cursor
//!   cell is left out of the last row (see `Masks::for_text`).
//! - `text_colours`: the same colour measure for eight chrome texts (the
//!   title's two words, two tab labels and an index, the pane head, the
//!   status bar), each word on its own, within 16 levels.
//! - `runs`: the colour of five terminal runs (hash, branch, folder, cwd,
//!   `main`): the mean of the 10 % most saturated ink pixels (the farthest
//!   from the ground among equals), within 16 levels per channel.
//!
//! Masked, because the window does not draw them as the boards do:
//! content right of x 640 between the tab row and the status bar
//! (splits), the find bar with its shadow and its match highlights, the
//! status bar's left text (the board shows a placeholder, kimbo the real
//! shell), and the window's rounded corners (AppKit draws those, not
//! gpui).
//!
//! The boards are not committed (`docs/` is ignored). The measures are:
//! `cargo test --test look_boards -- --regen` reads the boards from
//! `notes/superpowers/design-reference/grok-redesign/` (local only) and rewrites
//! `tests/fixtures/boards/*.json`. When the boards are on disk, a run also
//! writes the board, the capture, their difference and the masks to
//! `docs/spike-1c-board-{dark,light}.png` to look at (not an assertion).
//!
//! Design change (2026-12-16): every tab is as wide as the
//! others (`chrome::tab_motion`), where the boards draw each tab as wide
//! as its content. The board's own tab geometry is superseded, nothing
//! else: the tab row's checks follow the equal-width layout (see
//! [`TabLayout`]). The active tab's box is the board's top, bottom and
//! left edge with the layout's width; each tab label's ink box, region
//! and colour box are the board's, moved by how far the layout moves that
//! tab (same text, same font, same tolerance); the board's flat runs in
//! the row are replaced by the layout's ground and the active tab's fill,
//! in the board's colours.
//!
//! Design change (2026-12-16): the "Run a command" pill at
//! the right of the tab row is gone (⌘K still opens the palette). The
//! board's pill is superseded: its edge is not checked, and the row right
//! of the new tab button must be the row's ground.
//!
//! `harness = false`, same runner as `tests/look_pixels.rs`.

mod support;

use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gpui::{px, HeadlessAppContext, WindowHandle};
use image::{Rgb, RgbImage, RgbaImage};
use kimbo::chrome::tab_motion::{strip_room, tab_width};
use kimbo::look::metrics::{
    ACTIVITY_DOT, BOARD_HEIGHT, BOARD_WIDTH, NEW_TAB_BUTTON, TAB_ACTIVE_PAD_RIGHT, TAB_CLOSE,
    TAB_GAP, TAB_HEIGHT, TAB_INACTIVE_PAD_RIGHT, TAB_INDEX_GAP, TAB_PAD_LEFT, TAB_ROW_HEIGHT,
    TAB_ROW_PAD_X, TAB_ROW_TOP,
};
use kimbo::look::{self, text, Look};
use kimbo::{KimboWindow, PaneInfo, TerminalLaunch};
use kimbo_config::look::{builtin, Base, LookTheme, GEIST, GEIST_MONO};
use serde_json::{json, Value};

use support::{activate, capture, headless, open};

/// Pane 1 of board-00 as bytes, escapes written as `\e`.
const FIXTURE: &str = include_str!("fixtures/board-pane1.txt");

const W: u32 = 1280;
const H: u32 = 800;

struct Board {
    slug: &'static str,
    png: &'static str,
    /// The window's top row in the board PNG (measured: the page above it
    /// holds the board's caption).
    top: u32,
    measures: &'static str,
    out: &'static str,
}

const DARK: Board = Board {
    slug: "kimbo-dark",
    png: "board-00.png",
    top: 30,
    measures: "board-00.json",
    out: "spike-1c-board-dark.png",
};

const LIGHT: Board = Board {
    slug: "kimbo-light",
    png: "board-05.png",
    top: 31,
    measures: "board-05.json",
    out: "spike-1c-board-light.png",
};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn boards_dir() -> PathBuf {
    crate_dir().join("notes/superpowers/design-reference/grok-redesign")
}

fn measures_path(board: &Board) -> PathBuf {
    crate_dir()
        .join("tests/fixtures/boards")
        .join(board.measures)
}

// ---------------------------------------------------------------------------
// Geometry shared by the boards and the captures.

/// A box, `x0..x1` by `y0..y1` (ends exclusive).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

const fn rect(x0: u32, y0: u32, x1: u32, y1: u32) -> Rect {
    Rect { x0, y0, x1, y1 }
}

impl Rect {
    fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
    fn to_json(self) -> Value {
        json!([self.x0, self.y0, self.x1, self.y1])
    }
}

const TERM_LEFT: f32 = 14.0;
const TERM_TOP: u32 = 122;
const CELL_W: f32 = 7.5;
const CELL_H: u32 = 20;
const ROWS: usize = 22;

/// The fixture's lines without escapes, for column positions.
fn fixture_lines() -> Vec<String> {
    let text = FIXTURE.replace("\\e", "\x1b");
    text.split('\n')
        .map(|line| {
            let mut out = String::new();
            let mut chars = line.chars();
            while let Some(c) = chars.next() {
                if c == '\x1b' {
                    for c in chars.by_ref() {
                        if c == 'm' {
                            break;
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            out
        })
        .collect()
}

/// The cells `col0..col1` of terminal row `row`, as a box.
fn cells(row: usize, col0: usize, col1: usize) -> Rect {
    let y0 = TERM_TOP + CELL_H * row as u32;
    rect(
        (TERM_LEFT + CELL_W * col0 as f32).floor() as u32,
        y0,
        (TERM_LEFT + CELL_W * col1 as f32).ceil() as u32,
        y0 + CELL_H,
    )
}

/// Column of the `nth` (from 0) occurrence of `needle` in row `row`.
fn column(lines: &[String], row: usize, needle: &str, nth: usize) -> usize {
    let line = &lines[row];
    let byte = line
        .match_indices(needle)
        .nth(nth)
        .unwrap_or_else(|| panic!("{needle:?} #{nth} not in row {row}: {line:?}"))
        .0;
    line[..byte].chars().count()
}

/// The masked regions (see the module doc).
struct Masks {
    boxes: Vec<(&'static str, Rect)>,
}

impl Masks {
    fn new() -> Self {
        let mut boxes = vec![
            // Splits: the board's panes 5 and 6.
            ("splits", rect(640, 90, W, 771)),
            // The find bar (256..628 x 717..755) with its shadow
            // (0 24px 64px): 64 px around, 24 px down.
            ("find bar", rect(192, 677, 692, H)),
            // The status bar's left text.
            ("status left text", rect(0, 772, 200, H)),
            // AppKit's rounded window corners.
            ("corner", rect(0, 0, 12, 12)),
            ("corner", rect(W - 12, 0, W, 12)),
            ("corner", rect(0, H - 12, 12, H)),
            ("corner", rect(W - 12, H - 12, W, H)),
        ];
        // The find bar's match highlights: every "feat" in pane 1.
        for (row, line) in fixture_lines().iter().enumerate() {
            for (byte, _) in line.match_indices("feat") {
                let col = line[..byte].chars().count();
                let c = cells(row, col, col + 4);
                boxes.push((
                    "find match",
                    rect(c.x0.saturating_sub(1), c.y0, c.x1 + 1, c.y1),
                ));
            }
        }
        Self { boxes }
    }

    /// The masks for the text lines: these plus the cursor cell after the
    /// last prompt. kimbo draws the block cursor over the whole 20 px
    /// cell, as Kimbo 1 (xterm.js) did, while the board draws it
    /// 8 x 16 (`.cur`, vertical-align -3px). The cursor stays a full cell
    /// on purpose, so only its cell is left out of the last
    /// row's box and mass; the rest of the row is compared as usual. One
    /// pixel wider each side, as the board's cursor is 8 px on a 7.5 px
    /// cell.
    fn for_text() -> Self {
        let mut masks = Self::new();
        let lines = fixture_lines();
        let row = lines.len() - 1;
        let col = lines[row].chars().count();
        let c = cells(row, col, col + 1);
        masks
            .boxes
            .push(("cursor", rect(c.x0.saturating_sub(1), c.y0, c.x1 + 1, c.y1)));
        masks
    }

    fn masked(&self, x: u32, y: u32) -> bool {
        self.boxes.iter().any(|(_, r)| r.contains(x, y))
    }
}

/// The text lines: name and the box its ink is looked for in.
fn text_lines() -> Vec<(String, Rect)> {
    let mut lines = vec![
        ("title".to_string(), rect(400, 4, 880, 40)),
        ("tab 1 label".to_string(), rect(16, 55, 100, 80)),
        ("tab 2 label".to_string(), rect(140, 55, 230, 80)),
        ("tab 3 label".to_string(), rect(246, 55, 296, 80)),
        ("tab 4 label".to_string(), rect(330, 55, 378, 80)),
        ("pane head".to_string(), rect(0, 92, 630, 118)),
        ("status bar right text".to_string(), rect(1000, 773, W, H)),
    ];
    for row in 0..ROWS {
        let y0 = TERM_TOP + CELL_H * row as u32;
        lines.push((format!("terminal row {row}"), rect(0, y0, 636, y0 + CELL_H)));
    }
    lines
}

/// The chrome texts whose colour is compared, one word or group each, so a
/// part drawn in the wrong token cannot hide in a line's total mass (the
/// title's name in fg-3 instead of fg-2 moves the title's mass by less
/// than the rasteriser does). Boxes are the boards' ink with 2 px or more
/// around; the ground is the box's own most common colour.
fn text_colour_boxes() -> Vec<(&'static str, Rect)> {
    vec![
        ("title app", rect(579, 10, 622, 36)),
        ("title name", rect(637, 10, 706, 36)),
        ("tab 1 index", rect(17, 58, 29, 78)),
        ("tab 1 label", rect(32, 58, 99, 78)),
        ("tab 2 label", rect(158, 58, 225, 78)),
        ("pane head label", rect(25, 95, 57, 116)),
        ("pane head detail", rect(75, 95, 146, 116)),
        ("status bar right text", rect(1198, 775, 1269, H)),
    ]
}

/// The terminal runs whose colour is compared.
fn run_boxes() -> Vec<(&'static str, Rect)> {
    let lines = fixture_lines();
    let hash = column(&lines, 3, "d59d2ed", 0);
    let branch = column(&lines, 3, "main", 0);
    let folder = column(&lines, 1, "src", 0);
    let main = column(&lines, 0, "main", 0);
    vec![
        ("hash", cells(3, hash, hash + 7)),
        ("branch", cells(3, branch, branch + 4)),
        ("folder", cells(1, folder, folder + 3)),
        ("cwd", cells(0, 0, 10)),
        ("main", cells(0, main, main + 4)),
    ]
}

// ---------------------------------------------------------------------------
// Measuring one 1x image.

fn at(img: &RgbImage, x: u32, y: u32) -> [u8; 3] {
    img.get_pixel(x, y).0
}

fn diff(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap()
}

fn hex(c: [u8; 3]) -> String {
    format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn unhex(s: &str) -> [u8; 3] {
    let v = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).expect("hex colour");
    [v(0), v(2), v(4)]
}

/// The most common colour of the unmasked pixels of `r`.
fn ground(img: &RgbImage, r: Rect, masks: &Masks) -> [u8; 3] {
    let mut counts: BTreeMap<[u8; 3], usize> = BTreeMap::new();
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            if !masks.masked(x, y) {
                *counts.entry(at(img, x, y)).or_default() += 1;
            }
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(c, _)| c)
        .expect("a region with unmasked pixels")
}

/// Pixels farther than this from the ground (largest channel) are ink.
const INK: u8 = 24;

/// How far a text line's ink mass may be from the board's: from 10 %
/// lighter to 45 % heavier. The boards were drawn by Chrome
/// (Skia) at 1x with `-webkit-font-smoothing: antialiased`; kimbo
/// draws through CoreText at 2x, which dilates strokes by the text
/// colour's luminance (macOS font smoothing, as native text), and is then
/// box-downsampled. Measured on the branch with every box in place: dark
/// +23.7 to +36.8 % on all 29 lines, light +11.5 to +25.8 %. The heavy
/// side is that worst case plus a small margin. The light side keeps the
/// spec's 10 %: the rasteriser only adds ink, so a line lighter than the
/// board means missing glyphs or a dimmer colour (fg-2 for fg, for one).
const TEXT_MASS_BAND: (f64, f64) = (-0.10, 0.45);

/// The bounding box of the pixels of `r` farther than `threshold` from
/// `ground` (unmasked only).
fn ink_box(img: &RgbImage, r: Rect, ground: [u8; 3], threshold: u8, masks: &Masks) -> Option<Rect> {
    let mut b: Option<Rect> = None;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            if masks.masked(x, y) || diff(at(img, x, y), ground) <= threshold {
                continue;
            }
            b = Some(match b {
                None => rect(x, y, x + 1, y + 1),
                Some(b) => rect(b.x0.min(x), b.y0.min(y), b.x1.max(x + 1), b.y1.max(y + 1)),
            });
        }
    }
    b
}

/// The summed channel distance from `ground` of the unmasked pixels of
/// `r` that differ from it by more than 3 levels.
fn ink_mass(img: &RgbImage, r: Rect, ground: [u8; 3], masks: &Masks) -> u64 {
    let mut mass = 0u64;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let p = at(img, x, y);
            if !masks.masked(x, y) && diff(p, ground) > 3 {
                mass += (0..3)
                    .map(|i| u64::from(p[i].abs_diff(ground[i])))
                    .sum::<u64>();
            }
        }
    }
    mass
}

/// Clusters of columns in `r` holding pixels farther than `threshold`
/// from the ground (gaps over `gap` px split them), each as the bounding
/// box of those pixels.
fn ink_clusters(img: &RgbImage, r: Rect, gap: u32, threshold: u8, masks: &Masks) -> Vec<Rect> {
    let g = ground(img, r, masks);
    let columns: Vec<u32> = (r.x0..r.x1)
        .filter(|&x| (r.y0..r.y1).any(|y| diff(at(img, x, y), g) > threshold))
        .collect();
    let mut spans: Vec<(u32, u32)> = Vec::new();
    for x in columns {
        match spans.last_mut() {
            Some((_, end)) if x - *end <= gap => *end = x,
            _ => spans.push((x, x)),
        }
    }
    spans
        .into_iter()
        .filter_map(|(a, b)| ink_box(img, rect(a, r.y0, b + 1, r.y1), g, threshold, masks))
        .collect()
}

/// Rows of column `x` in `y0..y1` that are a 1 px line: unlike both
/// neighbours, by more than 3 levels.
fn hairlines(img: &RgbImage, x: u32, y0: u32, y1: u32) -> Vec<u32> {
    (y0..y1)
        .filter(|&y| {
            let (a, p, b) = (at(img, x, y - 1), at(img, x, y), at(img, x, y + 1));
            diff(a, p) > 3 && diff(b, p) > 3
        })
        .collect()
}

/// Bounding box of the pixels of `r` more than 3 levels from the colour
/// of its top left pixel (each region is chosen with that corner on the
/// row's ground; the shape inside may cover most of the region).
fn shape_box(img: &RgbImage, r: Rect, masks: &Masks) -> Option<Rect> {
    let g = at(img, r.x0, r.y0);
    ink_box(img, r, g, 3, masks)
}

fn edges(img: &RgbImage, masks: &Masks) -> BTreeMap<String, Vec<f64>> {
    let mut e = BTreeMap::new();
    let lines = |v: Vec<u32>| v.into_iter().map(f64::from).collect::<Vec<_>>();
    e.insert(
        "hairlines in the chrome rows".into(),
        lines(hairlines(img, 900, 30, 100)),
    );
    e.insert(
        "status bar line".into(),
        lines(hairlines(img, 900, 740, 799)),
    );
    let centres = |rs: Vec<Rect>| {
        rs.into_iter()
            .flat_map(|r| [f64::from(r.x0 + r.x1) / 2.0, f64::from(r.y0 + r.y1) / 2.0])
            .collect::<Vec<_>>()
    };
    e.insert(
        "traffic light centres".into(),
        centres(ink_clusters(img, rect(8, 8, 80, 36), 2, 3, masks)),
    );
    let boxes = |rs: Vec<Rect>| {
        rs.into_iter()
            .flat_map(|r| [r.x0, r.y0, r.x1, r.y1].map(f64::from))
            .collect::<Vec<_>>()
    };
    e.insert(
        "title button icons".into(),
        boxes(ink_clusters(img, rect(1190, 4, W, 40), 4, INK, masks)),
    );
    e.insert(
        "active tab".into(),
        boxes(
            shape_box(img, rect(0, 46, 140, 89), masks)
                .into_iter()
                .collect(),
        ),
    );
    // The badge sits inside the splits mask: measured on its own.
    let none = Masks { boxes: Vec::new() };
    e.insert(
        "badge".into(),
        boxes(
            shape_box(img, rect(1150, 690, W, 771), &none)
                .into_iter()
                .collect(),
        ),
    );
    e
}

/// Mean of the 10 % most saturated ink pixels of `r` (ties: the farthest
/// from the ground first).
fn run_colour(img: &RgbImage, r: Rect, masks: &Masks) -> Option<[u8; 3]> {
    ink_colour(img, r, rect(0, r.y0, 636, r.y1), true, masks)
}

/// The colour of the ink in `r` against the ground of `around`: the mean
/// of its 10 % most saturated ink pixels, the farthest from the ground
/// among equals (`by_chroma`), or of its 10 % farthest from the ground.
/// The second is for grey text: Kimbo Light's greys are warm by a level
/// or two, so sorting by chroma would pick a tinted ring or fill over the
/// text's most covered pixels.
fn ink_colour(
    img: &RgbImage,
    r: Rect,
    around: Rect,
    by_chroma: bool,
    masks: &Masks,
) -> Option<[u8; 3]> {
    let g = ground(img, around, masks);
    let mut ink: Vec<(u8, u8, [u8; 3])> = Vec::new();
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let p = at(img, x, y);
            if !masks.masked(x, y) && diff(p, g) > INK {
                let chroma = if by_chroma {
                    p.iter().max().unwrap() - p.iter().min().unwrap()
                } else {
                    0
                };
                ink.push((chroma, diff(p, g), p));
            }
        }
    }
    if ink.is_empty() {
        return None;
    }
    ink.sort_by_key(|p| std::cmp::Reverse((p.0, p.1)));
    let n = (ink.len() / 10).max(1);
    let mean = |i: usize| {
        let s: u32 = ink[..n].iter().map(|p| u32::from(p.2[i])).sum();
        ((s as f64) / n as f64).round() as u8
    };
    Some([mean(0), mean(1), mean(2)])
}

/// Whether `(x, y)` is flat: no pixel within 2 px differs from its right
/// or lower neighbour by more than 3 levels.
fn flat_map(img: &RgbImage) -> Vec<bool> {
    let (w, h) = img.dimensions();
    let mut edge = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let p = at(img, x, y);
            if x + 1 < w && diff(p, at(img, x + 1, y)) > 3 {
                edge[(y * w + x) as usize] = true;
                edge[(y * w + x + 1) as usize] = true;
            }
            if y + 1 < h && diff(p, at(img, x, y + 1)) > 3 {
                edge[(y * w + x) as usize] = true;
                edge[((y + 1) * w + x) as usize] = true;
            }
        }
    }
    let mut flat = vec![true; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if edge[(y * w + x) as usize] {
                for yy in y.saturating_sub(2)..(y + 3).min(h) {
                    for xx in x.saturating_sub(2)..(x + 3).min(w) {
                        flat[(yy * w + xx) as usize] = false;
                    }
                }
            }
        }
    }
    flat
}

/// The board's measures, as written to the JSON file.
fn measure_board(board: &Board, img: &RgbImage) -> Value {
    let masks = Masks::new();
    let flat = flat_map(img);
    let mut rows = serde_json::Map::new();
    for y in 0..H {
        let mut runs = Vec::new();
        let mut x = 0;
        while x < W {
            if flat[(y * W + x) as usize] && !masks.masked(x, y) {
                let c = at(img, x, y);
                let start = x;
                while x < W
                    && flat[(y * W + x) as usize]
                    && !masks.masked(x, y)
                    && at(img, x, y) == c
                {
                    x += 1;
                }
                runs.push(json!([start, x, hex(c)]));
            } else {
                x += 1;
            }
        }
        if !runs.is_empty() {
            rows.insert(y.to_string(), Value::Array(runs));
        }
    }
    let text_masks = Masks::for_text();
    let text: Vec<Value> = text_lines()
        .into_iter()
        .map(|(name, r)| {
            let g = ground(img, r, &text_masks);
            let ink = ink_box(img, r, g, INK, &text_masks)
                .unwrap_or_else(|| panic!("{}: no ink in {name}", board.png));
            json!({
                "name": name,
                "region": r.to_json(),
                "ink": ink.to_json(),
                "mass": ink_mass(img, r, g, &text_masks),
            })
        })
        .collect();
    let text_colours: serde_json::Map<String, Value> = text_colour_boxes()
        .into_iter()
        .map(|(name, r)| {
            let c = ink_colour(img, r, r, false, &masks)
                .unwrap_or_else(|| panic!("{}: no ink in the {name} box", board.png));
            (name.to_string(), json!(hex(c)))
        })
        .collect();
    let runs: serde_json::Map<String, Value> = run_boxes()
        .into_iter()
        .map(|(name, r)| {
            let c = run_colour(img, r, &masks)
                .unwrap_or_else(|| panic!("{}: no ink in the {name} run", board.png));
            (name.to_string(), json!(hex(c)))
        })
        .collect();
    json!({
        "board": board.png,
        "window_top": board.top,
        "size": [W, H],
        "edges": edges(img, &masks),
        "text": text,
        "runs": runs,
        "text_colours": text_colours,
        "flat": rows,
    })
}

/// The mascot picture's title bar lights in `cap` (1x): one message per
/// light that is not its colour.
fn picture_lights(cap: &RgbImage) -> Vec<String> {
    use kimbo::mascot::sprite::{contained_rect, PNG_SIZE};
    let window = gpui::size(px(W as f32), px(H as f32));
    let origin =
        kimbo::chrome::mascot::badge_origin(kimbo_config::look::Corner::BottomRight, window);
    let (_, top, w, h) = contained_rect();
    type Light = (&'static str, f32, fn([u8; 3]) -> bool);
    let lights: [Light; 3] = [
        ("red", 95.0, |c| c[0] > 180 && c[1] < 120 && c[2] < 120),
        ("yellow", 162.0, |c| c[0] > 190 && c[1] > 140 && c[2] < 120),
        ("green", 230.0, |c| c[1] > 140 && c[0] < 160 && c[2] < 140),
    ];
    let mut failures = Vec::new();
    for (name, png_x, ok) in lights {
        let x = f32::from(origin.x) + png_x / PNG_SIZE.0 as f32 * w;
        let y = f32::from(origin.y) + top + 88.0 / PNG_SIZE.1 as f32 * h;
        let c = at(cap, x as u32, y as u32);
        if !ok(c) {
            failures.push(format!(
                "picture: the {name} light at ({x:.1}, {y:.1}) is #{}",
                hex(c)
            ));
        }
    }
    failures
}

// ---------------------------------------------------------------------------
// The board PNGs (only for --regen and the comparison image).

fn load_board(board: &Board) -> Option<RgbImage> {
    let path = boards_dir().join(board.png);
    if !path.exists() {
        return None;
    }
    let full = image::open(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .to_rgb8();
    assert!(
        full.width() == W && full.height() >= board.top + H,
        "{}: unexpected size",
        board.png
    );
    // The window starts at `top`: the page above it is lighter than any
    // chrome of the theme's bar, and the bar's first row is uniform.
    let page = at(&full, 640, board.top - 1);
    let bar = at(&full, 640, board.top);
    assert!(
        diff(page, bar) > 3,
        "{}: no window edge at y {}",
        board.png,
        board.top
    );
    Some(image::imageops::crop_imm(&full, 0, board.top, W, H).to_image())
}

fn regen() {
    for board in [DARK, LIGHT] {
        let img = load_board(&board)
            .unwrap_or_else(|| panic!("{} is missing from {}", board.png, boards_dir().display()));
        let measures = measure_board(&board, &img);
        let path = measures_path(&board);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string(&measures).unwrap() + "\n").unwrap();
        println!("wrote {}", path.display());
    }
}

// ---------------------------------------------------------------------------
// The scene.

fn dispatch(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    action: impl gpui::Action,
) {
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_action(Box::new(action), cx)
    })
    .expect("window open");
    cx.run_until_parked();
}

/// Panes opened from now on run `/bin/sh -c script arg`.
fn set_command(cx: &mut HeadlessAppContext, home: &Path, script: &str, arg: &str) {
    let mut launch = TerminalLaunch::isolated_sh(home.to_path_buf());
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        script.into(),
        arg.into(),
    ]);
    cx.update(|cx| cx.set_global(launch));
}

/// Box-downsamples a 2x capture to 1x.
fn downsample(image: &RgbaImage) -> RgbImage {
    assert_eq!(image.dimensions(), (2 * W, 2 * H), "a 2x capture");
    RgbImage::from_fn(W, H, |x, y| {
        let mut c = [0u8; 3];
        for (i, out) in c.iter_mut().enumerate() {
            let s: u32 = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .iter()
                .map(|(dx, dy)| u32::from(image.get_pixel(2 * x + dx, 2 * y + dy).0[i]))
                .sum();
            *out = ((s + 2) / 4) as u8;
        }
        Rgb(c)
    })
}

/// Board-00's window in `theme`: four tabs titled by OSC 0 (demo-app, dev
/// server, logs, api), a bell from the hidden logs tab, the first tab in
/// front showing pane 1 with the cursor after the last prompt, and the
/// pane head and status bar showing `pty1`, `zsh`, pid 1 and `~/demo-app`.
fn scene(theme: &LookTheme) -> (RgbImage, TabLayout) {
    let mut cx = headless();
    cx.update(|cx| {
        look::install(
            cx,
            Look {
                theme: theme.clone(),
                ..Look::builtin_default()
            },
        )
    });
    let home = support::test_home(&format!("boards-{}", theme.slug));
    std::fs::create_dir_all(&home).expect("test HOME");
    let mut bytes = FIXTURE.replace("\\e", "\x1b");
    if theme.base == Base::Light {
        // The fixture writes fg-2 text (the cwd) as SGR 37, Kimbo Dark's
        // ANSI white (#A8A8A8 = fg-2). In Kimbo Light, fg-2 (#525252) is
        // ANSI black, SGR 30.
        bytes = bytes.replace("\x1b[37m", "\x1b[30m");
    }
    let file = home.join("board-pane1.bin");
    std::fs::write(&file, bytes.as_bytes()).expect("fixture written");
    set_command(
        &mut cx,
        &home,
        "printf '\\033]0;demo-app\\007'; cat \"$0\"; exec sleep 600",
        file.to_str().expect("utf-8 path"),
    );
    // The boards predate the living mascot: its greeting, breathing and
    // bubbles are pinned in `parity6_pixels` and `tests/mascot.rs`. Here the
    // badge is drawn at rest: no greeting, reduced motion.
    cx.update(|cx| {
        kimbo::mascot::view::take_app_start(cx);
        cx.set_reduce_motion(true);
        cx.set_global(kimbo::tab_drag::ReduceMotion(true));
    });
    let window = open(&mut cx);
    activate(&mut cx, window);
    support::resize(
        &mut cx,
        window,
        gpui::size(px(BOARD_WIDTH), px(BOARD_HEIGHT)),
    );
    for title in ["dev server", "logs", "api"] {
        set_command(
            &mut cx,
            &home,
            "printf '\\033]0;%s\\007' \"$0\"; stty -echo; while IFS= read -r l; do printf \"$l\"; done",
            title,
        );
        dispatch(&mut cx, window, kimbo::NewTab);
    }
    dispatch(&mut cx, window, kimbo::SelectTab1);
    let logs = cx.update(|cx| window.read(cx).expect("open").tabs().view(2).clone());
    assert!(
        cx.update(|cx| logs.read(cx).pane().write(b"\\007\n")),
        "the logs pane took the bell"
    );
    let home_var = PathBuf::from(std::env::var_os("HOME").expect("HOME is set"));
    let info = PaneInfo {
        number: 1,
        shell: "zsh".into(),
        pid: 1,
        cwd: Some(home_var.join("demo-app")),
    };
    cx.update(|cx| {
        window
            .update(cx, |root, _, cx| root.override_pane_info(Some(info), cx))
            .expect("open")
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let (ready, state) = cx.update(|cx| {
            let tabs = window.read(cx).expect("open").tabs();
            let rows = tabs.view(0).read(cx).visible_text();
            let labels: Vec<String> = (0..tabs.len()).map(|i| tabs.label(i)).collect();
            let ready = rows.get(ROWS - 1).is_some_and(|r| r.ends_with("main ❯"))
                && tabs.badge(2) == Some(kimbo::tabs::Badge::Bell)
                && labels == TAB_NAMES;
            (ready, format!("labels {labels:?}, rows {rows:#?}"))
        });
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{}: the scene never settled: {state}",
            theme.slug
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // The scene's new tabs and commands made the mascot react (a bubble,
    // Excited). Let the reactions run out on the test clock, then hold Idle,
    // whose breathing reduced motion freezes.
    cx.background_executor()
        .advance_clock(std::time::Duration::from_secs(30));
    cx.run_until_parked();
    cx.update(|cx| {
        let mascot = window.read(cx).expect("open").mascot().clone();
        mascot.update(cx, |m, cx| m.force_mood(kimbo::mascot::Mood::Idle, cx));
    });
    cx.run_until_parked();
    // The tabs' numbers and names as the tab row shapes them.
    let shaped = |cx: &mut HeadlessAppContext, text: &str, family: &'static str, size: f32| {
        cx.update_window(window.into(), |_, window, _| {
            f32::from(text::shaped_width(
                window,
                text,
                family,
                size,
                gpui::FontWeight::NORMAL,
            ))
        })
        .expect("window open")
    };
    let mut index = [0.0; 4];
    let mut label = [0.0; 4];
    for (k, name) in TAB_NAMES.iter().enumerate() {
        index[k] = shaped(&mut cx, &(k + 1).to_string(), GEIST_MONO, 11.0);
        label[k] = shaped(&mut cx, name, GEIST, 13.0);
    }
    (
        downsample(&capture(&mut cx, window)),
        TabLayout::new(index, label),
    )
}

// ---------------------------------------------------------------------------
// The tab row: the boards' content-sized tabs against the equal-width
// layout (the spec change in the module doc).

/// The scene's four tab titles, the first in front, the third with the
/// bell's dot.
const TAB_NAMES: [&str; 4] = ["demo-app", "dev server", "logs", "api"];
const TAB_WITH_DOT: usize = 2;

/// Where the boards put each tab and where the equal-width layout does.
struct TabLayout {
    /// Each tab's width in the layout.
    width: f32,
    /// How far (px) the layout moves tab `k` from where the board draws it.
    shifts: [f64; 4],
}

impl TabLayout {
    /// From the shaped widths of the tabs' numbers and names (`index`,
    /// `label`): the board lays each tab out as its content (the padding,
    /// the number, the name, the dot when it has one, the close button on
    /// the tab in front); the layout gives every tab the same width.
    fn new(index: [f32; 4], label: [f32; 4]) -> Self {
        let width = tab_width(strip_room(BOARD_WIDTH), TAB_NAMES.len());
        let mut board_left = TAB_ROW_PAD_X;
        let mut shifts = [0.0; 4];
        for k in 0..4 {
            let layout_left = TAB_ROW_PAD_X + k as f32 * (width + TAB_GAP);
            shifts[k] = f64::from(layout_left - board_left);
            let end = if k == 0 {
                TAB_INDEX_GAP + TAB_CLOSE + TAB_ACTIVE_PAD_RIGHT
            } else if k == TAB_WITH_DOT {
                TAB_INDEX_GAP + ACTIVITY_DOT + TAB_INACTIVE_PAD_RIGHT
            } else {
                TAB_INACTIVE_PAD_RIGHT
            };
            board_left += TAB_PAD_LEFT + index[k] + TAB_INDEX_GAP + label[k] + end + TAB_GAP;
        }
        TabLayout { width, shifts }
    }

    /// Tab `k`'s left and right edges in the layout.
    fn tab_x(&self, k: usize) -> (f32, f32) {
        let left = TAB_ROW_PAD_X + k as f32 * (self.width + TAB_GAP);
        (left, left + self.width)
    }

    /// The pills' top and bottom rows.
    fn pill_y() -> (u32, u32) {
        let top = TAB_ROW_TOP + (TAB_ROW_HEIGHT - TAB_HEIGHT) / 2.0;
        (top as u32, (top + TAB_HEIGHT) as u32)
    }

    /// Where the row's board-measured runs stop being checked: the whole
    /// row, since the board's pill at its right end is superseded.
    const ROW_END: u32 = W;

    /// The tab row's rows between its hairlines.
    fn row_y() -> (u32, u32) {
        (
            TAB_ROW_TOP as u32 + 1,
            (TAB_ROW_TOP + TAB_ROW_HEIGHT) as u32,
        )
    }

    /// The tab whose label a text line or colour box `name` measures.
    fn label_tab(name: &str) -> Option<usize> {
        let rest = name.strip_prefix("tab ")?;
        let (n, what) = rest.split_once(' ')?;
        let n: usize = n.parse().ok()?;
        (what == "label" && (1..=4).contains(&n)).then(|| n - 1)
    }

    fn moved(r: Rect, by: f64) -> Rect {
        let m = |x: u32| (f64::from(x) + by).round().max(0.0) as u32;
        rect(m(r.x0), r.y0, m(r.x1), r.y1)
    }
}

/// The board's flat-run colour of row `y` at `x`, if a run holds it.
fn board_colour_at(measures: &Value, x: u32, y: u32) -> Option<[u8; 3]> {
    measures["flat"][y.to_string()]
        .as_array()?
        .iter()
        .find(|run| {
            let (x0, x1) = (
                run[0].as_u64().unwrap() as u32,
                run[1].as_u64().unwrap() as u32,
            );
            (x0..x1).contains(&x)
        })
        .map(|run| unhex(run[2].as_str().unwrap()))
}

/// The tab row left of [`TabLayout::ROW_END`], against the layout: the
/// row's ground (the board's, right of every tab) above and below the
/// pills, beside them, between them and inside the tabs behind; the tab in
/// front's fill (the board's) inside its pill, above its text. Within 1
/// level, as the flat runs.
fn tab_row_ground(measures: &Value, cap: &RgbImage, layout: &TabLayout) -> Vec<String> {
    let mut failures = Vec::new();
    let (row_top, row_bottom) = TabLayout::row_y();
    let (pill_top, pill_bottom) = TabLayout::pill_y();
    let Some(ground) = board_colour_at(measures, 900, (row_top + row_bottom) / 2) else {
        return vec!["tab row: the board has no ground at x 900".into()];
    };
    let fill_y = pill_top + 4;
    let Some(fill) = board_colour_at(measures, 60, fill_y) else {
        return vec![format!(
            "tab row: the board has no active fill at (60, {fill_y})"
        )];
    };
    let mut ground_px: Vec<(u32, u32)> = Vec::new();
    for y in (row_top..pill_top).chain(pill_bottom..row_bottom) {
        ground_px.extend((0..TabLayout::ROW_END).map(|x| (x, y)));
    }
    let (_, last_right) = layout.tab_x(3);
    let mut gaps = vec![(0, TAB_ROW_PAD_X as u32)];
    for k in 0..4 {
        let (_, right) = layout.tab_x(k);
        let next = if k < 3 {
            layout.tab_x(k + 1).0
        } else {
            last_right + TAB_GAP
        };
        gaps.push((right as u32, next as u32));
    }
    // Right of the new tab button, where the board drew the pill.
    let new_tab_right = last_right + TAB_GAP + NEW_TAB_BUTTON;
    gaps.push((new_tab_right.ceil() as u32 + 1, W));
    for y in pill_top..pill_bottom {
        for &(x0, x1) in &gaps {
            ground_px.extend((x0..x1).map(|x| (x, y)));
        }
    }
    // Inside the tabs behind, clear of their rounded ends, above the text.
    let end = (TAB_HEIGHT / 2.0) as u32 + 1;
    for k in 1..4 {
        let (l, r) = layout.tab_x(k);
        for y in pill_top + 2..fill_y + 1 {
            ground_px.extend((l as u32 + end..r as u32 - end).map(|x| (x, y)));
        }
    }
    let off: Vec<(u32, u32)> = ground_px
        .into_iter()
        .filter(|&(x, y)| diff(at(cap, x, y), ground) > 1)
        .collect();
    if let Some(&(x, y)) = off.first() {
        failures.push(format!(
            "tab row ground #{}: {} pixels off, first ({x}, {y}) #{}",
            hex(ground),
            off.len(),
            hex(at(cap, x, y))
        ));
    }
    let (l, r) = layout.tab_x(0);
    let off: Vec<u32> = (l as u32 + end..r as u32 - end)
        .filter(|&x| diff(at(cap, x, fill_y), fill) > 1)
        .collect();
    if let Some(&x) = off.first() {
        failures.push(format!(
            "active tab fill #{} at y {fill_y}: {} pixels off, first x {x} #{}",
            hex(fill),
            off.len(),
            hex(at(cap, x, fill_y))
        ));
    }
    failures
}

// ---------------------------------------------------------------------------
// The comparison.

fn as_rect(v: &Value) -> Rect {
    let n = |i: usize| v[i].as_u64().expect("box coordinate") as u32;
    rect(n(0), n(1), n(2), n(3))
}

/// Compares `cap` with `board`'s measures; returns one message per region
/// outside its tolerance.
fn compare(board: &Board, measures: &Value, cap: &RgbImage, tabs: &TabLayout) -> Vec<String> {
    let masks = Masks::new();
    let mut failures = Vec::new();

    // Flat runs: every pixel within 1 level.
    // In the tab row, left of `TabLayout::ROW_END`, the board's runs draw
    // its content-sized tabs: `tab_row_ground` checks that part instead.
    let (row_top, row_bottom) = TabLayout::row_y();
    let mut bad_runs = Vec::new();
    let mut bad_pixels = 0usize;
    for (y, runs) in measures["flat"].as_object().expect("flat rows") {
        let y: u32 = y.parse().expect("row number");
        for run in runs.as_array().expect("runs") {
            let (mut x0, x1) = (
                run[0].as_u64().unwrap() as u32,
                run[1].as_u64().unwrap() as u32,
            );
            if (row_top..row_bottom).contains(&y) {
                x0 = x0.max(TabLayout::ROW_END);
                if x0 >= x1 {
                    continue;
                }
            }
            let want = unhex(run[2].as_str().unwrap());
            let off: Vec<u32> = (x0..x1)
                .filter(|&x| diff(at(cap, x, y), want) > 1)
                .collect();
            if let Some(&first) = off.first() {
                bad_pixels += off.len();
                bad_runs.push(format!(
                    "y {y} x {x0}..{x1} #{}: {} pixels off, first x {first} #{}",
                    hex(want),
                    off.len(),
                    hex(at(cap, first, y))
                ));
            }
        }
    }
    if !bad_runs.is_empty() {
        let shown: Vec<&String> = bad_runs.iter().take(12).collect();
        failures.push(format!(
            "flat: {bad_pixels} pixels in {} runs differ by more than 1 level: {shown:#?}",
            bad_runs.len()
        ));
    }

    failures.extend(tab_row_ground(measures, cap, tabs));

    // Edges and boxes: within 1 px. The active tab: the board's top,
    // bottom and left edge, the layout's right edge, measured over the
    // layout's first tab (the next starts after a 4 px gap).
    let mut got = edges(cap, &masks);
    let (_, active_right) = tabs.tab_x(0);
    got.insert(
        "active tab".into(),
        shape_box(cap, rect(0, 46, active_right as u32 + 2, 89), &masks)
            .into_iter()
            .flat_map(|r| [r.x0, r.y0, r.x1, r.y1].map(f64::from))
            .collect(),
    );
    for (name, want) in measures["edges"].as_object().expect("edges") {
        // Superseded by the 2026-12-16 design change (see the module docs).
        if name == "command pill" {
            continue;
        }
        // The boards draw the old `>_<` text badge; the mascot picture
        // replaced it (3f6d0a46). The picture is checked on its own below
        // instead of against the board's badge box.
        if name == "badge" {
            continue;
        }
        let mut want: Vec<f64> = want
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        if name == "active tab" && want.len() == 4 {
            want[2] = f64::from(active_right);
        }
        let have = got.get(name).cloned().unwrap_or_default();
        let ok =
            have.len() == want.len() && have.iter().zip(&want).all(|(h, w)| (h - w).abs() <= 1.0);
        if !ok {
            failures.push(format!(
                "edge {name}: board {want:?}, window {have:?} (±1 px)"
            ));
        }
    }

    // Text lines: ink box within 1 px on every side, mass within
    // `TEXT_MASS_BAND`, the cursor cell left out.
    let text_masks = Masks::for_text();
    for line in measures["text"].as_array().expect("text") {
        let name = line["name"].as_str().unwrap();
        // A tab label: the board's region and ink moved with its tab.
        let shift = TabLayout::label_tab(name).map_or(0.0, |k| tabs.shifts[k]);
        let r = TabLayout::moved(as_rect(&line["region"]), shift);
        let board_ink = as_rect(&line["ink"]);
        let want = TabLayout::moved(board_ink, shift);
        let want_mass = line["mass"].as_u64().unwrap();
        let g = ground(cap, r, &text_masks);
        match ink_box(cap, r, g, INK, &text_masks) {
            None => failures.push(format!("text {name}: no ink in {r:?} (board {want:?})")),
            Some(have) => {
                // Against the unrounded move: the same tolerance as
                // every other line.
                let x =
                    |board: u32, have: u32| (f64::from(have) - (f64::from(board) + shift)).abs();
                let sides = [
                    x(board_ink.x0, have.x0),
                    f64::from(have.y0.abs_diff(want.y0)),
                    x(board_ink.x1, have.x1),
                    f64::from(have.y1.abs_diff(want.y1)),
                ];
                if sides.iter().any(|&d| d > 1.0) {
                    failures.push(format!(
                        "text {name}: ink box {:?} vs board {:?} (±1 px)",
                        [have.x0, have.y0, have.x1, have.y1],
                        [want.x0, want.y0, want.x1, want.y1]
                    ));
                }
            }
        }
        let mass = ink_mass(cap, r, g, &text_masks);
        let off = mass as f64 / want_mass as f64 - 1.0;
        let (lighter, heavier) = TEXT_MASS_BAND;
        if !(lighter..=heavier).contains(&off) {
            failures.push(format!(
                "text {name}: ink mass {mass} vs board {want_mass} ({:+.1} %, band {:+.0} to {:+.0} %)",
                off * 100.0,
                lighter * 100.0,
                heavier * 100.0
            ));
        }
    }

    // Chrome text colours: within 16 levels per channel, as the runs.
    for (name, r) in text_colour_boxes() {
        let r = TabLayout::moved(
            r,
            TabLayout::label_tab(name).map_or(0.0, |k| tabs.shifts[k]),
        );
        let want = unhex(
            measures["text_colours"][name]
                .as_str()
                .expect("text colour"),
        );
        match ink_colour(cap, r, r, false, &masks) {
            None => failures.push(format!(
                "text colour {name}: no ink at {r:?} (board #{})",
                hex(want)
            )),
            Some(have) if diff(have, want) > 16 => failures.push(format!(
                "text colour {name}: #{} vs board #{} (±16 levels)",
                hex(have),
                hex(want)
            )),
            Some(_) => {}
        }
    }

    // Run colours: within 16 levels per channel.
    for (name, r) in run_boxes() {
        let want = unhex(measures["runs"][name].as_str().expect("run colour"));
        match run_colour(cap, r, &masks) {
            None => failures.push(format!(
                "run {name}: no ink at {r:?} (board #{})",
                hex(want)
            )),
            Some(have) if diff(have, want) > 16 => failures.push(format!(
                "run {name}: #{} vs board #{} (±16 levels)",
                hex(have),
                hex(want)
            )),
            Some(_) => {}
        }
    }
    let _ = board;

    // The mascot picture in the bottom right corner: its three title bar
    // lights (red, yellow, green) at their places in the contained PNG.
    failures.extend(picture_lights(cap));
    failures
}

/// The comparison picture: board and window side by side, their difference
/// (x4) and the masks over the window.
fn write_comparison(board: &Board, img: &RgbImage, cap: &RgbImage) {
    let masks = Masks::new();
    let mut out = RgbImage::new(2 * W, 2 * H);
    for y in 0..H {
        for x in 0..W {
            let (b, c) = (at(img, x, y), at(cap, x, y));
            out.put_pixel(x, y, Rgb(b));
            out.put_pixel(W + x, y, Rgb(c));
            let d = (u32::from(diff(b, c)) * 4).min(255) as u8;
            out.put_pixel(x, H + y, Rgb([d, d, d]));
            let m = if masks.masked(x, y) {
                [c[0] / 2 + 64, c[1] / 2, c[2] / 2 + 64]
            } else {
                c
            };
            out.put_pixel(W + x, H + y, Rgb(m));
        }
    }
    let path = crate_dir().join("docs").join(board.out);
    match out.save(&path) {
        Ok(()) => println!("wrote {}", path.display()),
        Err(e) => println!("could not write {}: {e}", path.display()),
    }
}

fn board_matches(board: &Board) {
    let text = std::fs::read_to_string(measures_path(board)).unwrap_or_else(|e| {
        panic!(
            "{}: {e} (run `cargo test --test look_boards -- --regen` with the boards on disk)",
            measures_path(board).display()
        )
    });
    let measures: Value = serde_json::from_str(&text).expect("measures JSON");
    let theme = builtin(board.slug).expect("built in");
    let (cap, tabs) = scene(&theme);
    if let Some(img) = load_board(board) {
        write_comparison(board, &img, &cap);
    }
    let failures = compare(board, &measures, &cap, &tabs);
    assert!(
        failures.is_empty(),
        "{} ({}) differs from {} in {} regions:\n{}",
        board.slug,
        board.png,
        board.measures,
        failures.len(),
        failures.join("\n")
    );
}

fn board_dark_matches() {
    board_matches(&DARK);
}

fn board_light_matches() {
    board_matches(&LIGHT);
}

fn main() -> ExitCode {
    if std::env::args().any(|a| a == "--regen") {
        regen();
        return ExitCode::SUCCESS;
    }
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 2] = [
        ("board_dark_matches", board_dark_matches),
        ("board_light_matches", board_light_matches),
    ];
    let names: Vec<&str> = tests.iter().map(|(name, _)| *name).collect();
    let selected = selection.select(&names);
    let mut failed = false;
    for (name, test) in tests {
        if !selected.contains(&name) {
            continue;
        }
        match panic::catch_unwind(AssertUnwindSafe(test)) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed = true;
            }
        }
    }
    support::remove_test_homes();
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
