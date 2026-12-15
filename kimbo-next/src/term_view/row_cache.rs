//! Shaped rows, cached by row identity.
//!
//! [`RowCache`] maps `(RowId, generation)` to a [`ShapedRow`]: one
//! `gpui::ShapedLine` per style run plus the row's background runs. The view
//! gives a row a new generation only when damage names it and its cells
//! really changed, so a row is shaped again only when its text or style
//! changed, the theme or font changed (the view clears the cache), or its
//! id is not cached (a new row scrolled in).
//!
//! Colours are resolved here, against the engine's colours in effect
//! ([`EngineResolvedColors`]), so colours a program set (OSC 4, 10, 11)
//! show. Bold does not brighten (as Ghostty's default); inverse swaps the
//! resolved foreground and background; faint draws the foreground at
//! [`FAINT_ALPHA`]. A dimmed view (an unfocused pane) shapes its rows
//! with every colour's alpha multiplied by its `alpha` factor; the default
//! background is not a cell colour and so is never dimmed here.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    px, Hsla, Pixels, Rgba, ShapedLine, SharedString, StrikethroughStyle, TextRun, UnderlineStyle,
    WindowTextSystem,
};

use super::font::{cell_font, CellMetrics};
use crate::engine::{
    CellText, CellWidth, Color, EngineResolvedColors, RenderCell, RenderRow, Rgb, RowId, Style,
    StyleFlags, Underline,
};
use crate::look::fonts::JETBRAINS_NERD_FAMILY;

/// Foreground alpha of faint (SGR 2) text.
pub const FAINT_ALPHA: f32 = 0.5;
/// Thickness of underlines and strikethroughs, in logical pixels.
pub const LINE_THICKNESS: f32 = 1.0;

pub fn rgb_to_rgba(c: Rgb) -> Rgba {
    Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: 1.0,
    }
}

fn resolve(color: Color, default: Rgb, colors: &EngineResolvedColors) -> Rgb {
    match color {
        Color::Default => default,
        Color::Palette(n) => colors.palette[usize::from(n)],
        Color::Rgb(r, g, b) => Rgb::new(r, g, b),
    }
}

/// A cell's colours as drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellColors {
    pub fg: Rgba,
    /// `None` when the cell shows the default background, which the view
    /// paints under the whole grid.
    pub bg: Option<Rgba>,
    pub underline: Rgba,
}

/// Resolves a cell style against the colours in effect.
pub fn cell_colors(style: &Style, colors: &EngineResolvedColors) -> CellColors {
    let mut fg = resolve(style.fg, colors.foreground, colors);
    let mut bg = resolve(style.bg, colors.background, colors);
    let mut bg_is_default = style.bg == Color::Default;
    if style.flags.contains(StyleFlags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
        bg_is_default = false;
    }
    let mut fg = rgb_to_rgba(fg);
    if style.flags.contains(StyleFlags::FAINT) {
        fg.a = FAINT_ALPHA;
    }
    let underline = match style.underline_color {
        Color::Default => fg,
        other => rgb_to_rgba(resolve(other, colors.foreground, colors)),
    };
    CellColors {
        fg,
        bg: (!bg_is_default).then(|| rgb_to_rgba(bg)),
        underline,
    }
}

/// A run of equal background colour, in columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BgRun {
    pub start: u16,
    /// Exclusive.
    pub end: u16,
    pub color: Rgba,
}

/// One shaped style run, drawn from column `col`.
#[derive(Clone, Debug)]
pub struct TextSegment {
    pub col: u16,
    /// Columns the run covers.
    pub cols: u16,
    pub line: ShapedLine,
    /// A wide character: drawn clipped to its two cells.
    pub wide: bool,
}

/// A row ready to paint.
#[derive(Clone, Debug, Default)]
pub struct ShapedRow {
    pub backgrounds: Vec<BgRun>,
    pub text: Vec<TextSegment>,
}

/// `c` with its alpha multiplied by `alpha`.
pub fn with_alpha(c: Rgba, alpha: f32) -> Rgba {
    Rgba {
        a: c.a * alpha,
        ..c
    }
}

/// The background runs of a row: equal neighbours merged, default
/// background left out.
pub fn background_runs(row: &RenderRow, colors: &EngineResolvedColors) -> Vec<BgRun> {
    background_runs_at(row, colors, 1.0)
}

/// As [`background_runs`], each colour's alpha multiplied by `alpha`.
fn background_runs_at(row: &RenderRow, colors: &EngineResolvedColors, alpha: f32) -> Vec<BgRun> {
    let mut runs: Vec<BgRun> = Vec::new();
    for (col, cell) in row.cells.iter().enumerate() {
        let Some(color) = cell_colors(&cell.style, colors).bg else {
            continue;
        };
        let color = with_alpha(color, alpha);
        let col = col as u16;
        match runs.last_mut() {
            Some(last) if last.end == col && last.color == color => last.end += 1,
            _ => runs.push(BgRun {
                start: col,
                end: col + 1,
                color,
            }),
        }
    }
    runs
}

/// What makes two cells' text look the same.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TextAttrs {
    fg: Rgba,
    underline: Option<(Rgba, bool)>,
    strikethrough: bool,
    bold: bool,
    italic: bool,
    /// The cell holds a Private Use Area glyph (Nerd Font icons): drawn
    /// with the symbols family, so it is a run of its own.
    symbol: bool,
}

/// Private Use Area: the BMP block and the two supplementary planes.
fn is_private_use(c: char) -> bool {
    matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}')
}

fn is_symbol_cell(cell: &RenderCell, metrics: &CellMetrics) -> bool {
    if metrics.family.as_ref() == JETBRAINS_NERD_FAMILY
        || cell.style.flags.contains(StyleFlags::INVISIBLE)
    {
        return false;
    }
    match &cell.text {
        CellText::Empty => false,
        CellText::Char(c) => is_private_use(*c),
        CellText::Cluster(s) => s.chars().next().is_some_and(is_private_use),
    }
}

fn text_attrs(
    cell: &RenderCell,
    colors: &EngineResolvedColors,
    metrics: &CellMetrics,
    alpha: f32,
) -> TextAttrs {
    let c = cell_colors(&cell.style, colors);
    let c = CellColors {
        fg: with_alpha(c.fg, alpha),
        bg: c.bg,
        underline: with_alpha(c.underline, alpha),
    };
    let flags = cell.style.flags;
    // Concealed (SGR 8) hides the whole cell but its background, lines
    // under and through it included, as in xterm and Ghostty.
    let concealed = flags.contains(StyleFlags::INVISIBLE);
    TextAttrs {
        fg: c.fg,
        underline: match cell.style.underline {
            _ if concealed => None,
            Underline::None => None,
            Underline::Curly => Some((c.underline, true)),
            _ => Some((c.underline, false)),
        },
        strikethrough: !concealed && flags.contains(StyleFlags::STRIKETHROUGH),
        bold: flags.contains(StyleFlags::BOLD),
        italic: flags.contains(StyleFlags::ITALIC),
        symbol: is_symbol_cell(cell, metrics),
    }
}

fn push_cell_text(out: &mut String, cell: &RenderCell) {
    if cell.style.flags.contains(StyleFlags::INVISIBLE) {
        out.push(' ');
        return;
    }
    match &cell.text {
        CellText::Empty => out.push(' '),
        CellText::Char(c) => out.push(*c),
        CellText::Cluster(s) => out.push_str(s),
    }
}

struct Run {
    col: u16,
    cols: u16,
    text: String,
    attrs: TextAttrs,
    /// Holds something besides spaces, or a line through or under it.
    visible: bool,
}

/// Shapes `row`: background runs, and one `ShapedLine` per run of narrow
/// cells with equal text attributes. A wide character is a run of its own,
/// so the glyphs after it stay on the grid. Spacer cells draw nothing.
/// Runs of only blanks with no line under or through them are left out.
/// Every colour's alpha is multiplied by `alpha` (1.0: as resolved).
pub fn shape_row(
    row: &RenderRow,
    colors: &EngineResolvedColors,
    metrics: &CellMetrics,
    text_system: &WindowTextSystem,
    alpha: f32,
) -> ShapedRow {
    let mut shaped = ShapedRow {
        backgrounds: background_runs_at(row, colors, alpha),
        text: Vec::new(),
    };
    let mut current: Option<Run> = None;
    let flush = |run: Option<Run>, out: &mut Vec<TextSegment>, wide: bool| {
        let Some(run) = run else { return };
        if !run.visible {
            return;
        }
        let line = shape_run(&run, metrics, text_system, wide);
        out.push(TextSegment {
            col: run.col,
            cols: run.cols,
            line,
            wide,
        });
    };
    for (col, cell) in row.cells.iter().enumerate() {
        let col = col as u16;
        match cell.width {
            CellWidth::Spacer => flush(current.take(), &mut shaped.text, false),
            CellWidth::Wide => {
                flush(current.take(), &mut shaped.text, false);
                let mut text = String::new();
                push_cell_text(&mut text, cell);
                let attrs = text_attrs(cell, colors, metrics, alpha);
                let run = Run {
                    col,
                    cols: 2,
                    visible: text.trim() != "" || attrs.underline.is_some() || attrs.strikethrough,
                    text,
                    attrs,
                };
                flush(Some(run), &mut shaped.text, true);
            }
            CellWidth::Narrow => {
                let attrs = text_attrs(cell, colors, metrics, alpha);
                let blank = matches!(cell.text, CellText::Empty)
                    || cell.style.flags.contains(StyleFlags::INVISIBLE)
                    || matches!(cell.text, CellText::Char(' '));
                let decorated = attrs.underline.is_some() || attrs.strikethrough;
                match &mut current {
                    Some(run) if run.attrs == attrs && run.col + run.cols == col => {
                        push_cell_text(&mut run.text, cell);
                        run.cols += 1;
                        run.visible |= !blank || decorated;
                    }
                    _ => {
                        flush(current.take(), &mut shaped.text, false);
                        if blank && !decorated {
                            // A blank cell starts no run: nothing to draw.
                            continue;
                        }
                        let mut text = String::new();
                        push_cell_text(&mut text, cell);
                        current = Some(Run {
                            col,
                            cols: 1,
                            text,
                            attrs,
                            visible: true,
                        });
                    }
                }
            }
        }
    }
    flush(current.take(), &mut shaped.text, false);
    shaped
}

fn hsla(c: Rgba) -> Hsla {
    c.into()
}

/// The font for a Private Use Area glyph and its advance at `size`: the
/// bundled JetBrainsMono Nerd Font, which carries the icons. It bundles
/// Regular only, so the weight and slant are fixed. (gpui's macOS text
/// system refuses a font without an `m` glyph, which rules out the
/// symbols-only Nerd Font.)
fn symbol_font(
    text_system: &WindowTextSystem,
    glyph: char,
    size: Pixels,
) -> (gpui::Font, Option<Pixels>) {
    let font = cell_font(&SharedString::from(JETBRAINS_NERD_FAMILY), false, false);
    let id = text_system.resolve_font(&font);
    let advance = text_system.advance(id, size, glyph).ok().map(|s| s.width);
    (font, advance)
}

fn shape_run(
    run: &Run,
    metrics: &CellMetrics,
    text_system: &WindowTextSystem,
    wide: bool,
) -> ShapedLine {
    // Trailing blanks of an undecorated run draw nothing.
    let text = if run.attrs.underline.is_none() && !run.attrs.strikethrough {
        run.text.trim_end_matches(' ')
    } else {
        run.text.as_str()
    };
    let text = SharedString::from(text.to_string());
    let thickness: Pixels = px(LINE_THICKNESS);
    let mut font_size = metrics.font_size;
    let font = if run.attrs.symbol {
        let first = text.chars().next().unwrap_or(' ');
        let (font, advance) = symbol_font(text_system, first, font_size);
        // A symbols family can be wider than a terminal cell: scale it so
        // one glyph advances one cell and stays in it.
        let cell = if wide {
            metrics.cell_width * 2.0
        } else {
            metrics.cell_width
        };
        if let Some(advance) = advance.filter(|a| *a > px(0.0)) {
            font_size *= (cell / advance).min(1.0);
        }
        font
    } else {
        cell_font(&metrics.family, run.attrs.bold, run.attrs.italic)
    };
    let text_run = TextRun {
        len: text.len(),
        font,
        color: hsla(run.attrs.fg),
        background_color: None,
        underline: run.attrs.underline.map(|(color, wavy)| UnderlineStyle {
            thickness,
            color: Some(hsla(color)),
            wavy,
        }),
        strikethrough: run.attrs.strikethrough.then(|| StrikethroughStyle {
            thickness,
            color: Some(hsla(run.attrs.fg)),
        }),
    };
    // Narrow runs snap every glyph to the cell grid; a wide character is
    // alone in its run, so it needs no snapping.
    let force_width = (!wide).then_some(metrics.cell_width);
    text_system.shape_line(text, font_size, &[text_run], force_width)
}

/// Shaped rows by `(RowId, generation)`.
#[derive(Default)]
pub struct RowCache {
    rows: HashMap<(RowId, u64), Rc<ShapedRow>>,
    used: HashSet<(RowId, u64)>,
    misses: u64,
}

impl RowCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// The cached row for `key`, shaping it with `shape` on a miss.
    pub fn get_or_shape(
        &mut self,
        key: (RowId, u64),
        shape: impl FnOnce() -> ShapedRow,
    ) -> Rc<ShapedRow> {
        self.used.insert(key);
        if let Some(row) = self.rows.get(&key) {
            return row.clone();
        }
        self.misses += 1;
        let row = Rc::new(shape());
        self.rows.insert(key, row.clone());
        row
    }

    /// Drops every row not asked for since the last call, so the cache
    /// holds about one screen of rows.
    pub fn end_frame(&mut self) {
        let used = std::mem::take(&mut self.used);
        self.rows.retain(|key, _| used.contains(key));
    }

    /// Rows cached.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Drops every row (theme or font change).
    pub fn clear(&mut self) {
        self.rows.clear();
        self.used.clear();
    }

    /// Rows shaped so far (cache misses), over the cache's life.
    pub fn misses(&self) -> u64 {
        self.misses
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineKind;

    fn colors() -> EngineResolvedColors {
        EngineKind::KimboVt.create(10, 2, 0).colors()
    }

    fn style(fg: Color, bg: Color, flags: StyleFlags) -> Style {
        Style {
            fg,
            bg,
            flags,
            ..Style::default()
        }
    }

    #[test]
    fn default_colours_resolve_against_the_engine() {
        let c = colors();
        let r = cell_colors(&Style::default(), &c);
        assert_eq!(r.fg, rgb_to_rgba(c.foreground));
        assert_eq!(r.bg, None, "default background is left to the grid");
    }

    #[test]
    fn palette_and_direct_colours() {
        let c = colors();
        let r = cell_colors(
            &style(Color::Palette(1), Color::Rgb(1, 2, 3), StyleFlags::empty()),
            &c,
        );
        assert_eq!(r.fg, rgb_to_rgba(c.palette[1]));
        assert_eq!(r.bg, Some(rgb_to_rgba(Rgb::new(1, 2, 3))));
    }

    #[test]
    fn inverse_swaps_after_resolution() {
        let c = colors();
        let r = cell_colors(
            &style(Color::Default, Color::Default, StyleFlags::INVERSE),
            &c,
        );
        assert_eq!(r.fg, rgb_to_rgba(c.background));
        assert_eq!(r.bg, Some(rgb_to_rgba(c.foreground)));
        let r = cell_colors(
            &style(Color::Palette(2), Color::Palette(4), StyleFlags::INVERSE),
            &c,
        );
        assert_eq!(r.fg, rgb_to_rgba(c.palette[4]));
        assert_eq!(r.bg, Some(rgb_to_rgba(c.palette[2])));
    }

    #[test]
    fn faint_lowers_alpha_and_bold_does_not_brighten() {
        let c = colors();
        let faint = cell_colors(
            &style(Color::Palette(1), Color::Default, StyleFlags::FAINT),
            &c,
        );
        assert_eq!(faint.fg.a, FAINT_ALPHA);
        assert_eq!((faint.fg.r, faint.fg.g, faint.fg.b), {
            let p = rgb_to_rgba(c.palette[1]);
            (p.r, p.g, p.b)
        });
        let bold = cell_colors(
            &style(Color::Palette(1), Color::Default, StyleFlags::BOLD),
            &c,
        );
        assert_eq!(bold.fg, rgb_to_rgba(c.palette[1]), "not palette 9");
    }

    #[test]
    fn background_runs_merge_equal_neighbours() {
        let c = colors();
        let mut engine = EngineKind::KimboVt.create(10, 2, 0);
        engine.feed(b"\x1b[41m  \x1b[42m \x1b[0m  \x1b[41m \x1b[0m");
        let mut row = RenderRow::default();
        assert!(engine.read_row(0, &mut row));
        let runs = background_runs(&row, &c);
        let red = rgb_to_rgba(c.palette[1]);
        let green = rgb_to_rgba(c.palette[2]);
        assert_eq!(
            runs,
            vec![
                BgRun {
                    start: 0,
                    end: 2,
                    color: red
                },
                BgRun {
                    start: 2,
                    end: 3,
                    color: green
                },
                BgRun {
                    start: 5,
                    end: 6,
                    color: red
                },
            ]
        );
    }
}
