//! The terminal view: one pane's grid, drawn on the GPU.
//!
//! [`TerminalView`] owns a [`Pane`] and keeps a copy of the rows it last
//! drew. Each frame it locks the engine only to copy out what changed
//! (`take_damage`, then `read_row` for the damaged rows, the cursor and,
//! after a colour change, the colours), then shapes rows through its
//! [`RowCache`] and hands them to [`TerminalElement`], which paints
//! backgrounds, text and the cursor. Nothing gpui runs on the pane's reader
//! thread: its waker only pokes a channel, and a task on the UI thread
//! turns that into `cx.notify()`.
//!
//! While a program holds synchronized output (mode 2026) the view reads
//! nothing and draws its last frame again.

pub mod element;
pub mod font;
pub mod row_cache;

use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    point, px, size, App, AsyncApp, Bounds, Global, Hsla, Pixels, Point, Rgba, ShapedLine, Size,
    Task, TextRun, WeakEntity, Window,
};
use kimbo_config::config::FontConfig;
use kimbo_config::JsonResolvedTheme;

use crate::engine::{
    CellWidth, CursorShape, EngineColors, EngineCursor, EngineDamage, EngineEvent,
    EngineResolvedColors, RenderRow, RowId,
};
use crate::pane::{Pane, PaneOptions};

pub use element::TerminalElement;
pub use font::{CellMetrics, FALLBACK_FAMILY};
pub use row_cache::{RowCache, ShapedRow};

use row_cache::{cell_colors, rgb_to_rgba, shape_row};

/// Width of the bar cursor, in logical pixels.
pub const BAR_CURSOR_WIDTH: f32 = 2.0;
/// Height of the underline cursor, in logical pixels.
pub const UNDERLINE_CURSOR_HEIGHT: f32 = 2.0;
/// Border of the hollow block cursor (inactive window), in logical pixels.
pub const HOLLOW_CURSOR_BORDER: f32 = 1.0;

/// How a new window starts its terminal: the pane options (shell, size,
/// scrollback) and the font. Without this gpui global a window runs the
/// user's login shell with the default font. Tests install one that runs
/// `/bin/sh` with an empty `ENV` and a temporary `HOME`.
#[derive(Clone, Debug, Default)]
pub struct TerminalLaunch {
    pub pane: PaneOptions,
    pub font: FontConfig,
}

impl Global for TerminalLaunch {}

impl TerminalLaunch {
    /// `/bin/sh` with an empty `ENV` and `home` (created) as `HOME`, so the
    /// shell reads none of the user's config. For tests and benchmarks;
    /// the default font and size.
    pub fn isolated_sh(home: std::path::PathBuf) -> Self {
        if let Err(error) = std::fs::create_dir_all(&home) {
            log::warn!("could not create {}: {error}", home.display());
        }
        TerminalLaunch {
            pane: PaneOptions {
                shell: Some("/bin/sh".into()),
                env: vec![
                    ("ENV".into(), String::new()),
                    ("HOME".into(), home.display().to_string()),
                ],
                ..PaneOptions::default()
            },
            font: FontConfig::default(),
        }
    }
}

/// One row as last copied from the engine, with the row cache key its
/// shaped copy lives under: the row's id and a generation that changes only
/// when the cells change. A re-read row whose cells did not change keeps
/// its key, also when the engine gave it a new id (alacritty numbers every
/// read afresh), so it is not shaped again.
#[derive(Clone, Debug)]
struct SnapRow {
    row: RenderRow,
    key: (RowId, u64),
}

impl Default for SnapRow {
    /// A row not read yet: no cells, a key no shaped row uses.
    fn default() -> Self {
        SnapRow {
            row: RenderRow::default(),
            key: (RowId(0), 0),
        }
    }
}

/// How the cursor is drawn this frame.
#[derive(Clone, Debug)]
pub(crate) enum CursorPaint {
    /// A filled block, with the glyph under it drawn again in the cell's
    /// background colour so it stays readable.
    Block {
        bounds: Bounds<Pixels>,
        color: Hsla,
        glyph: Option<Box<ShapedLine>>,
    },
    /// The cell outline: a block cursor in an inactive window.
    Hollow { bounds: Bounds<Pixels>, color: Hsla },
    /// A filled rectangle: bar and underline cursors.
    Rect { bounds: Bounds<Pixels>, color: Hsla },
}

/// Everything [`TerminalElement`] paints in one frame (its prepaint state).
pub struct Frame {
    pub(crate) rows: Vec<Rc<ShapedRow>>,
    pub(crate) cell: Size<Pixels>,
    pub(crate) background: Hsla,
    pub(crate) cursor: Option<CursorPaint>,
}

/// A pane's grid as a gpui view.
pub struct TerminalView {
    pane: Pane,
    font: FontConfig,
    metrics: CellMetrics,
    colors: EngineResolvedColors,
    /// A `ColorsChanged` arrived and the colours were not read yet (a
    /// synchronized output hold defers the read).
    colors_dirty: bool,
    opacity: f32,
    rows: Vec<SnapRow>,
    cursor: EngineCursor,
    next_generation: u64,
    cache: RowCache,
    events: Vec<crate::engine::EngineEvent>,
    grid_origin: Option<Point<Pixels>>,
    frames: u64,
    _redraw: Task<()>,
}

impl TerminalView {
    /// A view of `pane`, coloured by `theme` and drawn in `font`. The pane's
    /// engine gets the theme's colours here; the caller sizes the pane (its
    /// cell size comes from [`CellMetrics::measure`] with the same font).
    pub fn new(
        pane: Pane,
        theme: &JsonResolvedTheme,
        font: &FontConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = {
            let mut engine = pane.engine();
            engine.set_theme_colors(&EngineColors::from_theme(theme));
            engine.colors()
        };
        let metrics = CellMetrics::measure(window.text_system(), font, window.scale_factor());

        // The reader thread calls the waker at most every 8 ms; it only
        // pokes this channel (a full channel already means "redraw"), and
        // the task below notifies the view on the UI thread.
        let (tx, rx) = async_channel::bounded::<()>(1);
        pane.set_waker(Box::new(move || {
            let _ = tx.try_send(());
        }));
        let redraw = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while rx.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });

        TerminalView {
            pane,
            font: font.clone(),
            metrics,
            colors,
            colors_dirty: false,
            opacity: 1.0,
            rows: Vec::new(),
            cursor: EngineCursor::default(),
            next_generation: 0,
            cache: RowCache::new(),
            events: Vec::new(),
            grid_origin: None,
            frames: 0,
            _redraw: redraw,
        }
    }

    pub fn pane(&self) -> &Pane {
        &self.pane
    }

    /// The size of one cell in logical pixels.
    pub fn cell_size(&self) -> Size<Pixels> {
        self.metrics.cell_size()
    }

    pub fn metrics(&self) -> &CellMetrics {
        &self.metrics
    }

    pub fn font(&self) -> &FontConfig {
        &self.font
    }

    pub fn row_cache(&self) -> &RowCache {
        &self.cache
    }

    /// Drops every shaped row; the next frame shapes the screen again.
    pub fn clear_row_cache(&mut self) {
        self.cache.clear();
    }

    /// The colours cells were last resolved with.
    pub fn colors(&self) -> &EngineResolvedColors {
        &self.colors
    }

    /// Frames drawn so far.
    pub fn frames_drawn(&self) -> u64 {
        self.frames
    }

    /// Where cell (`col`, `row`) was drawn in the last frame, in window
    /// coordinates. `None` before the first frame.
    pub fn cell_bounds(&self, col: u16, row: u16) -> Option<Bounds<Pixels>> {
        let origin = self.grid_origin?;
        let cell = self.cell_size();
        Some(Bounds::new(
            point(
                origin.x + cell.width * f32::from(col),
                origin.y + cell.height * f32::from(row),
            ),
            cell,
        ))
    }

    /// Recolours the grid. Colours a program set stay (see
    /// `TerminalEngine::set_theme_colors`); the engine raises no
    /// `ColorsChanged` for a theme change on every engine, so the colours
    /// are read back here.
    pub fn set_theme(&mut self, theme: &JsonResolvedTheme, cx: &mut Context<Self>) {
        let colors = {
            let mut engine = self.pane.engine();
            engine.set_theme_colors(&EngineColors::from_theme(theme));
            engine.colors()
        };
        self.colors = colors;
        self.cache.clear();
        cx.notify();
    }

    /// Draws in `font` from the next frame on. The pane keeps its grid size
    /// and learns the new cell size.
    pub fn set_font(&mut self, font: &FontConfig, window: &mut Window, cx: &mut Context<Self>) {
        self.font = font.clone();
        self.remeasure(window);
        cx.notify();
    }

    /// Opacity of the default background (window opacity).
    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.opacity = opacity.clamp(0.0, 1.0);
        cx.notify();
    }

    fn remeasure(&mut self, window: &mut Window) {
        let metrics = CellMetrics::measure(window.text_system(), &self.font, window.scale_factor());
        if metrics.cell_px() != self.metrics.cell_px() {
            let (cols, rows) = self.pane.engine().size();
            self.pane.resize(cols, rows, metrics.cell_px());
        }
        self.metrics = metrics;
        self.cache.clear();
    }

    /// Copies what changed out of the engine. The engine lock is held only
    /// here, never while shaping or painting.
    fn sync(&mut self) {
        self.events.clear();
        self.pane.take_events(&mut self.events);
        if self
            .events
            .iter()
            .any(|e| matches!(e, EngineEvent::ColorsChanged))
        {
            self.colors_dirty = true;
        }
        // Titles, bells, clipboard and the rest are the tab's business
        // (later tasks); this view only draws.

        let mut engine = self.pane.engine();
        if engine.synchronized() {
            // Mid-hold: draw the last frame again, read nothing.
            return;
        }
        let colors = self.colors_dirty.then(|| engine.colors());
        let damage = engine.take_damage();
        let (_, rows) = engine.size();
        let cursor = engine.cursor();
        let full = matches!(damage, EngineDamage::Full) || usize::from(rows) != self.rows.len();
        let wanted: Vec<u16> = match damage {
            _ if full => (0..rows).collect(),
            EngineDamage::Rows(ys) => ys.into_iter().filter(|y| *y < rows).collect(),
            EngineDamage::Full => unreachable!("full damage is handled above"),
        };
        let mut fresh = Vec::with_capacity(wanted.len());
        for y in wanted {
            let mut row = RenderRow::default();
            if engine.read_row(y as isize, &mut row) {
                fresh.push((y, row));
            }
        }
        drop(engine);

        if let Some(colors) = colors {
            self.colors_dirty = false;
            if colors != self.colors {
                self.colors = colors;
                self.cache.clear();
            }
        }
        self.cursor = cursor;

        // A row keeps its cache key when its cells did not change: found
        // by id when it moved (scrolling), else at the same position (an
        // engine without stable row ids, or a damaged row that did not
        // change). Its shaped copy is then reused.
        let old: HashMap<RowId, usize> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, snap)| (snap.row.id, i))
            .collect();
        let mut updates = Vec::with_capacity(fresh.len());
        for (y, row) in fresh {
            let same = |snap: &&SnapRow| snap.row.cells == row.cells;
            let by_id = old.get(&row.id).map(|&i| &self.rows[i]).filter(same);
            let in_place = self.rows.get(usize::from(y)).filter(same);
            let key = match by_id.or(in_place) {
                Some(snap) => snap.key,
                None => {
                    self.next_generation += 1;
                    (row.id, self.next_generation)
                }
            };
            updates.push((y, SnapRow { row, key }));
        }
        if full {
            self.rows = vec![SnapRow::default(); usize::from(rows)];
        }
        for (y, snap) in updates {
            self.rows[usize::from(y)] = snap;
        }
    }

    /// Prepares one frame for the grid at `bounds`.
    pub(crate) fn prepare_frame(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Frame {
        self.frames += 1;
        self.grid_origin = Some(bounds.origin);
        if window.scale_factor() != self.metrics.scale {
            self.remeasure(window);
        }
        self.sync();

        let text_system = window.text_system().clone();
        let (colors, metrics, cache) = (&self.colors, &self.metrics, &mut self.cache);
        let rows: Vec<Rc<ShapedRow>> = self
            .rows
            .iter()
            .map(|snap| {
                cache.get_or_shape(snap.key, || {
                    shape_row(&snap.row, colors, metrics, &text_system)
                })
            })
            .collect();
        cache.end_frame();

        let mut background = rgb_to_rgba(self.colors.background);
        background.a = self.opacity;
        Frame {
            rows,
            cell: self.cell_size(),
            background: background.into(),
            cursor: self.cursor_paint(bounds.origin, window),
        }
    }

    fn cursor_paint(&self, origin: Point<Pixels>, window: &mut Window) -> Option<CursorPaint> {
        let cursor = self.cursor;
        if !cursor.visible {
            return None;
        }
        let snap = self.rows.get(usize::from(cursor.y))?;
        let cell = snap.row.cells.get(usize::from(cursor.x));
        let wide = cell.is_some_and(|c| c.width == CellWidth::Wide);
        let cell_size = self.cell_size();
        let width = if wide {
            cell_size.width * 2.0
        } else {
            cell_size.width
        };
        let top_left = point(
            origin.x + cell_size.width * f32::from(cursor.x),
            origin.y + cell_size.height * f32::from(cursor.y),
        );
        let bounds = Bounds::new(top_left, size(width, cell_size.height));
        let color: Hsla = rgb_to_rgba(self.colors.cursor).into();
        if !window.is_window_active() {
            return Some(CursorPaint::Hollow { bounds, color });
        }
        Some(match cursor.shape {
            CursorShape::Block => {
                let glyph = cell.and_then(|cell| {
                    // A concealed (SGR 8) character stays hidden under
                    // the cursor too.
                    if cell
                        .style
                        .flags
                        .contains(crate::engine::StyleFlags::INVISIBLE)
                    {
                        return None;
                    }
                    let mut text = String::new();
                    match &cell.text {
                        crate::engine::CellText::Empty => return None,
                        crate::engine::CellText::Char(c) => text.push(*c),
                        crate::engine::CellText::Cluster(s) => text.push_str(s),
                    }
                    let on_cursor: Rgba = cell_colors(&cell.style, &self.colors)
                        .bg
                        .unwrap_or_else(|| rgb_to_rgba(self.colors.background));
                    let flags = cell.style.flags;
                    let run = TextRun {
                        len: text.len(),
                        font: font::cell_font(
                            &self.metrics.family,
                            flags.contains(crate::engine::StyleFlags::BOLD),
                            flags.contains(crate::engine::StyleFlags::ITALIC),
                        ),
                        color: Rgba {
                            a: 1.0,
                            ..on_cursor
                        }
                        .into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    Some(Box::new(window.text_system().shape_line(
                        text.into(),
                        self.metrics.font_size,
                        &[run],
                        None,
                    )))
                });
                CursorPaint::Block {
                    bounds,
                    color,
                    glyph,
                }
            }
            CursorShape::Bar => CursorPaint::Rect {
                bounds: Bounds::new(top_left, size(px(BAR_CURSOR_WIDTH), cell_size.height)),
                color,
            },
            CursorShape::Underline => CursorPaint::Rect {
                bounds: Bounds::new(
                    point(
                        top_left.x,
                        top_left.y + cell_size.height - px(UNDERLINE_CURSOR_HEIGHT),
                    ),
                    size(width, px(UNDERLINE_CURSOR_HEIGHT)),
                ),
                color,
            },
        })
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        TerminalElement::new(cx.entity())
    }
}

/// Opens a pane for a new window from the [`TerminalLaunch`] global (or the
/// defaults), with its cell size measured for `window`.
///
/// The engine gets `theme`'s colours before the pane starts reading the
/// PTY, so a program that asks for them at once (OSC 10, 11) is answered
/// with the theme's, not the engine's defaults.
pub(crate) fn spawn_pane(
    window: &Window,
    theme: &JsonResolvedTheme,
    cx: &App,
) -> anyhow::Result<(Pane, FontConfig)> {
    let launch = cx
        .try_global::<TerminalLaunch>()
        .cloned()
        .unwrap_or_default();
    let metrics = CellMetrics::measure(window.text_system(), &launch.font, window.scale_factor());
    let mut options = launch.pane;
    options.cell_px = metrics.cell_px();
    let mut engine = options.create_engine(crate::engine::EngineKind::from_env());
    engine.set_theme_colors(&EngineColors::from_theme(theme));
    let pane = Pane::spawn(engine, options)?;
    Ok((pane, launch.font))
}
