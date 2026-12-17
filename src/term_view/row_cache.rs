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
    px, Hsla, LineLayout, Pixels, Rgba, ShapedGlyph, ShapedGlyphs, ShapedLine, ShapedRun,
    SharedString, StrikethroughStyle, TextRun, UnderlineStyle, WindowTextSystem,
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

/// A background `transparent_black` draws as the default background,
/// today's near-black rule (src-ui/ansi-bg-transparent.ts): palette 0, 8
/// and 16, the first six grey rungs 232 to 237, and a direct colour whose
/// channels are all at or below 0x33.
fn is_black(color: Color) -> bool {
    match color {
        Color::Palette(0 | 8 | 16 | 232..=237) => true,
        Color::Rgb(r, g, b) => r <= 0x33 && g <= 0x33 && b <= 0x33,
        _ => false,
    }
}

/// Resolves a cell style against the colours in effect. With
/// `transparent_black` a black background ([`is_black`]) counts as the
/// default background and faint is ignored, both before inverse applies
/// (today's rewrite of those SGRs to 49 and 22, done at draw time).
pub fn cell_colors(
    style: &Style,
    colors: &EngineResolvedColors,
    transparent_black: bool,
) -> CellColors {
    let style_bg = if transparent_black && is_black(style.bg) {
        Color::Default
    } else {
        style.bg
    };
    let mut fg = resolve(style.fg, colors.foreground, colors);
    let mut bg = resolve(style_bg, colors.background, colors);
    let mut bg_is_default = style_bg == Color::Default;
    if style.flags.contains(StyleFlags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
        bg_is_default = false;
    }
    let mut fg = rgb_to_rgba(fg);
    if style.flags.contains(StyleFlags::FAINT) && !transparent_black {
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

/// A cell whose character is drawn as shapes ([`super::cell_glyphs`]),
/// not by the font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawnCell {
    pub col: u16,
    pub c: char,
    pub color: Rgba,
}

/// A row ready to paint.
#[derive(Clone, Debug, Default)]
pub struct ShapedRow {
    pub backgrounds: Vec<BgRun>,
    pub text: Vec<TextSegment>,
    /// Block elements, box lines and powerline separators.
    pub drawn: Vec<DrawnCell>,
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
pub fn background_runs(
    row: &RenderRow,
    colors: &EngineResolvedColors,
    transparent_black: bool,
) -> Vec<BgRun> {
    background_runs_at(row, colors, 1.0, transparent_black)
}

/// As [`background_runs`], each colour's alpha multiplied by `alpha`.
fn background_runs_at(
    row: &RenderRow,
    colors: &EngineResolvedColors,
    alpha: f32,
    transparent_black: bool,
) -> Vec<BgRun> {
    let mut runs: Vec<BgRun> = Vec::new();
    for (col, cell) in row.cells.iter().enumerate() {
        let Some(color) = cell_colors(&cell.style, colors, transparent_black).bg else {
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

fn text_attrs(cell: &RenderCell, colors: &EngineResolvedColors, how: &RowLook<'_>) -> TextAttrs {
    let (metrics, alpha) = (how.metrics, how.alpha);
    let c = cell_colors(&cell.style, colors, how.transparent_black);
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
    /// Holds a cell of more than one character (combining marks): its
    /// text is not one character per column, so it is shaped without
    /// ligatures.
    cluster: bool,
}

/// How a row is drawn besides its cells and colours.
pub struct RowLook<'a> {
    pub metrics: &'a CellMetrics,
    /// Every colour's alpha is multiplied by this (1.0: as resolved).
    pub alpha: f32,
    pub ligatures: bool,
    pub transparent_black: bool,
}

/// Shapes `row`: background runs, and one `ShapedLine` per run of narrow
/// cells with equal text attributes. A wide character is a run of its own,
/// so the glyphs after it stay on the grid. Spacer cells draw nothing.
/// Runs of only blanks with no line under or through them are left out.
pub fn shape_row(
    row: &RenderRow,
    colors: &EngineResolvedColors,
    how: &RowLook<'_>,
    text_system: &WindowTextSystem,
) -> ShapedRow {
    let mut shaped = ShapedRow {
        backgrounds: background_runs_at(row, colors, how.alpha, how.transparent_black),
        text: Vec::new(),
        drawn: Vec::new(),
    };
    let mut current: Option<Run> = None;
    let flush = |run: Option<Run>, out: &mut Vec<TextSegment>, wide: bool| {
        let Some(run) = run else { return };
        if !run.visible {
            return;
        }
        let line = shape_run(&run, how, text_system, wide);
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
                let attrs = text_attrs(cell, colors, how);
                let run = Run {
                    col,
                    cols: 2,
                    visible: text.trim() != "" || attrs.underline.is_some() || attrs.strikethrough,
                    text,
                    attrs,
                    cluster: true,
                };
                flush(Some(run), &mut shaped.text, true);
            }
            CellWidth::Narrow => {
                let attrs = text_attrs(cell, colors, how);
                let blank = matches!(cell.text, CellText::Empty)
                    || cell.style.flags.contains(StyleFlags::INVISIBLE)
                    || matches!(cell.text, CellText::Char(' '))
                    || is_kitty_placeholder(cell);
                let decorated = attrs.underline.is_some() || attrs.strikethrough;
                if let Some(c) = drawn_char(cell) {
                    // Drawn as shapes: the font draws nothing here but a
                    // line under or through it, as for a blank.
                    shaped.text_drawn(col, c, attrs.fg);
                    flush(current.take(), &mut shaped.text, false);
                    if decorated {
                        current = Some(Run {
                            col,
                            cols: 1,
                            text: " ".into(),
                            attrs,
                            visible: true,
                            cluster: false,
                        });
                    }
                    continue;
                }
                match &mut current {
                    Some(run) if run.attrs == attrs && run.col + run.cols == col => {
                        push_cell_text(&mut run.text, cell);
                        run.cols += 1;
                        run.cluster |= is_cluster(cell);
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
                            cluster: is_cluster(cell),
                        });
                    }
                }
            }
        }
    }
    flush(current.take(), &mut shaped.text, false);
    shaped
}

impl ShapedRow {
    fn text_drawn(&mut self, col: u16, c: char, color: Rgba) {
        self.drawn.push(DrawnCell { col, c, color });
    }
}

/// The character of a visible cell drawn as shapes, if it is one.
fn drawn_char(cell: &RenderCell) -> Option<char> {
    if cell.style.flags.contains(StyleFlags::INVISIBLE) {
        return None;
    }
    match cell.text {
        CellText::Char(c) if super::cell_glyphs::is_drawn(c) => Some(c),
        _ => None,
    }
}

/// A kitty graphics placeholder cell (U+10EEEE and its diacritics): the
/// image is drawn there, the character itself never (as in Ghostty).
fn is_kitty_placeholder(cell: &RenderCell) -> bool {
    use kimbo_vt::kitty::placeholder::PLACEHOLDER;
    match &cell.text {
        CellText::Char(c) => *c == PLACEHOLDER,
        CellText::Cluster(s) => s.starts_with(PLACEHOLDER),
        CellText::Empty => false,
    }
}

fn is_cluster(cell: &RenderCell) -> bool {
    !cell.style.flags.contains(StyleFlags::INVISIBLE) && matches!(cell.text, CellText::Cluster(_))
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
    let font = cell_font(
        &SharedString::from(JETBRAINS_NERD_FAMILY),
        false,
        false,
        false,
    );
    let id = text_system.resolve_font(&font);
    let advance = text_system.advance(id, size, glyph).ok().map(|s| s.width);
    (font, advance)
}

fn shape_run(
    run: &Run,
    how: &RowLook<'_>,
    text_system: &WindowTextSystem,
    wide: bool,
) -> ShapedLine {
    let metrics = how.metrics;
    // A wide character is alone in its run: nothing to join.
    let ligatures = how.ligatures && !run.cluster && !wide;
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
        cell_font(&metrics.family, run.attrs.bold, run.attrs.italic, ligatures)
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
    // alone in its run, so it needs no snapping. A run shaped with
    // ligatures is snapped here instead ([`snap_to_columns`]), from the
    // positions the font gave.
    let ligatures = ligatures && !run.attrs.symbol;
    let force_width = (!wide && !ligatures).then_some(metrics.cell_width);
    let mut line = text_system.shape_line(text, font_size, &[text_run], force_width);
    if ligatures {
        snap_to_columns(&mut line, metrics.cell_width);
    }
    line
}

/// Where each glyph of a ligature run goes on the cell grid, in paint
/// order. The run holds one character per column. Glyphs that share a
/// source index form a group that moves together. A group covering one
/// column starts at that column (what gpui's own snapping does); a
/// ligature covering several columns ends where its last column ends,
/// as wide as its advance: JetBrains Mono keeps one glyph per character
/// (`calt`), while Geist Mono draws `->` as one glyph one cell wide whose
/// ink reaches back over the cell before (`liga`).
fn column_targets(layout: &LineLayout, text: &str, cell_width: Pixels) -> Vec<Pixels> {
    let glyphs: Vec<(usize, Pixels)> = layout
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|g| (g.index, g.position.x)))
        .collect();
    let mut columns = Columns::new(text);
    let mut column = |index: usize| columns.at(index);
    let mut targets = Vec::with_capacity(glyphs.len());
    let mut group = 0;
    while group < glyphs.len() {
        let (index, base_x) = glyphs[group];
        let end = glyphs[group..]
            .iter()
            .position(|(i, _)| *i != index)
            .map_or(glyphs.len(), |n| group + n);
        let (next_index, next_x) = glyphs
            .get(end)
            .copied()
            .unwrap_or((text.len(), layout.width));
        let (first, last) = (column(index), column(next_index));
        let target = if last <= first + 1 {
            cell_width * first as f32
        } else {
            let advance = next_x - base_x;
            (cell_width * last as f32 - advance).max(cell_width * first as f32)
        };
        for (_, x) in &glyphs[group..end] {
            targets.push(target + (*x - base_x));
        }
        group = end;
    }
    targets
}

/// The column of a byte index in a text of one character per column,
/// counted on from the last index asked for (glyphs come in text order),
/// so a run costs one pass.
struct Columns<'a> {
    text: &'a str,
    index: usize,
    column: usize,
}

impl<'a> Columns<'a> {
    fn new(text: &'a str) -> Self {
        Columns {
            text,
            index: 0,
            column: 0,
        }
    }

    fn at(&mut self, index: usize) -> usize {
        let index = index.min(self.text.len());
        if index < self.index {
            *self = Columns::new(self.text);
        }
        self.column += self.text[self.index..index].chars().count();
        self.index = index;
        self.column
    }
}

/// Every glyph is its own character, in text order, within a pixel of
/// its column: what a run without a ligature that changed the glyph
/// count looks like. Glyph `k` must be the character of column `k`, and
/// there must be one glyph per character: a ligature at the end of the
/// run (nothing after it to fall off the grid) still has its glyph on its
/// first column, where its ink reaches back into the cell before.
/// Allocates nothing.
fn on_grid(layout: &LineLayout, text: &str, cell_width: Pixels) -> bool {
    let mut columns = Columns::new(text);
    let mut count = 0;
    let in_place = layout
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter())
        .all(|glyph| {
            let column = columns.at(glyph.index);
            let own = column == count;
            count += 1;
            let x = cell_width * column as f32;
            own && (glyph.position.x - x).abs() <= px(1.0)
        });
    in_place && count == text.chars().count()
}

/// Puts the glyphs of a ligature run on the cell grid
/// ([`column_targets`]). The line is rebuilt only when a glyph is more
/// than a pixel off, once, when the row is shaped (the row cache keeps
/// it); a run already on the grid ([`on_grid`]) costs one pass.
fn snap_to_columns(line: &mut ShapedLine, cell_width: Pixels) {
    if on_grid(line, &line.text, cell_width) {
        return;
    }
    let targets = column_targets(line, &line.text, cell_width);
    let off = line
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter())
        .zip(&targets)
        .any(|(glyph, x)| (glyph.position.x - *x).abs() > px(1.0));
    if !off {
        return;
    }
    let mut targets = targets.into_iter();
    let runs = line
        .runs
        .iter()
        .map(|run| ShapedRun {
            font_id: run.font_id,
            glyphs: ShapedGlyphs::from_vec(
                run.glyphs
                    .iter()
                    .map(|glyph| ShapedGlyph {
                        position: gpui::point(
                            targets.next().unwrap_or(glyph.position.x),
                            glyph.position.y,
                        ),
                        ..glyph.clone()
                    })
                    .collect(),
            ),
        })
        .collect();
    let layout = LineLayout {
        font_size: line.font_size,
        width: line
            .width
            .max(cell_width * line.text.chars().count() as f32),
        ascent: line.ascent,
        descent: line.descent,
        runs,
        len: line.len,
    };
    let slot: &mut std::sync::Arc<LineLayout> = line;
    *slot = std::sync::Arc::new(layout);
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
        let r = cell_colors(&Style::default(), &c, false);
        assert_eq!(r.fg, rgb_to_rgba(c.foreground));
        assert_eq!(r.bg, None, "default background is left to the grid");
    }

    #[test]
    fn palette_and_direct_colours() {
        let c = colors();
        let r = cell_colors(
            &style(Color::Palette(1), Color::Rgb(1, 2, 3), StyleFlags::empty()),
            &c,
            false,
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
            false,
        );
        assert_eq!(r.fg, rgb_to_rgba(c.background));
        assert_eq!(r.bg, Some(rgb_to_rgba(c.foreground)));
        let r = cell_colors(
            &style(Color::Palette(2), Color::Palette(4), StyleFlags::INVERSE),
            &c,
            false,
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
            false,
        );
        assert_eq!(faint.fg.a, FAINT_ALPHA);
        assert_eq!((faint.fg.r, faint.fg.g, faint.fg.b), {
            let p = rgb_to_rgba(c.palette[1]);
            (p.r, p.g, p.b)
        });
        let bold = cell_colors(
            &style(Color::Palette(1), Color::Default, StyleFlags::BOLD),
            &c,
            false,
        );
        assert_eq!(bold.fg, rgb_to_rgba(c.palette[1]), "not palette 9");
    }

    fn layout(glyphs: &[(usize, f32)], width: f32) -> LineLayout {
        LineLayout {
            width: px(width),
            runs: vec![ShapedRun {
                font_id: gpui::FontId(0),
                glyphs: ShapedGlyphs::from_vec(
                    glyphs
                        .iter()
                        .map(|(index, x)| ShapedGlyph {
                            id: gpui::GlyphId(0),
                            position: gpui::point(px(*x), px(0.0)),
                            index: *index,
                            is_emoji: false,
                        })
                        .collect(),
                ),
            }],
            ..LineLayout::default()
        }
    }

    /// A ligature that ends the run is not on the grid as shaped: Geist
    /// Mono's "->" glyph comes on the "-" column; snapped, it ends where
    /// the ">" column ends.
    #[test]
    fn ligature_ending_the_run_is_snapped() {
        let w = px(10.0);
        let end = layout(&[(0, 0.0), (1, 10.0)], 20.0);
        assert!(!on_grid(&end, " ->", w), "one glyph for two characters");
        assert_eq!(column_targets(&end, " ->", w), vec![px(0.0), px(20.0)]);
        let plain = layout(&[(0, 0.0), (1, 10.0), (2, 20.0)], 30.0);
        assert!(on_grid(&plain, " ->", w), "one glyph per character");
        let skipped = layout(&[(0, 0.0), (2, 10.0)], 20.0);
        assert!(!on_grid(&skipped, "a->", w), "a glyph off its column");
    }

    #[test]
    fn ligatures_stay_on_their_columns() {
        let w = px(10.0);
        // Geist Mono: "->" as one glyph one cell wide; it ends at the end
        // of column 2 and "b" stays on column 3.
        let geist = layout(&[(0, 0.0), (1, 10.0), (3, 20.0)], 30.0);
        assert_eq!(
            column_targets(&geist, "a->b", w),
            vec![px(0.0), px(20.0), px(30.0)]
        );
        // A ligature as wide as its two cells starts on its first.
        let wide = layout(&[(0, 0.0), (1, 10.0), (3, 30.0)], 40.0);
        assert_eq!(
            column_targets(&wide, "a->b", w),
            vec![px(0.0), px(10.0), px(30.0)]
        );
        // One glyph per character: each on its own column.
        let plain = layout(&[(0, 0.0), (1, 10.0), (2, 20.0), (3, 30.0)], 40.0);
        assert_eq!(
            column_targets(&plain, "a->b", w),
            vec![px(0.0), px(10.0), px(20.0), px(30.0)]
        );
    }

    #[test]
    fn transparent_black_clears_black_backgrounds() {
        let c = colors();
        for black in [
            Color::Palette(0),
            Color::Palette(8),
            Color::Palette(16),
            Color::Palette(232),
            Color::Palette(237),
            Color::Rgb(0, 0, 0),
            Color::Rgb(0x33, 0x33, 0x33),
        ] {
            let s = style(Color::Default, black, StyleFlags::empty());
            assert_eq!(
                cell_colors(&s, &c, true).bg,
                None,
                "{black:?} with the flag"
            );
        }
        let red = style(Color::Default, Color::Palette(1), StyleFlags::empty());
        assert_eq!(
            cell_colors(&red, &c, true).bg,
            Some(rgb_to_rgba(c.palette[1]))
        );
        // Just above near-black, and the next grey rung: kept.
        let dark_red = style(Color::Default, Color::Rgb(0x34, 0, 0), StyleFlags::empty());
        assert!(
            cell_colors(&dark_red, &c, true).bg.is_some(),
            "rgb(0x34,0,0) keeps its background"
        );
        let grey = style(Color::Default, Color::Palette(238), StyleFlags::empty());
        assert!(cell_colors(&grey, &c, true).bg.is_some(), "238 kept");
        let black = style(Color::Default, Color::Palette(0), StyleFlags::empty());
        assert_eq!(
            cell_colors(&black, &c, false).bg,
            Some(rgb_to_rgba(c.palette[0])),
            "flag off"
        );
        let faint = style(Color::Palette(1), Color::Default, StyleFlags::FAINT);
        assert_eq!(cell_colors(&faint, &c, true).fg.a, 1.0, "faint ignored");
        assert_eq!(cell_colors(&faint, &c, false).fg.a, FAINT_ALPHA);
        // Inverse of a black background: as with a default background.
        let inverse_black = style(Color::Default, Color::Palette(0), StyleFlags::INVERSE);
        let inverse_default = style(Color::Default, Color::Default, StyleFlags::INVERSE);
        let got = cell_colors(&inverse_black, &c, true);
        assert_eq!(got.bg, Some(rgb_to_rgba(c.foreground)));
        assert_eq!(got, cell_colors(&inverse_default, &c, true));
    }

    #[test]
    fn background_runs_merge_equal_neighbours() {
        let c = colors();
        let mut engine = EngineKind::KimboVt.create(10, 2, 0);
        engine.feed(b"\x1b[41m  \x1b[42m \x1b[0m  \x1b[41m \x1b[0m");
        let mut row = RenderRow::default();
        assert!(engine.read_row(0, &mut row));
        let runs = background_runs(&row, &c, false);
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
