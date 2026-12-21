//! The palette's query field: one line of text with a caret, IME and
//! marked text, paste and select all.
//!
//! Ported from gpui 0.3.0's `examples/input.rs` and cut to one line.
//! That example is Copyright the Zed Industries authors, licensed under
//! the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0).
//! Changes: one line only, Kimbo's look and keys, `Changed` events,
//! `crate::Paste` flattens line breaks and tabs, no copy or cut, the line
//! scrolls to keep the caret in view.
//!
//! Keys: the field's key context is `QueryField`, and its bindings sit in
//! [`key_bindings`]. A binding with a context
//! beats one without while the field has focus, so ⌘← and ⌘→ move the
//! caret here instead of focusing panes. ⌘V and ⌘A are bound with no
//! context and reach whichever of the field and the terminal has focus.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    actions, div, fill, point, px, relative, size, App, Bounds, ClipboardItem, ContentMask,
    Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, GlobalElementId, Hsla, InspectorElementId, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render,
    ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::look::{self, text, TokenKey};

/// The key context the field's bindings use.
pub const KEY_CONTEXT: &str = "QueryField";

/// The field's keys. With a context these beat the context-free pane
/// focus on cmd-left and cmd-right while the field has focus.
pub fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    vec![
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("cmd-left", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("cmd-right", End, context),
        KeyBinding::new("cmd-backspace", DeleteToStart, context),
    ]
}

actions!(
    query_field,
    [
        /// Delete the grapheme before the caret, or the selection.
        Backspace,
        /// Delete the grapheme after the caret, or the selection.
        Delete,
        /// One grapheme left.
        Left,
        /// One grapheme right.
        Right,
        /// To the line's start (home, ⌘←).
        Home,
        /// To the line's end (end, ⌘→).
        End,
        /// Delete from the line's start to the caret (⌘⌫).
        DeleteToStart,
    ]
);

/// What the field tells its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryFieldEvent {
    /// The text changed (typing, paste, deletion, IME, `set_text`).
    Changed,
}

/// The type size of the field's text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldTextSize {
    /// `input`, 16 / 24: the palette.
    #[default]
    Input,
    /// `desc`, 13 / 18: the find bar.
    Desc,
}

impl FieldTextSize {
    /// The type style that draws this size.
    pub fn style(self) -> fn(gpui::Div) -> gpui::Div {
        match self {
            FieldTextSize::Input => text::input,
            FieldTextSize::Desc => text::desc,
        }
    }
}

/// A one-line text field.
pub struct QueryField {
    focus_handle: FocusHandle,
    content: String,
    placeholder: SharedString,
    /// Byte offsets into `content`, on char boundaries.
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// How far the line is scrolled left to keep the caret in view.
    scroll_x: Pixels,
    is_selecting: bool,
    /// Paste actions this field handled (⌘V), whatever the clipboard
    /// held. Tests read it to check the key route without writing the
    /// user's clipboard.
    paste_dispatches: usize,
    /// The type style of the line (`text::input` unless set).
    text_style: fn(gpui::Div) -> gpui::Div,
}

impl EventEmitter<QueryFieldEvent> for QueryField {}

impl Focusable for QueryField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl QueryField {
    pub fn new(placeholder: SharedString, cx: &mut Context<Self>) -> Self {
        QueryField {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            placeholder,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.),
            is_selecting: false,
            paste_dispatches: 0,
            text_style: text::input,
        }
    }

    /// Draws the line in `style` instead of `text::input` (the settings
    /// number field uses Geist Mono 12).
    pub fn set_text_style(&mut self, style: fn(gpui::Div) -> gpui::Div, cx: &mut Context<Self>) {
        self.text_style = style;
        cx.notify();
    }

    /// Makes the field a tab stop (the palette's is not; a settings field
    /// is).
    pub fn set_tab_stop(&mut self, tab_stop: bool) {
        self.focus_handle = self.focus_handle.clone().tab_stop(tab_stop);
    }

    /// The field with its text in `size` instead of `input`.
    pub fn with_text_size(mut self, size: FieldTextSize) -> Self {
        self.text_style = size.style();
        self
    }

    /// Selects the whole text (what reopening the find bar does).
    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    /// The selected byte range (empty at the caret).
    pub fn selection(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    /// How many Paste actions reached this field, for tests.
    pub fn paste_dispatches(&self) -> usize {
        self.paste_dispatches
    }

    /// The text, marked text included (as a browser input reports it).
    pub fn text(&self) -> &str {
        &self.content
    }

    /// Replaces the text; the caret goes to its end.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let changed = self.content != text;
        self.content = text.to_string();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        if changed {
            cx.emit(QueryFieldEvent::Changed);
        }
        cx.notify();
    }

    /// The text shown while the field is empty.
    pub fn placeholder(&self) -> &SharedString {
        &self.placeholder
    }

    pub fn set_placeholder(&mut self, placeholder: SharedString, cx: &mut Context<Self>) {
        self.placeholder = placeholder;
        cx.notify();
    }

    /// The caret's byte offset.
    pub fn caret(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    /// The marked (composing) text's byte range.
    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked_range.clone()
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.caret()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.caret()), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn select_all(&mut self, _: &crate::SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.caret());
            if prev == self.caret() {
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.caret());
            if next == self.caret() {
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            if self.caret() == 0 {
                return;
            }
            self.selected_range = 0..self.caret();
            self.selection_reversed = false;
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    /// Copies the selected text (⌘C, Edit > Copy). Registered only while
    /// text is selected, so the menu item follows the selection.
    fn copy(&mut self, _: &crate::Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.content.get(self.selected_range.clone()) {
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            }
        }
    }

    /// Clipboard text, flattened to one line ([`flatten_paste`]), at the
    /// caret (replacing the selection).
    fn paste(&mut self, _: &crate::Paste, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_dispatches += 1;
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &flatten_paste(&text), window, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.focus(&self.focus_handle, cx);
        let index = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.select_to(index, window, cx);
        } else {
            self.move_to(index, window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if line.text.as_str() != self.content {
            return self.caret();
        }
        line.closest_index_for_x(position.x - bounds.left() + self.scroll_x)
    }

    /// Replaces `range` with `new_text`; emits `Changed` if the text
    /// differs. Returns the start of the replaced range.
    fn splice(&mut self, range: Range<usize>, new_text: &str, cx: &mut Context<Self>) -> usize {
        let before = self.content.len();
        let same = self.content.get(range.clone()) == Some(new_text);
        self.content.replace_range(range.clone(), new_text);
        debug_assert!(before - range.len() + new_text.len() == self.content.len());
        if !same {
            cx.emit(QueryFieldEvent::Changed);
        }
        range.start
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for QueryField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let start = self.splice(range, new_text, cx);
        self.selected_range = start + new_text.len()..start + new_text.len();
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let start = self.splice(range, new_text, cx);
        self.marked_range = (!new_text.is_empty()).then(|| start..start + new_text.len());
        let insertion_start_utf16 = self.offset_to_utf16(start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| start + new_text.len()..start + new_text.len());
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    /// Where the IME's candidate window goes: the range's box on the line.
    /// While the cached layout is stale (the text changed since the last
    /// frame, for example the first marked text in an empty field, whose
    /// cached layout is the placeholder's), the field's left edge, so the
    /// window still appears at the field.
    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let Some(last_layout) = self
            .last_layout
            .as_ref()
            .filter(|l| l.text.as_str() == self.content)
        else {
            return Some(Bounds::new(
                point(bounds.left(), bounds.top()),
                size(px(0.), bounds.size.height),
            ));
        };
        let left = bounds.left() - self.scroll_x;
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(left + last_layout.x_for_index(range.start), bounds.top()),
            point(left + last_layout.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        // A stale layout (not yet drawn since the text changed): the
        // line's start.
        let Some(last_layout) = self
            .last_layout
            .as_ref()
            .filter(|l| l.text.as_str() == self.content)
        else {
            return Some(0);
        };
        let utf8_index = last_layout.closest_index_for_x(line_point.x + self.scroll_x);
        Some(self.offset_to_utf16(utf8_index))
    }
}

/// Draws the line, the caret, the selection and the marked text's
/// underline, and registers the field's input handler.
struct LineElement {
    field: Entity<QueryField>,
}

struct LinePrepaint {
    line: ShapedLine,
    scroll_x: Pixels,
    caret: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for LineElement {
    type RequestLayoutState = ();
    type PrepaintState = LinePrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let look = look::current(cx);
        let fg = look.color(TokenKey::Fg);
        let placeholder_color = look.color(TokenKey::Fg3);
        let selection_color = look.color(TokenKey::Selection);
        let field = self.field.read(cx);
        let style = window.text_style();

        let (display_text, color): (SharedString, Hsla) = if field.content.is_empty() {
            (field.placeholder.clone(), placeholder_color)
        } else {
            (field.content.clone().into(), fg)
        };
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match field.marked_range.as_ref() {
            Some(marked) if !field.content.is_empty() => [
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.end - marked.start,
                    underline: Some(UnderlineStyle {
                        color: Some(fg),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            _ => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        // Keep the caret in view: scroll only as far as needed.
        let caret_x = if field.content.is_empty() {
            px(0.)
        } else {
            line.x_for_index(field.caret())
        };
        let caret_w = px(1.);
        let mut scroll_x = field.scroll_x;
        if caret_x - scroll_x + caret_w > bounds.size.width {
            scroll_x = caret_x + caret_w - bounds.size.width;
        }
        if caret_x < scroll_x {
            scroll_x = caret_x;
        }
        // Never past the line's end (plus the caret): deleting from a
        // scrolled line must not leave blank space on the right.
        scroll_x = scroll_x.min((line.width + caret_w - bounds.size.width).max(px(0.)));
        if line.width <= bounds.size.width {
            scroll_x = px(0.);
        }
        let left = bounds.left() - scroll_x;

        let (selection, caret) = if field.selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(left + caret_x, bounds.top()),
                        size(caret_w, bounds.size.height),
                    ),
                    fg,
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            left + line.x_for_index(field.selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            left + line.x_for_index(field.selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    selection_color,
                )),
                None,
            )
        };
        LinePrepaint {
            line,
            scroll_x,
            caret,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.field.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );
        let line_height = window.line_height();
        let origin = point(bounds.left() - prepaint.scroll_x, bounds.top());
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection)
            }
            if let Err(e) =
                prepaint
                    .line
                    .paint(origin, line_height, gpui::TextAlign::Left, None, window, cx)
            {
                log::warn!("query field line not painted: {e}");
            }
            if focus_handle.is_focused(window) {
                if let Some(caret) = prepaint.caret.take() {
                    window.paint_quad(caret);
                }
            }
        });
        let line = prepaint.line.clone();
        let scroll_x = prepaint.scroll_x;
        self.field.update(cx, |field, _| {
            field.last_layout = Some(line);
            field.last_bounds = Some(bounds);
            field.scroll_x = scroll_x;
        });
    }
}

impl Render for QueryField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = look::current(cx).color(TokenKey::Fg);
        (self.text_style)(div())
            .flex()
            .flex_1()
            .min_w_0()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .text_color(fg)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .when(!self.selected_range.is_empty(), |node| {
                node.on_action(cx.listener(Self::copy))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(LineElement { field: cx.entity() })
    }
}

/// Pasted text as one line, as WebKit pastes into a text input
/// (`TextFieldInputType::handleBeforeTextInsertedEvent`): trailing line
/// breaks are dropped, then each CRLF, CR and LF becomes one space. A tab
/// becomes a space too, since the field draws no tab stops.
pub fn flatten_paste(text: &str) -> String {
    text.trim_end_matches(['\r', '\n'])
        .replace("\r\n", " ")
        .replace(['\r', '\n', '\t'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ClipboardItem, TestAppContext, VisualTestContext};

    /// A small root view that hosts the field and counts its `Changed`
    /// events.
    struct Host {
        field: Entity<QueryField>,
        changes: usize,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.field.clone())
        }
    }

    /// A focused field in a window with the whole keymap (so the ⌘ arrow
    /// pane focus bindings are there to lose against the field's).
    fn host(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
        cx.update(|cx| {
            crate::look::init(cx);
            crate::init_keymap(cx);
        });
        let (host, vcx) = cx.add_window_view(|_window, cx| {
            let field = cx.new(|cx| QueryField::new("Search commands".into(), cx));
            cx.subscribe(&field, |host: &mut Host, _, event, _| match event {
                QueryFieldEvent::Changed => host.changes += 1,
            })
            .detach();
            Host { field, changes: 0 }
        });
        let field = host.read_with(vcx, |h, _| h.field.clone());
        vcx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        vcx.run_until_parked();
        (host, vcx)
    }

    fn field(host: &Entity<Host>, vcx: &mut VisualTestContext) -> Entity<QueryField> {
        host.read_with(vcx, |h, _| h.field.clone())
    }

    fn text(host: &Entity<Host>, vcx: &mut VisualTestContext) -> String {
        let f = field(host, vcx);
        f.read_with(vcx, |f, _| f.text().to_string())
    }

    fn caret(host: &Entity<Host>, vcx: &mut VisualTestContext) -> usize {
        let f = field(host, vcx);
        f.read_with(vcx, |f, _| f.caret())
    }

    fn changes(host: &Entity<Host>, vcx: &mut VisualTestContext) -> usize {
        host.read_with(vcx, |h, _| h.changes)
    }

    #[gpui::test]
    fn typing_inserts_at_the_caret(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        vcx.simulate_keystrokes("a b c");
        assert_eq!(text(&host, vcx), "abc");
        assert_eq!(changes(&host, vcx), 3, "one Changed per inserted char");
        vcx.simulate_keystrokes("left left");
        vcx.simulate_keystrokes("x");
        assert_eq!(text(&host, vcx), "axbc");
        assert_eq!(caret(&host, vcx), 2);
        assert_eq!(changes(&host, vcx), 4);
    }

    #[gpui::test]
    fn backspace_removes_whole_graphemes(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        vcx.simulate_input("aé🙂👍🏽");
        assert_eq!(text(&host, vcx), "aé🙂👍🏽");
        vcx.simulate_keystrokes("backspace");
        assert_eq!(
            text(&host, vcx),
            "aé🙂",
            "the skin tone goes with its emoji"
        );
        vcx.simulate_keystrokes("backspace");
        assert_eq!(text(&host, vcx), "aé");
        vcx.simulate_keystrokes("left");
        assert_eq!(caret(&host, vcx), 1, "left steps over é whole");
        vcx.simulate_keystrokes("delete");
        assert_eq!(text(&host, vcx), "a");
    }

    #[gpui::test]
    fn select_all_then_type_replaces(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        vcx.simulate_input("hello");
        vcx.simulate_keystrokes("cmd-a");
        vcx.simulate_keystrokes("x");
        assert_eq!(text(&host, vcx), "x");
        assert_eq!(caret(&host, vcx), 1);

        vcx.simulate_keystrokes("backspace");
        vcx.simulate_input("hello");
        vcx.simulate_keystrokes("cmd-a");
        vcx.simulate_keystrokes("backspace");
        assert_eq!(text(&host, vcx), "");
    }

    /// As WebKit pastes into a text input: trailing line breaks
    /// dropped, then CRLF, CR and LF each one space. A tab is a space too
    /// (the field draws no tab stops).
    #[gpui::test]
    fn paste_flattens_newlines(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        vcx.write_to_clipboard(ClipboardItem::new_string(
            "foo\nbar\tbaz\r\nqux\rend\r\n\n".into(),
        ));
        vcx.simulate_keystrokes("cmd-v");
        assert_eq!(text(&host, vcx), "foo bar baz qux end");
        assert_eq!(changes(&host, vcx), 1, "exactly one Changed");
        assert_eq!(caret(&host, vcx), "foo bar baz qux end".len());
    }

    /// ⌘C copies the field's selected text, as Edit > Copy does in a
    /// text input. Without a selection
    /// Copy has no handler here: the menu item is disabled and the
    /// clipboard keeps what it held.
    #[gpui::test]
    fn copy_copies_the_selected_text(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        vcx.write_to_clipboard(ClipboardItem::new_string("before".into()));
        vcx.simulate_input("hello world");
        let copy_available = |vcx: &mut VisualTestContext| {
            vcx.update(|w, cx| w.is_action_available(&crate::Copy, cx))
        };
        assert!(!copy_available(vcx), "no selection: no Copy");
        vcx.simulate_keystrokes("cmd-c");
        assert_eq!(
            vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some("before")
        );
        vcx.simulate_keystrokes("cmd-a");
        assert!(copy_available(vcx), "a selection: Copy");
        vcx.simulate_keystrokes("cmd-c");
        assert_eq!(
            vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some("hello world")
        );
        assert_eq!(text(&host, vcx), "hello world", "Copy leaves the text");
    }

    #[gpui::test]
    fn home_end_and_delete_to_start(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        vcx.simulate_input("abcd");
        vcx.simulate_keystrokes("cmd-left");
        assert_eq!(caret(&host, vcx), 0, "cmd-left is Home in the field");
        vcx.simulate_keystrokes("cmd-right");
        assert_eq!(caret(&host, vcx), 4, "cmd-right is End in the field");
        vcx.simulate_keystrokes("home");
        assert_eq!(caret(&host, vcx), 0);
        vcx.simulate_keystrokes("end");
        assert_eq!(caret(&host, vcx), 4);
        vcx.simulate_keystrokes("left");
        vcx.simulate_keystrokes("cmd-backspace");
        assert_eq!(text(&host, vcx), "d");
        assert_eq!(caret(&host, vcx), 0);
    }

    #[gpui::test]
    fn marked_text_counts_until_committed(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        let f = field(&host, vcx);
        f.update_in(vcx, |f, window, cx| {
            f.replace_and_mark_text_in_range(None, "にほ", None, window, cx)
        });
        assert_eq!(text(&host, vcx), "にほ", "marked text is part of the text");
        assert_eq!(f.read_with(vcx, |f, _| f.marked_range()), Some(0..6));
        assert_eq!(changes(&host, vcx), 1);

        f.update_in(vcx, |f, window, cx| {
            f.replace_text_in_range(None, "日本", window, cx)
        });
        assert_eq!(text(&host, vcx), "日本");
        assert_eq!(f.read_with(vcx, |f, _| f.marked_range()), None);
        assert_eq!(changes(&host, vcx), 2);
    }

    #[gpui::test]
    fn caret_moves_do_not_emit_changed(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        vcx.simulate_input("ab");
        let typed = changes(&host, vcx);
        assert_eq!(typed, 2);
        vcx.simulate_keystrokes("left right cmd-left");
        assert_eq!(caret(&host, vcx), 0);
        assert_eq!(changes(&host, vcx), typed, "no Changed after the typing");
    }

    #[gpui::test]
    fn ime_bounds_exist_before_the_first_layout_of_marked_text(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        let f = field(&host, vcx);
        // The cached layout is the placeholder's: stale for the marked text.
        let bounds = f.update_in(vcx, |f, window, cx| {
            f.replace_and_mark_text_in_range(None, "に", None, window, cx);
            let element = f.last_bounds.expect("the field was drawn");
            let candidate = f.bounds_for_range(0..1, element, window, cx);
            (element, candidate)
        });
        let (element, candidate) = bounds;
        let candidate = candidate.expect("the candidate window has a place");
        assert_eq!(candidate.left(), element.left());
        assert_eq!(candidate.top(), element.top());
        let index = f.update_in(vcx, |f, window, cx| {
            f.character_index_for_point(element.origin, window, cx)
        });
        assert_eq!(index, Some(0));
    }

    #[gpui::test]
    fn deleting_from_a_scrolled_line_leaves_no_blank_space(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        vcx.simulate_input(&"abcdefghij".repeat(40));
        vcx.run_until_parked();
        let f = field(&host, vcx);
        let scrolled = f.read_with(vcx, |f, _| f.scroll_x);
        assert!(scrolled > px(0.), "a long line scrolls");
        for _ in 0..20 {
            vcx.simulate_keystrokes("backspace");
        }
        vcx.run_until_parked();
        let (scroll_x, line_w, bounds_w) = f.read_with(vcx, |f, _| {
            (
                f.scroll_x,
                f.last_layout.as_ref().unwrap().width,
                f.last_bounds.unwrap().size.width,
            )
        });
        let most = (line_w + px(1.) - bounds_w).max(px(0.));
        assert!(
            scroll_x <= most,
            "scroll {scroll_x:?} leaves blank space (most {most:?})"
        );
    }

    #[gpui::test]
    fn select_all_text_then_typing_replaces(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        let f = field(&host, vcx);
        f.update(vcx, |f, cx| f.set_text("needle", cx));
        f.update(vcx, |f, cx| f.select_all_text(cx));
        assert_eq!(f.read_with(vcx, |f, _| f.selection()), 0..6);
        vcx.simulate_input("x");
        assert_eq!(text(&host, vcx), "x");
    }

    #[gpui::test]
    fn desc_size_lays_out_a_shorter_line(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        let f = field(&host, vcx);
        let input = f.read_with(vcx, |f, _| f.last_bounds.unwrap().size.height);
        f.update(vcx, |f, cx| {
            f.set_text_style(FieldTextSize::Desc.style(), cx);
        });
        vcx.run_until_parked();
        let desc = f.read_with(vcx, |f, _| f.last_bounds.unwrap().size.height);
        assert_eq!((input, desc), (px(24.), px(18.)), "16 / 24, then 13 / 18");
    }

    #[gpui::test]
    fn set_text_and_placeholder(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx);
        let f = field(&host, vcx);
        f.update(vcx, |f, cx| f.set_text("open", cx));
        assert_eq!(text(&host, vcx), "open");
        assert_eq!(caret(&host, vcx), 4);
        assert_eq!(changes(&host, vcx), 1);
        f.update(vcx, |f, cx| f.set_text("open", cx));
        assert_eq!(changes(&host, vcx), 1, "the same text is no change");
        f.update(vcx, |f, cx| f.set_placeholder("Search projects".into(), cx));
        assert_eq!(changes(&host, vcx), 1);
    }
}
