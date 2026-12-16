//! The tab row under the title bar (spec 9): pill tabs with their index,
//! name, dot slot ([`TabDot`]: Claude's activity and the tab's badge) and
//! close button, the new tab button and the
//! "Run a command" pill. Drawn from the window's [`Tabs`] every frame;
//! which tab is hovered lives in `Tabs`, the tabs' widths and motion in
//! the window's [`TabStrip`] ([`super::tab_motion`]). Every tab is as wide
//! as the others and keeps the places of its dot and close button, so
//! nothing but opening, closing or dragging a tab moves one.
//!
//! A press on empty row space moves the window and a double-click runs the
//! title bar setting, as on the title bar. Every control stops the press so
//! it never starts a move.

use gpui::prelude::*;
use std::time::Duration;

use gpui::{
    div, linear_color_stop, linear_gradient, point, px, Animation, AnimationExt as _, AnyElement,
    App, BoxShadow, Div, Entity, FontWeight, Hsla, MouseButton, MouseDownEvent, Role, Stateful,
    Window,
};
use kimbo_config::look::{GEIST, GEIST_MONO};

use super::colors::{glass_pill, GlassPill};
use super::tab_motion::{fitted_width, strip_room, Ghost, LiveTab, Slot};
use super::tab_rename::{self, TabRename};
use super::{drag_press, hairline};
use crate::keys::keymap::{chord_for_action, with_chord};
use crate::look::metrics::{
    ACTIVITY_DOT, ACTIVITY_DOT_RING, ACTIVITY_DOT_RING_ALPHA, BREATH_MIN_OPACITY, BREATH_MIN_SCALE,
    BUSY_BREATH_MS, ICON_SIZE, LINE, NEW_TAB_BUTTON, RUN_PILL_GAP, RUN_PILL_HEIGHT,
    RUN_PILL_PAD_LEFT, RUN_PILL_PAD_RIGHT, RUN_PILL_WIDTH, TAB_ACTIVE_PAD_RIGHT, TAB_CLOSE,
    TAB_CLOSE_ICON, TAB_GAP, TAB_HEIGHT, TAB_INDEX_GAP, TAB_PAD_LEFT, TAB_ROW_HEIGHT,
    TAB_ROW_PAD_X, TAB_WAITING_FILL_ALPHA, WAITING_BREATH_MS,
};
use crate::look::ui::{icon, key_cap, tooltip};
use crate::look::widgets::probe::Probe;
use crate::look::{text, Icon, Look, TokenKey};
use crate::tab_drag::{TabStrip, ARROW_BUTTON};
use crate::tabs::{TabDot, Tabs};
use crate::{CloseTab, KimboWindow, NewTab, ToggleCommandPalette};

/// The text of the command pill.
pub const RUN_COMMAND_TEXT: &str = "Run a command";

/// Test lookup key of a closed tab while it shrinks out.
pub const TAB_CLOSING: &str = "tab-closing";

/// Every tab keeps the close button's place, so its right padding is the
/// one beside the button.
const TAB_CLOSE_PAD_RIGHT: f32 = TAB_ACTIVE_PAD_RIGHT;
/// The dragged tab (today's `.tab.dragging`: `opacity: 0.92`,
/// `box-shadow: 0 4px 16px rgba(0, 0, 0, 0.35)`; its `scale(1.04)` has no
/// gpui counterpart for a laid-out element).
const DRAGGED_OPACITY: f32 = 0.92;
const DRAGGED_SHADOW_Y: f32 = 4.0;
const DRAGGED_SHADOW_BLUR: f32 = 16.0;
/// The glass tab's small drop shadow (Glass tabs).
const GLASS_SHADOW_Y: f32 = 1.0;
const GLASS_SHADOW_BLUR: f32 = 3.0;
const DRAGGED_SHADOW_ALPHA: f32 = 0.35;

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

/// `a` to `b` by `t` (0 to 1).
fn blend(a: Hsla, b: Hsla, t: f32) -> Hsla {
    if t <= 0.0 {
        a
    } else if t >= 1.0 {
        b
    } else {
        super::mix(a.to_rgb(), b.to_rgb(), t).into()
    }
}

/// `colour` with its alpha scaled by `t`.
fn faded(mut colour: Hsla, t: f32) -> Hsla {
    colour.a *= t.clamp(0.0, 1.0);
    colour
}

/// The shell every tab, open or closing, is drawn in: `slot`'s width
/// (its whole footprint, from exactly 0: the shell has no padding of its
/// own), margins and drag shift, the pill's fill and ring. `content` is
/// laid out inside at the tab's full width, with the padding, and
/// clipped by the shell while it grows in or shrinks out, so nothing is
/// squashed; it and the fill and ring fade with `slot.content`.
///
/// With `glass` (Glass tabs on) the tab in front looks like glass, to the
/// degree it is in front (`slot.active`): a gradient from
/// [`GlassPill::top`] to [`GlassPill::bottom`] instead of the flat fill, a
/// 1 px highlight just inside the ring along the top edge, a `line-strong` ring and a small
/// drop shadow. A hovered tab behind keeps the flat fill.
fn tab_shell(
    el: Stateful<Div>,
    slot: &Slot,
    fill: Option<Hsla>,
    glass: Option<&GlassPill>,
    look: &Look,
    content: Vec<AnyElement>,
) -> Stateful<Div> {
    let shown = slot.content;
    let front = slot.active * shown;
    let glass = glass.filter(|_| front > 0.0);
    // The glass takes over the fill as the tab comes to the front.
    let fill = match glass {
        Some(_) => fill.map(|f| faded(f, 1.0 - slot.active)),
        None => fill,
    };
    let ring_colour = match glass {
        Some(g) => Hsla::from(g.ring),
        None => look.color(TokenKey::Line),
    };
    el.relative()
        .when(slot.shift != 0.0, |el| el.left(px(slot.shift)))
        .when(slot.margin_left != 0.0, |el| el.ml(px(slot.margin_left)))
        .when(slot.margin_right != 0.0, |el| el.mr(px(slot.margin_right)))
        .flex_none()
        .w(px(slot.width))
        .h(px(TAB_HEIGHT))
        .overflow_hidden()
        .rounded_full()
        .when_some(fill, |el, fill| el.bg(faded(fill, shown)))
        .when_some(glass, |el, g| {
            let at = |c: gpui::Rgba| faded(c.into(), front);
            el.shadow(vec![BoxShadow {
                color: at(g.shadow),
                offset: point(px(0.0), px(GLASS_SHADOW_Y)),
                blur_radius: px(GLASS_SHADOW_BLUR),
                spread_radius: px(0.0),
                inset: false,
            }])
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(at(g.top), 0.0),
                        linear_color_stop(at(g.bottom), 1.0),
                    )),
            )
            // Just inside the ring, so the ring does not cover it.
            .child(
                div()
                    .absolute()
                    .top(px(LINE))
                    .left(px(LINE))
                    .right(px(LINE))
                    .bottom(px(LINE))
                    .rounded_full()
                    .border_t(px(LINE))
                    .border_color(at(g.highlight)),
            )
        })
        .when(front > 0.0, |el| el.child(ring(faded(ring_colour, front))))
        .child(
            div()
                .flex_none()
                .w(px(slot.full_width))
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(TAB_INDEX_GAP))
                .pl(px(TAB_PAD_LEFT))
                .pr(px(TAB_CLOSE_PAD_RIGHT))
                .when(shown < 1.0, |el| el.opacity(shown))
                .children(content),
        )
}

/// The tab's number at its shaped width (`text::exact_width`).
fn number(n: usize, look: &Look, window: &Window) -> Div {
    let index = n.to_string();
    let width = text::shaped_width(window, &index, GEIST_MONO, 11.0, FontWeight::NORMAL);
    text::exact_width(
        text::mono_meta(div())
            .whitespace_nowrap()
            .text_color(look.color(TokenKey::Fg3))
            .child(index),
        width,
    )
}

/// The name, in the room the tab leaves it, cut with an ellipsis.
fn name(label: String, colour: Hsla) -> Div {
    text::desc(div())
        .flex_1()
        .min_w_0()
        .truncate()
        .text_color(colour)
        .child(label)
}

/// The close button's place: always kept, so the name never moves when
/// the button shows; the button itself only while it shows.
fn close_slot(button: Option<AnyElement>, fading: Option<(f32, &Look)>) -> Div {
    div()
        .flex_none()
        .size(px(TAB_CLOSE))
        .children(button)
        .when_some(fading, |el, (opacity, look)| {
            el.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(opacity)
                    .child(icon(
                        Icon::Close,
                        px(TAB_CLOSE_ICON),
                        look.color(TokenKey::Fg3),
                    )),
            )
        })
}

// The row's per-frame state, passed through as is.
#[allow(clippy::too_many_arguments)]
fn tab(
    tabs: &Tabs,
    ix: usize,
    slot: &Slot,
    dragging: bool,
    look: &Look,
    editor: Option<Stateful<Div>>,
    root: &Entity<KimboWindow>,
    window: &Window,
    motion: Motion,
    cx: &App,
) -> Stateful<Div> {
    let dot = tabs.dot(ix, cx);
    let dot_el = dot_slot(ix, dot, tabs.dot_tooltip(ix, cx), look, motion);
    let show_close = show_close(tabs, ix);
    let fill = if dot == TabDot::Waiting {
        faded(look.color(TokenKey::Yellow), TAB_WAITING_FILL_ALPHA)
    } else {
        faded(look.color(TokenKey::Hover), slot.highlight)
    };
    // Glass tabs: the tab in front looks like glass (a waiting tab keeps
    // its yellow).
    let glass = (crate::settings::current(cx).prefs.glass_tabs && dot != TabDot::Waiting)
        .then(|| glass_pill(look));
    let label_colour = blend(
        look.color(TokenKey::Fg2),
        look.color(TokenKey::Fg),
        slot.active,
    );
    let fg3 = look.color(TokenKey::Fg3);
    let close_hover = look.color(TokenKey::Active);
    let label = tabs.label(ix);

    let on_hover = root.downgrade();
    let on_press = root.downgrade();
    let on_close = root.downgrade();
    let on_menu = root.downgrade();
    let close = show_close.then(|| {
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
        .cursor_pointer()
        .opacity(slot.close)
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
        })
        .into_any_element()
    });
    // A button going away fades out without being one any more.
    let fading = (!show_close && slot.close > 0.0).then_some((slot.close, look));
    let content: Vec<AnyElement> = vec![
        number(ix + 1, look, window).into_any_element(),
        // The rename field may shrink to the room the tab has.
        match editor {
            Some(editor) => editor.flex_shrink(1.0).min_w_0().into_any_element(),
            None => name(label, label_colour)
                .debug_selector(move || tab_label_selector(ix))
                .probe(tab_label_selector(ix))
                .into_any_element(),
        },
        // The dot's place is kept too.
        match dot_el {
            Some(dot) => dot,
            None => div().flex_none().size(px(ACTIVITY_DOT)).into_any_element(),
        },
        close_slot(close, fading).into_any_element(),
    ];
    tab_shell(
        div()
            .id(("tab", ix))
            .debug_selector(move || tab_selector(ix))
            .probe(tab_selector(ix)),
        slot,
        Some(fill),
        glass.as_ref(),
        look,
        content,
    )
    // Today's `.tab { cursor: pointer }`.
    .cursor_pointer()
    // The dragged tab lifts (today's `.tab.dragging`).
    .when(dragging, |el| {
        el.opacity(DRAGGED_OPACITY).shadow(vec![BoxShadow {
            color: gpui::hsla(0.0, 0.0, 0.0, DRAGGED_SHADOW_ALPHA),
            offset: point(px(0.0), px(DRAGGED_SHADOW_Y)),
            blur_radius: px(DRAGGED_SHADOW_BLUR),
            spread_radius: px(0.0),
            inset: false,
        }])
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
}

/// A closed tab shrinking out: what it showed last, not a control.
fn closing_tab(slot: &Slot, ghost: &Ghost, look: &Look, window: &Window) -> Stateful<Div> {
    let label_colour = blend(
        look.color(TokenKey::Fg2),
        look.color(TokenKey::Fg),
        ghost.active,
    );
    let fill = faded(look.color(TokenKey::Hover), ghost.highlight);
    let fading = (ghost.close > 0.0).then_some((ghost.close, look));
    // Its number keeps its place but is not drawn: the tabs after it
    // were renumbered at once, so it would repeat its neighbour's.
    let content: Vec<AnyElement> = vec![
        number(ghost.number, look, window)
            .opacity(0.0)
            .into_any_element(),
        name(ghost.label.clone(), label_colour).into_any_element(),
        div().flex_none().size(px(ACTIVITY_DOT)).into_any_element(),
        close_slot(None, fading).into_any_element(),
    ];
    tab_shell(
        stop_press(
            div()
                .id(("tab-closing", ghost.number))
                .debug_selector(|| TAB_CLOSING.into()),
        )
        .probe(TAB_CLOSING),
        slot,
        Some(fill),
        None,
        look,
        content,
    )
}

/// Whether tab `ix` shows its close button: in front or hovered, and not
/// the only tab (parity).
fn show_close(tabs: &Tabs, ix: usize) -> bool {
    tabs.len() > 1 && (ix == tabs.active() || tabs.is_hovered(ix))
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
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(icon(Icon::Plus, px(ICON_SIZE), look.color(TokenKey::Fg3)))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(NewTab), cx))
}

/// An overflow arrow at one end of the tab strip (the new tab button's
/// look): scrolls the strip by one tab toward its side. Drawn at
/// `opacity` (its fade). It is a control exactly while it `shown`s, as
/// today's arrow is clickable the moment it gets `.visible`: also while
/// it fades in, never while it fades out or at its end of the scroll,
/// where it keeps its place with no hover, click or pointer.
fn scroll_arrow(
    look: &Look,
    right: bool,
    opacity: f32,
    shown: bool,
    root: &Entity<KimboWindow>,
) -> Stateful<Div> {
    let hover = look.color(TokenKey::Hover);
    let (id, label, glyph) = if right {
        ("tab-scroll-right", "Scroll tabs right", Icon::ChevronRight)
    } else {
        ("tab-scroll-left", "Scroll tabs left", Icon::ChevronLeft)
    };
    let root = root.downgrade();
    let live = shown;
    stop_press(div().id(id).debug_selector(move || id.into()))
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(ARROW_BUTTON))
        .rounded_full()
        .opacity(opacity.clamp(0.0, 1.0))
        .when(live, |el| {
            el.hover(move |style| style.bg(hover))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let _ = root.update(cx, |this, cx| this.scroll_tabs(right, cx));
                })
        })
        .child(icon(glyph, px(ICON_SIZE), look.color(TokenKey::Fg3)))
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
    strip: &mut TabStrip,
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
    let dragged = preview.as_ref().map(|p| p.from);
    // "Fit tabs to their titles": each tab needs its number and name at
    // their shaped widths (a tab being renamed keeps the shared width, so
    // the field has room).
    let fit_titles = crate::settings::current(cx).prefs.tabs_fit_titles;
    let fit = |ix: usize, label: &str| {
        if !fit_titles || rename.is_some_and(|r| r.tab() == tabs.id(ix)) {
            return None;
        }
        let number = text::shaped_width(
            window,
            &(ix + 1).to_string(),
            GEIST_MONO,
            11.0,
            FontWeight::NORMAL,
        );
        let label = text::shaped_width(window, label, GEIST, 13.0, FontWeight::NORMAL);
        Some(fitted_width(f32::from(number), f32::from(label)))
    };
    let live: Vec<LiveTab> = (0..tabs.len())
        .map(|ix| {
            let label = tabs.label(ix);
            LiveTab {
                id: tabs.id(ix),
                fit: fit(ix, &label),
                label,
                active: ix == tabs.active(),
                hovered: tabs.is_hovered(ix),
                show_close: show_close(tabs, ix),
                shift: shift(ix),
                dragged: dragged == Some(ix),
            }
        })
        .collect();
    // Whether the tabs fit and how wide they are comes from the window's
    // width alone, in this frame: no frame waits on the last one's layout,
    // so a resize never shows a frame of tabs that do not fit.
    let room = strip_room(f32::from(window.viewport_size().width));
    let layout = strip.lay_out(room, tabs.len());
    let now = cx.background_executor().now();
    let frame = strip
        .tab_motion_mut()
        .frame(&live, layout.tab_width, room, now, !motion.still);
    if frame.running {
        window.request_animation_frame();
    }
    let active = (!tabs.is_empty())
        .then(|| {
            frame
                .slots
                .iter()
                .find(|slot| slot.tab == Some(tabs.active()))
                .map(|slot| (tabs.id(tabs.active()), slot.left, slot.left + slot.width))
        })
        .flatten();
    strip.place(
        room,
        tabs.len(),
        layout,
        frame.extent,
        active,
        frame.running,
    );
    let tab_list = div()
        .id("tab-list")
        .debug_selector(|| "tab-list".into())
        .flex()
        .flex_row()
        .items_center()
        .gap(px(TAB_GAP))
        .min_w_0()
        // Overflowing, the list is exactly as wide as the room it is seen
        // through, so the arrows and the scroll range never depend on how
        // the row's flex layout shared out the room.
        .when(layout.overflow, |el| el.flex_none().w(px(layout.view)))
        .overflow_x_scroll()
        .track_scroll(strip.scroll_handle())
        .on_scroll({
            let root = root.downgrade();
            move |_, _, cx| {
                // The arrows follow the scroll in the next frame.
                let _ = root.update(cx, |this, cx| {
                    this.tab_wheel();
                    cx.notify();
                });
            }
        })
        .children(
            frame
                .slots
                .iter()
                .map(|slot| match (slot.tab, &slot.ghost) {
                    (Some(ix), _) => {
                        let editor = rename
                            .filter(|r| r.tab() == tabs.id(ix))
                            .map(|r| tab_rename::editor(r, look, root, window, cx));
                        tab(
                            tabs,
                            ix,
                            slot,
                            dragged == Some(ix),
                            look,
                            editor,
                            root,
                            window,
                            motion,
                            cx,
                        )
                    }
                    (None, Some(ghost)) => closing_tab(slot, ghost, look, window),
                    (None, None) => unreachable!("a slot is a tab or a closing tab"),
                }),
        );
    let overflow = layout.overflow;
    let (fades, fading) = strip.arrow_fades(layout, frame.extent, now, !motion.still);
    if fading {
        window.request_animation_frame();
    }
    let shown = [strip.arrow_shown(false), strip.arrow_shown(true)];
    let tab_strip = div()
        .id("tab-strip")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(TAB_GAP))
        .min_w_0()
        // While the tabs overflow both arrows keep their room, shown or
        // not, so an arrow fading in or out never moves a tab.
        .when(overflow, |el| {
            el.child(scroll_arrow(look, false, fades[0], shown[0], root))
        })
        .child(tab_list)
        .when(overflow, |el| {
            el.child(scroll_arrow(look, true, fades[1], shown[1], root))
        });
    div()
        .flex_none()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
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
