//! The cursor: its shape, its blinking and the glyph under it.

use super::row_cache::{cell_colors, rgb_to_rgba, with_alpha};
use super::TerminalView;
use crate::engine::{CellWidth, CursorShape};
use gpui::prelude::*;
use gpui::{
    point, px, size, AsyncApp, Bounds, Hsla, Pixels, Point, Rgba, ShapedLine, TextRun, WeakEntity,
    Window,
};
use std::time::Duration;

/// Width of the bar cursor, in logical pixels.
pub const BAR_CURSOR_WIDTH: f32 = 2.0;

/// Height of the underline cursor, in logical pixels.
pub const UNDERLINE_CURSOR_HEIGHT: f32 = 2.0;

/// Border of the hollow block cursor (inactive window, in `fg-3`), in
/// logical pixels.
pub const HOLLOW_CURSOR_BORDER: f32 = 1.0;

/// A blinking cursor is drawn this long, then hidden this long
/// (xterm.js's blink interval).
pub const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(600);

/// How the cursor is drawn this frame.
#[derive(Clone, Debug)]
pub(crate) enum CursorPaint {
    /// A filled block, with the glyph under it drawn again in the cell's
    /// background colour so it stays readable.
    Block {
        bounds: Bounds<Pixels>,
        color: Hsla,
        glyph: Option<Box<ShapedLine>>,
        /// A character drawn as a shape ([`cell_glyphs`]), in its colour on
        /// the cursor, in place of `glyph`.
        shape: Option<(char, Hsla)>,
    },
    /// The cell outline: a block cursor in an inactive window.
    Hollow { bounds: Bounds<Pixels>, color: Hsla },
    /// A filled rectangle: bar and underline cursors.
    Rect { bounds: Bounds<Pixels>, color: Hsla },
}

impl TerminalView {
    /// The last frame drew the cursor (a blinking cursor in its hidden
    /// phase is not drawn).
    pub fn cursor_visible(&self) -> bool {
        self.cursor_drawn.0
    }

    /// The last frame drew the cursor as the hollow outline (an unfocused
    /// view or an inactive window).
    pub fn cursor_hollow(&self) -> bool {
        self.cursor_drawn.1
    }

    /// Hides a blinking cursor in its hidden phase and keeps one timer
    /// for the next phase. Only a filled cursor (focused view, active
    /// window) blinks; the hollow one stays steady. Without a blinking
    /// cursor drawn there is no timer.
    pub(super) fn blink(
        &mut self,
        paint: Option<CursorPaint>,
        cx: &mut Context<Self>,
    ) -> Option<CursorPaint> {
        let filled = matches!(
            paint,
            Some(CursorPaint::Block { .. } | CursorPaint::Rect { .. })
        );
        if !filled || !self.cursor.blinking {
            self.blink_timer = None;
            return paint;
        }
        let now = cx.background_executor().now();
        let elapsed = now.saturating_duration_since(self.blink_epoch);
        let phase = elapsed.as_nanos() / CURSOR_BLINK_INTERVAL.as_nanos();
        // A timer still to fire is kept even when the phase moved (input
        // or output restarted it): it draws early once and the next frame
        // sets the timer again, so a flood spawns no task per frame.
        if self.blink_timer.as_ref().is_none_or(|(at, _)| *at <= now) {
            let next = self.blink_epoch
                + CURSOR_BLINK_INTERVAL * u32::try_from(phase + 1).unwrap_or(u32::MAX);
            let wait = next.saturating_duration_since(now);
            let timer = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            });
            self.blink_timer = Some((next, timer));
        }
        if phase.is_multiple_of(2) {
            paint
        } else {
            None
        }
    }

    pub(super) fn cursor_paint(
        &self,
        origin: Point<Pixels>,
        window: &mut Window,
    ) -> Option<CursorPaint> {
        let cursor = self.cursor;
        if !cursor.visible {
            return None;
        }
        // The cursor's screen row, moved down by the viewport's offset; off
        // the bottom when scrolled far enough back.
        let row = usize::from(cursor.y).checked_add(self.drawn_offset)?;
        let snap = self.rows.get(row)?;
        let cell = snap.row.cells.get(usize::from(cursor.x));
        let wide = cell.is_some_and(|c| c.width == CellWidth::Wide);
        let cell_size = self.cell_size();
        let width = if wide {
            cell_size.width * 2.0
        } else {
            cell_size.width
        };
        let top_left = point(
            origin.x + cell_size.width * f32::from(cursor.x),
            origin.y + cell_size.height * row as f32,
        );
        let bounds = Bounds::new(top_left, size(width, cell_size.height));
        let alpha = self.paint_alpha();
        let color: Hsla = with_alpha(rgb_to_rgba(self.colors.cursor), alpha).into();
        if !window.is_window_active() || !self.focus_handle.is_focused(window) {
            let mut outline = self.outline;
            outline.a *= alpha;
            return Some(CursorPaint::Hollow {
                bounds,
                color: outline,
            });
        }
        Some(match cursor.shape {
            CursorShape::Block => {
                let mut shape = None;
                let glyph = cell.and_then(|cell| {
                    // A concealed (SGR 8) character stays hidden under
                    // the cursor too.
                    if cell
                        .style
                        .flags
                        .contains(crate::engine::StyleFlags::INVISIBLE)
                    {
                        return None;
                    }
                    let mut text = String::new();
                    match &cell.text {
                        crate::engine::CellText::Empty => return None,
                        crate::engine::CellText::Char(c) => text.push(*c),
                        crate::engine::CellText::Cluster(s) => text.push_str(s),
                    }
                    let on_cursor: Rgba =
                        cell_colors(&cell.style, &self.colors, self.options.transparent_black)
                            .bg
                            .unwrap_or_else(|| rgb_to_rgba(self.colors.background));
                    if let crate::engine::CellText::Char(c) = cell.text {
                        if super::cell_glyphs::is_drawn(c) {
                            shape = Some((
                                c,
                                Rgba {
                                    a: alpha,
                                    ..on_cursor
                                }
                                .into(),
                            ));
                            return None;
                        }
                    }
                    let flags = cell.style.flags;
                    let run = TextRun {
                        len: text.len(),
                        font: crate::look::cell_font::cell_font(
                            &self.metrics.family,
                            flags.contains(crate::engine::StyleFlags::BOLD),
                            flags.contains(crate::engine::StyleFlags::ITALIC),
                            false,
                        ),
                        color: Rgba {
                            a: alpha,
                            ..on_cursor
                        }
                        .into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    Some(Box::new(window.text_system().shape_line(
                        text.into(),
                        self.metrics.font_size,
                        &[run],
                        None,
                    )))
                });
                CursorPaint::Block {
                    bounds,
                    color,
                    glyph,
                    shape,
                }
            }
            CursorShape::Bar => CursorPaint::Rect {
                bounds: Bounds::new(top_left, size(px(BAR_CURSOR_WIDTH), cell_size.height)),
                color,
            },
            CursorShape::Underline => CursorPaint::Rect {
                bounds: Bounds::new(
                    point(
                        top_left.x,
                        top_left.y + cell_size.height - px(UNDERLINE_CURSOR_HEIGHT),
                    ),
                    size(width, px(UNDERLINE_CURSOR_HEIGHT)),
                ),
                color,
            },
        })
    }
}
