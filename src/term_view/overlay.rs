//! What a view paints with its shaped rows: the selection and the find
//! matches and the hovered link's underline. Built in `prepare_frame` only when
//! there is something to draw, so a view with no selection and no find
//! does no work for it; the row cache and the PTY pump never see it.

use gpui::{point, size, Bounds, Hsla, Pixels, Point, ShapedLine};

use super::viewport::Viewport;
use crate::images::paint::ImagePaint;
use kimbo_core::text::select::Span;

/// A character drawn as shapes: its cell, the character and its colour.
pub type DrawnAt = (Bounds<Pixels>, char, Hsla);

/// The overlay of one frame. Paint order: cell backgrounds, `matches`,
/// the selection, `current`, the text, `current_glyphs` (clipped to
/// `current`), `images`, link underlines, the cursor. The selection is
/// under the text, as xterm draws it, so selected glyphs stay readable.
#[derive(Clone, Debug, Default)]
pub struct OverlayPaint {
    /// One rectangle per drawn row of the selection, in window coordinates.
    pub selection: Vec<Bounds<Pixels>>,
    /// The `selection` token, with a dimmed pane's alpha applied.
    pub selection_color: Hsla,
    /// One rectangle per drawn row of every find match on screen but the
    /// current one, painted under the text with radius `MATCH_RADIUS`.
    pub matches: Vec<Bounds<Pixels>>,
    /// The current match's rectangles, one per drawn row.
    pub current: Vec<Bounds<Pixels>>,
    /// The current match's characters, per row, shaped in
    /// `on-match-current` (as the block cursor's glyph), drawn over the
    /// text clipped to `current`.
    pub current_glyphs: Vec<(Point<Pixels>, ShapedLine)>,
    /// The current match's characters drawn as shapes (block elements,
    /// box lines, powerline separators): each cell's bounds, character and
    /// colour, painted with `current_glyphs`.
    pub current_drawn: Vec<DrawnAt>,
    /// The `match` token, with a dimmed pane's alpha applied.
    pub match_color: Hsla,
    /// The `match-current` token, with a dimmed pane's alpha applied.
    pub current_color: Hsla,
    /// The hovered link's underline: 1 px rectangles in each cell's
    /// resolved foreground, painted over the text.
    pub link_underlines: Vec<(Bounds<Pixels>, Hsla)>,
    /// Inline images on screen, painted over the text and the selection
    /// and under the hovered link's underline and the cursor.
    pub images: Vec<ImagePaint>,
    /// A dimmed pane's veil over its images: the default background at
    /// `1 - alpha`, so an image dims as the text does.
    pub image_veil: Option<Hsla>,
}

impl OverlayPaint {
    pub fn is_empty(&self) -> bool {
        self.selection.is_empty()
            && self.matches.is_empty()
            && self.current.is_empty()
            && self.link_underlines.is_empty()
            && self.images.is_empty()
    }
}

/// The rectangles `span` covers on a `cols` wide screen shown as `view`
/// (see [`Viewport`]), from the grid's
/// `origin` with cells of `cell`. Whole cells: a block takes its columns on
/// every row; otherwise the first row runs from the start column, the last
/// to the end column, and the rows between take the full width. Rows off
/// screen are left out. Returns the rectangles and their screen rows.
pub(crate) fn selection_rects(
    span: &Span,
    cols: u16,
    view: Viewport,
    origin: Point<Pixels>,
    cell: gpui::Size<Pixels>,
) -> (Vec<Bounds<Pixels>>, Vec<u16>) {
    let mut rects = Vec::new();
    let mut screen_rows = Vec::new();
    if cols == 0 {
        return (rects, screen_rows);
    }
    let last_col = cols - 1;
    // Only the rows on screen: a long selection costs what is drawn.
    let visible = view.engine_rows();
    let first_y = span.start.y.max(*visible.start());
    let last_y = span.end.y.min(*visible.end());
    for y in first_y..=last_y {
        let Some(screen) = view.screen_row(y).and_then(|s| u16::try_from(s).ok()) else {
            continue;
        };
        let (c0, c1) = if span.block {
            (span.start.col, span.end.col)
        } else {
            let c0 = if y == span.start.y { span.start.col } else { 0 };
            let c1 = if y == span.end.y {
                span.end.col
            } else {
                last_col
            };
            (c0, c1)
        };
        let (c0, c1) = (c0.min(last_col), c1.min(last_col));
        if c0 > c1 {
            continue;
        }
        rects.push(Bounds::new(
            point(
                origin.x + cell.width * f32::from(c0),
                origin.y + cell.height * f32::from(screen),
            ),
            size(cell.width * f32::from(c1 - c0 + 1), cell.height),
        ));
        screen_rows.push(screen);
    }
    (rects, screen_rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;
    use kimbo_core::text::GridPoint;

    fn gp(y: isize, col: u16) -> GridPoint {
        GridPoint { y, col }
    }

    const CELL: gpui::Size<Pixels> = gpui::Size {
        width: px(10.0),
        height: px(20.0),
    };

    fn origin() -> Point<Pixels> {
        point(px(100.0), px(50.0))
    }

    #[test]
    fn rows_between_take_the_full_width() {
        let span = Span {
            start: gp(0, 3),
            end: gp(2, 1),
            block: false,
        };
        let (rects, rows) = selection_rects(&span, 8, Viewport::new(5, 0), origin(), CELL);
        assert_eq!(rows, vec![0, 1, 2]);
        assert_eq!(
            rects,
            vec![
                Bounds::new(point(px(130.0), px(50.0)), size(px(50.0), px(20.0))),
                Bounds::new(point(px(100.0), px(70.0)), size(px(80.0), px(20.0))),
                Bounds::new(point(px(100.0), px(90.0)), size(px(20.0), px(20.0))),
            ]
        );
    }

    #[test]
    fn block_takes_its_columns_on_every_row() {
        let span = Span {
            start: gp(0, 1),
            end: gp(1, 2),
            block: true,
        };
        let (rects, _) = selection_rects(&span, 8, Viewport::new(5, 0), origin(), CELL);
        assert_eq!(
            rects,
            vec![
                Bounds::new(point(px(110.0), px(50.0)), size(px(20.0), px(20.0))),
                Bounds::new(point(px(110.0), px(70.0)), size(px(20.0), px(20.0))),
            ]
        );
    }

    #[test]
    fn history_rows_draw_at_the_offset_and_off_screen_rows_are_left_out() {
        // Rows -12..=-1 with the viewport 10 back: screen rows 0..=4 hold
        // engine rows -10..=-6; only those are drawn.
        let span = Span {
            start: gp(-12, 0),
            end: gp(-1, 0),
            block: false,
        };
        let (_, rows) = selection_rects(&span, 8, Viewport::new(5, 10), origin(), CELL);
        assert_eq!(rows, vec![0, 1, 2, 3, 4]);
        let (_, rows) = selection_rects(&span, 8, Viewport::new(5, 0), origin(), CELL);
        assert!(rows.is_empty(), "all of it above the screen");
    }
}
