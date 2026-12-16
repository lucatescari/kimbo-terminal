//! The tab row under the title bar (spec 9): pill tabs with their index,
//! name, dot slot ([`TabDot`]: Claude's activity and the tab's badge) and
//! close button, the new tab button and the
//! "Run a command" pill. Drawn from the window's [`Tabs`] every frame; the
//! only state it keeps (which tab is hovered) lives in `Tabs`.
//!
//! A press on empty row space moves the window and a double-click runs the
//! title bar setting, as on the title bar. Every control stops the press so
//! it never starts a move.

use gpui::prelude::*;
use std::time::Duration;

use gpui::{
    div, px, Animation, AnimationExt as _, AnyElement, App, Div, Entity, FontWeight, MouseButton,
    MouseDownEvent, Role, Stateful, Window,
};
use kimbo_config::look::{GEIST, GEIST_MONO};

use super::tab_rename::{self, TabRename};
use super::{drag_press, hairline};
use crate::keys::keymap::{chord_for_action, with_chord};
use crate::look::metrics::{
    ACTIVITY_DOT, ACTIVITY_DOT_RING, ACTIVITY_DOT_RING_ALPHA, BREATH_MIN_OPACITY, BREATH_MIN_SCALE,
    BUSY_BREATH_MS, ICON_SIZE, LINE, NEW_TAB_BUTTON, RUN_PILL_GAP, RUN_PILL_HEIGHT,
    RUN_PILL_PAD_LEFT, RUN_PILL_PAD_RIGHT, RUN_PILL_WIDTH, TAB_ACTIVE_PAD_RIGHT, TAB_CLOSE,
    TAB_CLOSE_ICON, TAB_GAP, TAB_HEIGHT, TAB_INACTIVE_PAD_RIGHT, TAB_INDEX_GAP,
    TAB_LABEL_MAX_WIDTH, TAB_PAD_LEFT, TAB_ROW_HEIGHT, TAB_ROW_PAD_X, TAB_WAITING_FILL_ALPHA,
    WAITING_BREATH_MS,
};
use crate::look::ui::{icon, key_cap, tooltip};
use crate::look::widgets::probe::Probe;
use crate::look::{text, Icon, Look, TokenKey};
use crate::tab_drag::{TabStrip, ARROW_BUTTON};
use crate::tabs::{TabDot, Tabs};
use crate::{CloseTab, KimboWindow, NewTab, ToggleCommandPalette};

/// The text of the command pill.
pub const RUN_COMMAND_TEXT: &str = "Run a command";

/// Test lookup key of tab `ix` (`VisualTestContext::debug_bounds`).
pub fn tab_selector(ix: usize) -> String {
    format!("tab-{ix}")
}

/// Test lookup key of tab `ix`'s name.
pub fn tab_label_selector(ix: usize) -> String {
    format!("tab-label-{ix}")
}

/// Test lookup key of tab `ix`'s close button.
pub fn tab_close_selector(ix: usize) -> String {
    format!("tab-close-{ix}")
}

/// Test lookup key of tab `ix`'s dot slot.
pub fn tab_dot_selector(ix: usize) -> String {
    format!("tab-dot-{ix}")
}

/// How the dots move in this frame.
#[derive(Clone, Copy)]
struct Motion {
    /// The user asked for reduced motion: no breathing, and the waiting
    /// dot gets its ring.
    reduce: bool,
    /// No breathing (reduced motion, or the window is not in front:
    /// ruling P6C-2, motion only where it is seen).
    still: bool,
}

/// One breath at `t` of its cycle: 0 at the ends, 1 halfway.
fn breath(t: f32) -> f32 {
    (1.0 - (std::f32::consts::TAU * t).cos()) / 2.0
}

/// Tab `ix`'s dot slot showing `dot`, with `tip` as its tooltip; `None`
/// for [`TabDot::None`].
fn dot_slot(
    ix: usize,
    dot: TabDot,
    tip: Option<String>,
    look: &Look,
    motion: Motion,
) -> Option<AnyElement> {
    let (key, breathe) = match dot {
        TabDot::None => return None,
        TabDot::Idle => (TokenKey::Fg3, None),
        TabDot::Busy => (TokenKey::Accent, Some(BUSY_BREATH_MS)),
        TabDot::Bell => (TokenKey::Fg, None),
        TabDot::Stop => (TokenKey::Green, None),
        TabDot::Perm => (TokenKey::Yellow, None),
        TabDot::Waiting => (TokenKey::Yellow, Some(WAITING_BREATH_MS)),
    };
    let inner = div()
        .flex_none()
        .size(px(ACTIVITY_DOT))
        .rounded_full()
        .bg(look.color(key));
    let inner: AnyElement = match breathe.filter(|_| !motion.still) {
        Some(ms) => inner
            .with_animation(
                ("tab-dot-breath", ms as usize),
                Animation::new(Duration::from_millis(ms)).repeat(),
                |el, t| {
                    let f = breath(t);
                    el.size(px(ACTIVITY_DOT * (1.0 - (1.0 - BREATH_MIN_SCALE) * f)))
                        .opacity(1.0 - (1.0 - BREATH_MIN_OPACITY) * f)
                },
            )
            .into_any_element(),
        None => inner.into_any_element(),
    };
    let ring = (dot == TabDot::Waiting && motion.reduce).then(|| {
        let mut colour = look.color(TokenKey::Yellow);
        colour.a *= ACTIVITY_DOT_RING_ALPHA;
        div()
            .absolute()
            .top(px(-ACTIVITY_DOT_RING))
            .left(px(-ACTIVITY_DOT_RING))
            .size(px(ACTIVITY_DOT + 2.0 * ACTIVITY_DOT_RING))
            .rounded_full()
            .border(px(ACTIVITY_DOT_RING))
            .border_color(colour)
    });
    let name = tab_dot_selector(ix);
    let key = name.clone();
    Some(
        div()
            .id(("tab-dot", ix))
            .debug_selector(move || key)
            .probe(name)
            .role(Role::Image)
            .aria_label(dot_label(dot))
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(ACTIVITY_DOT))
            .child(inner)
            .children(ring)
            .when_some(tip, |el, tip| {
                el.tooltip(move |_, cx| tooltip(tip.clone().into(), cx))
            })
            .into_any_element(),
    )
}

/// What VoiceOver reads for a tab's dot.
pub fn dot_label(dot: TabDot) -> &'static str {
    match dot {
        TabDot::None => "",
        TabDot::Idle => "Claude idle",
        TabDot::Busy => "Busy",
        TabDot::Bell => "Bell rang",
        TabDot::Stop => "Claude finished",
        TabDot::Perm => "Claude needs permission",
        TabDot::Waiting => "Claude waiting for input",
    }
}

/// A ring drawn over its parent: like CSS `box-shadow: inset 0 0 0 1px`, it
/// takes no layout space, so padding is measured from the outer edge.
fn ring(colour: gpui::Hsla) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded_full()
        .border(px(LINE))
        .border_color(colour)
}

/// Stops a press from reaching the row (which would move the window).
fn stop_press(el: Stateful<Div>) -> Stateful<Div> {
    el.on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
        cx.stop_propagation()
    })
}

// The row's per-frame state, passed through as is.
#[allow(clippy::too_many_arguments)]
fn tab(
    tabs: &Tabs,
    ix: usize,
    shift: f32,
    look: &Look,
    editor: Option<Stateful<Div>>,
    root: &Entity<KimboWindow>,
    window: &Window,
    motion: Motion,
    cx: &App,
) -> Stateful<Div> {
    let active = ix == tabs.active();
    let dot = tabs.dot(ix, cx);
    let dot_el = dot_slot(ix, dot, tabs.dot_tooltip(ix, cx), look, motion);
    let mut waiting_fill = look.color(TokenKey::Yellow);
    waiting_fill.a *= TAB_WAITING_FILL_ALPHA;
    let hovered = tabs.is_hovered(ix);
    // Parity: no close button when there is only one tab.
    let show_close = tabs.len() > 1 && (active || hovered);
    let label_colour = if active {
        look.color(TokenKey::Fg)
    } else {
        look.color(TokenKey::Fg2)
    };
    let fg3 = look.color(TokenKey::Fg3);
    let close_hover = look.color(TokenKey::Active);
    let index = (ix + 1).to_string();
    let index_width = text::shaped_width(window, &index, GEIST_MONO, 11.0, FontWeight::NORMAL);
    let label = tabs.label(ix);
    let label_width = text::shaped_width(window, &label, GEIST, 13.0, FontWeight::NORMAL)
        .min(px(TAB_LABEL_MAX_WIDTH));

    let on_hover = root.downgrade();
    let on_press = root.downgrade();
    let on_close = root.downgrade();
    let on_menu = root.downgrade();
    let editing = editor.is_some();
    div()
        .id(("tab", ix))
        .debug_selector(move || tab_selector(ix))
        .probe(tab_selector(ix))
        .relative()
        // A drag in progress: the dragged tab follows the pointer and the
        // others slide to show where it lands.
        .when(shift != 0.0, |el| el.left(px(shift)))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(TAB_INDEX_GAP))
        .h(px(TAB_HEIGHT))
        .pl(px(TAB_PAD_LEFT))
        .pr(px(if show_close {
            TAB_ACTIVE_PAD_RIGHT
        } else {
            TAB_INACTIVE_PAD_RIGHT
        }))
        .rounded_full()
        .map(|el| {
            if dot == TabDot::Waiting {
                el.bg(waiting_fill)
            } else if active || hovered {
                el.bg(look.color(TokenKey::Hover))
            } else {
                el
            }
        })
        .on_hover(move |hovered: &bool, _, cx| {
            let _ = on_hover.update(cx, |this, cx| {
                if this.tabs_mut().set_hovered(ix, *hovered) {
                    cx.notify();
                }
            });
        })
        // A press on a tab does not move the window: its release selects
        // the tab, unless the pointer dragged it ([`crate::tab_drag`]).
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let x = f32::from(event.position.x);
                // The second press of a double click renames the tab.
                if event.click_count == 2 {
                    let _ = on_press.update(cx, |this, cx| this.start_rename(ix, window, cx));
                    return;
                }
                let _ = on_press.update(cx, |this, _| this.press_tab(ix, x));
            },
        )
        .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let at = event.position;
            let _ = on_menu.update(cx, |this, cx| this.open_tab_menu(ix, at, cx));
        })
        // Both texts at their shaped widths (`text::exact_width`).
        .child(text::exact_width(
            text::mono_meta(div())
                .whitespace_nowrap()
                .text_color(fg3)
                .child(index),
            index_width,
        ))
        .children(editor.map(|editor| editor.into_any_element()))
        .children(if editing {
            None
        } else {
            Some(
                text::exact_width(
                    text::desc(div())
                        .max_w(px(TAB_LABEL_MAX_WIDTH))
                        .truncate()
                        .text_color(label_colour)
                        .child(label),
                    label_width,
                )
                .debug_selector(move || tab_label_selector(ix)),
            )
        })
        .children(dot_el)
        .when(show_close, |el| {
            el.child(
                stop_press(
                    div()
                        .id(("tab-close", ix))
                        .debug_selector(move || tab_close_selector(ix)),
                )
                .probe(tab_close_selector(ix))
                .role(Role::Button)
                .aria_label("Close tab")
                .tooltip(|_, cx| tooltip(with_chord(cx, "Close", &CloseTab).into(), cx))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(TAB_CLOSE))
                .rounded_full()
                .hover(move |style| style.bg(close_hover))
                .child(icon(Icon::Close, px(TAB_CLOSE_ICON), fg3))
                // The click that brought the window to the front closes
                // nothing: the button may only have shown under it then.
                .on_click(move |_, window, cx| {
                    let _ = on_close.update(cx, |this, cx| {
                        if !this.activating_press() {
                            this.request_close_tab_at(ix, window, cx);
                        }
                    });
                }),
            )
        })
        .when(active, |el| el.child(ring(look.color(TokenKey::Line))))
}

fn new_tab_button(look: &Look) -> Stateful<Div> {
    let hover = look.color(TokenKey::Hover);
    stop_press(div().id("new-tab").debug_selector(|| "new-tab".into()))
        .role(Role::Button)
        .aria_label("New tab")
        .tooltip(|_, cx| tooltip(with_chord(cx, "New tab", &NewTab).into(), cx))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(NEW_TAB_BUTTON))
        .rounded_full()
        .hover(move |style| style.bg(hover))
        .child(icon(Icon::Plus, px(ICON_SIZE), look.color(TokenKey::Fg3)))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(NewTab), cx))
}

/// An overflow arrow at one end of the tab strip (the new tab button's
/// look): scrolls the strip by one tab toward its side.
fn scroll_arrow(look: &Look, right: bool, root: &Entity<KimboWindow>) -> Stateful<Div> {
    let hover = look.color(TokenKey::Hover);
    let (id, label, glyph) = if right {
        ("tab-scroll-right", "Scroll tabs right", Icon::ChevronRight)
    } else {
        ("tab-scroll-left", "Scroll tabs left", Icon::ChevronLeft)
    };
    let root = root.downgrade();
    stop_press(div().id(id).debug_selector(move || id.into()))
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(ARROW_BUTTON))
        .rounded_full()
        .hover(move |style| style.bg(hover))
        .child(icon(glyph, px(ICON_SIZE), look.color(TokenKey::Fg3)))
        .on_click(move |_, _, cx| {
            let _ = root.update(cx, |this, cx| this.scroll_tabs(right, cx));
        })
}

/// The command pill: a click opens the command palette, as ⌘K does.
fn run_pill(look: &Look, cx: &App) -> Stateful<Div> {
    let key = chord_for_action(cx, &ToggleCommandPalette)
        .map(|chord| chord.display())
        .unwrap_or_default();
    let fg2 = look.color(TokenKey::Fg2);
    stop_press(
        div()
            .id("run-command")
            .debug_selector(|| "run-command".into()),
    )
    .role(Role::Button)
    .aria_label(RUN_COMMAND_TEXT)
    .tooltip(|_, cx| {
        tooltip(
            with_chord(cx, "Command palette", &ToggleCommandPalette).into(),
            cx,
        )
    })
    .relative()
    .flex()
    .flex_none()
    .flex_row()
    .items_center()
    .gap(px(RUN_PILL_GAP))
    .w(px(RUN_PILL_WIDTH))
    .h(px(RUN_PILL_HEIGHT))
    .pl(px(RUN_PILL_PAD_LEFT))
    .pr(px(RUN_PILL_PAD_RIGHT))
    .rounded_full()
    .bg(look.color(TokenKey::Surface))
    .child(icon(Icon::Search, px(ICON_SIZE), fg2))
    .child(
        text::desc(div())
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(fg2)
            .child(RUN_COMMAND_TEXT),
    )
    .child(
        div()
            .debug_selector({
                let key = key.clone();
                move || format!("run-command-key:{key}")
            })
            .child(key_cap(key)),
    )
    .child(ring(look.color(TokenKey::LineStrong)))
    .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleCommandPalette), cx))
}

/// The tab row and its bottom line, for `root`'s `tabs`. The tabs scroll
/// sideways in their strip, with arrows at its ends when they do not fit
/// (`strip`).
pub fn tab_row(
    tabs: &Tabs,
    strip: &TabStrip,
    rename: Option<&TabRename>,
    look: &Look,
    root: &Entity<KimboWindow>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let reduce = cx.reduce_motion() || crate::tab_drag::reduce_motion(cx);
    let motion = Motion {
        reduce,
        still: reduce || !window.is_window_active() || !window.is_visible(),
    };
    let preview = strip.preview(tabs);
    let shift = |ix: usize| {
        preview
            .as_ref()
            .and_then(|p| p.shifts.get(ix).copied())
            .unwrap_or(0.0)
    };
    let tab_list = div()
        .id("tab-list")
        .debug_selector(|| "tab-list".into())
        .flex()
        .flex_row()
        .items_center()
        .gap(px(TAB_GAP))
        .min_w_0()
        .overflow_x_scroll()
        .track_scroll(strip.scroll_handle())
        .on_scroll({
            let root = root.downgrade();
            move |_, _, cx| {
                let _ = root.update(cx, |this, _| this.tab_wheel());
            }
        })
        .children((0..tabs.len()).map(|ix| {
            let editor = rename
                .filter(|r| r.tab() == tabs.id(ix))
                .map(|r| tab_rename::editor(r, look, root, window, cx));
            tab(tabs, ix, shift(ix), look, editor, root, window, motion, cx)
        }));
    let overflow = strip.overflows();
    let tab_strip = div()
        .id("tab-strip")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(TAB_GAP))
        .min_w_0()
        .when(overflow, |el| el.child(scroll_arrow(look, false, root)))
        .child(tab_list)
        .when(overflow, |el| el.child(scroll_arrow(look, true, root)));
    // After layout: whether the tabs fit in the room the strip got. The
    // tabs keep their width, so the strip is narrower than its tabs only
    // when the row is full; a change shows or hides the arrows in the
    // next frame.
    let measure = {
        let handle = strip.scroll_handle().clone();
        let cell = strip.overflow_cell();
        let root_id = root.entity_id();
        move |bounds: Vec<gpui::Bounds<gpui::Pixels>>, _: &mut Window, cx: &mut App| {
            let Some(strip_box) = bounds.first() else {
                return;
            };
            let (mut content, mut n) = (0.0, 0);
            while let Some(b) = handle.bounds_for_item(n) {
                content += f32::from(b.size.width);
                n += 1;
            }
            content += TAB_GAP * n.saturating_sub(1) as f32;
            let now = content > f32::from(strip_box.size.width) + 0.5;
            if now != cell.get() {
                cell.set(now);
                cx.defer(move |cx| cx.notify(root_id));
            }
        }
    };
    div()
        .flex_none()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .on_children_prepainted(measure)
                .id("tab-row")
                .debug_selector(|| "tab-row".into())
                .w_full()
                .h(px(TAB_ROW_HEIGHT))
                .px(px(TAB_ROW_PAD_X))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(TAB_GAP))
                .overflow_hidden()
                .bg(look.color(TokenKey::Chrome))
                .on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, cx| {
                    drag_press(event.click_count, window, cx)
                })
                .child(tab_strip)
                .child(new_tab_button(look))
                .child(div().flex_1())
                .child(run_pill(look, cx)),
        )
        .child(hairline(look))
        .into_any_element()
}
