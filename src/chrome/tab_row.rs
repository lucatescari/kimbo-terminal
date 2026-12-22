//! The tab row under the title bar: pill tabs with their index,
//! name, dot slot ([`TabDot`]: Claude's activity and the tab's badge) and
//! close button, and the new tab button. Drawn every frame from the
//! window's tabs as [`TabInfo`]s; the tabs' widths and motion in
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
    div, point, px, size, svg, Animation, AnimationExt as _, AnyElement, App, BoxShadow, Context,
    Div, Entity, FontWeight, Hsla, MouseButton, MouseDownEvent, Pixels, Point, Role, Stateful,
    Transformation, Window,
};
use kimbo_config::look::{GEIST, GEIST_MONO};
use kimbo_core::workspace::TabId;

use super::tab_drag::{Preview, TabStrip, ARROW_BUTTON};
use super::tab_info::{TabDot, TabInfo};
use super::tab_motion::{fitted_width, strip_room, Frame, Ghost, LiveTab, Slot};
use super::tab_rename::{self, RenameHandlers, TabRename};
use super::{drag_press, hairline};
use crate::keys::keymap::with_chord;
use crate::look::metrics::{
    ACTIVITY_DOT, ACTIVITY_DOT_RING, ACTIVITY_DOT_RING_ALPHA, BREATH_MIN_OPACITY, BREATH_MIN_SCALE,
    BUSY_BREATH_MS, ICON_SIZE, LINE, NEW_TAB_BUTTON, TAB_ACTIVE_PAD_RIGHT, TAB_CLOSE,
    TAB_CLOSE_ICON, TAB_GAP, TAB_HEIGHT, TAB_INDEX_GAP, TAB_PAD_LEFT, TAB_ROW_HEIGHT,
    TAB_ROW_PAD_X, TAB_WAITING_FILL_ALPHA, WAITING_BREATH_MS,
};
use crate::look::ui::{icon, tooltip};
use crate::look::{text, Icon, Look, TokenKey};
use crate::ui::probe::Probe;
use crate::{CloseTab, NewTab};

/// What the tab row's controls do on its view `V`.
pub struct TabRowHandlers<V> {
    /// The pointer entered (`true`) or left tab `ix`.
    pub hover: fn(&mut V, usize, bool, &mut Context<V>),
    /// A press on tab `ix` at window x: its release selects the tab.
    pub press: fn(&mut V, usize, f32),
    /// A double click on tab `ix`: start renaming it.
    pub rename: fn(&mut V, usize, &mut Window, &mut Context<V>),
    /// A right click on tab `ix` at a window position: open its menu.
    pub menu: fn(&mut V, usize, Point<Pixels>, &mut Context<V>),
    /// A click on tab `ix`'s close button.
    pub close: fn(&mut V, usize, &mut Window, &mut Context<V>),
    /// A click on an overflow arrow (`true`: the right one).
    pub scroll: fn(&mut V, bool, &mut Context<V>),
    /// The tab list scrolled.
    pub wheel: fn(&mut V, &mut Context<V>),
    /// The rename field's handlers.
    pub edit: RenameHandlers<V>,
}

impl<V> Clone for TabRowHandlers<V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V> Copy for TabRowHandlers<V> {}

/// Test lookup key of a closed tab while it shrinks out.
pub const TAB_CLOSING: &str = "tab-closing";

/// Every tab keeps the close button's place, so its right padding is the
/// one beside the button.
const TAB_CLOSE_PAD_RIGHT: f32 = TAB_ACTIVE_PAD_RIGHT;
/// The dragged tab lifts: slightly transparent, with a soft shadow (no
/// scale: gpui has none for a laid-out element).
const DRAGGED_OPACITY: f32 = 0.92;
const DRAGGED_SHADOW_Y: f32 = 4.0;
const DRAGGED_SHADOW_BLUR: f32 = 16.0;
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
    /// motion only where it is seen).
    still: bool,
}

/// A breathing dot's shape: a circle filling its box, drawn in the text
/// colour.
const DOT_SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 6 6"><circle cx="3" cy="3" r="3" fill="black"/></svg>"#;

/// One breath at `t` of its cycle: 0 at the ends, 1 halfway.
fn breath(t: f32) -> f32 {
    (1.0 - (std::f32::consts::TAU * t).cos()) / 2.0
}

/// A breathing dot redraws at most this often: each step redraws the whole
/// window, for as long as a program is busy.
const BREATH_FPS: f32 = 30.0;

/// A breathing dot's pose at breath `f`: scaled about its centre at paint
/// time and faded. Animating the element's size instead snapped it to
/// whole device pixels: a 12 px dot stepped through four sizes, and the odd
/// ones sat half a pixel off centre, so it wobbled and stuttered.
fn breath_pose(f: f32) -> Transformation {
    let scale = 1.0 - (1.0 - BREATH_MIN_SCALE) * f;
    Transformation::scale(size(scale, scale)).with_alpha(1.0 - (1.0 - BREATH_MIN_OPACITY) * f)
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
    let inner: AnyElement = match breathe.filter(|_| !motion.still) {
        Some(ms) => svg()
            .data(DOT_SVG)
            .flex_none()
            .size(px(ACTIVITY_DOT))
            .text_color(look.color(key))
            .with_animation(
                ("tab-dot-breath", ms as usize),
                Animation::new(Duration::from_millis(ms))
                    .repeat()
                    .with_max_fps(BREATH_FPS),
                |el, t| el.with_transformation(breath_pose(breath(t))),
            )
            .into_any_element(),
        None => div()
            .flex_none()
            .size(px(ACTIVITY_DOT))
            .rounded_full()
            .bg(look.color(key))
            .into_any_element(),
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

/// A tab's dot in words: what VoiceOver reads and the palette shows. Any
/// program can raise one, so it names none.
pub fn dot_label(dot: TabDot) -> &'static str {
    match dot {
        TabDot::None => "",
        TabDot::Idle => "Idle",
        TabDot::Busy => "Busy",
        TabDot::Bell => "Bell rang",
        TabDot::Stop => "Finished",
        TabDot::Perm => "Needs you",
        TabDot::Waiting => "Waiting for you",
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
fn tab_shell(
    el: Stateful<Div>,
    slot: &Slot,
    fill: Option<Hsla>,
    look: &Look,
    content: Vec<AnyElement>,
) -> Stateful<Div> {
    let shown = slot.content;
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
        .when(slot.active * shown > 0.0, |el| {
            el.child(ring(faded(
                look.color(TokenKey::Border),
                slot.active * shown,
            )))
        })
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

/// A tab's fill at `active` (0 to 1): the theme's `tab` on the active
/// tab, `hover` under the pointer on the others.
fn tab_fill(look: &Look, active: f32) -> Hsla {
    blend(
        look.color(TokenKey::Hover),
        look.color(TokenKey::Tab),
        active,
    )
}

/// A tab's name at `active` (0 to 1): `tab-fg-2`, then `tab-fg`.
fn tab_label_colour(look: &Look, active: f32) -> Hsla {
    blend(
        look.color(TokenKey::TabFg2),
        look.color(TokenKey::TabFg),
        active,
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
#[expect(
    clippy::too_many_arguments,
    reason = "one tab is drawn from its slot, drag, rename and motion state and the window"
)]
fn tab<V: 'static>(
    tabs: &[TabInfo],
    ix: usize,
    slot: &Slot,
    dragging: bool,
    look: &Look,
    editor: Option<Stateful<Div>>,
    root: &Entity<V>,
    on: TabRowHandlers<V>,
    window: &Window,
    motion: Motion,
) -> Stateful<Div> {
    let dot = tabs[ix].dot;
    let dot_el = dot_slot(ix, dot, tabs[ix].dot_tooltip.clone(), look, motion);
    // Renaming: the name is edited in place, the close button makes room
    // and the outline lights up (`fg-2`).
    let renaming = editor.is_some();
    let show_close = show_close(tabs, ix) && !renaming;
    let fill = if dot == TabDot::Waiting {
        faded(look.color(TokenKey::Yellow), TAB_WAITING_FILL_ALPHA)
    } else {
        faded(tab_fill(look, slot.active), slot.highlight)
    };
    let label_colour = tab_label_colour(look, slot.active);
    let fg3 = look.color(TokenKey::Fg3);
    let close_hover = look.color(TokenKey::Active);
    let label = tabs[ix].label.clone();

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
        .on_click(move |_, window, cx| {
            on_close
                .update(cx, |this, cx| (on.close)(this, ix, window, cx))
                .ok();
        })
        .into_any_element()
    });
    // A button going away fades out without being one any more.
    let fading = (!show_close && !renaming && slot.close > 0.0).then_some((slot.close, look));
    let content: Vec<AnyElement> = vec![
        number(ix + 1, look, window).into_any_element(),
        match editor {
            Some(editor) => editor.into_any_element(),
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
        look,
        content,
    )
    .when(renaming, |el| el.child(ring(look.color(TokenKey::Fg2))))
    .cursor_pointer()
    // The dragged tab lifts.
    .when(dragging, |el| {
        el.opacity(DRAGGED_OPACITY).shadow(vec![BoxShadow {
            color: crate::look::system::shadow(DRAGGED_SHADOW_ALPHA),
            offset: point(px(0.0), px(DRAGGED_SHADOW_Y)),
            blur_radius: px(DRAGGED_SHADOW_BLUR),
            spread_radius: px(0.0),
            inset: false,
        }])
    })
    .on_hover(move |hovered: &bool, _, cx| {
        on_hover
            .update(cx, |this, cx| (on.hover)(this, ix, *hovered, cx))
            .ok();
    })
    // A press on a tab does not move the window: its release selects
    // the tab, unless the pointer dragged it ([`crate::chrome::tab_drag`]).
    .on_mouse_down(
        MouseButton::Left,
        move |event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let x = f32::from(event.position.x);
            // The second press of a double click renames the tab.
            if event.click_count == 2 {
                on_press
                    .update(cx, |this, cx| (on.rename)(this, ix, window, cx))
                    .ok();
                return;
            }
            on_press.update(cx, |this, _| (on.press)(this, ix, x)).ok();
        },
    )
    .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
        cx.stop_propagation();
        let at = event.position;
        on_menu
            .update(cx, |this, cx| (on.menu)(this, ix, at, cx))
            .ok();
    })
}

/// A closed tab shrinking out: what it showed last, not a control.
fn closing_tab(slot: &Slot, ghost: &Ghost, look: &Look, window: &Window) -> Stateful<Div> {
    let label_colour = tab_label_colour(look, ghost.active);
    let fill = faded(tab_fill(look, ghost.active), ghost.highlight);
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
        look,
        content,
    )
}

/// Whether tab `ix` shows its close button: in front or hovered, and not
/// the only tab.
fn show_close(tabs: &[TabInfo], ix: usize) -> bool {
    tabs.len() > 1 && (tabs[ix].active || tabs[ix].hovered)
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
/// `opacity` (its fade). It is a control exactly while it `shown`s: also while
/// it fades in, never while it fades out or at its end of the scroll,
/// where it keeps its place with no hover, click or pointer.
fn scroll_arrow<V: 'static>(
    look: &Look,
    right: bool,
    opacity: f32,
    shown: bool,
    root: &Entity<V>,
    scroll: fn(&mut V, bool, &mut Context<V>),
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
                    root.update(cx, |this, cx| scroll(this, right, cx)).ok();
                })
        })
        .child(icon(glyph, px(ICON_SIZE), look.color(TokenKey::Fg3)))
}

/// The tab in front and where it starts and ends in the strip.
fn active_span(tabs: &[TabInfo], frame: &Frame) -> Option<(TabId, f32, f32)> {
    let ix = tabs.iter().position(|tab| tab.active)?;
    let slot = frame.slots.iter().find(|slot| slot.tab == Some(ix))?;
    Some((tabs[ix].id, slot.left, slot.left + slot.width))
}

/// What the row's motion needs to know of each tab this frame.
fn live_tabs(
    tabs: &[TabInfo],
    rename: Option<&TabRename>,
    preview: Option<&Preview>,
    window: &Window,
    cx: &App,
) -> Vec<LiveTab> {
    // "Fit tabs to their titles": each tab needs its number and name at
    // their shaped widths (a tab being renamed keeps the shared width, so
    // the field has room).
    let fit_titles = crate::settings::current(cx).prefs.tabs_fit_titles;
    let fit = |ix: usize, label: &str| {
        if !fit_titles || rename.is_some_and(|r| r.tab() == tabs[ix].id) {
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
    (0..tabs.len())
        .map(|ix| {
            let label = tabs[ix].label.clone();
            LiveTab {
                id: tabs[ix].id,
                fit: fit(ix, &label),
                label,
                active: tabs[ix].active,
                hovered: tabs[ix].hovered,
                show_close: show_close(tabs, ix),
                shift: preview
                    .and_then(|p| p.shifts.get(ix).copied())
                    .unwrap_or(0.0),
                dragged: preview.is_some_and(|p| p.from == ix),
            }
        })
        .collect()
}

/// The tab row and its bottom line, for `root`'s `tabs`. The tabs scroll
/// sideways in their strip, with arrows at its ends when they do not fit
/// (`strip`). Its controls act on `root` through `on`.
// The row's per-frame state, passed through as is.
#[expect(
    clippy::too_many_arguments,
    reason = "the row is drawn from the tabs, their strip, rename state, the window and its handlers"
)]
pub fn tab_row<V: 'static>(
    tabs: &[TabInfo],
    strip: &mut TabStrip,
    rename: Option<&TabRename>,
    look: &Look,
    root: &Entity<V>,
    on: TabRowHandlers<V>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let reduce = crate::ui::motion::reduced(cx);
    let motion = Motion {
        reduce,
        still: reduce || !window.is_window_active() || !window.is_visible(),
    };
    let ids: Vec<TabId> = tabs.iter().map(|tab| tab.id).collect();
    let preview = strip.preview(&ids);
    let dragged = preview.as_ref().map(|p| p.from);
    let live = live_tabs(tabs, rename, preview.as_ref(), window, cx);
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
    let active = active_span(tabs, &frame);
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
                root.update(cx, |this, cx| (on.wheel)(this, cx)).ok();
            }
        })
        .children(
            frame
                .slots
                .iter()
                .map(|slot| match (slot.tab, &slot.ghost) {
                    (Some(ix), _) => {
                        let editor = rename
                            .filter(|r| r.tab() == tabs[ix].id)
                            .map(|r| tab_rename::editor(r, root, on.edit, cx));
                        tab(
                            tabs,
                            ix,
                            slot,
                            dragged == Some(ix),
                            look,
                            editor,
                            root,
                            on,
                            window,
                            motion,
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
            el.child(scroll_arrow(
                look, false, fades[0], shown[0], root, on.scroll,
            ))
        })
        .child(tab_list)
        .when(overflow, |el| {
            el.child(scroll_arrow(
                look, true, fades[1], shown[1], root, on.scroll,
            ))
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
                .child(new_tab_button(look)),
        )
        .child(hairline(look))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kimbo_config::look::{builtin, parse, resolve, Color};

    fn hsla(c: Color) -> Hsla {
        gpui::Rgba {
            r: f32::from(c.r) / 255.0,
            g: f32::from(c.g) / 255.0,
            b: f32::from(c.b) / 255.0,
            a: f32::from(c.a) / 255.0,
        }
        .into()
    }

    fn look_with(tokens: kimbo_config::look::Tokens) -> Look {
        let mut look = Look::builtin_default();
        look.theme.tokens = tokens;
        look
    }

    #[test]
    fn a_legacy_theme_colours_the_tabs_with_its_own_tab_keys() {
        let sparse = parse(include_bytes!(
            "../../tests/fixtures/themes/jack-o-lantern.json"
        ))
        .expect("fixture parses");
        let look = look_with(resolve(&sparse));
        let c = |s: &str| hsla(Color::parse(s).unwrap());
        assert_eq!(
            tab_label_colour(&look, 1.0),
            c("#ff8c2e"),
            "tab.activeForeground"
        );
        assert_eq!(
            tab_label_colour(&look, 0.0),
            c("#9a6f6a"),
            "tab.inactiveForeground"
        );
        assert_eq!(tab_fill(&look, 1.0), c("#2b1628"), "tab.activeBackground");
        assert_eq!(look.color(TokenKey::Border), c("#5c2c1c"), "panel.border");
    }

    #[test]
    fn a_theme_without_them_looks_as_before() {
        let look = look_with(builtin("kimbo-dark").unwrap().tokens);
        assert_eq!(tab_label_colour(&look, 1.0), look.color(TokenKey::Fg));
        assert_eq!(tab_label_colour(&look, 0.0), look.color(TokenKey::Fg2));
        assert_eq!(tab_fill(&look, 1.0), look.color(TokenKey::Hover));
        assert_eq!(tab_fill(&look, 0.0), look.color(TokenKey::Hover));
        assert_eq!(look.color(TokenKey::Border), look.color(TokenKey::Line));
    }
}
