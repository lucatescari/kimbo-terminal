//! The pane area of the tab in front: its pane tree as nested flex rows
//! (split right) and columns (split down). Each split holds its first
//! child, a 1 px divider in `line`, and its second child; the first child
//! takes `ratio` of the split's length, the second the rest, each at
//! least [`MIN_PANE`]. Each leaf is the pane head, the Claude HUD strip
//! while a session runs there ([`crate::hud_view`]), and the
//! terminal.
//!
//! A divider drags with the primary button:
//! its grab area, [`PANE_DIVIDER_HIT`] wide and drawn over the panes on
//! either side, shows the resize cursor, turns the line `accent` while
//! hovered or dragged, and takes the press, so the pane under it is not
//! focused and its terminal gets nothing. Each side keeps at least
//! [`MIN_PANE`]. Each pane then fits its own grid (and its PTY) to its new
//! bounds after its resize debounce.
//!
//! Test lookup keys (`VisualTestContext::debug_bounds`): `pane-<id>` on
//! each leaf, `pane-head-<id>` on each leaf's head, `pane-divider-<split
//! id>` on each divider's line and `pane-divider-grab-<split id>` on its
//! grab area. The unnumbered `pane-head*` keys are on the focused pane's
//! head only. `drop-hint` is on the file drop hint pill.
//!
//! Files dragged from the Finder (gpui's `ExternalPaths`): each leaf tells
//! the window whether the pointer is over it
//! ([`KimboWindow::drag_files_over`]); the pane under the drag is outlined,
//! tinted and shows the hint ([`PaneOverlays::drop`]).
//!
//! The find bar ([`PaneOverlays::find_bar`]) sits over the focused leaf
//! of the tab in front. A bell's flash ([`crate::bell`]) tints a leaf's
//! terminal while [`super::PaneGroup::flash_until`] is set (lookup key
//! `pane-flash-<id>`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    canvas, deferred, div, px, relative, AnimationExt as _, AnyElement, App, Bounds, CursorStyle,
    Div, Entity, ExternalPaths, FontWeight, MouseButton, Pixels, Point, Window,
};

use super::{Node, Split, SplitDirection, SplitId};
use crate::chrome::pane_head::pane_head;
use crate::file_drop::drop_hint;
use crate::hud_view::hud_strip;
use crate::look::metrics::{
    DROP_HINT_PAD_X, DROP_HINT_PAD_Y, DROP_OUTLINE, DROP_TINT_ALPHA, FIND_BAR_BOTTOM,
    FIND_BAR_RIGHT, FIND_BAR_WIDTH, HUD_HEIGHT, MIN_PANE, PANE_DIVIDER, PANE_DIVIDER_HIT,
    PANE_HEAD_HEIGHT, PANE_RING, PANE_RING_ALPHA, PANE_RING_FADE_MS, PANE_RING_TINT_ALPHA,
    RADIUS_PILL,
};
use crate::look::{text, ui, Look, TokenKey};
use crate::tabs::{PaneInfo, TabId, Tabs};
use crate::ui::probe::Probe;
use crate::KimboWindow;

/// What gpui carries while a divider is dragged. `start` and
/// `start_ratio` of the drag in progress come from the press
/// ([`KimboWindow::press_divider`]): gpui builds the value when the
/// element is rendered, before the press, so the value it carries names
/// the split and its direction only (its `start` is the origin).
#[derive(Clone, Debug)]
pub(crate) struct DraggedDivider {
    pub split: SplitId,
    pub direction: SplitDirection,
    pub start_ratio: f32,
    pub start: Point<Pixels>,
}

/// What the pane area draws over its panes.
#[derive(Default)]
pub(crate) struct PaneOverlays {
    /// The pane under a file drag and how many paths it carries: outlined,
    /// tinted, with the hint.
    pub drop: Option<(super::PaneId, usize)>,
    /// Test seam: where the drop hint pill was laid out in the last frame.
    pub drop_hint_box: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The find bar, drawn over the bottom right of the focused pane of
    /// the tab in front.
    pub find_bar: Option<AnyElement>,
    /// Test seam: where the leaf holding the find bar was laid out in the
    /// last frame.
    pub find_leaf_box: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Test seam: each HUD strip's texts in the last frame, by pane.
    pub hud_shown: Rc<std::cell::RefCell<std::collections::HashMap<super::PaneId, Vec<String>>>>,
    /// How the focused pane's outline moves in this frame.
    pub ring: FocusRing,
    /// The focused pane is outlined even when it is its tab's only pane
    /// (the `paneBorderAlways` setting).
    pub ring_always: bool,
}

/// How the focused pane's outline is drawn in a frame: `serial` counts the
/// moves of the focus (each move fades anew), `from` is the pane it left
/// (it fades out there) and `animate` whether it fades at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FocusRing {
    pub serial: u64,
    pub from: Option<super::PaneId>,
    pub animate: bool,
}

/// The window's memory of the focused pane, from frame to frame, for
/// [`FocusRing`].
#[derive(Debug, Default)]
pub(crate) struct FocusRingState {
    /// The tab in front, its focused pane and whether it was outlined
    /// when last drawn.
    seen: Option<(TabId, super::PaneId, bool)>,
    ring: FocusRing,
}

impl FocusRingState {
    /// The outline for a frame where pane `pane` of tab `tab` has the
    /// focus and is `outlined` (its tab has more than one pane, or the
    /// setting outlines a single pane too); `animate` is false with
    /// reduced motion. A move within the tab fades the outline from the
    /// pane it left into the new one; a split that makes the outline
    /// appear fades it in; another tab coming to the front shows its
    /// outline at once. Anything else (a pane closed beside the focused
    /// one, a title change) restarts nothing.
    pub(crate) fn observe(
        &mut self,
        tab: TabId,
        pane: super::PaneId,
        outlined: bool,
        animate: bool,
    ) -> FocusRing {
        let split = outlined;
        let now = (tab, pane, split);
        if self.seen == Some(now) {
            return self.ring;
        }
        let same_tab = self.seen.is_some_and(|(t, _, _)| t == tab);
        let from = self
            .seen
            .filter(|&(t, p, was_split)| t == tab && p != pane && was_split && split)
            .map(|(_, p, _)| p);
        self.ring = FocusRing {
            serial: self.ring.serial + 1,
            from,
            animate: animate && same_tab && split,
        };
        self.seen = Some(now);
        self.ring
    }
}

/// The focused pane's outline (see [`PANE_RING`]), over the leaf's edges;
/// it takes no layout and no mouse.
fn focus_ring(look: &Look) -> Div {
    let accent = look.color(TokenKey::Accent);
    let mut tint = accent;
    tint.a *= PANE_RING_TINT_ALPHA;
    let mut outline = accent;
    outline.a *= PANE_RING_ALPHA;
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .border(px(PANE_RING))
                .border_color(outline),
        )
        .child(
            div()
                .absolute()
                .top(px(PANE_RING))
                .left(px(PANE_RING))
                .right(px(PANE_RING))
                .bottom(px(PANE_RING))
                .border(px(PANE_RING))
                .border_color(tint),
        )
}

/// The view gpui draws under the pointer during a divider drag: nothing.
struct DividerDragView;

impl Render for DividerDragView {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The panes of the tab in front, filling their parent. `window_active`:
/// the focused pane's head shows its dot only while its window is key.
/// `info_override` (a test seam, [`KimboWindow::override_pane_info`]) is
/// shown by the focused pane's head instead of its live info.
/// `dragging`: the split whose divider is being dragged. `overlays`: what
/// is drawn over the panes. `covered`: a dialog (Settings, the palette,
/// the welcome, a confirm question) is drawn over the panes, so no part
/// of them may be drawn in a deferred layer above it.
// The window's state, passed field by field so the borrow of `tabs` stays
// apart from the rest.
#[expect(
    clippy::too_many_arguments,
    reason = "the pane area is drawn from the tabs, look, focus, drag and overlay state"
)]
pub(crate) fn pane_area(
    tabs: &Tabs,
    look: &Look,
    window_active: bool,
    info_override: Option<&PaneInfo>,
    dragging: Option<SplitId>,
    mut overlays: PaneOverlays,
    covered: bool,
    root: &Entity<KimboWindow>,
    cx: &App,
) -> AnyElement {
    overlays.hud_shown.borrow_mut().clear();
    let find_bar = std::cell::RefCell::new(overlays.find_bar.take());
    let ix = tabs.active();
    if tabs.is_empty() {
        return div()
            .flex_1()
            .bg(look.color(TokenKey::Bg))
            .into_any_element();
    }
    let ctx = Ctx {
        tabs,
        ix,
        look,
        window_active,
        info_override,
        dragging,
        overlays: &overlays,
        covered,
        find_bar,
        root,
        cx,
    };
    div()
        .id("pane-area")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .overflow_hidden()
        .child(ctx.node(tabs.panes(ix).tree().root()))
        .into_any_element()
}

struct Ctx<'a> {
    tabs: &'a Tabs,
    ix: usize,
    look: &'a Look,
    window_active: bool,
    info_override: Option<&'a PaneInfo>,
    dragging: Option<SplitId>,
    overlays: &'a PaneOverlays,
    /// A dialog covers the panes: nothing of theirs is deferred.
    covered: bool,
    /// Taken by the focused leaf.
    find_bar: std::cell::RefCell<Option<AnyElement>>,
    root: &'a Entity<KimboWindow>,
    cx: &'a App,
}

impl Ctx<'_> {
    /// Pane `id`'s HUD strip, when the HUD is on and the monitor last saw
    /// a Claude session there. A pane of a hidden tab keeps the strip it
    /// had (the monitor keeps it), so coming back changes no grid; the
    /// HUD switched off hides every strip in this frame.
    fn hud(&self, id: super::PaneId, dimmed: bool) -> Option<AnyElement> {
        if !crate::settings::current(self.cx).prefs.claude_hud_enabled {
            return None;
        }
        let segments = crate::claude::monitor::ClaudeMonitor::global(self.cx)
            .pane(id)?
            .segments
            .as_ref()?;
        self.overlays
            .hud_shown
            .borrow_mut()
            .insert(id, segments.iter().map(|s| s.text.clone()).collect());
        Some(hud_strip(
            id,
            segments,
            self.look,
            dimmed,
            Rc::new(hud_copied),
        ))
    }

    fn node(&self, node: &Node) -> AnyElement {
        match node {
            Node::Leaf(id) => self.leaf(*id),
            Node::Split(split) => self.split(split),
        }
    }

    fn leaf(&self, id: super::PaneId) -> AnyElement {
        let panes = self.tabs.panes(self.ix);
        let focused_pane = panes.active() == id;
        let info = match self.info_override {
            Some(info) if focused_pane => Some(info.clone()),
            _ => self.tabs.pane_info_for(self.ix, id),
        };
        let head_key = format!("pane-head-{}", id.0);
        let head = info.as_ref().map(|info| {
            div()
                .debug_selector(move || head_key)
                .flex_none()
                .w_full()
                .child(pane_head(
                    info,
                    self.window_active && focused_pane,
                    focused_pane,
                    panes.pane_badge(id),
                    self.look,
                ))
        });
        let hud = self.hud(id, !focused_pane);
        // A bell's flash tints the terminal, under the head and the strip.
        let flash = panes.flash_until(id).map(|_| {
            let top = head.as_ref().map_or(0.0, |_| PANE_HEAD_HEIGHT)
                + hud.as_ref().map_or(0.0, |_| HUD_HEIGHT);
            let mut tint = self.look.color(TokenKey::Fg);
            tint.a *= crate::bell::FLASH_ALPHA;
            let name = format!("pane-flash-{}", id.0);
            let key = name.clone();
            div()
                .debug_selector(move || key)
                .probe(name)
                .absolute()
                .top(px(top))
                .left_0()
                .right_0()
                .bottom_0()
                .bg(tint)
        });
        let name = format!("pane-{}", id.0);
        let root = self.root.clone();
        let drag_root = self.root.clone();
        let drop = self
            .overlays
            .drop
            .filter(|(pane, _)| *pane == id)
            .map(|(_, n)| self.drop_overlay(n));
        let find_bar = if focused_pane {
            self.find_bar.borrow_mut().take()
        } else {
            None
        }
        .map(|bar| self.find_overlay(bar));
        let outlined = panes.len() > 1 || self.overlays.ring_always;
        let ring = self.ring(id, focused_pane, outlined);
        div()
            .debug_selector(move || name)
            .relative()
            // gpui sends every move of a drag to every listener, hovered
            // or not: each leaf checks whether the pointer is inside it.
            // The drop itself is the window's (`KimboWindow::finish_file_drop`).
            .on_drag_move::<ExternalPaths>(move |event, _, cx| {
                let Some(paths) = event.dragged_item().downcast_ref::<ExternalPaths>() else {
                    return;
                };
                let paths = paths.paths();
                let inside = event.bounds.contains(&event.event.position);
                drag_root.update(cx, |root, cx| root.drag_files_over(id, inside, paths, cx));
            })
            // A press anywhere in the pane focuses it first; the press then
            // reaches the terminal as before (selection, mouse reporting).
            // The click that brought the window to the front only focuses
            // (as xterm.js does): it is not reported to the
            // program and starts no selection.
            // Under an open dialog the press is not the pane's: the
            // dialog keeps the keys.
            .capture_any_mouse_down(move |_, window, cx| {
                let activating = root.update(cx, |root, cx| {
                    if root.dialog_open() {
                        return false;
                    }
                    root.focus_pane(id, window, cx);
                    root.activating_press()
                });
                if activating {
                    cx.stop_propagation();
                }
            })
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(head)
            .children(hud)
            // The terminal paints its own background (the engine's, which
            // a program may change), at the window opacity, over its
            // padding (2 top, 14 left and right) too.
            .children(panes.view(id).cloned())
            .children(flash)
            .children(ring)
            .children(drop)
            .children(find_bar)
            .into_any_element()
    }

    /// Leaf `id`'s outline: on the focused pane when it is `outlined`
    /// (its tab has more than one pane, or the setting outlines a single
    /// pane too), fading in after a move (and out of the pane the focus
    /// left).
    fn ring(&self, id: super::PaneId, focused: bool, outlined: bool) -> Option<AnyElement> {
        if !outlined {
            return None;
        }
        let ring = self.overlays.ring;
        let name = format!("pane-ring-{}", id.0);
        let fade = |into: bool| {
            let key = name.clone();
            let el = focus_ring(self.look).debug_selector(move || key);
            if !ring.animate {
                return el.into_any_element();
            }
            let label = if into {
                "pane-ring-in"
            } else {
                "pane-ring-out"
            };
            el.with_animation(
                gpui::ElementId::NamedInteger(label.into(), ring.serial),
                gpui::Animation::new(std::time::Duration::from_millis(PANE_RING_FADE_MS))
                    .with_easing(gpui::ease_in_out),
                move |el, t| el.opacity(if into { t } else { 1.0 - t }),
            )
            .into_any_element()
        };
        if focused {
            Some(fade(true))
        } else if ring.animate && ring.from == Some(id) {
            Some(fade(false))
        } else {
            None
        }
    }

    /// The find bar over the bottom right of its leaf: [`FIND_BAR_RIGHT`]
    /// from the right, [`FIND_BAR_BOTTOM`] from the bottom,
    /// [`FIND_BAR_WIDTH`] wide or the leaf's width less twice
    /// [`FIND_BAR_RIGHT`] when that is narrower.
    fn find_overlay(&self, bar: AnyElement) -> AnyElement {
        let leaf_box = self.overlays.find_leaf_box.clone();
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                canvas(move |b, _, _| leaf_box.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left(px(FIND_BAR_RIGHT))
                    .right(px(FIND_BAR_RIGHT))
                    .bottom(px(FIND_BAR_BOTTOM))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .child(div().flex().min_w_0().w(px(FIND_BAR_WIDTH)).child(bar)),
            )
            .into_any_element()
    }

    /// The pane under a file drag of `n` paths: tinted `accent`, a dashed
    /// `accent` outline inset by its width, and the hint pill centred.
    /// Takes no mouse: the drop reaches the leaf under it.
    fn drop_overlay(&self, n: usize) -> AnyElement {
        let accent = self.look.color(TokenKey::Accent);
        let mut tint = accent;
        tint.a *= DROP_TINT_ALPHA;
        let hint_box = self.overlays.drop_hint_box.clone();
        let pill = ui::floating_layer(self.look, text::desc(div()))
            .debug_selector(|| "drop-hint".into())
            .relative()
            .flex_none()
            .px(px(DROP_HINT_PAD_X))
            .py(px(DROP_HINT_PAD_Y))
            .rounded(px(RADIUS_PILL))
            .bg(accent)
            .text_color(self.look.color(TokenKey::OnAccent))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .child(drop_hint(n))
            .child(
                canvas(
                    move |bounds, _, _| hint_box.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(tint)
            .child(
                div()
                    .absolute()
                    .top(px(DROP_OUTLINE))
                    .left(px(DROP_OUTLINE))
                    .right(px(DROP_OUTLINE))
                    .bottom(px(DROP_OUTLINE))
                    .border(px(DROP_OUTLINE))
                    .border_dashed()
                    .border_color(accent),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(pill),
            )
            .into_any_element()
    }

    fn split(&self, split: &Split) -> AnyElement {
        let row = split.direction == SplitDirection::Right;
        let half = |el: Div| {
            let el = el.flex().overflow_hidden();
            if row {
                el.min_w(px(MIN_PANE)).h_full()
            } else {
                el.min_h(px(MIN_PANE)).w_full()
            }
        };
        let first = half(div())
            .flex_basis(relative(split.ratio))
            .flex_shrink_0()
            .child(self.node(&split.first));
        let second = half(div())
            .flex_1()
            .flex_basis(px(0.0))
            .child(self.node(&split.second));
        let id = split.id;
        let root = self.root.clone();
        let container = div()
            .size_full()
            .flex()
            // The split follows the pointer wherever it goes, also outside
            // the window, until the button is released.
            .on_drag_move::<DraggedDivider>(move |event, _, cx| {
                if event.drag(cx).split != id {
                    return;
                }
                let len = if row {
                    event.bounds.size.width
                } else {
                    event.bounds.size.height
                };
                let pointer = event.event.position;
                root.update(cx, |root, cx| {
                    root.drag_divider(id, f32::from(len), pointer, cx)
                });
            });
        let container = if row {
            container.flex_row()
        } else {
            container.flex_col()
        };
        container
            .child(first)
            .child(self.divider(split))
            .child(second)
            .into_any_element()
    }

    /// The 1 px line between a split's halves, with a wider grab area
    /// centred on it that drags it.
    fn divider(&self, split: &Split) -> AnyElement {
        let row = split.direction == SplitDirection::Right;
        let id = split.id;
        let direction = split.direction;
        let ratio = split.ratio;
        let name = format!("pane-divider-{}", id.0);
        let grab_name = format!("pane-divider-grab-{}", id.0);
        let group = format!("pane-divider-{}", id.0);
        let offset = px(-(PANE_DIVIDER_HIT - PANE_DIVIDER) / 2.0);
        let inset = px((PANE_DIVIDER_HIT - PANE_DIVIDER) / 2.0);
        let accent = self.look.color(TokenKey::Accent);
        let fill = if self.dragging == Some(id) {
            accent
        } else {
            self.look.color(TokenKey::Border)
        };
        // The visible line, inside the grab area so the grab's hover can
        // colour it.
        let visible = div().absolute().bg(fill);
        let visible = if row {
            visible.top_0().bottom_0().left(inset).w(px(PANE_DIVIDER))
        } else {
            visible.left_0().right_0().top(inset).h(px(PANE_DIVIDER))
        };
        let visible = visible.group_hover(group.clone(), move |s| s.bg(accent));
        let press_root = self.root.clone();
        let drag_root = self.root.clone();
        let grab = div()
            .id(gpui::ElementId::Name(grab_name.clone().into()))
            .debug_selector(move || grab_name)
            .group(group)
            .absolute()
            // Over the panes on either side: the press is the divider's.
            .occlude()
            .cursor(if row {
                CursorStyle::ResizeLeftRight
            } else {
                CursorStyle::ResizeUpDown
            })
            .on_any_mouse_down(move |event, _, cx| {
                if event.button == MouseButton::Left {
                    let press = DraggedDivider {
                        split: id,
                        direction,
                        start_ratio: ratio,
                        start: event.position,
                    };
                    press_root.update(cx, |root, _| root.press_divider(press));
                }
                // Neither the pane under the grab area nor its terminal
                // gets the press (gpui's own drag tracking ran first).
                cx.stop_propagation();
            })
            .on_drag(
                DraggedDivider {
                    split: id,
                    direction,
                    start_ratio: ratio,
                    start: Point::default(),
                },
                move |_, _, _, cx| {
                    drag_root.update(cx, |root, cx| root.start_divider_drag(cx));
                    cx.new(|_| DividerDragView)
                },
            )
            .child(visible);
        let grab = if row {
            grab.top_0().bottom_0().left(offset).w(px(PANE_DIVIDER_HIT))
        } else {
            grab.left_0().right_0().top(offset).h(px(PANE_DIVIDER_HIT))
        };
        let line = div()
            .id(gpui::ElementId::Name(name.clone().into()))
            .debug_selector(move || name)
            .role(gpui::Role::Splitter)
            .aria_label("Pane divider")
            .relative()
            .flex_none()
            // `line` is translucent: drawn over the content ground, like
            // the other hairlines.
            .bg(self.look.color(TokenKey::Bg));
        let line = if row {
            line.w(px(PANE_DIVIDER)).h_full()
        } else {
            line.h(px(PANE_DIVIDER)).w_full()
        };
        // Under a dialog the line is drawn in its place in the tree, below
        // the dialog, with no grab area: a deferred one is painted after
        // the whole window, so its line showed through Settings and the
        // palette, and its hitbox took presses meant for them.
        if self.covered {
            return line
                .child(div().absolute().inset_0().bg(fill))
                .into_any_element();
        }
        // Deferred: drawn after both halves, so the grab area is on top of
        // the pane it overlaps.
        line.child(deferred(grab)).into_any_element()
    }
}

/// A HUD span copied its value: say so in the window's toast stack.
fn hud_copied(done: &'static str, value: String, window: &mut Window, cx: &mut App) {
    let toast = crate::toast::Toast::success(done).detail(value);
    match window.root::<crate::KimboWindow>() {
        Some(Some(root)) => {
            root.update(cx, |root, cx| root.show_toast(toast, cx));
        }
        _ => {
            crate::toast::show(cx, toast);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::PaneId;
    use super::*;

    #[test]
    fn the_outline_fades_only_when_the_focus_moves() {
        let (a, b) = (TabId::test(1), TabId::test(2));
        let (p, q) = (PaneId(1), PaneId(2));
        let mut s = FocusRingState::default();
        let first = s.observe(a, p, false, true);
        assert!(!first.animate, "a single pane has no outline to fade");
        // A split focuses the new pane: its outline fades in, nothing
        // fades out (the single pane had none).
        let split = s.observe(a, q, true, true);
        assert!(split.animate && split.from.is_none());
        assert!(split.serial > first.serial);
        // Nothing changed: the same frame state, no restart.
        assert_eq!(s.observe(a, q, true, true), split);
        // A third pane closing beside the focused one restarts nothing.
        s.observe(a, q, true, true);
        assert_eq!(s.observe(a, q, true, true).serial, split.serial);
        // The focus moves: out of q, into p.
        let moved = s.observe(a, p, true, true);
        assert_eq!(moved.from, Some(q));
        assert!(moved.animate && moved.serial > split.serial);
        // Another tab in front: at once.
        let other = s.observe(b, PaneId(7), true, true);
        assert!(!other.animate && other.from.is_none());
        // Reduced motion: never animated.
        let still = s.observe(b, PaneId(8), true, false);
        assert!(!still.animate);
        assert_eq!(still.from, Some(PaneId(7)));
    }
}
