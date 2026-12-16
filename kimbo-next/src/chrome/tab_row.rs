//! The tab row under the title bar (spec 9): pill tabs with their index,
//! name, activity dot and close button, the new tab button and the
//! "Run a command" pill. Drawn from the window's [`Tabs`] every frame; the
//! only state it keeps (which tab is hovered) lives in `Tabs`.
//!
//! A press on empty row space moves the window and a double-click runs the
//! title bar setting, as on the title bar. Every control stops the press so
//! it never starts a move.

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, Div, Entity, FontWeight, MouseButton, MouseDownEvent, Role, Stateful,
    Window,
};
use kimbo_config::look::{GEIST, GEIST_MONO};

use super::tab_rename::{self, TabRename};
use super::{drag_press, hairline};
use crate::keys::keymap::{chord_for_action, with_chord};
use crate::look::metrics::{
    ACTIVITY_DOT, ICON_SIZE, LINE, NEW_TAB_BUTTON, RUN_PILL_GAP, RUN_PILL_HEIGHT,
    RUN_PILL_PAD_LEFT, RUN_PILL_PAD_RIGHT, RUN_PILL_WIDTH, TAB_ACTIVE_PAD_RIGHT, TAB_CLOSE,
    TAB_CLOSE_ICON, TAB_GAP, TAB_HEIGHT, TAB_INACTIVE_PAD_RIGHT, TAB_INDEX_GAP,
    TAB_LABEL_MAX_WIDTH, TAB_PAD_LEFT, TAB_ROW_HEIGHT, TAB_ROW_PAD_X,
};
use crate::look::ui::{icon, key_cap, tooltip};
use crate::look::{text, Icon, Look, TokenKey};
use crate::tab_drag::{TabStrip, ARROW_BUTTON};
use crate::tabs::Tabs;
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

fn tab(
    tabs: &Tabs,
    ix: usize,
    shift: f32,
    look: &Look,
    editor: Option<Div>,
    root: &Entity<KimboWindow>,
    window: &Window,
) -> Stateful<Div> {
    let active = ix == tabs.active();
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
        .when(active || hovered, |el| el.bg(look.color(TokenKey::Hover)))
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
        .when(tabs.has_activity(ix), |el| {
            el.child(
                div()
                    .flex_none()
                    .size(px(ACTIVITY_DOT))
                    .rounded_full()
                    .bg(look.color(TokenKey::Fg)),
            )
        })
        .when(show_close, |el| {
            el.child(
                stop_press(
                    div()
                        .id(("tab-close", ix))
                        .debug_selector(move || tab_close_selector(ix)),
                )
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
            tab(tabs, ix, shift(ix), look, editor, root, window)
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
