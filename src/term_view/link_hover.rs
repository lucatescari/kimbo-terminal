//! Links in the terminal: the hovered link, its underline and ⌘-click.
//!
//! On a pointer move into another grid cell (history rows included) with
//! no button held, the view looks for a link at that cell, by priority:
//! an OSC 8 link (the drawn cells with the same link id), a URL in the
//! logical line through the cell, then a file path. Paths are a TUI chain
//! first (the plain rows from [`CHAIN_SPAN`] above to [`CHAIN_SPAN`] below,
//! stopping at soft-wrapped rows), then the paths in the logical line.
//! URLs and OSC 8 links apply at once. Path candidates go through the
//! view's [`PathCache`] and, on a miss, [`resolve_in`] on the background
//! executor; the result applies only if the pointer is still in that cell
//! and the rows it was read from are unchanged.
//!
//! The hovered link is cleared when the pointer leaves the grid, on a
//! scroll, and when one of its drawn rows changes (it is looked up again
//! at the next move). Nothing here runs unless the pointer moves over the
//! grid or a link is hovered.
//!
//! A left press with ⌘ on the hovered link, released on it with no drag,
//! opens it ([`activate`]; with Shift a path is revealed in Finder). That
//! press starts no selection and is never reported to the program, nor is
//! its motion or release.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{
    point, px, size, AsyncApp, Bounds, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Task, WeakEntity,
};

use super::row_cache::{cell_colors, with_alpha};
use super::{TerminalEvent, TerminalView};
use crate::engine::{CellWidth, RowId, TerminalEngine};
use crate::links::chain::{detect_chains, ContinuationChain, CHAIN_SPAN};
use crate::links::open::{activate, How, LinkAction, LinkTarget, PathResolver};
use crate::links::paths::{detect_paths, PathCandidate};
use crate::links::resolve::{resolve_in, PathCache, PathKey};
use crate::links::url::find_urls;
use crate::look::metrics::{LINK_UNDERLINE, LINK_UNDERLINE_FROM_BOTTOM};
use crate::notice;
use kimbo_core::text::MAX_WRAP_ROWS;
use kimbo_core::text::{anchor, locate, logical_line, row_line, GridPoint, LogicalLine, TextPoint};

/// The link under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct HoveredLink {
    /// The cells it covers, one run per row (first and last cell), oldest
    /// row first.
    pub runs: Vec<(TextPoint, TextPoint)>,
    pub target: LinkTarget,
    /// The line of the file named behind it.
    pub line: Option<u32>,
}

/// The cells of a path, the file it is, and the line named behind it.
type FoundPath = (Vec<GridPoint>, PathBuf, Option<u32>);

/// A ⌘ press on the hovered link, waiting for its release.
struct LinkPress {
    target: LinkTarget,
    cell: (u16, u16),
    reveal: bool,
    dragged: bool,
}

/// What a view keeps for links.
#[derive(Default)]
pub(crate) struct LinkState {
    /// The pane's working folder, for relative paths.
    cwd: Option<PathBuf>,
    cache: PathCache,
    hovered: Option<HoveredLink>,
    /// The screen rows the hovered link is drawn on and their row cache
    /// keys when it was found: a changed key clears it.
    keys: Vec<(usize, (RowId, u64))>,
    /// The viewport offset the hovered link was found at.
    offset: usize,
    /// The screen cell (column, row) the pointer was last seen in over
    /// the grid.
    cell: Option<(u16, u16)>,
    /// Bumped on every lookup; a background result for an older one is
    /// dropped.
    seq: u64,
    pending: Option<Task<()>>,
    press: Option<LinkPress>,
}

impl LinkState {
    /// Forgets the hovered link and the pointer's cell. Returns whether a
    /// link was hovered.
    fn clear(&mut self) -> bool {
        self.cell = None;
        self.pending = None;
        self.keys.clear();
        self.hovered.take().is_some()
    }
}

/// What a path lookup needs, read from the engine on the UI thread.
struct PathQuery {
    /// The plain rows around the pointer's row, for TUI chains.
    rows: Vec<LogicalLine>,
    /// The pointer's row in `rows` and its char index there.
    target: usize,
    target_char: Option<usize>,
    chains: Vec<ContinuationChain>,
    /// The logical line through the pointer.
    line: LogicalLine,
    candidates: Vec<PathCandidate>,
    cwd: Option<PathBuf>,
}

impl PathQuery {
    fn key(&self, raw: &str, bare: bool) -> PathKey {
        PathKey {
            cwd: self.cwd.clone(),
            raw: raw.to_owned(),
            bare,
        }
    }

    /// Every resolution the decision may ask for.
    fn keys(&self) -> Vec<PathKey> {
        let mut keys = Vec::new();
        for chain in &self.chains {
            let mut prefix = String::new();
            for piece in &chain.pieces {
                prefix.push_str(&piece.raw);
                keys.push(self.key(&prefix, false));
            }
        }
        for c in &self.candidates {
            keys.push(self.key(&c.raw, c.bare));
        }
        keys
    }

    /// The path link under the pointer, given every resolution: a chain
    /// whose first fragment does not resolve alone, by its longest
    /// resolving prefix, then a path in the logical line.
    fn decide(&self, known: &HashMap<PathKey, Option<PathBuf>>) -> Option<FoundPath> {
        let get = |key: PathKey| known.get(&key).cloned().flatten();
        for chain in &self.chains {
            let Some(first) = chain.pieces.first() else {
                continue;
            };
            if get(self.key(&first.raw, false)).is_some() {
                // Printed whole, not broken.
                continue;
            }
            let mut prefix = first.raw.clone();
            let mut best = None;
            for (n, piece) in chain.pieces.iter().enumerate().skip(1) {
                prefix.push_str(&piece.raw);
                if let Some(real) = get(self.key(&prefix, false)) {
                    best = Some((n, real));
                }
            }
            let Some((n, real)) = best else {
                continue;
            };
            let pieces = &chain.pieces[..=n];
            let under = self.target_char.is_some_and(|at| {
                pieces
                    .iter()
                    .any(|p| p.row == self.target && p.start <= at && at < p.end)
            });
            if !under {
                continue;
            }
            let cells = pieces
                .iter()
                .flat_map(|p| {
                    let cells = &self.rows[p.row].cells;
                    cells[p.start.min(cells.len())..p.end.min(cells.len())].to_vec()
                })
                .collect();
            return Some((cells, real, None));
        }
        for c in &self.candidates {
            if let Some(real) = get(self.key(&c.raw, c.bare)) {
                let cells = &self.line.cells;
                return Some((
                    cells[c.start.min(cells.len())..c.end.min(cells.len())].to_vec(),
                    real,
                    c.line,
                ));
            }
        }
        None
    }
}

/// The char index of cell `at` in `line`, a wide character's second half
/// counting as the character.
fn char_at(line: &LogicalLine, at: GridPoint) -> Option<usize> {
    line.cells.iter().position(|p| *p == at).or_else(|| {
        let before = GridPoint {
            y: at.y,
            col: at.col.checked_sub(1)?,
        };
        line.cells.iter().position(|p| *p == before)
    })
}

/// The cells, as one run per row (first and last), in order.
fn runs_of(cells: &[GridPoint]) -> Vec<(GridPoint, GridPoint)> {
    let mut runs: Vec<(GridPoint, GridPoint)> = Vec::new();
    for &p in cells {
        match runs.last_mut() {
            Some((first, last)) if first.y == p.y => {
                *first = (*first).min(p);
                *last = (*last).max(p);
            }
            _ => runs.push((p, p)),
        }
    }
    runs
}

fn to_text_runs(
    engine: &dyn TerminalEngine,
    runs: &[(GridPoint, GridPoint)],
) -> Option<Vec<(TextPoint, TextPoint)>> {
    runs.iter()
        .map(|(a, b)| Some((anchor(engine, *a)?, anchor(engine, *b)?)))
        .collect()
}

impl TerminalView {
    /// The folder relative paths in this pane resolve against (the
    /// polled cwd, else OSC 7). Its tab sets it whenever that changes.
    pub fn set_link_cwd(&mut self, cwd: Option<PathBuf>) {
        self.links.cwd = cwd;
    }

    /// The folder relative paths resolve against.
    pub fn link_cwd(&self) -> Option<&PathBuf> {
        self.links.cwd.as_ref()
    }

    /// The link under the pointer, if any.
    pub fn hovered_link(&self) -> Option<&HoveredLink> {
        self.links.hovered.as_ref()
    }

    /// Drops the hovered link (a scroll, the view hidden). The caller
    /// redraws.
    pub(crate) fn clear_link_hover(&mut self) -> bool {
        self.links.press = None;
        self.links.clear()
    }

    /// The screen cell (column, row) under window position `at`, inside
    /// the grid only.
    fn screen_cell(&self, at: Point<Pixels>) -> Option<(u16, u16)> {
        let origin = self.grid_origin?;
        let cell = self.cell_size();
        let (cw, ch) = (f32::from(cell.width), f32::from(cell.height));
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }
        let fx = f32::from(at.x - origin.x) / cw;
        let fy = f32::from(at.y - origin.y) / ch;
        let (cols, rows) = self.grid;
        let in_grid = fx >= 0.0
            && fy >= 0.0
            && fx < f32::from(cols)
            && fy < f32::from(rows)
            && (fy as usize) < self.rows.len();
        in_grid.then(|| (fx.floor() as u16, fy.floor() as u16))
    }

    fn grid_point(&self, (col, row): (u16, u16)) -> GridPoint {
        GridPoint {
            y: self.drawn_viewport().engine_row(usize::from(row)),
            col,
        }
    }

    /// A pointer move. Returns whether a ⌘ press on a link holds the
    /// pointer (the move is then nobody else's).
    pub(crate) fn link_motion(
        &mut self,
        event: &MouseMoveEvent,
        inside: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.links.press.is_some() && event.pressed_button != Some(MouseButton::Left) {
            // The release was lost (it happened outside every window):
            // the press is over, and must not swallow later events.
            self.links.press = None;
        }
        if self.links.press.is_some() {
            let cell = self.screen_cell(event.position);
            if let Some(press) = self.links.press.as_mut() {
                if cell != Some(press.cell) {
                    press.dragged = true;
                }
            }
            return true;
        }
        if event.pressed_button.is_some() {
            return false;
        }
        let cell = if inside {
            self.screen_cell(event.position)
        } else {
            None
        };
        let Some(cell) = cell else {
            if self.links.clear() {
                cx.notify();
            }
            return false;
        };
        if self.links.cell == Some(cell) {
            return false;
        }
        self.links.cell = Some(cell);
        self.look_up_link(cell, cx);
        false
    }

    /// Finds the link at screen cell `cell`: at once for OSC 8 and URLs,
    /// through the cache or the background executor for paths.
    fn look_up_link(&mut self, cell: (u16, u16), cx: &mut Context<Self>) {
        self.links.seq += 1;
        self.links.pending = None;
        let had = self.links.hovered.take().is_some();
        self.links.keys.clear();
        let at = self.grid_point(cell);
        let screen = usize::from(cell.1);
        let Some(row_key) = self.rows.get(screen).map(|snap| snap.key) else {
            if had {
                cx.notify();
            }
            return;
        };

        let engine = self.pane.engine();
        // OSC 8: the drawn cells with the same link id.
        if let Some((runs, uri)) = self.osc8_at(&**engine, at) {
            if let Some(runs) = to_text_runs(&**engine, &runs) {
                drop(engine);
                self.set_hovered(runs, LinkTarget::Url(uri), None);
                cx.notify();
                return;
            }
        }
        let Some(line) = logical_line(&**engine, at.y, MAX_WRAP_ROWS) else {
            drop(engine);
            if had {
                cx.notify();
            }
            return;
        };
        let Some(line_char) = char_at(&line, at) else {
            drop(engine);
            if had {
                cx.notify();
            }
            return;
        };
        // A URL in the logical line.
        let url = find_urls(&line.text)
            .into_iter()
            .find(|r| r.contains(&line_char));
        if let Some(range) = url {
            let text: String = line
                .text
                .chars()
                .skip(range.start)
                .take(range.len())
                .collect();
            let runs = runs_of(&line.cells[range]);
            if let Some(runs) = to_text_runs(&**engine, &runs) {
                drop(engine);
                self.set_hovered(runs, LinkTarget::Url(text), None);
                cx.notify();
                return;
            }
        }
        // Paths.
        let query = self.path_query(&**engine, at, line, line_char);
        drop(engine);
        let now = cx.background_executor().now();
        let mut known = HashMap::new();
        let mut missing = Vec::new();
        for key in query.keys() {
            if known.contains_key(&key) || missing.contains(&key) {
                continue;
            }
            match self.links.cache.get(&key, now) {
                Some(value) => {
                    known.insert(key, value);
                }
                None => missing.push(key),
            }
        }
        if missing.is_empty() {
            let found = query.decide(&known);
            self.apply_path(found);
            if had || self.links.hovered.is_some() {
                cx.notify();
            }
            return;
        }
        if had {
            cx.notify();
        }
        let home = cx.try_global::<PathResolver>().and_then(|r| r.home.clone());
        let seq = self.links.seq;
        let offset = self.drawn_offset;
        let resolving = cx.background_executor().spawn(async move {
            missing
                .into_iter()
                .map(|key| {
                    let real = resolve_in(&key.raw, key.cwd.as_deref(), home.as_deref(), key.bare);
                    (key, real)
                })
                .collect::<Vec<_>>()
        });
        self.links.pending = Some(cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let resolved = resolving.await;
                this.update(cx, |view, cx| {
                    let now = cx.background_executor().now();
                    for (key, real) in &resolved {
                        view.links.cache.put(key.clone(), real.clone(), now);
                    }
                    // Only for the cell the pointer is still in, over the
                    // rows the lookup read.
                    let current = view.links.seq == seq
                        && view.links.cell == Some(cell)
                        && view.drawn_offset == offset
                        && view.rows.get(screen).map(|s| s.key) == Some(row_key);
                    if !current {
                        return;
                    }
                    known.extend(resolved);
                    let found = query.decide(&known);
                    view.links.pending = None;
                    view.apply_path(found);
                    if view.links.hovered.is_some() {
                        cx.notify();
                    }
                    view.preview_follow(cx);
                })
                .ok();
            },
        ));
    }

    fn apply_path(&mut self, found: Option<FoundPath>) {
        let Some((cells, real, line)) = found else {
            return;
        };
        let runs = runs_of(&cells);
        let runs = to_text_runs(&**self.pane.engine(), &runs);
        if let Some(runs) = runs {
            self.set_hovered(runs, LinkTarget::Path(real), line);
        }
    }

    /// Hovers `target` over `runs`, noting the drawn rows it covers.
    fn set_hovered(
        &mut self,
        runs: Vec<(TextPoint, TextPoint)>,
        target: LinkTarget,
        line: Option<u32>,
    ) {
        let engine = self.pane.engine();
        let view = self.snapshot_viewport();
        let keys = runs
            .iter()
            .filter_map(|(a, _)| {
                let y = locate(&**engine, *a)?.y;
                let screen = view.screen_row(y)?;
                Some((screen, self.rows.get(screen)?.key))
            })
            .collect();
        drop(engine);
        self.links.keys = keys;
        self.links.offset = self.drawn_offset;
        self.links.hovered = Some(HoveredLink { runs, target, line });
    }

    /// The hovered link's box in window coordinates: the union of its
    /// drawn cells.
    pub(crate) fn hovered_link_bounds(&self) -> Option<Bounds<Pixels>> {
        let link = self.links.hovered.as_ref()?;
        let origin = self.grid_origin?;
        let cell = self.cell_size();
        let engine = self.pane.engine();
        let offset = self.drawn_offset as isize;
        let mut out: Option<Bounds<Pixels>> = None;
        for (a, b) in &link.runs {
            let (Some(a), Some(b)) = (locate(&**engine, *a), locate(&**engine, *b)) else {
                continue;
            };
            let screen = (a.y + offset) as f32;
            let run = Bounds::new(
                point(
                    origin.x + cell.width * f32::from(a.col),
                    origin.y + cell.height * screen,
                ),
                size(
                    cell.width * (f32::from(b.col) - f32::from(a.col) + 1.0),
                    cell.height,
                ),
            );
            out = Some(match out {
                Some(o) => o.union(&run),
                None => run,
            });
        }
        out
    }

    /// The OSC 8 link at `at`: the runs of drawn cells with its id, and
    /// its URI.
    fn osc8_at(
        &self,
        engine: &dyn TerminalEngine,
        at: GridPoint,
    ) -> Option<(Vec<(GridPoint, GridPoint)>, String)> {
        let view = self.snapshot_viewport();
        let screen = view.screen_row(at.y)?;
        let cells = &self.rows.get(screen)?.row.cells;
        let mut col = usize::from(at.col);
        if cells.get(col)?.width == CellWidth::Spacer && col > 0 {
            col -= 1;
        }
        let id = cells.get(col)?.hyperlink?;
        let uri = engine.hyperlink_uri(id)?;
        let mut runs = Vec::new();
        for (s, snap) in self.rows.iter().enumerate() {
            let y = view.engine_row(s);
            let mut run: Option<(u16, u16)> = None;
            for (x, cell) in snap.row.cells.iter().enumerate() {
                let x = x as u16;
                let linked = cell.hyperlink == Some(id)
                    || (cell.width == CellWidth::Spacer && run.is_some());
                match (linked, run.as_mut()) {
                    (true, Some((_, end))) => *end = x,
                    (true, None) => run = Some((x, x)),
                    (false, Some(&mut (a, b))) => {
                        runs.push((GridPoint { y, col: a }, GridPoint { y, col: b }));
                        run = None;
                    }
                    (false, None) => {}
                }
            }
            if let Some((a, b)) = run {
                runs.push((GridPoint { y, col: a }, GridPoint { y, col: b }));
            }
        }
        Some((runs, uri))
    }

    /// Reads what a path lookup at `at` needs.
    fn path_query(
        &self,
        engine: &dyn TerminalEngine,
        at: GridPoint,
        line: LogicalLine,
        line_char: usize,
    ) -> PathQuery {
        let oldest = -(engine.history_len() as isize);
        // Back over plain rows, stopping at a row soft-wrapped into from
        // the one above (that belongs to the logical line).
        let starts = |y: isize| row_line(engine, y).is_none_or(|l| l.starts_line);
        let mut from = at.y;
        while from > oldest && ((at.y - from) as usize) < CHAIN_SPAN && starts(from) {
            from -= 1;
        }
        let mut rows = Vec::new();
        for y in from..=at.y + CHAIN_SPAN as isize {
            let Some(row) = row_line(engine, y) else {
                break;
            };
            if y > from && !row.starts_line {
                break;
            }
            rows.push(row);
        }
        let target = (at.y - from) as usize;
        let target_char = rows.get(target).and_then(|row| char_at(row, at));
        let texts: Vec<String> = rows.iter().map(|r| r.text.clone()).collect();
        let chains = if target < rows.len() {
            detect_chains(&texts, target)
        } else {
            Vec::new()
        };
        let candidates = detect_paths(&line.text)
            .into_iter()
            .filter(|c| c.start <= line_char && line_char < c.end)
            .collect();
        PathQuery {
            rows,
            target,
            target_char,
            chains,
            line,
            candidates,
            cwd: self.links.cwd.clone(),
        }
    }

    /// After a frame's read: a hovered link whose drawn rows changed, or
    /// that a scroll moved, is dropped (found again at the next move).
    pub(crate) fn check_link_rows(&mut self) {
        if self.links.hovered.is_none() {
            return;
        }
        let moved = self.links.offset != self.drawn_offset;
        let changed = self
            .links
            .keys
            .iter()
            .any(|(screen, key)| self.rows.get(*screen).map(|s| s.key) != Some(*key));
        if moved || changed {
            self.links.clear();
        }
    }

    /// The hovered link's underline for this frame: 1 px in each cell's
    /// resolved foreground, its top [`LINK_UNDERLINE_FROM_BOTTOM`] above
    /// the cell's bottom. Nothing without a hovered link.
    pub(crate) fn link_underlines(&self, origin: Point<Pixels>) -> Vec<(Bounds<Pixels>, Hsla)> {
        let Some(link) = self.links.hovered.as_ref() else {
            return Vec::new();
        };
        let engine = self.pane.engine();
        let cell = self.cell_size();
        let alpha = self.paint_alpha();
        let view = self.snapshot_viewport();
        let mut out = Vec::new();
        for (a, b) in &link.runs {
            let (Some(a), Some(b)) = (locate(&**engine, *a), locate(&**engine, *b)) else {
                continue;
            };
            let Some(screen) = view.screen_row(a.y) else {
                continue;
            };
            let Some(snap) = self.rows.get(screen) else {
                continue;
            };
            let cells = &snap.row.cells;
            let mut last = usize::from(b.col);
            if cells.get(last).is_some_and(|c| c.width == CellWidth::Wide) {
                last += 1;
            }
            let last = last.min(cells.len().saturating_sub(1));
            let top =
                origin.y + cell.height * (screen as f32 + 1.0) - px(LINK_UNDERLINE_FROM_BOTTOM);
            let mut group: Option<(usize, usize, Hsla)> = None;
            for x in usize::from(a.col)..=last {
                let Some(c) = cells.get(x) else { break };
                let fg: Hsla = with_alpha(
                    cell_colors(&c.style, &self.colors, self.options.transparent_black).fg,
                    alpha,
                )
                .into();
                match group.as_mut() {
                    Some((_, end, color)) if *color == fg => *end = x,
                    _ => {
                        if let Some(g) = group.take() {
                            out.push(underline(origin, top, cell.width, g));
                        }
                        group = Some((x, x, fg));
                    }
                }
            }
            if let Some(g) = group {
                out.push(underline(origin, top, cell.width, g));
            }
        }
        out
    }

    /// A press: with ⌘ and the left button on the hovered link, it is the
    /// link's (no selection, not reported). Returns whether it was taken.
    pub(crate) fn link_press(&mut self, event: &MouseDownEvent) -> bool {
        if event.button != MouseButton::Left || !event.modifiers.platform {
            return false;
        }
        let Some(cell) = self.screen_cell(event.position) else {
            return false;
        };
        let Some(link) = self.links.hovered.as_ref() else {
            return false;
        };
        if !self.link_covers(link, self.grid_point(cell)) {
            return false;
        }
        let target = link.target.clone();
        let reveal = event.modifiers.shift && target.is_file();
        self.links.press = Some(LinkPress {
            target,
            cell,
            reveal,
            dragged: false,
        });
        true
    }

    /// A release: ends a ⌘ press on a link, opening it when released on
    /// the same link with no drag. Returns whether it was the link's.
    pub(crate) fn link_release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) -> bool {
        if event.button != MouseButton::Left {
            return false;
        }
        let Some(press) = self.links.press.take() else {
            return false;
        };
        let same = !press.dragged
            && self.screen_cell(event.position) == Some(press.cell)
            && self
                .links
                .hovered
                .as_ref()
                .is_some_and(|l| l.target == press.target);
        if same {
            let how = if press.reveal {
                How::Finder
            } else if crate::settings::current(cx).prefs.markdown_reader {
                How::Reader
            } else {
                How::DefaultApp
            };
            let this = cx.weak_entity();
            activate(
                press.target,
                how,
                Box::new(move |action, cx| {
                    if let LinkAction::Document(path) = action {
                        let event = TerminalEvent::Document(path.clone().into());
                        this.update(cx, |_, cx| cx.emit(event)).ok();
                    } else if let Some(toast) = notice::link_toast(action) {
                        notice::show(cx, toast);
                    }
                }),
                cx,
            );
        }
        true
    }

    fn link_covers(&self, link: &HoveredLink, at: GridPoint) -> bool {
        let engine = self.pane.engine();
        link.runs.iter().any(|(a, b)| {
            let (Some(a), Some(b)) = (locate(&**engine, *a), locate(&**engine, *b)) else {
                return false;
            };
            // A wide character's second half belongs to it.
            let in_run = at.col <= b.col
                || (Some(at.col) == b.col.checked_add(1) && self.is_wide(at.y, b.col));
            a.y == at.y && a.col <= at.col && in_run
        })
    }

    fn is_wide(&self, y: isize, col: u16) -> bool {
        self.snapshot_viewport()
            .screen_row(y)
            .and_then(|s| self.rows.get(s))
            .and_then(|snap| snap.row.cells.get(usize::from(col)))
            .is_some_and(|c| c.width == CellWidth::Wide)
    }
}

fn underline(
    origin: Point<Pixels>,
    top: Pixels,
    cell_width: Pixels,
    (first, last, color): (usize, usize, Hsla),
) -> (Bounds<Pixels>, Hsla) {
    (
        Bounds::new(
            point(origin.x + cell_width * first as f32, top),
            size(cell_width * (last - first + 1) as f32, px(LINK_UNDERLINE)),
        ),
        color,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gp(y: isize, col: u16) -> GridPoint {
        GridPoint { y, col }
    }

    #[test]
    fn runs_are_one_per_row() {
        let cells = [
            gp(0, 20),
            gp(0, 21),
            gp(0, 23),
            gp(1, 0),
            gp(1, 1),
            gp(2, 0),
        ];
        assert_eq!(
            runs_of(&cells),
            vec![
                (gp(0, 20), gp(0, 23)),
                (gp(1, 0), gp(1, 1)),
                (gp(2, 0), gp(2, 0))
            ]
        );
    }
}
