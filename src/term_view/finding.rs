//! Find in a terminal pane:
//!
//! - [`TerminalView::find`] runs a query over the whole buffer and lists
//!   its matches oldest first ([`find_all`], the newest [`MATCH_LIMIT`]).
//!   A new query (`Restart`, or a query that differs from the last) stays
//!   at the current match when it is one of the new query's too, else it
//!   starts near the bottom of what is on screen ([`start_at`]). `Next`
//!   and `Prev` step and wrap; `Prev` with no current match goes to the
//!   last.
//! - The current match is selected, so Copy copies it. The
//!   selection colour is not drawn over it while the selection is exactly
//!   that match: the current match shows in `match-current`.
//! - When the current match changes and its row is off screen, the
//!   viewport scrolls so the row is in the middle.
//! - New output re-runs the search [`FIND_REFRESH`] later (longer after a
//!   slow search, [`refresh_delay`]), also while output keeps coming,
//!   without moving the viewport, keeping the current match while it still
//!   exists, and raises [`TerminalEvent::FindUpdated`].
//!
//! Nothing here runs without a query: no timer, no overlay work.

use std::time::Duration;

use gpui::{App, AsyncApp, Context, WeakEntity};

use super::overlay::{selection_rects, OverlayPaint};
use super::viewport::Viewport;
use super::{TerminalEvent, TerminalView};
pub use kimbo_core::text::search::FIND_REFRESH;
use kimbo_core::text::search::{
    count_text, find_all, refresh_delay, resume_at, start_at, step, FindError, FindQuery,
    FindResults, Match, MATCH_LIMIT,
};
use kimbo_core::text::select::{Selection, SelectionMode, Side, Span};
use kimbo_core::text::{locate, text_in, GridPoint};

/// How [`TerminalView::find`] moves the current match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindStep {
    /// Search again and start at the previous current match, else near
    /// the bottom of what is on screen.
    Restart,
    Next,
    Prev,
}

/// What the find bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindStatus {
    /// The current match's index, oldest first.
    pub current: Option<usize>,
    pub total: usize,
    /// More than [`MATCH_LIMIT`] matches exist.
    pub capped: bool,
    /// The query is a regular expression that does not compile.
    pub bad_pattern: bool,
    /// The query is empty.
    pub empty: bool,
}

impl FindStatus {
    /// The count: `1/3`, `5/1000+`, `No matches`, `Invalid pattern`,
    /// `0/0` for an empty query.
    pub fn text(&self) -> String {
        if self.bad_pattern {
            return "Invalid pattern".into();
        }
        count_text(self.current, self.total, self.capped, self.empty)
    }
}

/// A pane's find: the query, its results and the current match.
pub(crate) struct FindState {
    query: FindQuery,
    results: FindResults,
    current: Option<usize>,
    bad_pattern: bool,
    /// How long the last search took.
    took: Duration,
    /// Re-runs the search. Output that comes while it waits is covered by
    /// that run.
    refresh: Option<gpui::Task<()>>,
}

impl FindState {
    pub(crate) fn current_match(&self) -> Option<Match> {
        self.results.matches.get(self.current?).copied()
    }

    pub(crate) fn matches(&self) -> &[Match] {
        &self.results.matches
    }

    fn status(&self) -> FindStatus {
        FindStatus {
            current: self.current,
            total: self.results.matches.len(),
            capped: self.results.capped,
            bad_pattern: self.bad_pattern,
            empty: false,
        }
    }
}

impl TerminalView {
    /// Searches the buffer for `query` and moves the current match by
    /// `step` (see the module docs). An empty query clears the find.
    pub fn find(
        &mut self,
        query: &FindQuery,
        step_by: FindStep,
        cx: &mut Context<Self>,
    ) -> FindStatus {
        if query.text.is_empty() {
            self.clear_find(cx);
            return self.find_status();
        }
        let same_query = self.find.as_ref().is_some_and(|f| f.query == *query);
        if step_by == FindStep::Restart || !same_query {
            let previous = self.find.as_ref().and_then(FindState::current_match);
            let (results, bad_pattern, took) = self.search(query, cx);
            let bottom = self.last_row_on_screen();
            let current = start_at(&**self.pane.engine(), &results, previous, bottom);
            let refresh = self.find.take().and_then(|f| f.refresh);
            self.find = Some(FindState {
                query: query.clone(),
                results,
                current,
                bad_pattern,
                took,
                refresh,
            });
        } else if let Some(find) = self.find.as_mut() {
            find.current = step(
                find.current,
                find.results.matches.len(),
                step_by == FindStep::Next,
            );
        }
        self.show_current_match(cx);
        cx.notify();
        self.find_status()
    }

    /// Ends the find: no query, no results, no highlights. A selection the
    /// find made stays, as xterm leaves it.
    pub fn clear_find(&mut self, cx: &mut Context<Self>) {
        if self.find.take().is_some() {
            self.overlay_match_rows.clear();
            cx.notify();
        }
    }

    /// What the find bar shows for the current find (`0/0` without one).
    pub fn find_status(&self) -> FindStatus {
        match &self.find {
            Some(find) => find.status(),
            None => FindStatus {
                empty: true,
                ..FindStatus::default()
            },
        }
    }

    /// The text of match `ix` (oldest first) by the copy rules, `None`
    /// when there is no such match or its rows are gone. For tests.
    pub fn find_match_text(&self, ix: usize) -> Option<String> {
        let m = *self.find.as_ref()?.results.matches.get(ix)?;
        let engine = self.pane.engine();
        let (start, end) = (locate(&**engine, m.start)?, locate(&**engine, m.end)?);
        Some(text_in(&**engine, start, end, false))
    }

    /// The screen rows a match (current or not) was drawn on in the last
    /// frame, top to bottom. For tests.
    pub fn overlay_match_rows(&self) -> Vec<u16> {
        self.overlay_match_rows.clone()
    }

    /// The buffer was cleared (⌘L): runs the query again over what is
    /// left and raises [`TerminalEvent::FindUpdated`]. Nothing without a
    /// query. [`TerminalView::clear_buffer`] calls it after the engine's
    /// clear.
    pub fn find_after_clear(&mut self, cx: &mut Context<Self>) {
        if self.find.is_none() {
            return;
        }
        self.refresh_find(cx);
    }

    /// New output: run the search again after [`refresh_delay`]. A refresh
    /// already waiting stays, so steady output cannot put it off. Nothing
    /// without a query.
    pub(crate) fn schedule_find_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut().filter(|f| f.refresh.is_none()) else {
            return;
        };
        let delay = refresh_delay(find.took);
        find.refresh = Some(
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |view, cx| view.refresh_find(cx)).ok();
            }),
        );
    }

    /// Runs the query again without moving the viewport. The current
    /// match stays while it still exists ([`resume_at`]). Raises
    /// `FindUpdated`.
    fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let query = find.query.clone();
        let old = find.current_match();
        let (results, bad_pattern, took) = self.search(&query, cx);
        let bottom = self.last_row_on_screen();
        let current = resume_at(&**self.pane.engine(), &results, old, bottom);
        let new = current.and_then(|i| results.matches.get(i).copied());
        // The selection follows the current match only while it is the
        // find's (the user may have selected something else since).
        let follow = old.is_some_and(|m| self.selection_is_match(m)) && new != old;
        if let Some(find) = self.find.as_mut() {
            find.results = results;
            find.current = current;
            find.bad_pattern = bad_pattern;
            find.took = took;
            find.refresh = None;
        }
        if follow {
            match new {
                Some(m) => self.select_match(m),
                None => {
                    self.drop_selection();
                }
            }
        }
        cx.emit(TerminalEvent::FindUpdated);
        cx.notify();
    }

    /// The lowest row the viewport shows, as the engine counts rows.
    fn last_row_on_screen(&self) -> isize {
        let rows = self.pane.engine().size().1;
        *Viewport::new(rows, self.offset).engine_rows().end()
    }

    /// The matches of `query`, whether the pattern was refused, and how
    /// long the search took.
    fn search(&self, query: &FindQuery, cx: &App) -> (FindResults, bool, Duration) {
        let engine = self.pane.engine();
        let clock = cx.background_executor();
        let started = clock.now();
        let (results, bad_pattern) = match find_all(&**engine, query, MATCH_LIMIT) {
            Ok(results) => (results, false),
            Err(FindError::BadPattern(_)) => (FindResults::default(), true),
        };
        (results, bad_pattern, clock.now() - started)
    }

    /// Selects the current match and scrolls its row to the
    /// middle when it is off screen.
    fn show_current_match(&mut self, _cx: &mut Context<Self>) {
        let Some(m) = self.find.as_ref().and_then(FindState::current_match) else {
            return;
        };
        self.select_match(m);
        let (y, rows, history) = {
            let engine = self.pane.engine();
            let Some(start) = locate(&**engine, m.start) else {
                return;
            };
            (start.y, engine.size().1, engine.history_len())
        };
        if Viewport::new(rows, self.offset).screen_row(y).is_some() {
            return;
        }
        let middle = (rows / 2) as isize;
        let target = (middle - y).clamp(0, isize::try_from(history).unwrap_or(isize::MAX));
        self.offset = usize::try_from(target).unwrap_or(0);
        self.scroll_accum = 0.0;
    }

    /// Makes `m` the selection (whole cells, first to last).
    fn select_match(&mut self, m: Match) {
        let engine = self.pane.engine();
        let (Some(start), Some(end)) = (locate(&**engine, m.start), locate(&**engine, m.end))
        else {
            return;
        };
        let selection =
            Selection::new(&**engine, start, Side::Left, SelectionMode::Cell).map(|mut s| {
                s.extend(&**engine, end, Side::Right);
                s
            });
        drop(engine);
        self.drop_selection();
        self.selection = selection;
    }

    /// The selection is exactly match `m` (as the find selected it).
    pub(crate) fn selection_is_match(&self, m: Match) -> bool {
        self.selection.as_ref().is_some_and(|s| {
            s.mode == SelectionMode::Cell
                && s.anchor.at == m.start
                && s.anchor.side == Side::Left
                && s.head.at == m.end
                && s.head.side == Side::Right
        })
    }
}

impl TerminalView {
    /// Adds this frame's find layers to `paint`: a rectangle per drawn row
    /// of each match on screen, the current match's rectangles, and its
    /// characters shaped in `on-match-current`. Each match's place is
    /// looked up once per frame; nothing runs without a query.
    pub(crate) fn find_overlay(
        &mut self,
        origin: gpui::Point<gpui::Pixels>,
        paint: &mut OverlayPaint,
        window: &mut gpui::Window,
    ) {
        self.overlay_match_rows.clear();
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let cols = self.grid.0;
        let cell = self.cell_size();
        let visible = self.drawn_viewport().engine_rows();
        let (top, bottom) = (*visible.start(), *visible.end());
        let current = find.current;
        let mut drawn_rows = Vec::new();
        let mut current_span = None;
        {
            let engine = self.pane.engine();
            for (ix, m) in find.matches().iter().enumerate() {
                let Some(start) = locate(&**engine, m.start) else {
                    continue;
                };
                if start.y > bottom {
                    // Oldest first: every later match is below the screen.
                    break;
                }
                let Some(end) = locate(&**engine, m.end) else {
                    continue;
                };
                if end.y < top {
                    continue;
                }
                let span = Span {
                    start,
                    end: self.widened_end(end),
                    block: false,
                };
                let (rects, screen_rows) =
                    selection_rects(&span, cols, self.drawn_viewport(), origin, cell);
                drawn_rows.extend(screen_rows);
                if Some(ix) == current {
                    paint.current = rects;
                    current_span = Some(span);
                } else {
                    paint.matches.extend(rects);
                }
            }
        }
        drawn_rows.sort_unstable();
        drawn_rows.dedup();
        self.overlay_match_rows = drawn_rows;
        let alpha = self.paint_alpha();
        paint.match_color = self.match_color;
        paint.match_color.a *= alpha;
        paint.current_color = self.match_current_color;
        paint.current_color.a *= alpha;
        if let Some(span) = current_span {
            (paint.current_glyphs, paint.current_drawn) =
                self.current_glyphs(&span, origin, window);
        }
    }

    /// The current match's characters, row by row, shaped as the row
    /// cache shapes them but all in `on-match-current` with no background,
    /// placed at their cells.
    fn current_glyphs(
        &self,
        span: &Span,
        origin: gpui::Point<gpui::Pixels>,
        window: &mut gpui::Window,
    ) -> (
        Vec<(gpui::Point<gpui::Pixels>, gpui::ShapedLine)>,
        Vec<super::overlay::DrawnAt>,
    ) {
        let view = self.snapshot_viewport();
        let mut colors = self.colors.clone();
        colors.foreground = self.on_match_current;
        let text_system = window.text_system().clone();
        let cell = self.cell_size();
        let mut glyphs = Vec::new();
        let mut drawn = Vec::new();
        for y in span.start.y..=span.end.y {
            let Some(screen) = view.screen_row(y) else {
                continue;
            };
            let Some(snap) = self.rows.get(screen) else {
                continue;
            };
            let c0 = if y == span.start.y { span.start.col } else { 0 };
            let c1 = if y == span.end.y {
                span.end.col
            } else {
                u16::MAX
            };
            let mut row = snap.row.clone();
            for (col, cell) in row.cells.iter_mut().enumerate() {
                if col < usize::from(c0) || col > usize::from(c1) {
                    cell.text = crate::engine::CellText::Empty;
                    cell.style = crate::engine::Style::default();
                    continue;
                }
                let style = &mut cell.style;
                style.fg = crate::engine::Color::Default;
                style.bg = crate::engine::Color::Default;
                style.underline_color = crate::engine::Color::Default;
                style
                    .flags
                    .remove(crate::engine::StyleFlags::INVERSE | crate::engine::StyleFlags::FAINT);
            }
            let how = super::row_cache::RowLook {
                metrics: &self.metrics,
                alpha: self.paint_alpha(),
                ligatures: self.options.ligatures,
                transparent_black: self.options.transparent_black,
            };
            let shaped = super::row_cache::shape_row(&row, &colors, &how, &text_system);
            for segment in shaped.text {
                let at = gpui::point(
                    origin.x + cell.width * f32::from(segment.col),
                    origin.y + cell.height * screen as f32,
                );
                glyphs.push((at, segment.line));
            }
            for d in shaped.drawn {
                let at = gpui::point(
                    origin.x + cell.width * f32::from(d.col),
                    origin.y + cell.height * screen as f32,
                );
                drawn.push((gpui::Bounds::new(at, cell), d.c, d.color.into()));
            }
        }
        (glyphs, drawn)
    }

    /// A match's last cell, widened to the second cell of a wide character
    /// (a match ends on the start cell of its last character). Read from
    /// the rows drawn this frame; a row off screen is left as it is.
    fn widened_end(&self, end: GridPoint) -> GridPoint {
        let wide = self
            .snapshot_viewport()
            .screen_row(end.y)
            .and_then(|screen| self.rows.get(screen))
            .and_then(|snap| snap.row.cells.get(usize::from(end.col)))
            .is_some_and(|c| c.width == crate::engine::CellWidth::Wide);
        if wide {
            GridPoint {
                y: end.y,
                col: end.col + 1,
            }
        } else {
            end
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_text_follows_the_count_copy() {
        let s = |current, total, capped, bad_pattern, empty| FindStatus {
            current,
            total,
            capped,
            bad_pattern,
            empty,
        };
        assert_eq!(s(Some(0), 3, false, false, false).text(), "1/3");
        assert_eq!(s(Some(4), 1000, true, false, false).text(), "5/1000+");
        assert_eq!(s(None, 0, false, false, false).text(), "No matches");
        assert_eq!(s(None, 0, false, true, false).text(), "Invalid pattern");
        assert_eq!(s(None, 0, false, false, true).text(), "0/0");
    }
}
