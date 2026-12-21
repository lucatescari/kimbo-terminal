//! `TerminalElement`: the gpui element that paints a [`TerminalView`]'s
//! grid. The grid sits inside the element's padding (2 px top,
//! 14 px left and right; [`grid_bounds`]), and the default background
//! fills the padding too. Prepaint asks the view for a [`Frame`] (rows
//! shaped through the row cache); paint draws the default background, the background runs,
//! the text runs, the cursor and any marked (composing) text, clipped to
//! the element, with find matches and the selection under the text, the
//! current match's text redrawn over it, and registers the view as the window's text input handler
//! while it has focus (see `ime`).

use crate::log_err::ResultExt;
use gpui::{
    fill, point, px, quad, relative, App, BorderStyle, Bounds, ContentMask, CursorStyle,
    DispatchPhase, Element, ElementId, Entity, GlobalElementId, HitboxBehavior, InspectorElementId,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollEvent,
    Style, TextAlign, Window,
};

use super::cell_glyphs;
use super::ime::TerminalInputHandler;
use super::{CursorPaint, Frame, TerminalView, HOLLOW_CURSOR_BORDER};
use crate::look::metrics::{MATCH_RADIUS, TERMINAL_PAD_TOP, TERMINAL_PAD_X};
use crate::term_view::scrollbar::SCROLLBAR_RADIUS;

/// Where the grid goes in an element at `bounds`: inside the terminal
/// padding (none at the bottom), never negative.
pub fn grid_bounds(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let origin = point(
        bounds.origin.x + px(TERMINAL_PAD_X),
        bounds.origin.y + px(TERMINAL_PAD_TOP),
    );
    let size = gpui::size(
        (bounds.size.width - px(2.0 * TERMINAL_PAD_X)).max(px(0.0)),
        (bounds.size.height - px(TERMINAL_PAD_TOP)).max(px(0.0)),
    );
    Bounds::new(origin, size)
}

pub struct TerminalElement {
    view: Entity<TerminalView>,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>) -> Self {
        TerminalElement { view }
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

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
        // Fill whatever the parent gives (the pane area between the tab row
        // and the status bar).
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        style.flex_grow = 1.0;
        style.flex_shrink = 1.0;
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
        let grid = grid_bounds(bounds);
        let mut frame = self.view.update(cx, |view, cx| {
            let mut frame = view.prepare_frame(grid, window, cx);
            frame.scrollbar = view.prepare_scrollbar(bounds, window, cx);
            frame
        });
        frame.hitbox = Some(window.insert_hitbox(grid, HitboxBehavior::Normal));
        frame.scrollbar_hitbox = frame
            .scrollbar
            .map(|bar| window.insert_hitbox(bar.hit, HitboxBehavior::Normal));
        frame
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        frame: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            // The default background fills the padding as well.
            window.paint_quad(fill(bounds, frame.background));
            paint_frame(grid_bounds(bounds), frame, window, cx);
            // The scrollbar, in the right padding.
            if let Some(bar) = &frame.scrollbar {
                window.paint_quad(fill(bar.thumb, bar.color).corner_radii(px(SCROLLBAR_RADIUS)));
            }
        });
        // The grid's own box: input outside it (the padding) is not the
        // program's.
        let bounds = grid_bounds(bounds);
        // A pointing hand over a hovered link; else an I-beam over the
        // grid; an arrow while the program tracks the
        // mouse and Shift is up (a press is then the program's); a
        // crosshair while Option is held where a press would start a
        // block selection (xterm.js's `column-select`).
        if let Some(hitbox) = &frame.hitbox {
            let modifiers = window.modifiers();
            let program_owns = frame.program_mouse && !modifiers.shift;
            let style = if frame.pointing {
                CursorStyle::PointingHand
            } else if program_owns {
                CursorStyle::Arrow
            } else if modifiers.alt {
                CursorStyle::Crosshair
            } else {
                CursorStyle::IBeam
            };
            window.set_cursor_style(style, hitbox);
            // Option and Shift change the pointer: draw again when they
            // change over the grid.
            let hovered = hitbox.clone();
            window.on_modifiers_changed(move |_, window, _| {
                if hovered.is_hovered(window) {
                    window.refresh();
                }
            });
        }
        if let Some(hitbox) = &frame.scrollbar_hitbox {
            window.set_cursor_style(CursorStyle::Arrow, hitbox);
        }
        // IME and dead keys reach the view through this, while it has focus.
        let focus = self.view.read(cx).focus_handle().clone();
        window.handle_input(
            &focus,
            TerminalInputHandler::new(bounds, self.view.downgrade()),
            cx,
        );
        // Mouse and wheel input (see `input`). Releases and drags are
        // followed outside the grid too.
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            // The scrollbar's presses are never the program's.
            if view.update(cx, |view, cx| view.scrollbar_down(event, cx)) {
                cx.stop_propagation();
                return;
            }
            if !bounds.contains(&event.position) {
                return;
            }
            if view.update(cx, |view, cx| view.mouse_down(event, window, cx)) {
                cx.stop_propagation();
            }
        });
        // A thumb drag owns the pointer until its release, wherever it
        // goes: caught in the capture phase, before any pane's grid (this
        // one or another) sees the motion or the release.
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
            if phase != DispatchPhase::Capture || !view.read(cx).scrollbar_dragging() {
                return;
            }
            // No button held: the release was lost (it came up outside the
            // window). The drag ends and this motion is the grid's again.
            if event.pressed_button != Some(MouseButton::Left) {
                view.update(cx, |view, cx| view.scrollbar_up(cx));
                return;
            }
            view.update(cx, |view, cx| view.scrollbar_move(event.position, cx));
            cx.stop_propagation();
        });
        let view = self.view.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
            if phase != DispatchPhase::Capture || !view.read(cx).scrollbar_dragging() {
                return;
            }
            view.update(cx, |view, cx| view.scrollbar_up(cx));
            cx.stop_propagation();
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if view.update(cx, |view, cx| view.scrollbar_up(cx)) {
                cx.stop_propagation();
                return;
            }
            if view.update(cx, |view, cx| view.mouse_up(event, cx)) {
                cx.stop_propagation();
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let inside = bounds.contains(&event.position);
            // A thumb drag takes the motion: no report, no selection.
            if view.update(cx, |view, cx| view.scrollbar_move(event.position, cx)) {
                cx.stop_propagation();
                return;
            }
            view.update(cx, |view, cx| view.mouse_move(event, inside, cx));
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, _window, cx| {
            if phase != DispatchPhase::Bubble || !bounds.contains(&event.position) {
                return;
            }
            view.update(cx, |view, cx| {
                // A scroll takes the image preview away.
                view.preview_dismiss(cx);
                if view.wheel(event) {
                    cx.notify();
                }
            });
            cx.stop_propagation();
        });
    }
}

fn paint_frame(bounds: Bounds<Pixels>, frame: &Frame, window: &mut Window, cx: &mut App) {
    let origin = bounds.origin;
    let cw = frame.cell.width;
    let ch = frame.cell.height;
    let cell_origin =
        |col: u16, row: usize| point(origin.x + cw * f32::from(col), origin.y + ch * row as f32);

    // Every background first, so a glyph that overhangs its cell (italics)
    // is not covered by the next row's background. Each run's edges are
    // on whole device pixels, so neighbouring runs and the shapes drawn
    // for block and powerline characters meet without a seam.
    let scale = window.scale_factor();
    for (y, row) in frame.rows.iter().enumerate() {
        for run in &row.backgrounds {
            let at = cell_origin(run.start, y);
            let width = cw * f32::from(run.end - run.start);
            window.paint_quad(fill(
                cell_glyphs::snap_bounds(Bounds::new(at, gpui::size(width, ch)), scale),
                gpui::Hsla::from(run.color),
            ));
        }
    }

    // Find matches under the text (`match`, then the current match in
    // `match-current`), radius `MATCH_RADIUS`.
    let radius = px(MATCH_RADIUS);
    for bounds in &frame.overlay.matches {
        window.paint_quad(fill(*bounds, frame.overlay.match_color).corner_radii(radius));
    }
    // The selection, in the theme's `terminal.selectionBackground`, under
    // the text as xterm draws it: the glyphs keep their colours over it.
    // Painted over the text, an opaque selection colour (Kimbo Dark's
    // #404040) hid every selected glyph.
    for bounds in &frame.overlay.selection {
        window.paint_quad(fill(*bounds, frame.overlay.selection_color));
    }
    for bounds in &frame.overlay.current {
        window.paint_quad(fill(*bounds, frame.overlay.current_color).corner_radii(radius));
    }

    // Block elements, box lines and powerline separators, as shapes.
    for (y, row) in frame.rows.iter().enumerate() {
        for drawn in &row.drawn {
            let at = cell_origin(drawn.col, y);
            cell_glyphs::paint(
                drawn.c,
                Bounds::new(at, gpui::size(cw, ch)),
                drawn.color.into(),
                window,
            );
        }
    }

    for (y, row) in frame.rows.iter().enumerate() {
        for segment in &row.text {
            let at = cell_origin(segment.col, y);
            if segment.wide {
                // A wide glyph stays inside its two cells.
                let clip = Bounds::new(at, gpui::size(cw * f32::from(segment.cols), ch));
                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    segment
                        .line
                        .paint(at, ch, TextAlign::Left, None, window, cx)
                        .log_err();
                });
            } else {
                segment
                    .line
                    .paint(at, ch, TextAlign::Left, None, window, cx)
                    .log_err();
            }
        }
    }

    // The current match's text again, in `on-match-current`, inside its
    // rectangles.
    for (at, line) in &frame.overlay.current_glyphs {
        let Some(clip) = frame
            .overlay
            .current
            .iter()
            .find(|b| b.origin.y <= at.y && at.y < b.origin.y + b.size.height)
        else {
            continue;
        };
        window.with_content_mask(Some(ContentMask { bounds: *clip }), |window| {
            line.paint(*at, ch, TextAlign::Left, None, window, cx)
                .log_err();
        });
    }

    for (cell, c, color) in &frame.overlay.current_drawn {
        cell_glyphs::paint(*c, *cell, *color, window);
    }

    // Inline images over their cells, clipped to the grid.
    for paint in &frame.overlay.images {
        let clip = paint.clip.map_or(bounds, |c| c.intersect(&bounds));
        if let Err(error) = window.paint_image(
            clip,
            paint.bounds,
            gpui::Corners::default(),
            paint.image.clone(),
            0,
            false,
        ) {
            log::warn!("could not paint an inline image: {error:#}");
            continue;
        }
        if let Some(veil) = frame.overlay.image_veil {
            window.paint_quad(fill(paint.bounds.intersect(&clip), veil));
        }
    }

    // The hovered link's underline, over the text.
    for (bounds, color) in &frame.overlay.link_underlines {
        window.paint_quad(fill(*bounds, *color));
    }

    if let Some(cursor) = &frame.cursor {
        paint_cursor(cursor, ch, window, cx);
    }

    // Marked text covers the cursor and the cells under it.
    if let Some(marked) = &frame.marked {
        window.paint_quad(fill(marked.cells, marked.background));
        if let Err(error) =
            marked
                .line
                .paint(marked.cells.origin, ch, TextAlign::Left, None, window, cx)
        {
            log::warn!("could not paint marked text: {error:#}");
        }
        window.paint_quad(fill(marked.underline, marked.color));
    }
}

fn paint_cursor(cursor: &CursorPaint, ch: Pixels, window: &mut Window, cx: &mut App) {
    match cursor {
        CursorPaint::Block {
            bounds,
            color,
            glyph,
            shape,
        } => {
            window.paint_quad(fill(*bounds, *color));
            if let Some((c, on_cursor)) = shape {
                cell_glyphs::paint(*c, *bounds, *on_cursor, window);
            }
            if let Some(glyph) = glyph {
                let bounds = *bounds;
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    glyph
                        .paint(bounds.origin, ch, TextAlign::Left, None, window, cx)
                        .log_err();
                });
            }
        }
        CursorPaint::Hollow { bounds, color } => {
            window.paint_quad(quad(
                *bounds,
                px(0.),
                gpui::transparent_black(),
                px(HOLLOW_CURSOR_BORDER),
                *color,
                BorderStyle::Solid,
            ));
        }
        CursorPaint::Rect { bounds, color } => {
            window.paint_quad(fill(*bounds, *color));
        }
    }
}
