//! Mouse selection in a terminal pane, by xterm.js 5's rules:
//!
//! - A left press starts a selection when the program does not track the
//!   mouse, or with Shift held while it does (as xterm does off macOS;
//!   xterm.js cannot select in such programs at all). By click count: 1
//!   by cell halves (a rectangle with Option held), 2 by words, 3 by
//!   logical lines. Motion with the button held extends it, in the same
//!   unit; the release ends the drag. A drag that ends where it started
//!   selects nothing.
//! - Shift+click with no mouse tracking extends the current selection.
//! - A right press selects the word under it unless it lands inside the
//!   selection.
//! - While a drag is past the top or bottom edge of the grid, a timer
//!   scrolls every [`DRAG_SCROLL_INTERVAL`] by `sign(d) + round(d * 14)`
//!   rows, `d` the distance past the edge clamped to
//!   [`DRAG_SCROLL_MAX_THRESHOLD`] and divided by it, and moves the head
//!   to the row at that edge. It stops on the release or when the pointer
//!   comes back.
//!
//! - Option+click (a press and release with Option held, within
//!   [`ALT_CLICK_MAX`], no drag, no mouse tracking, viewport at the bottom)
//!   moves the program's cursor with arrow keys (xterm's
//!   `altClickMovesCursor`, see `text::cursor_move`).
//!
//! Presses the program's mouse mode asks for, with Shift up, are reported
//! to it exactly as before (see `input`). What clears a selection: input
//! sent to the program (`send_input`: typing, pastes), a change of the
//! grid's row count, the program turning on mouse tracking, and its rows
//! leaving the buffer (evicted, or a switch of screen), found in
//! `prepare_frame`. Scrolling does not.

use std::time::{Duration, Instant};

use gpui::{
    AsyncApp, Context, MouseButton as GpuiButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Task, WeakEntity,
};

use super::viewport::Viewport;
use super::TerminalView;
use crate::engine::{KeyCode, KeyInput, KeyMods, MouseTracking};
use kimbo_core::text::cursor_move::{cursor_moves, Arrow};
use kimbo_core::text::select::{self, Selection, SelectionMode, Side};
use kimbo_core::text::GridPoint;

/// How often a drag past an edge scrolls (xterm's `DRAG_SCROLL_INTERVAL`).
pub const DRAG_SCROLL_INTERVAL: Duration = Duration::from_millis(50);
/// The distance past an edge, in logical pixels, at which a drag scrolls
/// fastest (xterm's `DRAG_SCROLL_MAX_THRESHOLD`).
pub const DRAG_SCROLL_MAX_THRESHOLD: f32 = 50.0;
/// The most rows one tick scrolls (xterm's `DRAG_SCROLL_MAX_SPEED`).
pub const DRAG_SCROLL_MAX_SPEED: f32 = 15.0;

/// The longest an Option press may be held for its release to move the
/// cursor (xterm's `altClickMovesCursor` click time).
pub const ALT_CLICK_MAX: Duration = Duration::from_millis(500);

/// What the view remembers about selecting between mouse events.
#[derive(Default)]
pub(crate) struct SelectState {
    /// A left drag is extending the selection.
    dragging: bool,
    /// The column and side of the pointer in the drag, for a rectangle
    /// past an edge (it keeps its column there).
    head: Option<(u16, Side)>,
    /// Rows per tick while the drag is past an edge: positive back into
    /// history (above the top), negative towards the bottom, 0 inside.
    scroll: isize,
    /// Scrolls while `scroll` is not 0. Dropped (cancelled) when the
    /// pointer comes back or the button is released.
    timer: Option<Task<()>>,
    /// The program tracked the mouse when last looked at.
    program_tracks: bool,
    /// When and where an Option press began: a release that is a click
    /// moves the cursor there.
    alt_press: Option<(Instant, GridPoint)>,
}

/// Rows one tick scrolls for a pointer `past` logical pixels beyond the
/// grid's edge (negative above the top): xterm's
/// `_getMouseEventScrollAmount`, in Kimbo's sign (positive back into
/// history). 0 inside.
pub fn drag_scroll_rows(past: f32) -> isize {
    if past == 0.0 || !past.is_finite() {
        return 0;
    }
    let d = past.clamp(-DRAG_SCROLL_MAX_THRESHOLD, DRAG_SCROLL_MAX_THRESHOLD)
        / DRAG_SCROLL_MAX_THRESHOLD;
    let amount = d.signum() + (d * (DRAG_SCROLL_MAX_SPEED - 1.0)).round();
    // xterm scrolls down (towards the bottom) for a positive amount.
    -(amount as isize)
}

fn arrow_key(arrow: Arrow) -> KeyCode {
    match arrow {
        Arrow::Left => KeyCode::ArrowLeft,
        Arrow::Right => KeyCode::ArrowRight,
        Arrow::Up => KeyCode::ArrowUp,
        Arrow::Down => KeyCode::ArrowDown,
    }
}

impl TerminalView {
    /// The selection, if any. In `Cell` mode during a drag it may cover
    /// nothing yet (see [`Selection::span`]).
    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// The selected text by the copy rules, or `None` with no selection or
    /// one that covers nothing.
    pub fn selection_text(&self) -> Option<String> {
        let selection = self.selection.as_ref()?;
        selection.text(&**self.pane.engine())
    }

    /// Something is selected (a selection that covers at least one cell).
    pub fn has_selection(&self) -> bool {
        self.selection
            .as_ref()
            .is_some_and(|s| s.span(&**self.pane.engine()).is_some())
    }

    /// Copies the selection to the clipboard (⌘C) and keeps it. Text that
    /// is empty after trimming (a double click on blanks) leaves the
    /// clipboard as it is.
    pub(crate) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection_text().filter(|t| !t.trim().is_empty()) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.drop_selection() {
            cx.notify();
        }
    }

    /// ⌘A: selects the whole buffer, history and screen.
    ///
    /// With the cursor in the command line of a prompt the shell marks
    /// (OSC 133), the first press selects only that command line, from
    /// the end of the prompt to the last character typed; a press with
    /// exactly that selected (the second press), or any press without
    /// marks or outside a command line (a program running, Claude Code's
    /// input box), selects the whole buffer.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.end_drag();
        let engine = self.pane.engine();
        let selection = select::select_all_step(&**engine, self.selection.as_ref());
        drop(engine);
        self.selection = selection;
        cx.notify();
    }

    /// Selects the whole cells `from..=to` in `mode` (engine coordinates):
    /// for tests, the pixel runner and later commands.
    pub fn select(
        &mut self,
        from: GridPoint,
        to: GridPoint,
        mode: SelectionMode,
        cx: &mut Context<Self>,
    ) {
        self.end_drag();
        let engine = self.pane.engine();
        let selection = Selection::new(&**engine, from, Side::Left, mode).map(|mut s| {
            s.extend(&**engine, to, Side::Right);
            s
        });
        drop(engine);
        self.selection = selection;
        cx.notify();
    }

    /// The screen rows the selection was drawn on in the last frame, top
    /// to bottom (empty without one). For tests.
    pub fn overlay_rows(&self) -> Vec<u16> {
        self.overlay_rows.clone()
    }

    /// Drops the selection and ends any drag. Returns whether there was
    /// one.
    pub(crate) fn drop_selection(&mut self) -> bool {
        self.end_drag();
        self.overlay_rows.clear();
        self.selection.take().is_some()
    }

    fn end_drag(&mut self) {
        self.select_state.dragging = false;
        self.select_state.scroll = 0;
        self.select_state.timer = None;
        self.select_state.head = None;
        self.select_state.alt_press = None;
    }

    /// Follows the program's mouse tracking (`mode` as the engine reports
    /// it): turning it on clears the selection. Returns whether it is on.
    pub(crate) fn follow_tracking(&mut self, mode: MouseTracking) -> bool {
        let tracks = mode != MouseTracking::None;
        if tracks && !self.select_state.program_tracks {
            self.drop_selection();
        }
        self.select_state.program_tracks = tracks;
        tracks
    }

    /// The program tracks the mouse and Shift is up: the pointer is the
    /// program's (an arrow, not an I-beam).
    pub(crate) fn program_tracks_mouse(&self) -> bool {
        self.select_state.program_tracks
    }

    /// The cell and half under window position `at`, in engine
    /// coordinates, and how far past the top (negative) or bottom edge of
    /// the grid it is, in logical pixels. Outside the grid it is clamped:
    /// left of it the first column's left half, right of it the last
    /// column's right half; above the top, the top row's start, below the
    /// bottom, the bottom row's end (a rectangle keeps the column). `None`
    /// before the first frame.
    fn pointer_cell(&self, at: Point<Pixels>, block: bool) -> Option<(GridPoint, Side, f32)> {
        let origin = self.grid_origin?;
        let cell = self.cell_size();
        let (cw, ch) = (f32::from(cell.width), f32::from(cell.height));
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }
        let (cols, rows) = self.grid;
        let (cols, rows) = (cols.max(1), rows.max(1));
        let fx = f32::from(at.x - origin.x) / cw;
        let fy = f32::from(at.y - origin.y) / ch;
        let (mut col, mut side) = if fx < 0.0 {
            (0, Side::Left)
        } else if fx >= f32::from(cols) {
            (cols - 1, Side::Right)
        } else {
            let side = if fx.fract() >= 0.5 {
                Side::Right
            } else {
                Side::Left
            };
            (fx.floor() as u16, side)
        };
        let height = ch * f32::from(rows);
        let y_px = f32::from(at.y - origin.y);
        let (row, past) = if fy < 0.0 {
            if !block {
                (col, side) = (0, Side::Left);
            }
            (0, y_px)
        } else if fy >= f32::from(rows) {
            if !block {
                (col, side) = (cols - 1, Side::Right);
            }
            (rows - 1, y_px - height)
        } else {
            (fy.floor() as u16, 0.0)
        };
        let drawn = isize::try_from(self.drawn_offset).unwrap_or(isize::MAX);
        let y = (row as isize) - drawn;
        Some((GridPoint { y, col }, side, past))
    }

    /// A left or right press the terminal takes for its selection (the
    /// program does not track the mouse, or Shift forces it). Returns
    /// whether it was taken.
    pub(crate) fn selection_press(
        &mut self,
        event: &MouseDownEvent,
        tracks: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        match event.button {
            GpuiButton::Left => {
                let mode = match event.click_count {
                    0 | 1 if event.modifiers.alt => SelectionMode::Block,
                    0 | 1 => SelectionMode::Cell,
                    2 => SelectionMode::Word,
                    _ => SelectionMode::Line,
                };
                let extend = event.modifiers.shift
                    && !tracks
                    && event.click_count <= 1
                    && self.selection.is_some();
                let block = if extend {
                    self.selection
                        .as_ref()
                        .is_some_and(|s| s.mode == SelectionMode::Block)
                } else {
                    mode == SelectionMode::Block
                };
                let Some((at, side, _)) = self.pointer_cell(event.position, block) else {
                    return false;
                };
                self.end_drag();
                self.select_state.alt_press = (event.modifiers.alt && !tracks && !extend)
                    .then(|| (cx.background_executor().now(), at))
                    .filter(|_| event.click_count <= 1);
                let engine = self.pane.engine();
                if extend {
                    if let Some(selection) = self.selection.as_mut() {
                        selection.extend(&**engine, at, side);
                    }
                } else {
                    self.selection = Selection::new(&**engine, at, side, mode);
                }
                drop(engine);
                self.select_state.dragging = self.selection.is_some();
                self.select_state.head = Some((at.col, side));
                cx.notify();
                true
            }
            GpuiButton::Right => {
                let Some((at, _, _)) = self.pointer_cell(event.position, false) else {
                    return false;
                };
                self.end_drag();
                let engine = self.pane.engine();
                let inside = self
                    .selection
                    .as_ref()
                    .is_some_and(|s| s.contains(&**engine, at));
                if !inside {
                    // The word under the pointer; on blanks nothing, as
                    // xterm.js selects no whitespace-only word on a right
                    // click (so the menu's Copy is dimmed there).
                    self.selection = Selection::new(&**engine, at, Side::Left, SelectionMode::Word)
                        .filter(|s| s.text(&**engine).is_some_and(|t| !t.trim().is_empty()));
                }
                drop(engine);
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// Motion during a selection drag: the head follows the pointer, and
    /// past an edge the autoscroll timer runs. Returns whether the drag
    /// took the motion (it is then not reported to the program).
    pub(crate) fn selection_motion(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.select_state.dragging {
            return false;
        }
        if event.pressed_button != Some(GpuiButton::Left) {
            // The release was missed (it happened outside every window).
            self.end_drag();
            self.drop_empty_selection();
            cx.notify();
            return true;
        }
        let block = self
            .selection
            .as_ref()
            .is_some_and(|s| s.mode == SelectionMode::Block);
        let Some((at, side, past)) = self.pointer_cell(event.position, block) else {
            return true;
        };
        if let Some(selection) = self.selection.as_mut() {
            selection.extend(&**self.pane.engine(), at, side);
        }
        self.select_state.head = Some((at.col, side));
        let scroll = drag_scroll_rows(past);
        self.select_state.scroll = scroll;
        if scroll == 0 {
            self.select_state.timer = None;
        } else if self.select_state.timer.is_none() {
            self.select_state.timer = Some(cx.spawn(
                async move |this: WeakEntity<Self>, cx: &mut AsyncApp| loop {
                    cx.background_executor().timer(DRAG_SCROLL_INTERVAL).await;
                    if this
                        .update(cx, |view, cx| view.drag_scroll_tick(cx))
                        .is_err()
                    {
                        break;
                    }
                },
            ));
        }
        cx.notify();
        true
    }

    /// One autoscroll tick: scroll by the rule, then the head to the row
    /// at that edge.
    fn drag_scroll_tick(&mut self, cx: &mut Context<Self>) {
        let scroll = self.select_state.scroll;
        if !self.select_state.dragging || scroll == 0 {
            return;
        }
        let (offset_before, selection_before) = (self.offset, self.selection.clone());
        self.scroll_lines(scroll);
        let (cols, rows) = self.grid;
        let visible = Viewport::new(rows, self.offset).engine_rows();
        let block = self
            .selection
            .as_ref()
            .is_some_and(|s| s.mode == SelectionMode::Block);
        let (head_col, head_side) = self.select_state.head.unwrap_or((0, Side::Left));
        let (y, col, side) = if scroll > 0 {
            let (col, side) = if block {
                (head_col, head_side)
            } else {
                (0, Side::Left)
            };
            (*visible.start(), col, side)
        } else {
            let (col, side) = if block {
                (head_col, head_side)
            } else {
                (cols.saturating_sub(1), Side::Right)
            };
            (*visible.end(), col, side)
        };
        if let Some(selection) = self.selection.as_mut() {
            selection.extend(&**self.pane.engine(), GridPoint { y, col }, side);
        }
        // Held at the history limit or the bottom, nothing moved: no redraw.
        if self.offset != offset_before || self.selection != selection_before {
            cx.notify();
        }
    }

    /// The left button came up: the drag ends, and a selection that covers
    /// nothing (a click) is dropped. Returns whether a drag ended.
    pub(crate) fn selection_release(
        &mut self,
        event: &MouseUpEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.button != GpuiButton::Left || !self.select_state.dragging {
            return false;
        }
        let alt_press = self.select_state.alt_press.take();
        self.end_drag();
        self.drop_empty_selection();
        if let Some((pressed, at)) = alt_press {
            let quick = cx.background_executor().now().duration_since(pressed) <= ALT_CLICK_MAX;
            let same = self
                .pointer_cell(event.position, true)
                .is_some_and(|(cell, _, _)| cell == at);
            if quick
                && same
                && self.selection.is_none()
                && self.offset == 0
                && !self.select_state.program_tracks
            {
                self.alt_click_move(at, cx);
            }
        }
        cx.notify();
        true
    }

    /// Sends the arrow keys that move the program's cursor to `at`.
    fn alt_click_move(&mut self, at: GridPoint, cx: &mut Context<Self>) {
        let mut bytes = Vec::new();
        {
            let engine = self.pane.engine();
            for code in cursor_moves(&**engine, at) {
                engine.encode_key(
                    &KeyInput::new(arrow_key(code), "", KeyMods::default()),
                    &mut bytes,
                );
            }
        }
        self.send_input(&bytes, cx);
    }

    fn drop_empty_selection(&mut self) {
        let empty = self
            .selection
            .as_ref()
            .is_some_and(|s| s.span(&**self.pane.engine()).is_none());
        if empty {
            self.selection = None;
            self.overlay_rows.clear();
        }
    }

    pub(crate) fn is_selecting(&self) -> bool {
        self.select_state.dragging
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_scroll_follows_xterm() {
        assert_eq!(drag_scroll_rows(0.0), 0);
        // 30 px above: d = -0.6, xterm -1 + round(-8.4) = -9 (up 9).
        assert_eq!(drag_scroll_rows(-30.0), 9);
        assert_eq!(drag_scroll_rows(30.0), -9);
        // Clamped at 50 px: 1 + 14 = 15.
        assert_eq!(drag_scroll_rows(-500.0), 15);
        assert_eq!(drag_scroll_rows(500.0), -15);
        // Just past: 1 row.
        assert_eq!(drag_scroll_rows(-1.0), 1);
        assert_eq!(drag_scroll_rows(1.0), -1);
    }
}
