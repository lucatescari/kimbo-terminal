//! Find in a terminal pane, by xterm addon-search's rules as today's app
//! uses it:
//!
//! - [`TerminalView::find`] runs a query over the whole buffer, oldest
//!   match first ([`find_all`], at most [`MATCH_LIMIT`]). A new query
//!   (`Restart`, or a query that differs from the last) starts at the
//!   first match at or after the previous current match's start, else at
//!   the oldest match (ruling P4-7). `Next` and `Prev` step and wrap;
//!   `Prev` with no current match goes to the last.
//! - The current match is selected (ruling P4-9), so Copy copies it. The
//!   selection colour is not drawn over it while the selection is exactly
//!   that match: the current match shows in `match-current`.
//! - When the current match changes and its row is off screen, the
//!   viewport scrolls so the row is in the middle.
//! - New output re-runs the search [`FIND_REFRESH`] after the latest
//!   output, without moving the viewport, keeping the current match while
//!   it still exists, and raises [`TerminalEvent::FindUpdated`].
//!
//! Nothing here runs without a query: no timer, no overlay work.

use std::time::Duration;

use gpui::{AsyncApp, Context, WeakEntity};

use super::overlay::{selection_rects, OverlayPaint};
use super::{TerminalEvent, TerminalView};
use crate::text::search::{
    count_text, find_all, first_at_or_after, step, FindError, FindQuery, FindResults, Match,
    MATCH_LIMIT,
};
use crate::text::select::{Selection, SelectionMode, Side, Span};
use crate::text::{locate, text_in, GridPoint};

/// How long after the latest output the search runs again.
pub const FIND_REFRESH: Duration = Duration::from_millis(200);

/// How [`TerminalView::find`] moves the current match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindStep {
    /// Search again and start at the previous current match, else the
    /// oldest match.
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
    /// The count: `1/3`, `5/1000+`, `No matches` (also for a bad
    /// pattern), `0/0` for an empty query.
    pub fn text(&self) -> String {
        if self.bad_pattern {
            return "No matches".into();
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
    /// Re-runs the search [`FIND_REFRESH`] after the latest output.
    /// Replaced (the old one cancelled) on each output.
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
            let previous = self
                .find
                .as_ref()
                .and_then(FindState::current_match)
                .and_then(|m| locate(&**self.pane.engine(), m.start));
            let (results, bad_pattern) = self.search(query);
            let current = if results.matches.is_empty() {
                None
            } else {
                previous
                    .and_then(|p| first_at_or_after(&**self.pane.engine(), &results, p))
                    .or(Some(0))
            };
            let refresh = self.find.take().and_then(|f| f.refresh);
            self.find = Some(FindState {
                query: query.clone(),
                results,
                current,
                bad_pattern,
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
        self.refresh_find(false, cx);
    }

    /// New output: re-run the search [`FIND_REFRESH`] after it, replacing
    /// any refresh still waiting. Nothing without a query.
    pub(crate) fn schedule_find_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.refresh = Some(
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(FIND_REFRESH).await;
                let _ = this.update(cx, |view, cx| view.refresh_find(true, cx));
            }),
        );
    }

    /// Runs the query again without moving the viewport. The current
    /// match stays when it still exists (`keep`); otherwise the first match
    /// at or after where it was, else the oldest. Raises `FindUpdated`.
    fn refresh_find(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let query = find.query.clone();
        let old = find.current_match();
        let (results, bad_pattern) = self.search(&query);
        let current = {
            let engine = self.pane.engine();
            let same = old
                .filter(|_| keep)
                .and_then(|m| results.matches.iter().position(|r| *r == m));
            same.or_else(|| {
                let at = old.and_then(|m| locate(&**engine, m.start))?;
                first_at_or_after(&**engine, &results, at)
            })
            .or_else(|| (!results.matches.is_empty()).then_some(0))
        };
        let new = current.and_then(|i| results.matches.get(i).copied());
        // The selection follows the current match only while it is the
        // find's (the user may have selected something else since).
        let follow = old.is_some_and(|m| self.selection_is_match(m)) && new != old;
        if let Some(find) = self.find.as_mut() {
            find.results = results;
            find.current = current;
            find.bad_pattern = bad_pattern;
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

    /// Every match of `query`, and whether the pattern was refused.
    fn search(&self, query: &FindQuery) -> (FindResults, bool) {
        match find_all(&**self.pane.engine(), query, MATCH_LIMIT) {
            Ok(results) => (results, false),
            Err(FindError::BadPattern(_)) => (FindResults::default(), true),
        }
    }

    /// Selects the current match (ruling P4-9) and scrolls its row to the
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
        let offset = isize::try_from(self.offset).unwrap_or(isize::MAX);
        let screen = y + offset;
        if screen >= 0 && screen < rows as isize {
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
        let (cols, rows) = self.grid;
        let cell = self.cell_size();
        let offset = isize::try_from(self.drawn_offset).unwrap_or(isize::MAX);
        let (top, bottom) = (-offset, rows as isize - 1 - offset);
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
                    selection_rects(&span, cols, rows, self.drawn_offset, origin, cell);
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
        let offset = isize::try_from(self.drawn_offset).unwrap_or(isize::MAX);
        let mut colors = self.colors.clone();
        colors.foreground = self.on_match_current;
        let text_system = window.text_system().clone();
        let cell = self.cell_size();
        let mut glyphs = Vec::new();
        let mut drawn = Vec::new();
        for y in span.start.y..=span.end.y {
            let Some(snap) = usize::try_from(y + offset)
                .ok()
                .and_then(|screen| self.rows.get(screen))
            else {
                continue;
            };
            let screen = (y + offset) as usize;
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
        let offset = isize::try_from(self.drawn_offset).unwrap_or(isize::MAX);
        let wide = usize::try_from(end.y + offset)
            .ok()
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
        assert_eq!(s(None, 0, false, true, false).text(), "No matches");
        assert_eq!(s(None, 0, false, false, true).text(), "0/0");
    }
}
