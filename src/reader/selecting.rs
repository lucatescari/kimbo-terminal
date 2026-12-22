//! Selecting text in the reader with the mouse, and copying it.
//!
//! Every text that is drawn notes its layout ([`Drawn`]), so a point of the
//! window can be told as a place in the document.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    canvas, px, App, AsyncApp, Bounds, ClipboardItem, Context, DispatchPhase, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Task, TextLayout,
    WeakEntity, Window,
};
use kimbo_core::excerpt::{end, excerpt, parts, word_at, Place};

use super::ReaderView;

/// How often the page moves on while the pointer is held past its edge.
const SCROLL_EVERY: Duration = Duration::from_millis(30);
const SLOWEST: f32 = 4.0;
const FASTEST: f32 = 60.0;

/// The texts of the last frame, by row and part.
#[derive(Clone, Default)]
pub(super) struct Drawn(Rc<RefCell<BTreeMap<(usize, usize), TextLayout>>>);

impl Drawn {
    pub(super) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// Notes `layout` once it is placed. Goes after its text in the same
    /// parent.
    pub(super) fn note(&self, row: usize, part: usize, layout: TextLayout) -> impl IntoElement {
        let drawn = self.clone();
        canvas(
            move |_, _, _| {
                drawn.0.borrow_mut().insert((row, part), layout);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
    }

    /// The line `place` is in, when it is drawn.
    pub(super) fn line(&self, place: Place) -> Option<Bounds<Pixels>> {
        let drawn = self.0.borrow();
        let layout = drawn.get(&(place.row, place.part))?;
        let origin = layout.position_for_index(place.at)?;
        Some(Bounds::new(
            origin,
            gpui::size(px(1.0), layout.line_height()),
        ))
    }

    /// The place closest to `point`.
    fn place(&self, point: Point<Pixels>) -> Option<Place> {
        let away =
            |from: Pixels, to: Pixels, at: Pixels| f32::from((from - at).max(at - to).max(px(0.0)));
        let drawn = self.0.borrow();
        let ((row, part), layout) = drawn.iter().min_by(|(_, a), (_, b)| {
            let distance = |layout: &TextLayout| {
                let b = layout.bounds();
                (
                    away(b.top(), b.bottom(), point.y),
                    away(b.left(), b.right(), point.x),
                )
            };
            let (a, b) = (distance(a), distance(b));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        })?;
        Some(Place {
            row: *row,
            part: *part,
            at: closest(layout, point),
        })
    }
}

/// The gap between characters closest to `point`.
fn closest(layout: &TextLayout, point: Point<Pixels>) -> usize {
    let bounds = layout.bounds();
    if point.y < bounds.top() {
        return 0;
    }
    let height = layout.line_height();
    let mut top = bounds.top();
    let mut start = 0;
    for line in layout.line_layouts() {
        let below = top + line.size(height).height;
        if point.y < below {
            let within = gpui::point(point.x - bounds.left(), point.y - top);
            let (Ok(at) | Err(at)) = line.closest_index_for_position(within, height);
            return start + at.min(line.len());
        }
        top = below;
        start += line.len() + 1;
    }
    start.saturating_sub(1)
}

#[derive(Default)]
pub(super) struct Selecting {
    /// Where it began and where it is now, in either order.
    ends: Option<(Place, Place)>,
    /// The button is held; the pointer is here.
    held: Option<Point<Pixels>>,
    scroll: Option<Task<()>>,
}

impl Selecting {
    /// The selected text's first and last place, when there is any.
    pub(super) fn range(&self) -> Option<(Place, Place)> {
        let (a, b) = self.ends?;
        (a != b).then(|| (a.min(b), a.max(b)))
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Keeps the selection where its rows are now.
    pub(super) fn follow(&mut self, moved: impl Fn(Place) -> Option<Place>) {
        self.ends = self.ends.and_then(|(a, b)| Some((moved(a)?, moved(b)?)));
    }
}

impl ReaderView {
    /// The selected text as it is copied.
    pub fn selected_text(&self) -> Option<String> {
        let (from, to) = self.selecting.range()?;
        Some(excerpt(self.document.as_ref()?, from, to))
    }

    pub(super) fn copy(&mut self, _: &crate::Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn select_all(
        &mut self,
        _: &crate::SelectAll,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(document) = &self.document {
            self.selecting.ends = Some((Place::default(), end(document)));
            cx.notify();
        }
    }

    /// A press on the page: one puts the start there, or with shift moves
    /// the end; two select a word, three a paragraph.
    pub(super) fn press(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let (Some(place), Some(document)) = (self.drawn.place(event.position), &self.document)
        else {
            return;
        };
        let range = match event.click_count {
            0 | 1 => {
                let from = self.selecting.ends.map(|(from, _)| from);
                let from = from.filter(|_| event.modifiers.shift).unwrap_or(place);
                self.selecting.ends = Some((from, place));
                self.selecting.held = Some(event.position);
                return cx.notify();
            }
            clicks => {
                let texts = document.rows.get(place.row).map(parts).unwrap_or_default();
                let text = texts.get(place.part).map_or("", |text| text.as_ref());
                if clicks == 2 {
                    word_at(text, place.at)
                } else {
                    0..text.len()
                }
            }
        };
        let at = |at| Place { at, ..place };
        self.selecting.ends = Some((at(range.start), at(range.end)));
        cx.notify();
    }

    fn drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.selecting.held.is_none() {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            // The release happened outside every window.
            return self.release();
        }
        self.selecting.held = Some(event.position);
        self.reach(event.position);
        if self.past_edge(event.position) == 0.0 {
            self.selecting.scroll = None;
        } else if self.selecting.scroll.is_none() {
            self.selecting.scroll = Some(cx.spawn(Self::scroll_on));
        }
        cx.notify();
    }

    fn reach(&mut self, point: Point<Pixels>) {
        let place = self.drawn.place(point);
        if let (Some((_, to)), Some(place)) = (&mut self.selecting.ends, place) {
            *to = place;
        }
    }

    fn release(&mut self) {
        self.selecting.held = None;
        self.selecting.scroll = None;
    }

    /// How far `point` is above (negative) or below the page.
    fn past_edge(&self, point: Point<Pixels>) -> f32 {
        let page = self.list.viewport_bounds();
        let past = (point.y - page.bottom()).max(px(0.0)) + (point.y - page.top()).min(px(0.0));
        f32::from(past)
    }

    async fn scroll_on(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        loop {
            cx.background_executor().timer(SCROLL_EVERY).await;
            let scrolled = this.update(cx, |this, cx| {
                let Some(point) = this.selecting.held else {
                    return;
                };
                let past = this.past_edge(point);
                let step = past.abs().clamp(SLOWEST, FASTEST) * past.signum();
                this.reach(point);
                this.scroll(step, cx);
            });
            if scrolled.is_err() {
                return;
            }
        }
    }

    /// Hears the pointer wherever it goes while the button is held.
    pub(super) fn pointer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window: &mut Window, _: &mut App| {
                let moved = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |this, cx| this.drag(event, cx)).ok();
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        this.update(cx, |this, _| this.release()).ok();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}
