//! Copying what changed out of the engine, and answering its events.

use super::TerminalView;
use super::{TerminalEvent, PROCESS_EXITED};
use crate::engine::{EngineDamage, EngineEvent, RenderRow, RowId};
use crate::pane::PaneState;
use gpui::prelude::*;
use gpui::{AsyncApp, WeakEntity};
use std::collections::HashMap;
use std::time::Duration;

/// The longest the view keeps its last frame for a synchronized output
/// hold (Ghostty's `sync_reset_ms`).
pub const SYNC_HOLD_TIMEOUT: Duration = Duration::from_secs(1);

/// One row as last copied from the engine, with the row cache key its
/// shaped copy lives under: the row's id and a generation that changes only
/// when the cells change. A re-read row whose cells did not change keeps
/// its key, also when the engine gave it a new id, so it is not shaped
/// again.
#[derive(Clone, Debug)]
pub(super) struct SnapRow {
    pub(super) row: RenderRow,
    pub(super) key: (RowId, u64),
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

impl TerminalView {
    /// The pane woke the view: new output, or its shell ended.
    pub(super) fn pane_woke(&mut self, cx: &mut Context<Self>) {
        // Output starts a blinking cursor's visible phase over.
        self.blink_epoch = cx.background_executor().now();
        self.drain_events(cx);
        cx.emit(TerminalEvent::Output);
        self.schedule_find_refresh(cx);
        if !self.exit_reported {
            if let PaneState::Exited(code) = self.pane.state() {
                self.exit_reported = true;
                // The pane stays, with this line under the shell's last
                // output. All of that output
                // was fed before the state became `Exited`.
                self.pane.engine().feed(PROCESS_EXITED);
                cx.emit(TerminalEvent::Exited(code));
            }
        }
        if self.visible {
            cx.notify();
        }
    }

    /// Takes the pane's events: the view's own are handled here, the tab's
    /// are emitted. The only place that drains the pane's events.
    pub(super) fn drain_events(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let mut events = std::mem::take(&mut self.events);
        self.pane.take_events(&mut events);
        // Events of output an image held back, handled in a second round.
        let mut released = Vec::new();
        loop {
            for event in events.drain(..) {
                match event {
                    EngineEvent::ColorsChanged => self.colors_dirty = true,
                    EngineEvent::RenderHold(true) => {
                        self.hold_started.get_or_insert(now);
                    }
                    EngineEvent::RenderHold(false) => self.hold_started = None,
                    EngineEvent::InlineImage(img, fit) => {
                        self.inline_image(img, fit, &mut released, cx)
                    }
                    EngineEvent::ImagesCleared(tokens) => {
                        // Clearing the screen removes the
                        // images on it, as iTerm2 does.
                        for token in tokens {
                            if let Some(Some(image)) = self.images.take(token) {
                                cx.drop_image(image, None);
                            }
                        }
                        cx.notify();
                    }
                    // Command marks count only with shell integration on.
                    EngineEvent::Command(_) if !self.options.shell_integration => {}
                    event @ (EngineEvent::Title(_)
                    | EngineEvent::Command(_)
                    | EngineEvent::Cwd(_)
                    | EngineEvent::Bell
                    | EngineEvent::Clipboard { .. }
                    | EngineEvent::ProgramStatus(_)
                    | EngineEvent::Notification { .. }) => cx.emit(TerminalEvent::Engine(event)),
                }
            }
            if released.is_empty() {
                break;
            }
            std::mem::swap(&mut events, &mut released);
        }
        // Kept for its capacity.
        self.events = events;
    }

    /// Copies what changed out of the engine. The engine lock is held only
    /// here, never while shaping or painting.
    pub(super) fn sync(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        self.drain_events(cx);

        let mut engine = self.pane.engine();
        // The engine's state, not the events, is the truth: a hold can end
        // without an event (DECCOLM).
        if engine.synchronized() {
            let started = *self.hold_started.get_or_insert(now);
            let deadline = started + SYNC_HOLD_TIMEOUT;
            if now < deadline {
                // Mid-hold: draw the last frame again, read nothing. The
                // timer draws at the deadline even if no output comes.
                drop(engine);
                if self.hold_timer.as_ref().map(|(at, _)| *at) != Some(deadline) {
                    let wait = deadline - now;
                    let timer = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                        cx.background_executor().timer(wait).await;
                        this.update(cx, |_, cx| cx.notify()).ok();
                    });
                    self.hold_timer = Some((deadline, timer));
                }
                return;
            }
            // The hold ran out: end it in the engine (what the program wrote
            // during it is on the grid then) and draw. The program's next
            // begin is a new hold.
            engine.end_synchronized();
        }
        self.hold_started = None;
        self.hold_timer = None;

        let history = engine.history_len();
        let before = (self.offset, self.last_history);
        let resized = std::mem::take(&mut self.resized);
        if self.offset > 0 {
            self.offset = self.follow_rows(&**engine, history, resized);
        }
        self.hidden_anchor = None;
        self.offset = self.offset.min(history);
        self.last_history = history;
        let offset = self.offset;
        // Output that moves a scrolled back viewport (the thumb moves)
        // shows the scrollbar; output at the bottom does not.
        if offset > 0 && (offset, history) != before {
            self.scrollbar.poked = true;
        }
        self.alt_screen = engine.alt_screen();

        let colors = self.colors_dirty.then(|| engine.colors());
        let damage = engine.take_damage();
        let (cols, rows) = engine.size();
        self.grid = (cols, rows);
        let cursor = engine.cursor();
        let mouse_mode = engine.mouse_mode().0;
        // Damage names screen rows. A scrolled viewport shows other rows,
        // so it reads every visible row; unchanged ones keep their shaped
        // copy (see below).
        let full = matches!(damage, EngineDamage::Full)
            || usize::from(rows) != self.rows.len()
            || offset != 0
            || offset != self.drawn_offset;
        let wanted: Vec<u16> = match damage {
            _ if full => (0..rows).collect(),
            EngineDamage::Rows(ys) => ys.into_iter().filter(|y| *y < rows).collect(),
            EngineDamage::Full => unreachable!("full damage is handled above"),
        };
        let shift = isize::try_from(offset).unwrap_or(isize::MAX);
        let mut fresh = Vec::with_capacity(wanted.len());
        for y in wanted {
            let mut row = RenderRow::default();
            if engine.read_row(y as isize - shift, &mut row) {
                fresh.push((y, row));
            }
        }
        // Images whose row left the scrollback go (the other screen's rows
        // do not resolve while it is shown; they are not gone).
        let mut dropped = if self.images.is_empty() || engine.alt_screen() {
            Vec::new()
        } else {
            self.images.retain(|id| engine.row_y(id).is_some())
        };
        // Kitty graphics: a new snapshot when they changed (or the screens
        // switched). Its images are decoded once the frame says which of
        // them are on screen.
        let kitty =
            (engine.kitty_generation() != self.kitty.generation()).then(|| engine.kitty_graphics());
        drop(engine);
        if let Some(graphics) = kitty {
            dropped.extend(self.kitty.update(graphics));
        }
        for image in dropped {
            cx.drop_image(image, None);
        }
        self.drawn_offset = offset;
        self.follow_tracking(mouse_mode);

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

    /// The offset that keeps a scrolled back viewport on the rows it showed,
    /// now that history holds `history` rows.
    ///
    /// With stable row ids the top row's id is looked up, starting where
    /// history growth puts it and searching outwards: this also holds when
    /// the scrollback is full (old rows evicted, history no longer growing)
    /// and across a resize (reflow). If the row is gone it was evicted (the
    /// viewport goes to the oldest row), or after a resize the estimate
    /// stays. Without row ids only growth counts: once the scrollback is
    /// full the offset stays and the rows under the viewport move up with
    /// the output, and a resize keeps the offset.
    pub(super) fn follow_rows(
        &self,
        engine: &dyn crate::engine::TerminalEngine,
        history: usize,
        resized: bool,
    ) -> usize {
        let grown = history.saturating_sub(self.last_history);
        let shrunk = self.last_history.saturating_sub(history);
        // The anchor is the top row of the last frame, at `drawn_offset`
        // then; a scroll by the user since that frame moves the viewport
        // on from wherever that row is now.
        let estimate = (self.drawn_offset + grown).saturating_sub(shrunk);
        let scrolled = self.offset as isize - self.drawn_offset as isize;
        let moved = |at: usize| usize::try_from(at as isize + scrolled).unwrap_or(0);
        let anchor = self
            .rows
            .first()
            .map(|snap| snap.row.id)
            .or(self.hidden_anchor)
            .filter(|_| self.drawn_offset > 0 && engine.capabilities().row_ids);
        let Some(anchor) = anchor else {
            return if resized {
                self.offset
            } else {
                self.offset + grown
            };
        };
        if !resized && grown == 0 && scrolled >= 0 && self.drawn_offset >= self.last_history {
            // Already at the oldest row of a full scrollback: it stays
            // there (no search each frame while output evicts rows).
            return history;
        }
        let mut row = RenderRow::default();
        let mut is_anchor = |offset: usize| {
            offset >= 1
                && offset <= history
                && engine.read_row(-(offset as isize), &mut row)
                && row.id == anchor
        };
        // Output moves rows up (a larger offset), a reflow either way. The
        // search reads at most `history + 1` rows, and usually one.
        let mut d = 0;
        while d <= history {
            if is_anchor(estimate + d) {
                return moved(estimate + d);
            }
            if d > 0 && d <= estimate && is_anchor(estimate - d) {
                return moved(estimate - d);
            }
            d += 1;
        }
        if resized {
            moved(estimate)
        } else {
            history
        }
    }
}
