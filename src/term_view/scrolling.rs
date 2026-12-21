//! Scrolling back through the history: the wheel, the prompts and the
//! scrollbar.

use super::TerminalEvent;
use super::TerminalView;
use crate::term_view::scrollbar::{self as bar, Fade, ScrollbarPaint};
use gpui::prelude::*;
use gpui::{
    point, px, size, AsyncApp, Bounds, Pixels, Point, ScrollDelta, Task, WeakEntity, Window,
};
use kimbo_core::text::prompts::pick_prompt;
use std::time::Instant;

/// The auto-hiding scrollbar's state (see `term_view::scrollbar`).
#[derive(Default)]
pub(super) struct ScrollbarState {
    /// A scroll asked for the thumb since the last frame.
    pub(super) poked: bool,
    /// Shown, fading in, resting or fading out.
    fade: Option<Fade>,
    /// Draws when the fade out starts, and that time.
    timer: Option<(Instant, Task<()>)>,
    /// The pointer is over the thumb.
    hovered: bool,
    /// The thumb is dragged: the pointer's distance below its top.
    drag: Option<Pixels>,
    /// As drawn in the last frame.
    drawn: Option<ScrollbarPaint>,
}

impl TerminalView {
    /// The scrollbar as drawn in the last frame; `None` when it was not.
    pub fn drawn_scrollbar(&self) -> Option<ScrollbarPaint> {
        self.scrollbar.drawn
    }

    /// Scrolls the viewport `delta` rows: positive back into history,
    /// negative towards the bottom, clamped to the history the engine
    /// holds. The caller redraws (`cx.notify()`).
    pub fn scroll_lines(&mut self, delta: isize) {
        let history = self.pane.engine().history_len();
        let offset = isize::try_from(self.offset).unwrap_or(isize::MAX);
        let target = offset
            .saturating_add(delta)
            .clamp(0, isize::try_from(history).unwrap_or(isize::MAX));
        let before = self.offset;
        self.offset = usize::try_from(target).unwrap_or(0);
        if delta != 0 {
            // A scroll shows the scrollbar (next frame).
            self.scrollbar.poked = true;
        }
        if self.offset != before {
            // The rows move under the pointer: no link until it moves.
            self.clear_link_hover();
        }
        if self.offset == 0 || self.offset == history {
            // At an end, leftover wheel movement must not carry over.
            self.scroll_accum = 0.0;
        }
    }

    /// Rows the viewport is scrolled back into history; 0 at the bottom.
    pub fn viewport_offset(&self) -> usize {
        self.offset
    }

    /// ⌘⇧↑ and ⌘⇧↓: scrolls so the prompt [`pick_prompt`] names is the top
    /// row, clamped to the history. Without shell integration it only
    /// raises [`TerminalEvent::PromptJumpUnavailable`].
    pub fn jump_prompt(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.options.shell_integration {
            cx.emit(TerminalEvent::PromptJumpUnavailable);
            return;
        }
        let rows = self.pane.engine().prompt_starts();
        let top = -isize::try_from(self.offset).unwrap_or(isize::MAX);
        let Some(target) = pick_prompt(&rows, top, forward) else {
            return;
        };
        self.scroll_lines(top.saturating_sub(target));
        cx.notify();
    }

    /// Back to the bottom, following new output again. The caller redraws.
    pub fn scroll_to_bottom(&mut self) {
        if self.offset != 0 {
            self.clear_link_hover();
        }
        self.offset = 0;
        self.scroll_accum = 0.0;
    }

    /// One wheel or trackpad movement through history. Returns whether
    /// the viewport moved. Positive `y` scrolls back; a pixel delta counts
    /// in rows of the cell height, with the remainder kept for the next
    /// event.
    pub fn scroll_wheel(&mut self, delta: ScrollDelta) -> bool {
        let whole = self.wheel_rows(delta);
        if whole == 0 {
            return false;
        }
        let before = self.offset;
        self.scroll_lines(whole);
        self.offset != before
    }

    /// Whole rows of wheel movement, positive back into history, keeping
    /// the remainder for the next event.
    pub(super) fn wheel_rows(&mut self, delta: ScrollDelta) -> isize {
        let rows = match delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => {
                let cell = f32::from(self.cell_size().height);
                if cell > 0.0 {
                    f32::from(pixels.y) / cell
                } else {
                    0.0
                }
            }
        };
        if !rows.is_finite() {
            return 0;
        }
        self.scroll_accum += rows;
        let whole = self.scroll_accum.trunc();
        self.scroll_accum -= whole;
        // `as` saturates for floats beyond isize.
        whole as isize
    }

    /// The scrollbar for this frame, in an element at `bounds` (the pane's
    /// terminal area, padding included): `None` when it does not show
    /// (never poked, faded out, no history, the alternate screen). Asks
    /// for frames while it fades and for one when the fade out starts.
    pub(crate) fn prepare_scrollbar(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ScrollbarPaint> {
        let now = cx.background_executor().now();
        let sb = &mut self.scrollbar;
        // Held by the pointer: it stays.
        if sb.hovered || sb.drag.is_some() {
            sb.poked = true;
        }
        if std::mem::take(&mut sb.poked) {
            match &mut sb.fade {
                Some(fade) => fade.poke(now),
                None => sb.fade = Some(Fade::new(now)),
            }
        }
        let track = Bounds::new(
            point(
                bounds.right() - px(bar::SCROLLBAR_INSET + bar::SCROLLBAR_WIDTH),
                bounds.top() + px(bar::SCROLLBAR_INSET),
            ),
            size(
                px(bar::SCROLLBAR_WIDTH),
                (bounds.size.height - px(2.0 * bar::SCROLLBAR_INSET)).max(px(0.0)),
            ),
        );
        let geometry = bar::thumb(
            usize::from(self.grid.1),
            self.last_history,
            self.offset,
            f32::from(track.size.height),
            bar::SCROLLBAR_MIN_THUMB,
        );
        let (Some(fade), Some(geometry), false) = (sb.fade, geometry, self.alt_screen) else {
            *sb = ScrollbarState::default();
            return None;
        };
        if fade.done(now) {
            *sb = ScrollbarState::default();
            return None;
        }
        if fade.animating(now) {
            let id = cx.entity_id();
            window.on_next_frame(move |_, cx| cx.notify(id));
        }
        let hide_at = fade.hide_at();
        if now < hide_at && sb.timer.as_ref().map(|(at, _)| *at) != Some(hide_at) {
            let wait = hide_at - now;
            let timer = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            });
            sb.timer = Some((hide_at, timer));
        }
        let thumb = Bounds::new(
            point(track.left(), track.top() + px(geometry.top)),
            size(px(bar::SCROLLBAR_WIDTH), px(geometry.height)),
        );
        let hit = Bounds::new(
            point(bounds.right() - px(bar::SCROLLBAR_HIT_WIDTH), track.top()),
            size(px(bar::SCROLLBAR_HIT_WIDTH), track.size.height),
        );
        let held = sb.hovered || sb.drag.is_some();
        let mut color = self.thumb_color;
        color.a *= if held {
            bar::THUMB_HOVER_ALPHA
        } else {
            bar::THUMB_ALPHA
        } * fade.alpha(now);
        // A dimmed pane's thumb dims as its text does.
        color.a *= self.paint_alpha();
        let paint = ScrollbarPaint {
            track,
            thumb,
            color,
            hit,
        };
        self.scrollbar.drawn = Some(paint);
        Some(paint)
    }

    /// A press on the scrollbar's strip while it shows: the primary
    /// button grabs the thumb, or pages towards the press on the empty
    /// track. Returns whether the press was the scrollbar's (any button on
    /// the strip is, so none reaches the program).
    pub(crate) fn scrollbar_down(
        &mut self,
        event: &gpui::MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(paint) = self.scrollbar.drawn else {
            return false;
        };
        if !paint.hit.contains(&event.position) {
            return false;
        }
        if event.button == gpui::MouseButton::Left {
            let y = event.position.y;
            if y >= paint.thumb.top() && y < paint.thumb.bottom() {
                self.scrollbar.drag = Some(y - paint.thumb.top());
            } else {
                let page = isize::try_from(self.grid.1).unwrap_or(1).max(1);
                self.scroll_lines(if y < paint.thumb.top() { page } else { -page });
            }
            cx.notify();
        }
        true
    }

    /// The pointer moved: drags the thumb (returns `true`, the move is the
    /// scrollbar's), or tracks whether it is over the thumb.
    pub(crate) fn scrollbar_move(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(paint) = self.scrollbar.drawn else {
            return self.scrollbar.drag.is_some();
        };
        if let Some(grab) = self.scrollbar.drag {
            let history = self.pane.engine().history_len();
            let top = position.y - grab - paint.track.top();
            let target = bar::offset_for_top(
                f32::from(top),
                f32::from(paint.thumb.size.height),
                f32::from(paint.track.size.height),
                history,
            );
            let delta = target as isize - self.offset as isize;
            if delta != 0 {
                self.scroll_lines(delta);
                cx.notify();
            }
            return true;
        }
        let over = paint.thumb.contains(&position);
        if over != self.scrollbar.hovered {
            self.scrollbar.hovered = over;
            cx.notify();
        }
        false
    }

    /// Whether the thumb is being dragged.
    pub(crate) fn scrollbar_dragging(&self) -> bool {
        self.scrollbar.drag.is_some()
    }

    /// A release ends a thumb drag; returns whether there was one.
    pub(crate) fn scrollbar_up(&mut self, cx: &mut Context<Self>) -> bool {
        if self.scrollbar.drag.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }
}
