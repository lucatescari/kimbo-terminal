//! The tab row's layout and motion. Every tab is as wide as the others
//! ([`tab_width`]): its name, the program's title, the dot and the close
//! button never change its width, so a title that changes (a cwd, a
//! program's OSC title), a dot that comes or goes, hover and the tab in
//! front never move a neighbour.
//!
//! What does change the row moves, with today's timings (`src-ui`'s tab
//! bar): a tab that opens grows in from nothing and one that closes
//! shrinks out (its neighbours slide), the tabs between slide aside while
//! one is dragged and the dropped tab settles into its place, all in
//! [`TAB_SLIDE`] eased out (today's `.drag-shifting`: `transform 150ms
//! ease-out`). The pill's fill, the name's colour, the ring of the tab in
//! front and the close button fade in [`TAB_FADE`] with CSS `ease`
//! (today's `.tab` and `.tab-close`: `transition: background 0.12s, color
//! 0.12s` and `opacity 0.12s`).
//!
//! With reduced motion, in a window that is not in front or not shown, and
//! in a window's first frame, every change is instant (ruling P6C-2:
//! motion only where it is seen). Time comes from gpui's executor clock,
//! which tests advance.

use std::time::{Duration, Instant};

use crate::look::metrics::{
    NEW_TAB_BUTTON, RUN_PILL_WIDTH, TAB_GAP, TAB_MAX_WIDTH, TAB_MIN_WIDTH, TAB_ROW_PAD_X,
};
use crate::tab_drag::ARROW_BUTTON;
use crate::tabs::TabId;

/// How long a tab takes to grow in, shrink out, slide aside or settle.
pub const TAB_SLIDE: Duration = Duration::from_millis(150);
/// How long the pill's fill, the name's colour and the close button fade.
pub const TAB_FADE: Duration = Duration::from_millis(120);

/// The room the tab strip has in a window `viewport_width` wide: the row
/// less its padding, the new tab button, the command pill and the three
/// gaps between the row's four parts.
pub fn strip_room(viewport_width: f32) -> f32 {
    viewport_width - 2.0 * TAB_ROW_PAD_X - NEW_TAB_BUTTON - RUN_PILL_WIDTH - 3.0 * TAB_GAP
}

/// The width of each of `n` tabs in `room`: they share it equally, from
/// [`TAB_MIN_WIDTH`] (the strip scrolls past that) to [`TAB_MAX_WIDTH`],
/// in whole pixels so the row of them ends on a pixel.
pub fn tab_width(room: f32, n: usize) -> f32 {
    if n == 0 {
        return TAB_MAX_WIDTH;
    }
    let share = (room - TAB_GAP * (n - 1) as f32) / n as f32;
    share.floor().clamp(TAB_MIN_WIDTH, TAB_MAX_WIDTH)
}

/// How much wider than its tabs need the strip must get before tabs that
/// overflowed fit again and the arrows go: a window resized by a pixel or
/// two back and forth at the threshold does not make them flicker.
pub const ARROW_HYSTERESIS: f32 = 16.0;

/// The room the two overflow arrows take from the strip: each arrow and
/// the gap beside it.
pub const ARROWS_ROOM: f32 = 2.0 * (ARROW_BUTTON + TAB_GAP);

/// How the strip lays out `n` tabs in a frame: decided from the numbers
/// alone, never from a measured layout, so a frame never waits for the
/// last one to know whether its tabs fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripLayout {
    /// Every tab's width.
    pub tab_width: f32,
    /// The tabs do not fit at their least width: the strip scrolls and
    /// shows its arrows.
    pub overflow: bool,
    /// The width the tab list is seen through.
    pub view: f32,
}

/// The layout of `n` tabs in a strip with `room` (see [`strip_room`]);
/// `was_overflowing` is the last frame's answer, for the hysteresis
/// ([`ARROW_HYSTERESIS`]). Tabs shrink to [`TAB_MIN_WIDTH`] before the
/// strip scrolls.
pub fn strip_layout(room: f32, n: usize, was_overflowing: bool) -> StripLayout {
    let need = if n == 0 {
        0.0
    } else {
        n as f32 * TAB_MIN_WIDTH + (n - 1) as f32 * TAB_GAP
    };
    let slack = if was_overflowing {
        ARROW_HYSTERESIS
    } else {
        0.0
    };
    let overflow = n > 1 && need > room - slack;
    if overflow {
        StripLayout {
            tab_width: TAB_MIN_WIDTH,
            overflow,
            view: (room - ARROWS_ROOM).max(TAB_MIN_WIDTH),
        }
    } else {
        StripLayout {
            tab_width: tab_width(room, n),
            overflow,
            view: room,
        }
    }
}

/// Where a strip scrolled to `scrolled` should be, with tabs `extent`
/// wide seen through `view`: within its range, and, given the span of the
/// tab in front (`active`, left and right edge in the strip), moved the
/// least that shows that tab whole.
pub fn keep_in_view(scrolled: f32, extent: f32, view: f32, active: Option<(f32, f32)>) -> f32 {
    let max = (extent - view).max(0.0);
    let mut x = scrolled.clamp(0.0, max);
    if let Some((left, right)) = active {
        if right - left >= view || left < x {
            x = left;
        } else if right > x + view {
            x = right - view;
        }
    }
    x.clamp(0.0, max)
}

/// A CSS timing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ease {
    /// `ease-out`: `cubic-bezier(0, 0, 0.58, 1)`.
    Out,
    /// `ease`, the CSS default: `cubic-bezier(0.25, 0.1, 0.25, 1)`.
    Standard,
}

impl Ease {
    /// The eased progress at `t` (0 to 1) of the way.
    pub fn apply(self, t: f32) -> f32 {
        let (x1, y1, x2, y2) = match self {
            Ease::Out => (0.0, 0.0, 0.58, 1.0),
            Ease::Standard => (0.25, 0.1, 0.25, 1.0),
        };
        if t <= 0.0 {
            0.0
        } else if t >= 1.0 {
            1.0
        } else {
            cubic_bezier(x1, y1, x2, y2, t)
        }
    }
}

/// The y of a CSS cubic Bézier (from (0, 0) to (1, 1)) at `x`.
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let curve = |a: f32, b: f32, s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    // x grows with s for every CSS curve (x1, x2 in 0..1): bisect.
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        if curve(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    curve(y1, y2, (lo + hi) / 2.0)
}

/// A value on its way from one number to another, retargeted mid-way
/// without a jump.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Option<Instant>,
    duration: Duration,
    ease: Ease,
}

impl Tween {
    /// At rest at `value`.
    pub fn at(value: f32, duration: Duration, ease: Ease) -> Self {
        Tween {
            from: value,
            to: value,
            start: None,
            duration,
            ease,
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        match self.start {
            None => 1.0,
            Some(start) => {
                let elapsed = now.saturating_duration_since(start).as_secs_f32();
                (elapsed / self.duration.as_secs_f32()).clamp(0.0, 1.0)
            }
        }
    }

    pub fn value(&self, now: Instant) -> f32 {
        self.from + (self.to - self.from) * self.ease.apply(self.progress(now))
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn running(&self, now: Instant) -> bool {
        self.start.is_some() && self.progress(now) < 1.0
    }

    /// At rest at `value` now.
    pub fn snap(&mut self, value: f32) {
        self.from = value;
        self.to = value;
        self.start = None;
    }

    /// On its way to `to` from where it is now; at `to` at once without
    /// `animate`.
    pub fn retarget(&mut self, to: f32, now: Instant, animate: bool) {
        if !animate {
            self.snap(to);
        } else if to != self.to {
            self.from = self.value(now);
            self.to = to;
            self.start = Some(now);
        }
    }

    /// From `from` to `to`, starting now.
    fn restart(&mut self, from: f32, to: f32, now: Instant) {
        self.from = from;
        self.to = to;
        self.start = Some(now);
    }
}

/// One tab of the frame, as the row knows it.
#[derive(Clone, Debug)]
pub struct LiveTab {
    pub id: TabId,
    /// Its name, kept for its closing frames.
    pub label: String,
    pub active: bool,
    pub hovered: bool,
    /// Its close button shows.
    pub show_close: bool,
    /// How far a drag draws it from its place.
    pub shift: f32,
    /// It is the tab being dragged (it follows the pointer, no easing).
    pub dragged: bool,
    /// With "Fit tabs to their titles" on: the width its number, name,
    /// dot and close button need ([`fitted_width`]). The tab is never
    /// wider than that, nor wider than the others' shared width.
    pub fit: Option<f32>,
}

/// The width a tab needs for its number (`number` px wide), its name
/// (`label` px wide), the dot and the close button, with the tab's
/// padding and gaps, in whole pixels.
pub fn fitted_width(number: f32, label: f32) -> f32 {
    use crate::look::metrics::{
        ACTIVITY_DOT, TAB_ACTIVE_PAD_RIGHT, TAB_CLOSE, TAB_INDEX_GAP, TAB_PAD_LEFT,
    };
    (TAB_PAD_LEFT
        + number
        + TAB_INDEX_GAP
        + label
        + TAB_INDEX_GAP
        + ACTIVITY_DOT
        + TAB_INDEX_GAP
        + TAB_CLOSE
        + TAB_ACTIVE_PAD_RIGHT)
        .ceil()
}

/// A tab that closed, drawn while it shrinks out: what it showed last.
#[derive(Clone, Debug, PartialEq)]
pub struct Ghost {
    pub label: String,
    /// Its position number when it closed (1-based).
    pub number: usize,
    pub highlight: f32,
    pub active: f32,
    pub close: f32,
}

/// What the row draws for one tab in this frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// The live tab's index, `None` for a closing one.
    pub tab: Option<usize>,
    pub ghost: Option<Ghost>,
    /// Its left edge in the strip as laid out (drag shift left out).
    pub left: f32,
    /// Its footprint: the full width times how far it has grown in, from
    /// exactly 0 to `full_width` (no padding floor: the content is laid
    /// out at `full_width` inside and clipped).
    pub width: f32,
    /// The width its content is laid out at.
    pub full_width: f32,
    /// Its content's opacity (fill, ring, number, name, dot, close
    /// button), 0 to 1: a closing tab's content is gone by about 60 % of
    /// the slide, an opening tab's shows once it is about 40 % open.
    pub content: f32,
    /// Negative margins that take up the gap of a tab growing in or
    /// shrinking out, so the row does not jump by a gap at either end.
    pub margin_left: f32,
    pub margin_right: f32,
    /// How far it is drawn from its place in the row.
    pub shift: f32,
    /// The pill's fill (hover or in front), 0 to 1.
    pub highlight: f32,
    /// In front (the ring and the name's colour), 0 to 1.
    pub active: f32,
    /// The close button's opacity, 0 to 1.
    pub close: f32,
}

/// The row's frame: its tabs and how wide they are laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub slots: Vec<Slot>,
    /// From the first tab's left edge to the last one's right edge, as
    /// laid out (drag shifts left out).
    pub extent: f32,
    /// Something is still moving: draw another frame.
    pub running: bool,
}

#[derive(Clone, Debug)]
struct Item {
    id: TabId,
    label: String,
    number: usize,
    ghost: Option<Ghost>,
    presence: Tween,
    width: Tween,
    shift: Tween,
    highlight: Tween,
    active: Tween,
    close: Tween,
    /// Where it was drawn last frame (layout plus shift), in the strip.
    drawn_left: Option<f32>,
}

impl Item {
    fn slide(value: f32) -> Tween {
        Tween::at(value, TAB_SLIDE, Ease::Out)
    }

    fn fade(value: f32) -> Tween {
        Tween::at(value, TAB_FADE, Ease::Standard)
    }

    fn running(&self, now: Instant) -> bool {
        self.presence.running(now)
            || self.width.running(now)
            || self.shift.running(now)
            || self.highlight.running(now)
            || self.active.running(now)
            || self.close.running(now)
    }
}

fn on(b: bool) -> f32 {
    if b {
        1.0
    } else {
        0.0
    }
}

/// The row's motion state, kept by the window from frame to frame.
#[derive(Default)]
pub struct TabMotion {
    items: Vec<Item>,
    drawn: bool,
    /// The strip's room in the last frame: a different one is a resize.
    room: Option<f32>,
}

impl TabMotion {
    pub fn new() -> Self {
        Self::default()
    }

    /// The child index (in the strip) of live tab `ix` in the last frame.
    pub fn child_of(&self, ix: usize) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.ghost.is_none())
            .nth(ix)
            .map(|(child, _)| child)
    }

    /// Whether a tab is still shrinking out.
    pub fn closing(&self) -> bool {
        self.items.iter().any(|item| item.ghost.is_some())
    }

    /// The frame for the tabs `live` (in order), each `width` wide in a
    /// strip with `room`, at `now`; every change instant without
    /// `animate`. A width that changes with the room (the window was
    /// resized) is never animated: the tabs follow the window at once.
    pub fn frame(
        &mut self,
        live: &[LiveTab],
        width: f32,
        room: f32,
        now: Instant,
        animate: bool,
    ) -> Frame {
        let animate = animate && self.drawn;
        self.drawn = true;
        let resized = self.room.is_some_and(|r| (r - room).abs() > 0.01);
        self.room = Some(room);
        let old = std::mem::take(&mut self.items);
        let old_live: Vec<TabId> = old
            .iter()
            .filter(|item| item.ghost.is_none())
            .map(|item| item.id)
            .collect();

        // The live tabs, in their new order.
        let mut items: Vec<Item> = live
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let width = tab.fit.map_or(width, |fit| fit.min(width));
                let mut item = match old.iter().find(|item| item.id == tab.id) {
                    // A closing tab that comes back grows in again from
                    // where it got to.
                    Some(item) => Item {
                        ghost: None,
                        ..item.clone()
                    },
                    None => Item {
                        id: tab.id,
                        label: String::new(),
                        number: 0,
                        ghost: None,
                        // A new tab grows in; its colours are its own at
                        // once.
                        presence: Item::slide(0.0),
                        width: Item::slide(width),
                        shift: Item::slide(tab.shift),
                        highlight: Item::fade(on(tab.active || tab.hovered)),
                        active: Item::fade(on(tab.active)),
                        close: Item::fade(on(tab.show_close)),
                        drawn_left: None,
                    },
                };
                item.presence.retarget(1.0, now, animate);
                item.label = tab.label.clone();
                item.number = ix + 1;
                // Only a tab that opened or closed eases the others' width;
                // a resize moves them at once (and ends a running ease).
                item.width.retarget(width, now, animate && !resized);
                item.highlight
                    .retarget(on(tab.active || tab.hovered), now, animate);
                item.active.retarget(on(tab.active), now, animate);
                item.close.retarget(on(tab.show_close), now, animate);
                if tab.dragged {
                    item.shift.snap(tab.shift);
                } else {
                    item.shift.retarget(tab.shift, now, animate);
                }
                item
            })
            .collect();

        // The tabs that closed shrink out where they were.
        if animate {
            for (pos, item) in old.iter().enumerate() {
                if items.iter().any(|i| i.id == item.id) {
                    continue;
                }
                let mut ghost = item.clone();
                if ghost.ghost.is_none() {
                    ghost.ghost = Some(Ghost {
                        label: item.label.clone(),
                        number: item.number,
                        highlight: item.highlight.value(now),
                        active: item.active.value(now),
                        close: item.close.value(now),
                    });
                    ghost.shift.snap(item.shift.value(now));
                    ghost.width.snap(item.width.value(now));
                    ghost.presence.retarget(0.0, now, true);
                }
                if !ghost.presence.running(now) && ghost.presence.value(now) <= 0.0 {
                    continue;
                }
                let at = old[..pos]
                    .iter()
                    .rev()
                    .find_map(|before| items.iter().position(|i| i.id == before.id))
                    .map_or(0, |p| p + 1);
                items.insert(at, ghost);
            }
        }

        // Laid out with this frame's widths.
        let flow = layout(&items, now);

        // A tab moved (a drop, a move from the keyboard): every tab starts
        // from where it was drawn and slides to its new place.
        let kept: Vec<TabId> = old_live
            .iter()
            .copied()
            .filter(|id| live.iter().any(|t| t.id == *id))
            .collect();
        let now_order: Vec<TabId> = live
            .iter()
            .map(|t| t.id)
            .filter(|id| kept.contains(id))
            .collect();
        if kept != now_order {
            for (item, (left, _, _)) in items.iter_mut().zip(&flow) {
                let Some(tab) = live.iter().find(|t| t.id == item.id) else {
                    continue;
                };
                match item.drawn_left {
                    Some(was) if animate && !tab.dragged => {
                        item.shift.restart(was - left, tab.shift, now)
                    }
                    _ => item.shift.snap(tab.shift),
                }
            }
        }

        let mut running = false;
        let mut slots = Vec::with_capacity(items.len());
        for (item, (left, ml, mr)) in items.iter_mut().zip(&flow) {
            let shift = item.shift.value(now);
            item.drawn_left = Some(left + shift);
            running |= item.running(now);
            let (highlight, active, close) = match &item.ghost {
                Some(g) => (g.highlight, g.active, g.close),
                None => (
                    item.highlight.value(now),
                    item.active.value(now),
                    item.close.value(now),
                ),
            };
            slots.push(Slot {
                tab: if item.ghost.is_none() {
                    live.iter().position(|t| t.id == item.id)
                } else {
                    None
                },
                ghost: item.ghost.clone(),
                left: *left,
                width: item.width.value(now) * item.presence.value(now),
                full_width: item.width.value(now),
                content: content_opacity(item.presence.value(now), item.presence.target()),
                margin_left: *ml,
                margin_right: *mr,
                shift,
                highlight,
                active,
                close,
            });
        }
        let extent = match (flow.last(), slots.last()) {
            (Some((left, _, mr)), Some(slot)) => left + slot.width + mr,
            _ => 0.0,
        };
        self.items = items;
        Frame {
            slots,
            extent,
            running,
        }
    }
}

/// Where a closing tab's content is gone: `TAB_SLIDE`'s ease-out has
/// covered about 78 % of the way at 60 % of its time, so the presence
/// left then is about 0.22.
const CLOSING_CONTENT_GONE: f32 = 0.22;
/// Where an opening tab's content starts to show: 40 % open.
const OPENING_CONTENT_FROM: f32 = 0.4;

/// A tab's content opacity at `presence` on its way to `target` (1 open,
/// 0 closing).
fn content_opacity(presence: f32, target: f32) -> f32 {
    let from = if target < 0.5 {
        CLOSING_CONTENT_GONE
    } else {
        OPENING_CONTENT_FROM
    };
    if presence >= 1.0 {
        1.0
    } else {
        ((presence - from) / (1.0 - from)).clamp(0.0, 1.0)
    }
}

/// Each item's left edge in the strip (drag shifts left out) and its
/// margins: a tab partly grown in or shrunk out gives back that part of
/// its gap, the first tab on its right, the others on their left.
fn layout(items: &[Item], now: Instant) -> Vec<(f32, f32, f32)> {
    let mut x = 0.0;
    let n = items.len();
    items
        .iter()
        .enumerate()
        .map(|(k, item)| {
            let presence = item.presence.value(now);
            let width = item.width.value(now) * presence;
            let collapse = -(1.0 - presence) * TAB_GAP;
            let (ml, mr) = if k == 0 {
                (0.0, if n > 1 { collapse } else { 0.0 })
            } else {
                (collapse, 0.0)
            };
            if k > 0 {
                x += TAB_GAP + ml;
            }
            let left = x;
            x += width + mr;
            (left, ml, mr)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u64) -> Vec<TabId> {
        (0..n).map(TabId::test).collect()
    }

    fn live(ids: &[TabId], active: usize) -> Vec<LiveTab> {
        ids.iter()
            .enumerate()
            .map(|(ix, id)| LiveTab {
                id: *id,
                label: format!("tab {ix}"),
                active: ix == active,
                hovered: false,
                show_close: ix == active,
                shift: 0.0,
                dragged: false,
                fit: None,
            })
            .collect()
    }

    #[test]
    fn fitted_tabs_are_never_wider_than_the_shared_width() {
        let ids = ids(3);
        let mut tabs = live(&ids, 0);
        // A short name, a long one and none fitted.
        tabs[0].fit = Some(fitted_width(7.0, 20.0));
        tabs[1].fit = Some(fitted_width(7.0, 400.0));
        let mut motion = TabMotion::default();
        let f = motion.frame(&tabs, 180.0, 1000.0, Instant::now(), false);
        let short = fitted_width(7.0, 20.0);
        assert!(short < 180.0, "setup: the short tab fits in less");
        assert_eq!(widths(&f), vec![short, 180.0, 180.0]);
        // The name grows: the tab grows with it, up to the shared width.
        tabs[0].fit = Some(fitted_width(7.0, 60.0));
        let f = motion.frame(&tabs, 180.0, 1000.0, Instant::now(), false);
        assert_eq!(widths(&f)[0], fitted_width(7.0, 60.0));
    }

    #[test]
    fn fitted_width_holds_every_part() {
        // 12 + 7 + 8 + 50 + 8 + 6 + 8 + 18 + 8.
        assert_eq!(fitted_width(7.0, 50.0), 125.0);
        assert_eq!(fitted_width(7.0, 50.2), 126.0, "whole pixels, rounded up");
    }

    fn widths(f: &Frame) -> Vec<f32> {
        f.slots.iter().map(|s| s.width).collect()
    }

    /// Where each slot is drawn, from its width, margins and shift.
    fn lefts(f: &Frame) -> Vec<f32> {
        let mut x = 0.0;
        f.slots
            .iter()
            .enumerate()
            .map(|(k, s)| {
                if k > 0 {
                    x += TAB_GAP + s.margin_left;
                }
                let left = x + s.shift;
                x += s.width + s.margin_right;
                left
            })
            .collect()
    }

    const W: f32 = 180.0;
    const ROOM: f32 = 1000.0;

    #[test]
    fn widths_share_the_room_between_min_and_max() {
        assert_eq!(tab_width(2000.0, 1), TAB_MAX_WIDTH);
        assert_eq!(tab_width(2000.0, 0), TAB_MAX_WIDTH);
        assert_eq!(tab_width(500.0, 3), ((500.0 - 8.0) / 3.0_f32).floor());
        assert_eq!(tab_width(300.0, 10), TAB_MIN_WIDTH);
        // The row of them fits the room.
        for n in 1..12 {
            let w = tab_width(700.0, n);
            if w > TAB_MIN_WIDTH {
                assert!(w * n as f32 + TAB_GAP * (n - 1) as f32 <= 700.0);
            }
        }
        assert_eq!(strip_room(1280.0), 1280.0 - 16.0 - 30.0 - 260.0 - 12.0);
    }

    #[test]
    fn easing_matches_css() {
        for ease in [Ease::Out, Ease::Standard] {
            assert_eq!(ease.apply(0.0), 0.0);
            assert!((ease.apply(1.0) - 1.0).abs() < 1e-4);
            let mut last = 0.0;
            for i in 1..=20 {
                let v = ease.apply(i as f32 / 20.0);
                assert!(v >= last, "{ease:?} goes back at {i}");
                last = v;
            }
        }
        // Known points of the CSS curves.
        assert!((Ease::Out.apply(0.5) - 0.6847).abs() < 2e-3);
        assert!((Ease::Standard.apply(0.5) - 0.8024).abs() < 2e-3);
    }

    #[test]
    fn titles_hover_and_the_tab_in_front_change_no_width() {
        let t0 = Instant::now();
        let id = ids(3);
        let mut m = TabMotion::new();
        let first = m.frame(&live(&id, 0), W, ROOM, t0, true);
        let mut tabs = live(&id, 0);
        tabs[1].label = "a much longer title than before".into();
        tabs[1].hovered = true;
        tabs[1].show_close = true;
        let f = m.frame(&tabs, W, ROOM, t0 + Duration::from_millis(10), true);
        assert_eq!(widths(&f), widths(&first));
        assert_eq!(lefts(&f), lefts(&first));
        let f = m.frame(&live(&id, 2), W, ROOM, t0 + Duration::from_millis(20), true);
        assert_eq!(lefts(&f), lefts(&first));
        assert!(f.running, "the colours fade");
    }

    #[test]
    fn the_first_frame_and_no_animation_are_instant() {
        let t0 = Instant::now();
        let id = ids(3);
        let mut m = TabMotion::new();
        let f = m.frame(&live(&id, 0), W, ROOM, t0, true);
        assert_eq!(widths(&f), vec![W; 3]);
        assert!(!f.running);
        let f = m.frame(&live(&id[..2], 0), W, ROOM, t0, false);
        assert_eq!(widths(&f), vec![W; 2], "a close is instant");
        assert!(!f.running);
        let f = m.frame(&live(&id, 2), W, ROOM, t0, false);
        assert_eq!(widths(&f), vec![W; 3], "an open is instant");
        assert_eq!(f.slots[2].highlight, 1.0);
        assert_eq!(f.slots[0].highlight, 0.0);
    }

    #[test]
    fn a_new_tab_grows_in_and_its_neighbours_slide() {
        let t0 = Instant::now();
        let id = ids(3);
        let mut m = TabMotion::new();
        m.frame(&live(&[id[0], id[2]], 0), W, ROOM, t0, true);
        let f = m.frame(&live(&id, 1), W, ROOM, t0, true);
        assert_eq!(widths(&f), vec![W, 0.0, W]);
        assert_eq!(lefts(&f)[2], W + TAB_GAP, "no jump by a gap");
        assert_eq!(f.extent, 2.0 * W + TAB_GAP);
        assert_eq!(f.slots[1].highlight, 1.0, "its colours at once");
        let mid = m.frame(&live(&id, 1), W, ROOM, t0 + TAB_SLIDE / 2, true);
        let w = mid.slots[1].width;
        assert!(w > 0.0 && w < W, "half way: {w}");
        let third = lefts(&mid)[2];
        assert!(third > W + TAB_GAP && third < 2.0 * (W + TAB_GAP));
        let end = m.frame(&live(&id, 1), W, ROOM, t0 + TAB_SLIDE, true);
        assert_eq!(widths(&end), vec![W; 3]);
        assert_eq!(lefts(&end)[2], 2.0 * (W + TAB_GAP));
        assert!(!end.running);
    }

    #[test]
    fn a_closed_tab_shrinks_out_where_it_was() {
        let t0 = Instant::now();
        let id = ids(3);
        let mut m = TabMotion::new();
        m.frame(&live(&id, 1), W, ROOM, t0, true);
        let f = m.frame(&live(&[id[0], id[2]], 0), W, ROOM, t0, true);
        assert_eq!(f.slots.len(), 3);
        assert_eq!(f.slots[1].tab, None);
        assert_eq!(f.slots[2].tab, Some(1));
        let ghost = f.slots[1].ghost.clone().expect("a closing tab");
        assert_eq!(ghost.label, "tab 1");
        assert_eq!(ghost.number, 2);
        assert_eq!(ghost.active, 1.0);
        assert_eq!(lefts(&f)[2], 2.0 * (W + TAB_GAP), "it starts in place");
        assert_eq!(m.child_of(1), Some(2));
        let mid = m.frame(&live(&[id[0], id[2]], 0), W, ROOM, t0 + TAB_SLIDE / 2, true);
        let w = mid.slots[1].width;
        assert!(w > 0.0 && w < W, "half way: {w}");
        let end = m.frame(&live(&[id[0], id[2]], 0), W, ROOM, t0 + TAB_SLIDE, true);
        assert_eq!(end.slots.len(), 2, "gone once shrunk");
        assert_eq!(lefts(&end), vec![0.0, W + TAB_GAP]);
        assert_eq!(end.extent, 2.0 * W + TAB_GAP, "no gap left behind");
        assert_eq!(m.child_of(1), Some(1));
        assert!(!end.running);
    }

    #[test]
    fn closing_the_first_tab_gives_back_its_gap() {
        let t0 = Instant::now();
        let id = ids(2);
        let mut m = TabMotion::new();
        m.frame(&live(&id, 0), W, ROOM, t0, true);
        m.frame(&live(&id[1..], 0), W, ROOM, t0, true);
        let mid = m.frame(&live(&id[1..], 0), W, ROOM, t0 + TAB_SLIDE / 2, true);
        assert_eq!(mid.slots.len(), 2);
        let l = lefts(&mid)[1];
        assert!(l > 0.0 && l < W + TAB_GAP, "half way: {l}");
        let end = m.frame(&live(&id[1..], 0), W, ROOM, t0 + TAB_SLIDE, true);
        assert_eq!(lefts(&end), vec![0.0]);
        assert_eq!(end.extent, W);
    }

    #[test]
    fn neighbours_slide_aside_and_the_dropped_tab_settles() {
        let t0 = Instant::now();
        let id = ids(3);
        let step = W + TAB_GAP;
        let mut m = TabMotion::new();
        m.frame(&live(&id, 0), W, ROOM, t0, true);
        // Tab 0 dragged right past tab 1: tab 1 slides left.
        let mut tabs = live(&id, 0);
        tabs[0].dragged = true;
        tabs[0].shift = step + 10.0;
        tabs[1].shift = -step;
        let f = m.frame(&tabs, W, ROOM, t0, true);
        assert_eq!(f.slots[0].shift, step + 10.0, "the dragged tab follows");
        assert_eq!(f.slots[1].shift, 0.0, "the neighbour starts in place");
        let mid = m.frame(&tabs, W, ROOM, t0 + TAB_SLIDE / 2, true);
        assert!(mid.slots[1].shift < 0.0 && mid.slots[1].shift > -step);
        let t1 = t0 + TAB_SLIDE;
        let at_rest = m.frame(&tabs, W, ROOM, t1, true);
        assert_eq!(at_rest.slots[1].shift, -step);
        let before = lefts(&at_rest);
        // The drop: tab 0 moves to index 1.
        let dropped = live(&[id[1], id[0], id[2]], 1);
        let f = m.frame(&dropped, W, ROOM, t1, true);
        let after = lefts(&f);
        assert_eq!(after[0], before[1], "the neighbour does not jump");
        assert_eq!(after[1], before[0], "the dropped tab starts where it was");
        let end = m.frame(&dropped, W, ROOM, t1 + TAB_SLIDE, true);
        assert_eq!(lefts(&end), vec![0.0, step, 2.0 * step], "settled");
    }

    #[test]
    fn a_cancelled_drag_slides_back() {
        let t0 = Instant::now();
        let id = ids(2);
        let mut m = TabMotion::new();
        m.frame(&live(&id, 0), W, ROOM, t0, true);
        let mut tabs = live(&id, 0);
        tabs[0].dragged = true;
        tabs[0].shift = 40.0;
        m.frame(&tabs, W, ROOM, t0, true);
        let f = m.frame(&live(&id, 0), W, ROOM, t0, true);
        assert_eq!(f.slots[0].shift, 40.0);
        let mid = m.frame(&live(&id, 0), W, ROOM, t0 + TAB_SLIDE / 2, true);
        assert!(mid.slots[0].shift > 0.0 && mid.slots[0].shift < 40.0);
    }

    #[test]
    fn a_window_that_stops_animating_jumps_to_the_end() {
        let t0 = Instant::now();
        let id = ids(2);
        let mut m = TabMotion::new();
        m.frame(&live(&id[..1], 0), W, ROOM, t0, true);
        m.frame(&live(&id, 1), W, ROOM, t0, true);
        let f = m.frame(
            &live(&id, 1),
            W,
            ROOM,
            t0 + Duration::from_millis(10),
            false,
        );
        assert_eq!(widths(&f), vec![W, W]);
        assert!(!f.running);
    }

    #[test]
    fn a_resize_moves_the_widths_at_once() {
        let t0 = Instant::now();
        let id = ids(3);
        let mut m = TabMotion::new();
        m.frame(&live(&id, 0), W, ROOM, t0, true);
        let f = m.frame(&live(&id, 0), 150.0, ROOM - 90.0, t0, true);
        assert_eq!(widths(&f), vec![150.0; 3], "no ease after a resize");
        assert!(!f.running, "a resize starts no animation");
        // A tab opening mid-way still grows in, and a resize during that
        // ends the others' width ease but not its growing in.
        let f = m.frame(&live(&ids(4), 3), 120.0, ROOM - 90.0, t0, true);
        assert!(f.running);
        let f = m.frame(&live(&ids(4), 3), 110.0, ROOM - 130.0, t0, true);
        assert_eq!(&widths(&f)[..3], &[110.0; 3]);
        assert_eq!(f.slots[3].width, 0.0, "the new tab still grows in");
    }

    /// The owner's bug: eleven tabs while the window is resized. Every
    /// room from wide to narrow and back, a pixel and a fraction apart:
    /// the arrows change at most once each way, no frame animates, and
    /// the tab in front is always shown whole.
    #[test]
    fn resizing_eleven_tabs_is_calm() {
        let t0 = Instant::now();
        let id = ids(11);
        let active = 5;
        for (sweep, rooms) in [
            (
                "narrowing",
                (0..=1800)
                    .rev()
                    .map(|k| 200.0 + k as f32 * 0.75)
                    .collect::<Vec<_>>(),
            ),
            (
                "widening",
                (0..=1800).map(|k| 200.0 + k as f32 * 0.75).collect(),
            ),
        ] {
            let mut m = TabMotion::new();
            let mut overflow = None::<bool>;
            let mut toggles = 0;
            let mut scrolled = 0.0;
            for (k, room) in rooms.iter().copied().enumerate() {
                let layout = strip_layout(room, id.len(), overflow.unwrap_or(false));
                if overflow.is_some_and(|o| o != layout.overflow) {
                    toggles += 1;
                }
                overflow = Some(layout.overflow);
                let f = m.frame(
                    &live(&id, active),
                    layout.tab_width,
                    room,
                    t0 + Duration::from_millis(16 * k as u64),
                    true,
                );
                assert!(!f.running, "{sweep}: an animation runs at {room}");
                assert!(widths(&f).iter().all(|w| *w == layout.tab_width));
                let slot = &f.slots[active];
                let span = (slot.left, slot.left + slot.width);
                if layout.overflow {
                    scrolled = keep_in_view(scrolled, f.extent, layout.view, Some(span));
                    assert!(
                        span.0 >= scrolled - 0.01 && span.1 <= scrolled + layout.view + 0.01,
                        "{sweep}: tab {active} {span:?} cut by the view at {scrolled} \
                         ({} wide) at room {room}",
                        layout.view
                    );
                    assert!(scrolled <= (f.extent - layout.view).max(0.0));
                } else {
                    scrolled = 0.0;
                    assert!(
                        f.extent <= room + 0.01,
                        "{sweep}: tabs past the room {room}"
                    );
                }
            }
            assert_eq!(toggles, 1, "{sweep}: the arrows changed {toggles} times");
        }
    }

    #[test]
    fn the_arrows_do_not_flicker_at_the_threshold() {
        let n = 11;
        let need = n as f32 * TAB_MIN_WIDTH + (n - 1) as f32 * TAB_GAP;
        let mut overflow = strip_layout(need - 1.0, n, false).overflow;
        assert!(overflow);
        for k in 0..40 {
            // A pixel or a few either side of the threshold.
            let room = need + if k % 2 == 0 { 3.0 } else { -2.0 };
            let next = strip_layout(room, n, overflow).overflow;
            assert!(next, "the arrows went at {room}");
            overflow = next;
        }
        assert!(!strip_layout(need + ARROW_HYSTERESIS, n, true).overflow);
        assert!(!strip_layout(need, n, false).overflow, "they fit exactly");
        // Tabs shrink down to their least width before the strip scrolls.
        assert_eq!(strip_layout(need, n, false).tab_width, TAB_MIN_WIDTH);
    }

    #[test]
    fn the_view_keeps_the_tab_in_front_whole_and_never_jumps() {
        // Within the range.
        assert_eq!(keep_in_view(500.0, 1000.0, 400.0, None), 500.0);
        assert_eq!(keep_in_view(900.0, 1000.0, 400.0, None), 600.0);
        assert_eq!(keep_in_view(-5.0, 1000.0, 400.0, None), 0.0);
        // Already shown whole: it stays.
        assert_eq!(
            keep_in_view(100.0, 1000.0, 400.0, Some((150.0, 250.0))),
            100.0
        );
        // Cut at the right or the left: the least move that shows it.
        assert_eq!(
            keep_in_view(100.0, 1000.0, 400.0, Some((450.0, 550.0))),
            150.0
        );
        assert_eq!(
            keep_in_view(300.0, 1000.0, 400.0, Some((250.0, 350.0))),
            250.0
        );
    }

    /// The owner's close bug (Kimbo Next UI bugs, follow-up): tab 2 of 5
    /// closes, sampled every 16 ms. Its footprint goes steadily to exactly
    /// 0 with no floor, its content is gone by 60 % of the slide, and the
    /// tabs after it slide steadily and land on the settled layout.
    #[test]
    fn a_close_runs_smoothly_to_the_end() {
        let t0 = Instant::now();
        let id = ids(5);
        let rest: Vec<TabId> = id.iter().copied().filter(|t| *t != id[1]).collect();
        let mut m = TabMotion::new();
        m.frame(&live(&id, 1), W, ROOM, t0, true);
        let settled = {
            let mut s = TabMotion::new();
            lefts(&s.frame(&live(&rest, 1), W, ROOM, t0, true))
        };
        let mut ghost_widths = Vec::new();
        let mut neighbour_lefts: Vec<Vec<f32>> = Vec::new();
        let mut last = None;
        for k in 0..=12 {
            let at = t0 + Duration::from_millis(16 * k);
            let f = m.frame(&live(&rest, 1), W, ROOM, at, true);
            let all = lefts(&f);
            let live_lefts: Vec<f32> = f
                .slots
                .iter()
                .zip(&all)
                .filter(|(s, _)| s.tab.is_some())
                .map(|(_, l)| *l)
                .collect();
            if let Some(ghost) = f.slots.iter().find(|s| s.ghost.is_some()) {
                ghost_widths.push(ghost.width);
                assert_eq!(ghost.full_width, W, "its content keeps its width");
                let t = (16 * k) as f32 / TAB_SLIDE.as_millis() as f32;
                if t >= 0.6 {
                    assert_eq!(ghost.content, 0.0, "content still shows at {t}");
                }
            } else {
                ghost_widths.push(0.0);
            }
            neighbour_lefts.push(live_lefts[1..].to_vec());
            last = Some(f);
        }
        let last = last.unwrap();
        assert!(!last.running);
        assert_eq!(
            lefts(&last),
            settled,
            "the last frame is the settled layout"
        );
        assert!(
            ghost_widths.windows(2).all(|w| w[1] <= w[0]),
            "{ghost_widths:?}"
        );
        assert_eq!(*ghost_widths.last().unwrap(), 0.0);
        for n in 0..3 {
            let xs: Vec<f32> = neighbour_lefts.iter().map(|l| l[n]).collect();
            assert!(
                xs.windows(2).all(|w| w[1] <= w[0] + 0.001),
                "tab {n}: {xs:?}"
            );
            let steps: Vec<f32> = xs.windows(2).map(|w| w[0] - w[1]).collect();
            let moved = xs[0] - xs[xs.len() - 1];
            assert!(moved > 0.0, "tab {n} did not slide");
            let moving: Vec<f32> = steps.iter().copied().filter(|s| *s > 0.001).collect();
            let average = moving.iter().sum::<f32>() / moving.len() as f32;
            let largest = moving.iter().copied().fold(0.0, f32::max);
            assert!(largest <= 3.0 * average, "tab {n} jumps: {steps:?}");
        }
    }

    #[test]
    fn content_fades_in_after_the_tab_opened_40_percent() {
        assert_eq!(content_opacity(0.3, 1.0), 0.0);
        assert_eq!(content_opacity(0.4, 1.0), 0.0);
        assert!(content_opacity(0.7, 1.0) > 0.0);
        assert_eq!(content_opacity(1.0, 1.0), 1.0);
        assert_eq!(content_opacity(0.2, 0.0), 0.0);
        assert!(content_opacity(0.9, 0.0) > 0.0 && content_opacity(0.9, 0.0) < 1.0);
    }
}
