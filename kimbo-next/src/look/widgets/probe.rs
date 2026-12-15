//! Test seam: where an element was laid out, by window and name.
//!
//! gpui keeps the bounds of `debug_selector` elements only for its test
//! platform's `VisualTestContext`; the Metal pixel tests run on
//! `HeadlessAppContext`, which cannot read them. They read them here.
//!
//! Off unless a test calls [`enable`]: [`Probe::probe`] then gives the
//! element an empty, absolutely positioned canvas over its box that
//! records the box at prepaint. Off, `probe` returns the element as it
//! was, so the app draws nothing extra.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{canvas, px, Bounds, ParentElement, Pixels, ScrollHandle, WindowId};

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static SEEN: RefCell<HashMap<(WindowId, String), Bounds<Pixels>>> =
        RefCell::new(HashMap::new());
}

/// Turns probing on for this thread (the UI thread of a test app).
pub fn enable() {
    ON.with(|on| on.set(true));
}

/// Probing is on.
pub fn enabled() -> bool {
    ON.with(|on| on.get())
}

/// Forgets every recorded box, so an element that is no longer drawn has
/// none after the next frame.
pub fn clear() {
    SEEN.with(|seen| seen.borrow_mut().clear());
}

/// The box `name` had in `window` when last laid out.
pub fn bounds(window: WindowId, name: &str) -> Option<Bounds<Pixels>> {
    SEEN.with(|seen| seen.borrow().get(&(window, name.to_string())).copied())
}

/// Records an element's box under a name (see the module doc).
pub trait Probe: ParentElement + Sized {
    /// Records this element's box as `name`.
    fn probe(self, name: impl Into<String>) -> Self {
        self.probe_bordered(name, 0.0)
    }

    /// As [`Probe::probe`] for an element with a `border` px border: an
    /// absolute child is placed inside the border, so the canvas reaches
    /// out over it to measure the whole box.
    fn probe_bordered(self, name: impl Into<String>, border: f32) -> Self {
        self.probe_with(name, border, None)
    }

    /// As [`Probe::probe`] for an element that scrolls with `scroll`: its
    /// children, the canvas too, move with the scroll, so the scroll is
    /// taken back out.
    fn probe_scrolling(self, name: impl Into<String>, scroll: &ScrollHandle) -> Self {
        self.probe_with(name, 0.0, Some(scroll.clone()))
    }

    #[doc(hidden)]
    fn probe_with(
        self,
        name: impl Into<String>,
        border: f32,
        scroll: Option<ScrollHandle>,
    ) -> Self {
        if !enabled() {
            return self;
        }
        let name = name.into();
        self.child(
            canvas(
                move |mut bounds, window, _| {
                    if let Some(scroll) = &scroll {
                        bounds.origin -= scroll.offset();
                    }
                    let key = (window.window_handle().window_id(), name);
                    SEEN.with(|seen| seen.borrow_mut().insert(key, bounds));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top(px(-border))
            .left(px(-border))
            .right(px(-border))
            .bottom(px(-border)),
        )
    }
}

impl<E: ParentElement + Sized> Probe for E {}
