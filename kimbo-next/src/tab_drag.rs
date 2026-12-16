//! Dragging a tab to reorder it, and scrolling a tab row whose tabs do
//! not fit (the overflow arrows, the wheel, the active tab kept in view).
//!
//! A primary press on a tab only notes it ([`TabStrip::press`]). The
//! window's capture-phase listeners then own the pointer until the
//! release, wherever it goes, so no terminal sees the motion or the
//! release of a tab drag (gpui's `on_drop` needs hover, which a drag over
//! a terminal would not give). Past [`DRAG_THRESHOLD`] the press becomes
//! a drag: the tab follows the pointer and the others slide to show
//! where it lands. The release moves it ([`crate::Tabs::move_tab`]); a
//! release before the threshold is a click and activates the tab. Escape
//! cancels a drag (its release then does nothing). The drag names its tab
//! by [`TabId`], so a frame drawn mid-drag (a new tab, a title change)
//! keeps it.
//!
//! The strip is a horizontal scroll container ([`ScrollHandle`]): gpui
//! scrolls it with a horizontal wheel or trackpad, and with a vertical
//! wheel too since it only scrolls sideways.

use std::time::{Duration, Instant};

use gpui::{point, px, App, ScrollHandle, Task};

use crate::chrome::tab_motion::{
    keep_in_view, strip_layout, Ease, StripLayout, TabMotion, Tween, TAB_FADE,
};
use crate::look::metrics::{TAB_GAP, TAB_ROW_HEIGHT};
use crate::tabs::{TabId, Tabs};

/// How far (px) the pointer moves from the press before it is a drag.
pub const DRAG_THRESHOLD: f32 = 5.0;
/// Width (px) of the zone at each end of the strip where a drag scrolls.
pub const AUTO_SCROLL_ZONE: f32 = 40.0;
/// Auto-scroll speed (px per frame) at the strip's edge.
pub const AUTO_SCROLL_MAX_SPEED: f32 = 8.0;
/// How long an overflow arrow's scroll takes (instant with reduce motion).
pub const ARROW_SCROLL_DURATION: Duration = Duration::from_millis(150);
/// Size (px) of an overflow arrow button.
pub const ARROW_BUTTON: f32 = 30.0;

/// Whether to skip animations. `false` until the settings set it.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReduceMotion(pub bool);

impl gpui::Global for ReduceMotion {}

/// Whether animations are off ([`ReduceMotion`]).
pub fn reduce_motion(cx: &App) -> bool {
    cx.try_global::<ReduceMotion>().is_some_and(|r| r.0)
}

/// Where a dragged tab lands: its index once the others are counted, as
/// the number of other tabs whose centre is left of `pointer_x` (the
/// dragged tab's own centre). `tab_centres` are the tabs' centres in their
/// current order, `dragged` the index of the tab being dragged.
pub fn drop_index(tab_centres: &[f32], pointer_x: f32, dragged: usize) -> usize {
    tab_centres
        .iter()
        .enumerate()
        .filter(|&(ix, &c)| ix != dragged && c < pointer_x)
        .count()
}

/// The auto-scroll speed (px per frame) for a drag at `pointer_x` over a
/// strip from `strip_left` to `strip_right`: 0 outside the end zones,
/// growing linearly to [`AUTO_SCROLL_MAX_SPEED`] at the edge (and past
/// it). Negative scrolls left, positive right.
pub fn auto_scroll_speed(pointer_x: f32, strip_left: f32, strip_right: f32) -> f32 {
    let into = |depth: f32| (depth / AUTO_SCROLL_ZONE).clamp(0.0, 1.0) * AUTO_SCROLL_MAX_SPEED;
    let right = into(pointer_x - (strip_right - AUTO_SCROLL_ZONE));
    let left = into((strip_left + AUTO_SCROLL_ZONE) - pointer_x);
    if right > 0.0 {
        right
    } else {
        -left
    }
}

/// The left edges of tabs `widths` wide laid out in a row, from 0.
fn lefts(widths: &[f32]) -> Vec<f32> {
    let mut x = 0.0;
    widths
        .iter()
        .map(|w| {
            let left = x;
            x += w + TAB_GAP;
            left
        })
        .collect()
}

/// How far each tab moves while tab `from` is dragged to `to`: the tabs
/// between slide over by the dragged tab's width and a gap.
fn shifts(widths: &[f32], from: usize, to: usize) -> Vec<f32> {
    let step = widths.get(from).copied().unwrap_or(0.0) + TAB_GAP;
    (0..widths.len())
        .map(|ix| {
            if from < to && ix > from && ix <= to {
                -step
            } else if to < from && ix >= to && ix < from {
                step
            } else {
                0.0
            }
        })
        .collect()
}

/// A primary press on a tab, a drag once it moved far enough.
#[derive(Clone, Copy, Debug)]
struct TabDrag {
    id: TabId,
    press_x: f32,
    pointer_x: f32,
    /// How far the strip was scrolled at the press.
    scrolled_at_press: f32,
    /// Moved past [`DRAG_THRESHOLD`].
    started: bool,
    /// Escape was pressed: the rest of the gesture does nothing.
    cancelled: bool,
}

/// What a release of a tab press does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// No drag: the press was a click on tab `ix`.
    Click(usize),
    /// Tab `from` was dragged to `to`.
    Move { from: usize, to: usize },
    /// Cancelled, dropped where it was, or its tab closed meanwhile.
    Nothing,
}

/// What the tab row draws while a tab is dragged.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    /// The dragged tab's index.
    pub from: usize,
    /// How far each tab is drawn from its place (the dragged tab follows
    /// the pointer, the others slide).
    pub shifts: Vec<f32>,
}

/// The tab row's scroll and drag state, kept by the window.
pub struct TabStrip {
    scroll: ScrollHandle,
    /// The arrows show (this frame's [`StripLayout`]).
    overflow: bool,
    drag: Option<TabDrag>,
    /// The strip's room, its number of tabs and the tab in front when
    /// last drawn: a change keeps the tab in front in view.
    shown: Option<(f32, usize, TabId)>,
    /// The tab in front is held in view until the row is at rest or the
    /// user scrolls it.
    follow: bool,
    /// The left and right arrows' opacity: each fades out at its end of
    /// the scroll (today's `updateScrollArrows`).
    arrows: [Tween; 2],
    /// Whether each arrow shows (its fade's target), as last drawn.
    arrow_shown: [bool; 2],
    anim: Option<Task<()>>,
    auto_scroll: Option<Task<()>>,
    /// The auto-scroll task is still looping.
    auto_running: bool,
    /// The tabs' widths and motion ([`crate::chrome::tab_motion`]).
    motion: TabMotion,
}

impl Default for TabStrip {
    fn default() -> Self {
        Self::new()
    }
}

impl TabStrip {
    pub fn new() -> Self {
        TabStrip {
            scroll: ScrollHandle::new(),
            overflow: false,
            drag: None,
            shown: None,
            follow: false,
            arrows: [Tween::at(0.0, TAB_FADE, Ease::Standard); 2],
            arrow_shown: [false; 2],
            anim: None,
            auto_scroll: None,
            auto_running: false,
            motion: TabMotion::new(),
        }
    }

    /// The tabs' widths and motion.
    pub fn tab_motion(&self) -> &TabMotion {
        &self.motion
    }

    pub(crate) fn tab_motion_mut(&mut self) -> &mut TabMotion {
        &mut self.motion
    }

    pub(crate) fn scroll_handle(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// Whether the tabs do not fit (the arrows show).
    pub fn overflows(&self) -> bool {
        self.overflow
    }

    /// This frame's layout of `n` tabs in a strip with `room`: whether
    /// they overflow (with hysteresis on the last frame's answer) and how
    /// wide they are.
    pub(crate) fn lay_out(&mut self, room: f32, n: usize) -> StripLayout {
        let layout = strip_layout(room, n, self.overflow);
        self.overflow = layout.overflow;
        layout
    }

    /// Sets this frame's scroll position before the strip is laid out: at
    /// the start when the tabs fit; otherwise within the range of tabs
    /// `extent` wide seen through `layout.view`, and, after a resize, a
    /// tab opened or closed or another tab brought to the front, moved
    /// the least that shows the tab in front (`active`: its id and its
    /// left and right edge) whole, until the row is at rest (`running`)
    /// or the user scrolls.
    pub(crate) fn place(
        &mut self,
        room: f32,
        n: usize,
        layout: StripLayout,
        extent: f32,
        active: Option<(TabId, f32, f32)>,
        running: bool,
    ) {
        if let Some((id, _, _)) = active {
            if self.shown != Some((room, n, id)) {
                self.shown = Some((room, n, id));
                self.follow = true;
            }
        }
        let x = if layout.overflow {
            let span = active
                .filter(|_| self.follow && self.drag.is_none())
                .map(|(_, left, right)| (left, right));
            keep_in_view(self.scrolled(), extent, layout.view, span)
        } else {
            0.0
        };
        if (x - self.scrolled()).abs() >= 0.01 {
            self.anim = None;
            self.scroll.set_offset(point(px(-x), px(0.0)));
        }
        if !running {
            self.follow = false;
        }
    }

    /// How far (px) the strip is scrolled from its start.
    pub fn scrolled(&self) -> f32 {
        -f32::from(self.scroll.offset().x)
    }

    /// The most it can scroll (from the last frame).
    pub fn max_scroll(&self) -> f32 {
        f32::from(self.scroll.max_offset().x).max(0.0)
    }

    /// Scrolls to `x` (within the range). Returns whether it moved.
    pub(crate) fn set_scrolled(&self, x: f32) -> bool {
        let x = x.clamp(0.0, self.max_scroll());
        if (x - self.scrolled()).abs() < 0.01 {
            return false;
        }
        self.scroll.set_offset(point(px(-x), px(0.0)));
        true
    }

    /// The arrows' opacity in this frame (left, right) and whether a fade
    /// is still running, for a strip laid out as `layout` with tabs
    /// `extent` wide, scrolled as [`Self::place`] left it. Today's rule
    /// (`updateScrollArrows`): while the tabs overflow, the left arrow
    /// shows once the strip is scrolled from its start and the right one
    /// until it is within a pixel of its end. Each fades in or out in
    /// [`TAB_FADE`], at once without `animate`. Their room is kept while
    /// the tabs overflow, so no tab moves when one shows or hides.
    pub(crate) fn arrow_fades(
        &mut self,
        layout: StripLayout,
        extent: f32,
        now: Instant,
        animate: bool,
    ) -> ([f32; 2], bool) {
        let x = self.scrolled();
        let max = (extent - layout.view).max(0.0);
        let shown = [layout.overflow && x > 0.5, layout.overflow && x < max - 1.0];
        let mut running = false;
        let mut out = [0.0; 2];
        for k in 0..2 {
            self.arrows[k].retarget(if shown[k] { 1.0 } else { 0.0 }, now, animate);
            running |= self.arrows[k].running(now);
            out[k] = self.arrows[k].value(now);
        }
        self.arrow_shown = shown;
        (out, running)
    }

    /// Whether the right (`true`) or left overflow arrow shows, as last
    /// drawn (its fade may still run).
    pub fn arrow_shown(&self, right: bool) -> bool {
        self.arrow_shown[usize::from(right)]
    }

    /// A wheel or trackpad scroll over the strip: it wins over an arrow's
    /// eased scroll, which stops.
    pub(crate) fn wheel(&mut self) {
        self.anim = None;
        self.follow = false;
    }

    /// The strip's left and right edges on screen (last frame).
    fn edges(&self) -> (f32, f32) {
        let b = self.scroll.bounds();
        (f32::from(b.left()), f32::from(b.right()))
    }

    /// Whether `y` is within the tab row's height (the strip is centred
    /// in the row).
    fn in_row(&self, y: f32) -> bool {
        let mid = f32::from(self.scroll.bounds().center().y);
        (y - mid).abs() <= TAB_ROW_HEIGHT / 2.0
    }

    /// Whether `pos` is over the strip (last frame).
    pub(crate) fn contains(&self, pos: gpui::Point<gpui::Pixels>) -> bool {
        self.scroll.bounds().contains(&pos)
    }

    /// The tabs' widths in the last frame (a tab still shrinking out
    /// left out).
    fn widths(&self) -> Vec<f32> {
        let mut out = Vec::new();
        let mut ix = 0;
        while let Some(b) = self
            .motion
            .child_of(ix)
            .and_then(|child| self.scroll.bounds_for_item(child))
        {
            out.push(f32::from(b.size.width));
            ix += 1;
        }
        out
    }

    /// A primary press on tab `id` at `x`.
    pub(crate) fn press(&mut self, id: TabId, x: f32) {
        self.drag = Some(TabDrag {
            id,
            press_x: x,
            pointer_x: x,
            scrolled_at_press: self.scrolled(),
            started: false,
            cancelled: false,
        });
    }

    /// Whether a tab press is held (its motion and release are the
    /// strip's).
    pub fn pressed(&self) -> bool {
        self.drag.is_some()
    }

    /// Whether a tab is being dragged (past the threshold, not cancelled).
    pub fn dragging(&self) -> bool {
        self.drag.is_some_and(|d| d.started && !d.cancelled)
    }

    /// The pointer moved to `x` with the press held. Returns whether the
    /// row must be drawn again.
    pub(crate) fn motion(&mut self, x: f32) -> bool {
        let Some(drag) = self.drag.as_mut() else {
            return false;
        };
        if drag.cancelled {
            return false;
        }
        drag.pointer_x = x;
        if !drag.started && (x - drag.press_x).abs() >= DRAG_THRESHOLD {
            drag.started = true;
            self.anim = None;
        }
        drag.started
    }

    /// The auto-scroll speed for the drag now (0 without one).
    pub(crate) fn auto_scroll_speed(&self) -> f32 {
        match self.drag {
            Some(d) if d.started && !d.cancelled => {
                let (left, right) = self.edges();
                auto_scroll_speed(d.pointer_x, left, right)
            }
            _ => 0.0,
        }
    }

    pub(crate) fn set_auto_scroll(&mut self, task: Task<()>) {
        self.auto_scroll = Some(task);
        self.auto_running = true;
    }

    /// The auto-scroll task stopped (the pointer left the end zones, or
    /// the strip cannot scroll further).
    pub(crate) fn auto_scroll_stopped(&mut self) {
        self.auto_running = false;
    }

    /// Whether the auto-scroll loop is running.
    pub fn auto_scrolling(&self) -> bool {
        self.auto_running
    }

    fn stop_auto_scroll(&mut self) {
        self.auto_scroll = None;
        self.auto_running = false;
    }

    /// Escape: the drag ends where it started. The press stays held, so
    /// its release is still the strip's (and does nothing).
    pub(crate) fn cancel(&mut self) -> bool {
        match self.drag.as_mut() {
            Some(d) if !d.cancelled => {
                d.cancelled = true;
                self.stop_auto_scroll();
                true
            }
            _ => false,
        }
    }

    /// The press ended without a release (no button held any more).
    pub(crate) fn forget(&mut self) {
        self.drag = None;
        self.stop_auto_scroll();
    }

    /// The dragged tab's index and where it lands now.
    fn target(&self, tabs: &Tabs) -> Option<(usize, usize, f32)> {
        let d = self.drag.filter(|d| d.started && !d.cancelled)?;
        let from = tabs.index_of(d.id)?;
        let widths = self.widths();
        if widths.len() != tabs.len() {
            return None;
        }
        let lefts = lefts(&widths);
        let end = lefts.last().copied().unwrap_or(0.0) + widths.last().copied().unwrap_or(0.0);
        let moved = d.pointer_x - d.press_x + self.scrolled() - d.scrolled_at_press;
        let centres: Vec<f32> = lefts
            .iter()
            .zip(&widths)
            .map(|(l, w)| l + w / 2.0)
            .collect();
        let to = drop_index(&centres, centres[from] + moved, from);
        // It is drawn within the row of tabs.
        let dx = moved.clamp(-lefts[from], end - widths[from] - lefts[from]);
        Some((from, to, dx))
    }

    /// What the row draws while a tab is dragged (`None` otherwise).
    pub fn preview(&self, tabs: &Tabs) -> Option<Preview> {
        let (from, to, dx) = self.target(tabs)?;
        let mut shifts = shifts(&self.widths(), from, to);
        shifts[from] = dx;
        Some(Preview { from, shifts })
    }

    /// The press was released at height `y`: what it does. The press is
    /// over. A release with no drag is a click only within the row.
    pub(crate) fn release(&mut self, tabs: &Tabs, y: f32) -> Option<Release> {
        let target = self.target(tabs);
        let d = self.drag.take()?;
        self.stop_auto_scroll();
        if d.cancelled {
            return Some(Release::Nothing);
        }
        if !d.started {
            if !self.in_row(y) {
                return Some(Release::Nothing);
            }
            return Some(tabs.index_of(d.id).map_or(Release::Nothing, Release::Click));
        }
        Some(match target {
            Some((from, to, _)) if from != to => Release::Move { from, to },
            _ => Release::Nothing,
        })
    }

    /// Where an overflow arrow scrolls to: by one tab, the one at the edge
    /// it scrolls toward (the first tab cut at the right for `right`, the
    /// last tab cut at the left otherwise), within the scroll range.
    pub(crate) fn arrow_target(&self, right: bool) -> Option<f32> {
        let widths = self.widths();
        let lefts = lefts(&widths);
        let (left_edge, right_edge) = self.edges();
        let view = right_edge - left_edge;
        let at = self.scrolled();
        let step = if right {
            (0..widths.len()).find(|&ix| lefts[ix] + widths[ix] > at + view + 0.5)
        } else {
            (0..widths.len()).rev().find(|&ix| lefts[ix] < at - 0.5)
        }
        .map(|ix| widths[ix] + TAB_GAP)?;
        let to = if right { at + step } else { at - step };
        let to = to.clamp(0.0, self.max_scroll());
        (to != at).then_some(to)
    }

    pub(crate) fn set_anim(&mut self, task: Option<Task<()>>) {
        self.follow = false;
        self.anim = task;
    }
}

/// The scroll position `t` of the way (0 to 1) from `from` to `to`, eased
/// out (fast, then settling).
pub(crate) fn ease_scroll(from: f32, to: f32, start: Instant, now: Instant) -> (f32, bool) {
    let t =
        now.saturating_duration_since(start).as_secs_f32() / ARROW_SCROLL_DURATION.as_secs_f32();
    if t >= 1.0 {
        return (to, true);
    }
    let eased = 1.0 - (1.0 - t).powi(3);
    (from + (to - from) * eased, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_index_and_speed() {
        let centres = [50.0, 150.0, 250.0];
        assert_eq!(drop_index(&centres, 260.0, 0), 2);
        assert_eq!(drop_index(&centres, 160.0, 0), 1);
        assert_eq!(drop_index(&centres, 40.0, 2), 0);
        assert_eq!(drop_index(&centres, 140.0, 2), 1);
        assert_eq!(drop_index(&centres, 150.0, 1), 1);

        let (l, r) = (100.0, 600.0);
        assert_eq!(auto_scroll_speed(600.0, l, r), 8.0);
        assert_eq!(auto_scroll_speed(580.0, l, r), 4.0);
        assert_eq!(auto_scroll_speed(650.0, l, r), 8.0);
        assert_eq!(auto_scroll_speed(400.0, l, r), 0.0);
        assert_eq!(auto_scroll_speed(560.0, l, r), 0.0);
        assert_eq!(auto_scroll_speed(100.0, l, r), -8.0);
        assert_eq!(auto_scroll_speed(120.0, l, r), -4.0);
    }

    #[test]
    fn others_slide_by_the_dragged_width() {
        let widths = [100.0, 80.0, 60.0];
        let g = TAB_GAP;
        assert_eq!(shifts(&widths, 0, 2), vec![0.0, -(100.0 + g), -(100.0 + g)]);
        assert_eq!(shifts(&widths, 2, 0), vec![60.0 + g, 60.0 + g, 0.0]);
        assert_eq!(shifts(&widths, 1, 1), vec![0.0, 0.0, 0.0]);
        assert_eq!(lefts(&widths), vec![0.0, 100.0 + g, 180.0 + 2.0 * g]);
    }

    #[test]
    fn arrow_scroll_eases_to_the_end() {
        let start = Instant::now();
        let (x, done) = ease_scroll(0.0, 100.0, start, start);
        assert_eq!((x, done), (0.0, false));
        let (x, done) = ease_scroll(0.0, 100.0, start, start + Duration::from_millis(75));
        assert!(x > 50.0 && x < 100.0 && !done, "{x}");
        assert_eq!(
            ease_scroll(0.0, 100.0, start, start + ARROW_SCROLL_DURATION),
            (100.0, true)
        );
    }
}
