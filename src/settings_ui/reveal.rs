//! Going to a place on a page: it scrolls into view, is marked for a
//! moment, and its control gets the keys.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    canvas, div, point, px, Animation, AnimationExt, AnyElement, Context, ElementId, SharedString,
    Task, Window,
};

use super::index::{Entry, Place};
use super::SettingsView;
use crate::look::metrics::RADIUS_ROW_TIGHT;
use crate::look::{self, TokenKey};
use crate::ui::{motion, Probe};

/// How long a place stays marked.
const MARK_FOR: Duration = Duration::from_millis(2000);
/// The part of that time in which the mark fades out.
const FADE: f32 = 0.4;
/// How far the mark reaches past the text on both sides.
const MARK_OUT: f32 = 10.0;
/// The room above a place that was scrolled to.
const ROOM_ABOVE: f32 = 56.0;

pub(super) struct Mark {
    place: Place,
    /// The label of the control that gets the keys, if there is one.
    control: SharedString,
    /// Counts the marks, so each one fades from its start.
    serial: usize,
    /// It was in view once: the page is the user's to scroll again.
    reached: Rc<Cell<bool>>,
    _ends: Task<()>,
}

impl SettingsView {
    /// Shows the page of `entry` and marks where on it that is.
    pub(super) fn go_to(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if entry.page != self.page || entry.place == Place::Top {
            self.set_page(entry.page, window, cx);
        }
        if entry.place == Place::Top {
            return;
        }
        let ends = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MARK_FOR).await;
            this.update(cx, |this, cx| {
                this.mark = None;
                cx.notify();
            })
            .ok();
        });
        self.marks += 1;
        self.mark = Some(Mark {
            place: entry.place,
            control: entry.title.clone(),
            serial: self.marks,
            reached: Rc::default(),
            _ends: ends,
        });
        cx.notify();
    }

    /// `el`, which is what is at `place`, with the mark under it while it
    /// has one.
    pub(super) fn marked(
        &self,
        place: Place,
        el: impl IntoElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(mark) = self.mark.as_ref().filter(|mark| mark.place == place) else {
            return el.into_any_element();
        };
        let wash = div()
            .debug_selector(|| "settings-mark".into())
            .probe("settings-mark")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-MARK_OUT))
            .right(px(-MARK_OUT))
            .rounded(px(RADIUS_ROW_TIGHT))
            .bg(look::current(cx).color(TokenKey::Hover));
        let wash = if motion::reduced(cx) {
            wash.into_any_element()
        } else {
            let id = ElementId::NamedInteger("settings-mark".into(), mark.serial as u64);
            wash.with_animation(id, Animation::new(MARK_FOR), |wash, t| {
                wash.opacity(((1.0 - t) / FADE).min(1.0))
            })
            .into_any_element()
        };
        div()
            .relative()
            .child(wash)
            .child(self.scroll_here(mark, cx))
            .child(el)
            .into_any_element()
    }

    /// Its control gets the keys, unless it is disabled: nothing on
    /// screen takes them then, which would close the dialog.
    fn reached(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mark = self.mark.as_ref();
        let control = mark.and_then(|mark| self.control_focus(&mark.control, cx));
        if let Some(control) = control.filter(|control| self.focus.contains(control, window)) {
            window.focus(&control, cx);
        }
        cx.notify();
    }

    /// Scrolls the page to the element this is put in, once.
    fn scroll_here(&self, mark: &Mark, cx: &Context<Self>) -> impl IntoElement {
        let reached = mark.reached.clone();
        let scroll = self.content_scroll.clone();
        let this = cx.weak_entity();
        canvas(
            move |bounds, window, cx| {
                if reached.replace(true) {
                    return;
                }
                let page = scroll.bounds();
                if bounds.top() < page.top() || bounds.bottom() > page.bottom() {
                    let up = bounds.top() - page.top() - px(ROOM_ABOVE);
                    scroll.set_offset(point(px(0.0), (scroll.offset().y - up).min(px(0.0))));
                }
                window.defer(cx, move |window, cx| {
                    this.update(cx, |this, cx| this.reached(window, cx)).ok();
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}
