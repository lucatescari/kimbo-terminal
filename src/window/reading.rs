//! The reader beside the panes of the tab in front.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    deferred, div, px, AnyElement, Context, CursorStyle, DragMoveEvent, Entity, MouseButton, Window,
};
use kimbo_core::reading::{share_at, width, Stop};
use kimbo_core::showing::{decide, Act, Refusal};

use crate::look::metrics::{PANE_DIVIDER, PANE_DIVIDER_HIT};
use crate::look::{Look, TokenKey};
use crate::panes::render::FocusRing;
use crate::panes::PaneId;
use crate::reader::{ReaderEvent, ReaderView};
use crate::tabs::OpenedBy;
use crate::ui::Probe;
use crate::KimboWindow;

/// The reader's edge being dragged; nothing is drawn under the pointer.
struct DraggedEdge;

impl Render for DraggedEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl KimboWindow {
    /// The reader of the tab in front.
    pub fn reader(&self) -> Option<&Entity<ReaderView>> {
        self.tabs.reader()
    }

    /// Shows `path` beside pane `pane` and gives it the keys.
    pub(super) fn read_document(
        &mut self,
        pane: PaneId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.tab_of_pane(pane) else {
            return;
        };
        self.put_document(ix, path, OpenedBy::User, window, cx);
        if ix == self.tabs.active() && !self.dialog_open() {
            self.tabs.focus_reader(window, cx);
        }
    }

    /// Shows `path` beside pane `pane` for a program: the keys, the tab in
    /// front and what the user reads stay as they are.
    pub(super) fn show_document(
        &mut self,
        pane: PaneId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Refusal> {
        let ix = self.tabs.tab_of_pane(pane).ok_or(Refusal::NoPane)?;
        let total = f32::from(window.viewport_size().width);
        let act = self
            .tabs
            .with_open_file(ix, cx, |open| decide(open, &path, total))?;
        if act == Act::Show {
            self.put_document(ix, path, OpenedBy::Program, window, cx);
        }
        Ok(())
    }

    fn put_document(
        &mut self,
        ix: usize,
        path: PathBuf,
        by: OpenedBy,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        self.tabs.read(
            ix,
            path,
            by,
            move |_, view: &Entity<ReaderView>, event, cx| {
                if *event != ReaderEvent::Close {
                    return;
                }
                let (this, view) = (cx.weak_entity(), view.clone());
                cx.defer(move |cx| {
                    handle
                        .update(cx, |_, window, cx| {
                            this.update(cx, |this, cx| this.close_reader(&view, window, cx))
                                .ok();
                        })
                        .ok();
                });
            },
            cx,
        );
    }

    fn close_reader(
        &mut self,
        view: &Entity<ReaderView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_keys = view.read(cx).has_keys(window, cx);
        self.tabs.close_reader(view, cx);
        if had_keys {
            self.focus_front(window, cx);
        }
        cx.notify();
    }

    /// `panes` with the reader at their right, or over them in a narrow
    /// window.
    pub(super) fn beside_reader(
        &self,
        panes: AnyElement,
        ring: FocusRing,
        look: &Look,
        root: &Entity<Self>,
        window: &Window,
    ) -> AnyElement {
        let Some(reader) = self.tabs.reader().cloned() else {
            return panes;
        };
        let pressed = root.clone();
        let reader = div()
            .relative()
            .size_full()
            // Terminals may lie under it. Not in the reader itself: this
            // element would lie under it then, and hear no press.
            .occlude()
            // As in a pane: a press anywhere in it gives it the keys first.
            .capture_any_mouse_down(move |_, window, cx| {
                pressed.update(cx, |this, cx| {
                    if !this.dialog_open() {
                        this.tabs.focus_reader(window, cx);
                    }
                });
            })
            .child(reader)
            .children(ring.over(Stop::Reader, "reader-ring".into(), look));
        let total = f32::from(window.viewport_size().width);
        let row = div().relative().flex_1().min_h_0().flex().child(panes);
        let Some(width) = width(total, self.reader_share) else {
            return row
                .child(div().absolute().top_0().left_0().size_full().child(reader))
                .into_any_element();
        };
        let moved = root.clone();
        row.on_drag_move::<DraggedEdge>(move |event: &DragMoveEvent<DraggedEdge>, _, cx| {
            let x = f32::from(event.event.position.x - event.bounds.left());
            let total = f32::from(event.bounds.size.width);
            moved.update(cx, |this, cx| {
                this.reader_share = share_at(total, x);
                cx.notify();
            });
        })
        .child(edge(look, self.dialog_open()))
        .child(
            div()
                .flex_none()
                .w(px(width - PANE_DIVIDER))
                .h_full()
                .child(reader),
        )
        .into_any_element()
    }
}

/// The line between the panes and the reader, which a wider area around it
/// drags. Under a dialog (`covered`) only the line is drawn.
fn edge(look: &Look, covered: bool) -> AnyElement {
    let accent = look.color(TokenKey::Accent);
    let line = div()
        .relative()
        .flex_none()
        .w(px(PANE_DIVIDER))
        .h_full()
        .bg(look.color(TokenKey::Bg))
        .child(div().absolute().inset_0().bg(look.color(TokenKey::Border)));
    if covered {
        return line.into_any_element();
    }
    let inset = (PANE_DIVIDER_HIT - PANE_DIVIDER) / 2.0;
    let grab = div()
        .id("reader-edge")
        .debug_selector(|| "reader-edge".into())
        .probe("reader-edge")
        .group("reader-edge")
        .role(gpui::Role::Splitter)
        .aria_label("Reader edge")
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(-inset))
        .w(px(PANE_DIVIDER_HIT))
        .occlude()
        .cursor(CursorStyle::ResizeLeftRight)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_drag(DraggedEdge, |_, _, _, cx| cx.new(|_| DraggedEdge))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(inset))
                .w(px(PANE_DIVIDER))
                .group_hover("reader-edge", move |s| s.bg(accent)),
        );
    line.child(deferred(grab)).into_any_element()
}
