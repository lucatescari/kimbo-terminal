//! IME and dead keys: the terminal as gpui's text input client.
//!
//! An input method (Japanese, Chinese) and a dead key (`¨` then `a`) both
//! compose: macOS first sends marked text, text that is shown but not
//! typed yet, and later commits the finished text. [`TerminalView`]
//! implements gpui's [`EntityInputHandler`]; the element registers a
//! [`TerminalInputHandler`] for it each frame with `Window::handle_input`
//! while the view has focus, and gpui's macOS window passes the
//! `NSTextInputClient` calls to it. That handler holds the view weakly:
//! gpui's own `ElementInputHandler` holds it strongly, and the platform
//! window keeps the last handler after the window closes, which kept the
//! view and its shell alive.
//!
//! - Marked text (`replace_and_mark_text_in_range`) is kept here and drawn
//!   at the cursor, over the grid, in the theme foreground and underlined.
//!   Nothing reaches the program. It follows the cursor when output moves
//!   it.
//! - A commit (`replace_text_in_range`) drops the marked text and sends the
//!   committed text's UTF-8 bytes through [`TerminalView::send_input`],
//!   plain (not a bracketed paste, not encoded as keys), and scrolls to the
//!   bottom as typing does.
//! - `unmark_text` drops the marked text and sends nothing, and so does the
//!   view losing focus or being hidden (gpui itself ends a composition
//!   only on a mouse press).
//! - Marked text is drawn also while the program hides the cursor, as
//!   iTerm2 and Ghostty draw it.
//!
//! The terminal has no editable document, so the ranges an input method
//! asks about (`marked_text_range`, `selected_text_range`,
//! `text_for_range`) describe only the marked text, in UTF-16 units.
//! `bounds_for_range` is the cursor cell, moved right by the cells of the
//! marked text before the range, so the candidate window opens at the
//! cursor.
//!
//! The handler prefers the input method for printable keys
//! (`prefers_ime_for_printable_keys`): with an input method active, gpui
//! gives it printable keys before `key_down`, so `ji` composes `じ` rather
//! than reaching the program as `j`. While text is marked every
//! key goes to the input method first; a key it hands back
//! (`doCommandBySelector:`) reaches `TerminalView::key_down`, which sends
//! nothing while text is still marked (see `input`).

use std::ops::Range;

use gpui::{
    point, px, size, App, Bounds, Context, EntityInputHandler, Hsla, InputHandler, Pixels, Point,
    ShapedLine, TextRun, UTF16Selection, WeakEntity, Window,
};

use super::row_cache::rgb_to_rgba;
use super::viewport::Viewport;
use super::TerminalView;
use crate::look::cell_font::cell_font;

/// Height of the line under marked text, in logical pixels.
pub const MARKED_UNDERLINE_HEIGHT: f32 = 1.0;

/// Text an input method is composing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Marked {
    pub(crate) text: String,
    /// The input method's caret or selection within `text`, UTF-16 units.
    selected: Range<usize>,
}

/// How marked text is drawn this frame.
pub(crate) struct MarkedPaint {
    /// The cells it covers, filled with the default background first so
    /// the grid under it does not show through.
    pub(crate) cells: Bounds<Pixels>,
    pub(crate) background: Hsla,
    pub(crate) line: ShapedLine,
    pub(crate) underline: Bounds<Pixels>,
    pub(crate) color: Hsla,
}

fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// The byte offset of UTF-16 offset `utf16` in `text`, clamped to its
/// length and moved back to a character boundary.
fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units >= utf16 {
            return i;
        }
        units += c.len_utf16();
        if units > utf16 {
            return i;
        }
    }
    text.len()
}

/// Cells `text` takes on the grid.
pub fn text_cells(text: &str) -> u16 {
    let cells: usize = text
        .chars()
        .map(|c| usize::from(kimbo_vt::unicode::width(c)))
        .sum();
    u16::try_from(cells).unwrap_or(u16::MAX)
}

impl TerminalView {
    /// The text an input method is composing (marked text), if any. It is
    /// shown at the cursor and not sent to the program.
    pub fn marked_text(&self) -> Option<&str> {
        self.marked.as_ref().map(|m| m.text.as_str())
    }

    /// Drops the marked text without sending it: the view lost focus or
    /// was hidden.
    pub(crate) fn discard_marked_text(&mut self, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            cx.notify();
        }
    }

    /// The cursor's cell on the drawn grid, clamped to the grid (the cursor
    /// sits past the last column after a full row).
    fn cursor_cell(&self) -> (u16, usize) {
        let (cols, rows) = self.grid;
        let col = self.cursor.x.min(cols.saturating_sub(1));
        let row = Viewport::new(rows, self.drawn_offset)
            .screen_row(self.cursor.y as isize)
            .unwrap_or(usize::from(rows.saturating_sub(1)));
        (col, row)
    }

    /// Where cell (`col`, `row`) of the drawn grid is, for a grid at
    /// `origin`, `cells` wide.
    fn cells_at(&self, origin: Point<Pixels>, col: u16, row: usize, cells: u16) -> Bounds<Pixels> {
        let cell = self.cell_size();
        Bounds::new(
            point(
                origin.x + cell.width * f32::from(col),
                origin.y + cell.height * row as f32,
            ),
            size(cell.width * f32::from(cells), cell.height),
        )
    }

    /// The marked text as it is drawn on a grid at `origin`.
    pub(crate) fn marked_paint(
        &self,
        origin: Point<Pixels>,
        window: &mut Window,
    ) -> Option<MarkedPaint> {
        let marked = self.marked.as_ref()?;
        let (col, row) = self.cursor_cell();
        let cells = self.cells_at(origin, col, row, text_cells(&marked.text).max(1));
        // Dimmed with the view; the ground under it is the default ground,
        // which hides the cells under the marked text and is not dimmed.
        let mut color: Hsla = rgb_to_rgba(self.colors.foreground).into();
        color.a *= self.paint_alpha();
        let background: Hsla = rgb_to_rgba(self.colors.background).into();
        let run = TextRun {
            len: marked.text.len(),
            font: cell_font(&self.metrics.family, false, false, false),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(
            marked.text.clone().into(),
            self.metrics.font_size,
            &[run],
            None,
        );
        let underline = Bounds::new(
            point(
                cells.origin.x,
                cells.origin.y + cells.size.height - px(MARKED_UNDERLINE_HEIGHT),
            ),
            size(cells.size.width, px(MARKED_UNDERLINE_HEIGHT)),
        );
        Some(MarkedPaint {
            cells,
            background,
            line,
            underline,
            color,
        })
    }

    /// The marked text's range (UTF-16) clamped to it, or `None` when
    /// nothing is marked or `range` starts past its end.
    fn marked_range(&self, range: &Range<usize>) -> Option<(&Marked, Range<usize>)> {
        let marked = self.marked.as_ref()?;
        let len = utf16_len(&marked.text);
        if range.start > len {
            return None;
        }
        Some((marked, range.start..range.end.clamp(range.start, len)))
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (marked, range) = self.marked_range(&range)?;
        let text = &marked.text;
        let slice = text[byte_offset(text, range.start)..byte_offset(text, range.end)].to_owned();
        *adjusted_range = Some(range);
        Some(slice)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        // With nothing marked the caret is at the start of an empty text.
        let range = self
            .marked
            .as_ref()
            .map_or(0..0, |marked| marked.selected.clone());
        Some(UTF16Selection {
            range,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|marked| 0..utf16_len(&marked.text))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A commit replaces the marked text, whatever range it names: the
        // program has only ever seen committed text.
        if self.marked.take().is_some() {
            // A composition's keys were not counted as typed (`key_down`
            // leaves them to the input method): its commit is.
            cx.emit(super::TerminalEvent::Typed);
            cx.notify();
        }
        if !self.send_input(text.as_bytes(), cx) {
            window.play_system_bell();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Empty marked text is how an input method cancels its composition.
        self.marked = (!new_text.is_empty()).then(|| {
            let len = utf16_len(new_text);
            let selected = new_selected_range
                .map(|r| r.start.min(len)..r.end.clamp(r.start.min(len), len))
                .unwrap_or(len..len);
            Marked {
                text: new_text.to_owned(),
                selected,
            }
        });
        // Composing is typing: back to the bottom, where the cursor is.
        if self.marked.is_some() && self.viewport_offset() != 0 {
            self.scroll_to_bottom();
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (before, inside) = match self.marked_range(&range_utf16) {
            Some((marked, range)) => {
                let text = &marked.text;
                let start = byte_offset(text, range.start);
                let end = byte_offset(text, range.end);
                (text_cells(&text[..start]), text_cells(&text[start..end]))
            }
            None => (0, 0),
        };
        let (col, row) = self.cursor_cell();
        Some(self.cells_at(
            element_bounds.origin,
            col.saturating_add(before),
            row,
            inside.max(1),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The view's text input handler for one frame: what
/// `Window::handle_input` gets. Holds the view weakly (see the module
/// docs); once the view is gone every call is a no-op.
pub struct TerminalInputHandler {
    view: WeakEntity<TerminalView>,
    element_bounds: Bounds<Pixels>,
}

impl TerminalInputHandler {
    pub fn new(element_bounds: Bounds<Pixels>, view: WeakEntity<TerminalView>) -> Self {
        TerminalInputHandler {
            view,
            element_bounds,
        }
    }
}

impl InputHandler for TerminalInputHandler {
    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.view
            .update(cx, |view, cx| {
                view.selected_text_range(ignore_disabled_input, window, cx)
            })
            .ok()
            .flatten()
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.view
            .update(cx, |view, cx| view.marked_text_range(window, cx))
            .ok()
            .flatten()
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.view
            .update(cx, |view, cx| {
                view.text_for_range(range_utf16, adjusted_range, window, cx)
            })
            .ok()
            .flatten()
    }

    fn replace_text_in_range(
        &mut self,
        replacement_range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.view
            .update(cx, |view, cx| {
                view.replace_text_in_range(replacement_range, text, window, cx)
            })
            .ok();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.view
            .update(cx, |view, cx| {
                view.replace_and_mark_text_in_range(
                    range_utf16,
                    new_text,
                    new_selected_range,
                    window,
                    cx,
                )
            })
            .ok();
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        self.view
            .update(cx, |view, cx| view.unmark_text(window, cx))
            .ok();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let element_bounds = self.element_bounds;
        self.view
            .update(cx, |view, cx| {
                view.bounds_for_range(range_utf16, element_bounds, window, cx)
            })
            .ok()
            .flatten()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.view
            .update(cx, |view, cx| {
                view.character_index_for_point(point, window, cx)
            })
            .ok()
            .flatten()
    }

    fn element_bounds(&mut self, _window: &mut Window, _cx: &mut App) -> Option<Bounds<Pixels>> {
        Some(self.element_bounds)
    }

    fn prefers_ime_for_printable_keys(&mut self, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }

    /// A held text key repeats (gpui types it through
    /// `replace_text_in_range`) instead of opening macOS's accent menu:
    /// a terminal key repeats.
    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_offsets_map_to_char_boundaries() {
        let text = "a日𝄞b";
        assert_eq!(utf16_len(text), 5);
        assert_eq!(byte_offset(text, 0), 0);
        assert_eq!(byte_offset(text, 1), 1);
        assert_eq!(byte_offset(text, 2), 4);
        // Inside the surrogate pair: back to the character's start.
        assert_eq!(byte_offset(text, 3), 4);
        assert_eq!(byte_offset(text, 4), 8);
        assert_eq!(byte_offset(text, 9), text.len());
    }

    #[test]
    fn cells_count_wide_characters_twice() {
        assert_eq!(text_cells("にほん"), 6);
        assert_eq!(text_cells("¨"), 1);
        assert_eq!(text_cells(""), 0);
    }
}
