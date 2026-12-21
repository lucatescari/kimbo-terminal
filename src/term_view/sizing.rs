//! The cell size, and the grid that follows the element's size.

use super::pictures::image_cell;
use super::TerminalView;
use crate::look::cell_font::CellMetrics;
use crate::look::fonts::installed_families;
use gpui::prelude::*;
use gpui::{point, App, AsyncApp, Bounds, Pixels, Size, WeakEntity, Window};
use kimbo_config::look::TerminalFont;
use std::time::Duration;

/// How long the content size must stay the same before the pane is
/// resized to it (a window drag resizes the PTY once, at the end).
pub const RESIZE_DEBOUNCE: Duration = Duration::from_millis(50);

/// The grid `content` holds: whole cells, at least one of each.
pub fn grid_for(content: Size<Pixels>, cell: Size<Pixels>) -> (u16, u16) {
    let fit = |length: Pixels, cell: Pixels| {
        let n = (f32::from(length) / f32::from(cell)).floor();
        if n.is_finite() {
            n.clamp(1.0, f32::from(u16::MAX)) as u16
        } else {
            1
        }
    };
    (
        fit(content.width, cell.width),
        fit(content.height, cell.height),
    )
}

impl TerminalView {
    pub fn cell_size(&self) -> Size<Pixels> {
        self.metrics.cell_size()
    }

    pub fn metrics(&self) -> &CellMetrics {
        &self.metrics
    }

    pub fn font(&self) -> &TerminalFont {
        &self.font
    }

    /// The size of the area the grid was laid out in in the last frame
    /// (`None` before the first).
    pub fn grid_area(&self) -> Option<Size<Pixels>> {
        self.grid_area
    }

    /// The grid follows the view's bounds (off: the pane keeps the launch
    /// size, see [`TerminalLaunch::fit_to_window`]).
    pub fn fits_bounds(&self) -> bool {
        self.fit_to_window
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

    /// Draws in `font` from the next frame on. The pane keeps its grid size
    /// and learns the new cell size.
    pub fn set_font(&mut self, font: &TerminalFont, window: &mut Window, cx: &mut Context<Self>) {
        self.font = font.clone();
        self.remeasure(window, cx);
        cx.notify();
    }

    pub(super) fn remeasure(&mut self, window: &mut Window, cx: &App) {
        let metrics = CellMetrics::measure(
            window.text_system(),
            &installed_families(cx),
            &self.font,
            window.scale_factor(),
        );
        self.pane.engine().set_image_cell(image_cell(&metrics));
        if metrics.cell_px() != self.metrics.cell_px() {
            let (cols, rows) = self.pane.engine().size();
            self.pane.resize(cols, rows, metrics.cell_px());
        }
        self.metrics = metrics;
        self.cache.clear();
    }

    /// Starts (or restarts) the resize debounce when the grid `content`
    /// holds differs from the last one computed.
    pub(super) fn track_size(&mut self, content: Size<Pixels>, cx: &mut Context<Self>) {
        if !self.fit_to_window {
            return;
        }
        let want = grid_for(content, self.cell_size());
        if want == self.grid {
            // The size the pane has: nothing to do, and any pending resize
            // to another size is cancelled.
            self.resize_target = Some(want);
            self.resize_task = None;
            self.resize_pending = false;
            return;
        }
        if !self.fitted_once {
            // A new window: fit it at once, before any output is laid out
            // at the launch size, so nothing reflows just after opening.
            self.resize_target = Some(want);
            self.apply_resize(cx);
            return;
        }
        if self.resize_target == Some(want) && self.resize_pending {
            return;
        }
        // A new size, or the engine changed its own size (DECCOLM) with no
        // resize pending: fit it back after the debounce. Replacing the
        // task drops (cancels) the one for the previous size.
        self.resize_target = Some(want);
        self.resize_pending = true;
        self.resize_task = Some(cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(RESIZE_DEBOUNCE).await;
                this.update(cx, |view, cx| view.apply_resize(cx)).ok();
            },
        ));
    }

    /// Resizes the pane to the settled size. Damage is then full by the
    /// engine's contract, so the next frame reads every row.
    pub(super) fn apply_resize(&mut self, cx: &mut Context<Self>) {
        self.resize_pending = false;
        self.fitted_once = true;
        let Some((cols, rows)) = self.resize_target else {
            return;
        };
        if self.grid == (cols, rows) && self.pane.engine().size() == (cols, rows) {
            return;
        }
        if rows != self.grid.1 {
            // A change of the row count ends the selection;
            // a width change keeps it.
            self.drop_selection();
        }
        self.pane.resize(cols, rows, self.metrics.cell_px());
        // The next read finds the viewport's rows again (a reflow changes
        // history, and output may have come since the last read).
        self.resized = true;
        self.grid = (cols, rows);
        cx.notify();
    }
}
