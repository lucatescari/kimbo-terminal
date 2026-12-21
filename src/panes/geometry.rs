//! Pixel geometry of panes: what a divider drag and a split mean in px.

use gpui::{px, size, Pixels, Size};

use super::SplitDirection;
use crate::look::metrics::{
    MIN_PANE, PANE_DIVIDER, PANE_HEAD_HEIGHT, TERMINAL_PAD_TOP, TERMINAL_PAD_X,
};
use crate::term_view::grid_for;

/// The first child's new share when a divider is dragged `delta` px from
/// where it started at `start_ratio` of a split `container_len` long.
/// The first child keeps at least [`MIN_PANE`], and so does the second
/// unless the container is too short for both (then the first wins).
pub fn dragged_ratio(start_ratio: f32, container_len: f32, delta: f32) -> f32 {
    if container_len <= 0.0 {
        return start_ratio;
    }
    let max = MIN_PANE.max(container_len - PANE_DIVIDER - MIN_PANE);
    let first = (start_ratio * container_len + delta).clamp(MIN_PANE, max);
    first / container_len
}

/// The grid the new half of a split will hold. `content` is the focused
/// pane's grid area; the pane is that plus its chrome, the new half is
/// `(pane_len - divider) / 2`, less the same chrome.
pub fn predicted_grid(
    content: Size<Pixels>,
    cell: Size<Pixels>,
    direction: SplitDirection,
) -> (u16, u16) {
    let pad_w = TERMINAL_PAD_X * 2.0;
    let pad_h = PANE_HEAD_HEIGHT + TERMINAL_PAD_TOP;
    let half = |len: f32, pad: f32| ((len + pad - PANE_DIVIDER) / 2.0 - pad).max(0.0);
    let (w, h) = (f32::from(content.width), f32::from(content.height));
    let new = match direction {
        SplitDirection::Right => size(px(half(w, pad_w)), content.height),
        SplitDirection::Down => size(content.width, px(half(h, pad_h))),
    };
    grid_for(new, cell)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragged_ratio_follows_pointer_and_clamps_at_80px() {
        assert!((dragged_ratio(0.5, 1000.0, 100.0) - 0.6).abs() < 1e-6);
        assert_eq!(dragged_ratio(0.5, 1000.0, -460.0), 80.0 / 1000.0);
        assert_eq!(
            dragged_ratio(0.5, 1000.0, 600.0),
            (1000.0 - 1.0 - 80.0) / 1000.0
        );
        assert_eq!(dragged_ratio(0.5, 100.0, 10.0), 80.0 / 100.0);
        assert_eq!(dragged_ratio(0.4, 0.0, 10.0), 0.4);
    }

    #[test]
    fn predicted_grid_halves_the_pane() {
        let cell = size(px(8.0), px(20.0));
        let content = size(px(1000.0), px(600.0));
        assert_eq!(
            predicted_grid(content, cell, SplitDirection::Right),
            (60, 30)
        );
        assert_eq!(
            predicted_grid(content, cell, SplitDirection::Down),
            (125, 14)
        );
        let tiny = size(px(10.0), px(10.0));
        assert_eq!(predicted_grid(tiny, cell, SplitDirection::Right), (1, 1));
        assert_eq!(predicted_grid(tiny, cell, SplitDirection::Down), (1, 1));
    }
}
