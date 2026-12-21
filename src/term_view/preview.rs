//! The image hover preview: a thumbnail of the hovered path when it names
//! an image (see `links::preview`).
//!
//! The hovered link (see `link_hover`) is followed after every pointer move
//! and lookup: a plain path that is previewable and inside the opener's
//! scope (`may_open`) is read and decoded on the background executor, and
//! shown once ready if the pointer is still on it. A failed read is not
//! tried again for [`FAILURE_MEMO`] (at most [`MAX_FAILURES`] remembered).
//! The thumbnail hides [`HIDE_GRACE`] after the link is no longer hovered,
//! and at once on a non-modifier key, a wheel scroll, the window going
//! inactive or the view being hidden; a dismissed thumbnail stays away
//! until the pointer moves more than [`MOVED_PX`].
//!
//! It is drawn from `TerminalView::render` as a deferred, window-anchored
//! element, so no pane clips it. It has no mouse handlers and no hitbox:
//! every pointer event still reaches the terminal under it.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    anchored, deferred, div, img, point, px, AnyElement, App, AsyncApp, Bounds, Context,
    FontWeight, ImageSource, Pixels, Point, RenderImage, Size, Task, WeakEntity, Window,
};
use kimbo_config::look::GEIST_MONO;

use super::TerminalView;
use crate::links::open::{LinkTarget, PathResolver};
use crate::links::preview::{decode, is_previewable, load, PreviewError};
use crate::links::resolve::may_open;
use crate::look::metrics::{
    LINE, PREVIEW_CAPTION_GAP, PREVIEW_CAPTION_LINE, PREVIEW_GAP, PREVIEW_MARGIN, PREVIEW_MAX_EDGE,
    PREVIEW_PAD, RADIUS_POPOVER, RADIUS_SM,
};
use crate::look::{text, ui, TokenKey};

/// How long a failed read is remembered.
pub(super) const FAILURE_MEMO: Duration = Duration::from_secs(5);
/// The most failed reads remembered.
pub(super) const MAX_FAILURES: usize = 64;
/// How long a thumbnail outlives its link's hover.
pub(super) const HIDE_GRACE: Duration = Duration::from_millis(150);
/// How far the pointer must move for a dismissed thumbnail to come back.
pub(super) const MOVED_PX: f32 = 2.0;

/// The caption's hint after the file name.
const HINT: &str = "⌘-click to open";
const CAPTION_SIZE: f32 = 11.0;

struct Shown {
    path: PathBuf,
    image: Arc<RenderImage>,
    /// The link's bounds (window coordinates) it was last placed against.
    anchor: Option<Bounds<Pixels>>,
}

/// What a view keeps for the image preview.
#[derive(Default)]
pub(crate) struct PreviewState {
    shown: Option<Shown>,
    /// The path being read and decoded, and the task applying the result.
    loading: Option<(PathBuf, Task<()>)>,
    hide: Option<Task<()>>,
    /// Failed reads and when, oldest first.
    failures: VecDeque<(PathBuf, Instant)>,
    /// The path dismissed and where the pointer was then.
    dismissed: Option<(PathBuf, Point<Pixels>)>,
    /// The pointer's last position over the window.
    pointer: Option<Point<Pixels>>,
    /// The last path a thumbnail was wanted for.
    last_wanted: Option<PathBuf>,
    /// The hovered path last checked and whether it may be previewed (the
    /// check canonicalises: once per hovered path, not per move).
    checked: Option<(PathBuf, bool)>,
    /// Reads started (test seam).
    loads: u64,
    /// The drawn image's bounds in the last render (test seam).
    image_bounds: Option<Bounds<Pixels>>,
    /// Images taken down so far: each was dropped from the atlas (test
    /// seam).
    dropped: u64,
}

impl PreviewState {
    fn busy(&self) -> bool {
        self.shown.is_some() || self.loading.is_some() || self.hide.is_some()
    }
}

impl TerminalView {
    /// The path whose thumbnail is shown, if any.
    pub fn preview(&self) -> Option<&Path> {
        self.preview.shown.as_ref().map(|s| s.path.as_path())
    }

    /// Image reads started by this view (test seam).
    pub fn preview_loads(&self) -> u64 {
        self.preview.loads
    }

    /// Thumbnails taken down and dropped from every window's atlas (test
    /// seam).
    pub fn preview_images_dropped(&self) -> u64 {
        self.preview.dropped
    }

    /// Where the thumbnail's image was drawn in the last render (window
    /// coordinates), if shown.
    pub fn preview_image_bounds(&self) -> Option<Bounds<Pixels>> {
        self.preview.shown.as_ref()?;
        self.preview.image_bounds
    }

    /// The pointer moved to `at`: a dismissal ends once it is more than
    /// [`MOVED_PX`] away from where it was.
    pub(crate) fn preview_pointer(&mut self, at: Point<Pixels>) {
        self.preview.pointer = Some(at);
        if let Some((_, from)) = &self.preview.dismissed {
            let dx = f32::from(at.x - from.x).abs();
            let dy = f32::from(at.y - from.y).abs();
            if dx > MOVED_PX || dy > MOVED_PX {
                self.preview.dismissed = None;
            }
        }
    }

    /// The hovered path, when it may be previewed.
    fn preview_wanted(&mut self, cx: &Context<Self>) -> Option<PathBuf> {
        let Some(LinkTarget::Path(path)) = self.hovered_link().map(|l| &l.target) else {
            return None;
        };
        let path = path.clone();
        let ok = match &self.preview.checked {
            Some((checked, ok)) if *checked == path => *ok,
            _ => {
                let home = cx.try_global::<PathResolver>().and_then(|r| r.home.clone());
                let ok = is_previewable(&path) && may_open(&path, home.as_deref());
                self.preview.checked = Some((path.clone(), ok));
                ok
            }
        };
        ok.then_some(path)
    }

    /// The path a thumbnail should show for now: the wanted one, unless it
    /// failed recently or was dismissed with the pointer still there.
    fn preview_target(&mut self, cx: &Context<Self>) -> Option<PathBuf> {
        let path = self.preview_wanted(cx)?;
        self.preview.last_wanted = Some(path.clone());
        let now = cx.background_executor().now();
        let failures = &mut self.preview.failures;
        failures.retain(|(_, at)| now.saturating_duration_since(*at) < FAILURE_MEMO);
        if failures.iter().any(|(p, _)| *p == path) {
            return None;
        }
        if self
            .preview
            .dismissed
            .as_ref()
            .is_some_and(|(p, _)| *p == path)
        {
            return None;
        }
        Some(path)
    }

    /// Brings the preview in line with the hovered link. Cheap when
    /// nothing is hovered and nothing is shown.
    pub(crate) fn preview_follow(&mut self, cx: &mut Context<Self>) {
        if !self.preview.busy()
            && !matches!(
                self.hovered_link().map(|l| &l.target),
                Some(LinkTarget::Path(_))
            )
        {
            return;
        }
        let want = self.preview_target(cx);
        let shown = self.preview.shown.as_ref().map(|s| s.path.clone());
        if want.is_some() && want == shown {
            self.preview.hide = None;
            let anchor = self.hovered_link_bounds();
            if let Some(s) = self.preview.shown.as_mut() {
                if anchor.is_some() && s.anchor != anchor {
                    s.anchor = anchor;
                    cx.notify();
                }
            }
            return;
        }
        if shown.is_some() && self.preview.hide.is_none() {
            let timer = cx.background_executor().timer(HIDE_GRACE);
            self.preview.hide = Some(cx.spawn(
                async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    timer.await;
                    this.update(cx, |view, cx| {
                        view.preview.hide = None;
                        let want = view.preview_target(cx);
                        let shown = view.preview.shown.as_ref().map(|s| s.path.clone());
                        if want.is_none() || want != shown {
                            view.preview_take_down(cx);
                            cx.notify();
                        }
                    })
                    .ok();
                },
            ));
        }
        let Some(path) = want else {
            return;
        };
        if self
            .preview
            .loading
            .as_ref()
            .is_some_and(|(p, _)| *p == path)
        {
            return;
        }
        self.preview.loads += 1;
        let renderer = cx.svg_renderer();
        let read = path.clone();
        let reading = cx.background_executor().spawn(async move {
            let image = load(&read)?;
            decode(&image, renderer)
        });
        let applied = path.clone();
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = reading.await;
            this.update(cx, |view, cx| view.preview_loaded(applied, result, cx))
                .ok();
        });
        self.preview.loading = Some((path, task));
    }

    fn preview_loaded(
        &mut self,
        path: PathBuf,
        result: Result<Arc<RenderImage>, PreviewError>,
        cx: &mut Context<Self>,
    ) {
        if self.preview.loading.as_ref().map(|(p, _)| p) != Some(&path) {
            return;
        }
        self.preview.loading = None;
        let image = match result {
            Ok(image) => image,
            Err(_) => {
                let failures = &mut self.preview.failures;
                if failures.len() >= MAX_FAILURES {
                    failures.pop_front();
                }
                failures.push_back((path, cx.background_executor().now()));
                return;
            }
        };
        if self.preview_target(cx).as_ref() != Some(&path) {
            return;
        }
        self.preview_take_down(cx);
        self.preview.shown = Some(Shown {
            path,
            image,
            anchor: self.hovered_link_bounds(),
        });
        cx.notify();
    }

    /// Hides the thumbnail now and keeps it away until the pointer moves
    /// (a key, a scroll, the window going inactive).
    pub(crate) fn preview_dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.preview.busy() {
            return;
        }
        let path = self
            .preview
            .shown
            .as_ref()
            .map(|s| s.path.clone())
            .or_else(|| self.preview.last_wanted.clone());
        if let Some(path) = path {
            let at = self.preview.pointer.unwrap_or_default();
            self.preview.dismissed = Some((path, at));
        }
        let had = self.preview.shown.is_some();
        self.preview_reset(cx);
        if had {
            cx.notify();
        }
    }

    /// Drops the thumbnail, its read and its hide timer (the view hidden).
    pub(crate) fn preview_reset(&mut self, cx: &mut App) {
        self.preview.loading = None;
        self.preview.hide = None;
        self.preview_take_down(cx);
    }

    /// Hides the thumbnail and drops its image from every window's atlas
    /// at once (a render may never come: the pane closing, its tab hidden).
    pub(crate) fn preview_take_down(&mut self, cx: &mut App) {
        if let Some(shown) = self.preview.shown.take() {
            cx.drop_image(shown.image, None);
            self.preview.dropped += 1;
        }
        self.preview.image_bounds = None;
    }

    /// The thumbnail's popover for this render, if shown.
    pub(crate) fn preview_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.preview.busy() {
            self.preview_follow(cx);
        }
        let shown = self.preview.shown.as_ref()?;
        let anchor = shown.anchor?;
        let image = shown.image.clone();
        let name = shown
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let source = image.size(0);
        let thumb = thumb_size(source.width.0 as f32, source.height.0 as f32);
        let shaped = |s: &str| {
            f32::from(text::shaped_width(
                window,
                s,
                GEIST_MONO,
                CAPTION_SIZE,
                FontWeight::NORMAL,
            ))
        };
        let caption = (shaped(&name) + PREVIEW_CAPTION_GAP + shaped(HINT)).min(PREVIEW_MAX_EDGE);
        let inner = f32::from(thumb.width).max(caption.ceil());
        let edge = PREVIEW_PAD + LINE;
        let size = gpui::size(
            px(inner + 2.0 * edge),
            thumb.height + px(2.0 * edge + PREVIEW_PAD + PREVIEW_CAPTION_LINE),
        );
        let origin = place(anchor, size, window.viewport_size());
        self.preview.image_bounds = Some(Bounds::new(
            point(origin.x + px(edge), origin.y + px(edge)),
            thumb,
        ));

        let look = crate::look::current(cx);
        let caption = text::mono_meta(div())
            .flex()
            .flex_row()
            .justify_between()
            .gap(px(PREVIEW_CAPTION_GAP))
            .max_w(px(PREVIEW_MAX_EDGE))
            .line_height(px(PREVIEW_CAPTION_LINE))
            .child(
                div()
                    .min_w_0()
                    .flex_shrink(1.0)
                    .truncate()
                    .text_color(look.color(TokenKey::Fg))
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(look.color(TokenKey::Fg3))
                    .child(HINT),
            );
        let picture = div()
            .w(thumb.width)
            .h(thumb.height)
            .flex_none()
            .rounded(px(RADIUS_SM))
            .bg(look.color(TokenKey::Bg))
            .child(
                img(ImageSource::Render(image))
                    .w(thumb.width)
                    .h(thumb.height)
                    .rounded(px(RADIUS_SM)),
            );
        let popover = ui::floating_layer(look, div())
            .w(size.width)
            .h(size.height)
            .flex()
            .flex_col()
            .items_start()
            .gap(px(PREVIEW_PAD))
            .p(px(PREVIEW_PAD))
            .rounded(px(RADIUS_POPOVER))
            .bg(look.color(TokenKey::Surface))
            .child(picture)
            .child(caption);
        Some(deferred(anchored().position(origin).child(popover)).into_any_element())
    }
}

/// The thumbnail's size for an image of `w` x `h` pixels: its longest edge
/// at most [`PREVIEW_MAX_EDGE`], never enlarged.
fn thumb_size(w: f32, h: f32) -> Size<Pixels> {
    let longest = w.max(h).max(1.0);
    let scale = (PREVIEW_MAX_EDGE / longest).min(1.0);
    gpui::size(px((w * scale).round()), px((h * scale).round()))
}

/// Where a preview of `size` goes for the link at `link` in a window of
/// `window`: centred over the link, [`PREVIEW_GAP`] above it, or below it
/// when there is no room above, kept [`PREVIEW_MARGIN`] inside the window.
fn place(link: Bounds<Pixels>, size: Size<Pixels>, window: Size<Pixels>) -> Point<Pixels> {
    let (w, h) = (f32::from(size.width), f32::from(size.height));
    let (ww, wh) = (f32::from(window.width), f32::from(window.height));
    let centre = f32::from(link.origin.x) + f32::from(link.size.width) / 2.0;
    let left = (centre - w / 2.0).min(ww - w - PREVIEW_MARGIN);
    let top_of_link = f32::from(link.origin.y);
    let bottom_of_link = top_of_link + f32::from(link.size.height);
    let above = top_of_link - PREVIEW_GAP - h;
    let top = if above >= PREVIEW_MARGIN {
        above
    } else {
        (bottom_of_link + PREVIEW_GAP).min(wh - h - PREVIEW_MARGIN)
    };
    point(px(left.max(PREVIEW_MARGIN)), px(top.max(PREVIEW_MARGIN)))
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    use gpui::size;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn place_above_else_below_inside_the_window() {
        let image = size(px(200.0), px(150.0));
        let window = size(px(800.0), px(600.0));
        assert_eq!(
            place(bounds(100.0, 300.0, 80.0, 20.0), image, window),
            point(px(40.0), px(138.0))
        );
        assert_eq!(
            place(bounds(100.0, 40.0, 80.0, 20.0), image, window).y,
            px(72.0)
        );
        assert_eq!(
            place(bounds(760.0, 300.0, 80.0, 20.0), image, window).x,
            px(800.0 - 200.0 - 8.0)
        );
        assert_eq!(
            place(bounds(0.0, 300.0, 80.0, 20.0), image, window).x,
            px(8.0)
        );
    }

    #[test]
    fn thumbnails_shrink_to_the_longest_edge_only() {
        assert_eq!(thumb_size(720.0, 360.0), size(px(360.0), px(180.0)));
        assert_eq!(thumb_size(100.0, 900.0), size(px(40.0), px(360.0)));
        assert_eq!(thumb_size(4.0, 4.0), size(px(4.0), px(4.0)));
    }
}
