//! The pane area of the tab in front: its pane tree as nested flex rows
//! (split right) and columns (split down). Each split holds its first
//! child, a 1 px divider in `line`, and its second child; the first child
//! takes `ratio` of the split's length, the second the rest, each at
//! least [`MIN_PANE`]. Each leaf is the pane head over the terminal.
//!
//! Test lookup keys (`VisualTestContext::debug_bounds`): `pane-<id>` on
//! each leaf, `pane-head-<id>` on each leaf's head, `pane-divider-<split
//! id>` on each divider. The unnumbered `pane-head*` keys are on the
//! focused pane's head only.

use gpui::prelude::*;
use gpui::{div, px, relative, AnyElement, App, Div, Entity};

use super::{Node, Split, SplitDirection};
use crate::chrome::pane_head::pane_head;
use crate::look::metrics::{MIN_PANE, PANE_DIVIDER, PANE_DIVIDER_HIT};
use crate::look::{Look, TokenKey};
use crate::tabs::{PaneInfo, Tabs};
use crate::KimboWindow;

/// The panes of the tab in front, filling their parent. `window_active`:
/// the focused pane's head shows its dot only while its window is key.
/// `info_override` (a test seam, [`KimboWindow::override_pane_info`]) is
/// shown by the focused pane's head instead of its live info.
pub(crate) fn pane_area(
    tabs: &Tabs,
    look: &Look,
    window_active: bool,
    info_override: Option<&PaneInfo>,
    root: &Entity<KimboWindow>,
    _cx: &App,
) -> AnyElement {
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
        root,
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
    root: &'a Entity<KimboWindow>,
}

impl Ctx<'_> {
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
                    self.look,
                ))
        });
        let name = format!("pane-{}", id.0);
        let root = self.root.clone();
        div()
            .debug_selector(move || name)
            // A press anywhere in the pane focuses it first; the press then
            // reaches the terminal as before (selection, mouse reporting).
            .capture_any_mouse_down(move |_, window, cx| {
                root.update(cx, |root, cx| root.focus_pane(id, window, cx));
            })
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(head)
            // The terminal paints its own background (the engine's, which
            // a program may change), at the window opacity, over its
            // padding (2 top, 14 left and right) too.
            .children(panes.view(id).cloned())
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
        let container = div().size_full().flex();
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
    /// centred on it (dragging comes later).
    fn divider(&self, split: &Split) -> AnyElement {
        let row = split.direction == SplitDirection::Right;
        let name = format!("pane-divider-{}", split.id.0);
        let offset = px(-(PANE_DIVIDER_HIT - PANE_DIVIDER) / 2.0);
        let grab = div().absolute();
        let grab = if row {
            grab.top_0().bottom_0().left(offset).w(px(PANE_DIVIDER_HIT))
        } else {
            grab.left_0().right_0().top(offset).h(px(PANE_DIVIDER_HIT))
        };
        let line = div()
            .id(gpui::ElementId::Name(
                format!("pane-divider-{}", split.id.0).into(),
            ))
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
        line.child(
            div()
                .absolute()
                .inset_0()
                .bg(self.look.color(TokenKey::Line)),
        )
        .child(grab)
        .into_any_element()
    }
}
