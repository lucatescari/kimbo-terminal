//! The select and its listbox.
//!
//! Closed: a 210 x 34 box with the chosen label and a chevron
//! (`Role::ComboBox`). Click, Space, Enter or Down opens the listbox: a
//! popover drawn with `deferred(anchored())`, so no ancestor clips it (a
//! scrolling settings page included), 6 below the select, or 6 above when
//! below it would come closer than 16 to the window's bottom edge. In the
//! listbox Up and Down move the highlight (clamped), Enter picks, Escape
//! closes the listbox only, a click outside closes it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    actions, anchored, canvas, deferred, div, point, px, radians, svg, App, Bounds, ClickEvent,
    Context, Div, ElementId, EventEmitter, FocusHandle, Focusable, KeyBinding, MouseDownEvent,
    Pixels, Render, Role, SharedString, Stateful, Subscription, Transformation, Window,
};

use super::motion::{self, MotionState};
use super::{context, swallow_mouse, tokens, FocusNext, FocusPrev, Probe};
use crate::look::metrics::{
    ICON_SIZE, LINE, LISTBOX_OFFSET, LISTBOX_OPTION_HEIGHT, LISTBOX_PAD, LISTBOX_WINDOW_MARGIN,
    RADIUS_PILL, RADIUS_POPOVER, RADIUS_ROW_TIGHT, SELECT_GAP, SELECT_HEIGHT, SELECT_PAD_LEFT,
    SELECT_PAD_RIGHT, SELECT_WIDTH,
};
use crate::look::ui::{floating_layer, icon};
use crate::look::{current, text, Icon, Look, TokenKey};

pub const SELECT_CONTEXT: &str = "Select";

/// The compact select of a toolbar (the theme filter): a 140 x 36 pill
/// with a 1 px `line` ring, padding 0 10 0 14, gap 8, 13 px text.
const COMPACT_WIDTH: f32 = 140.0;
const COMPACT_HEIGHT: f32 = 36.0;
const COMPACT_PAD_LEFT: f32 = 14.0;
const COMPACT_PAD_RIGHT: f32 = 10.0;
const COMPACT_GAP: f32 = 8.0;
pub const LISTBOX_CONTEXT: &str = "Listbox";

actions!(
    select,
    [
        /// Open the listbox (space, enter, down).
        Open,
        /// Highlight the option above (up).
        HighlightPrev,
        /// Highlight the option below (down).
        HighlightNext,
        /// Pick the highlighted option (enter).
        Pick,
        /// Close the listbox, nothing picked (escape).
        Close,
    ]
);

pub(super) fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("space", Open, Some(SELECT_CONTEXT)),
        KeyBinding::new("enter", Open, Some(SELECT_CONTEXT)),
        KeyBinding::new("down", Open, Some(SELECT_CONTEXT)),
        KeyBinding::new("up", HighlightPrev, Some(LISTBOX_CONTEXT)),
        KeyBinding::new("down", HighlightNext, Some(LISTBOX_CONTEXT)),
        KeyBinding::new("enter", Pick, Some(LISTBOX_CONTEXT)),
        KeyBinding::new("escape", Close, Some(LISTBOX_CONTEXT)),
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectEvent {
    /// The user picked another value.
    Changed(SharedString),
}

/// A select over `(value, label)` options. Debug selectors
/// `select:<aria label>`, `listbox:<aria label>`.
pub struct Select {
    focus: FocusHandle,
    aria_label: SharedString,
    options: Vec<(SharedString, SharedString)>,
    value: SharedString,
    open: bool,
    /// Drawn as [`Select::compact`].
    compact: bool,
    highlight: usize,
    /// Where the closed box was last drawn, in window coordinates.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The box's hover, press, focus ring and chevron.
    motion: MotionState,
    /// The listbox's entry and exit and its sliding highlight.
    listbox_motion: MotionState,
    /// Where the listbox was last placed (its top, and whether above the
    /// box), for its exit frames.
    placed: Option<(f32, bool)>,
    _blur: Option<Subscription>,
}

impl EventEmitter<SelectEvent> for Select {}

impl Focusable for Select {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Where the listbox's top edge goes for a select drawn at `select` in a
/// window `window_h` high, the listbox `height` high: [`LISTBOX_OFFSET`]
/// below, or that far above when below would come within
/// [`LISTBOX_WINDOW_MARGIN`] of the bottom edge; never above the margin at
/// the top.
pub fn listbox_top(select: Bounds<Pixels>, height: f32, window_h: f32) -> f32 {
    let below = f32::from(select.bottom()) + LISTBOX_OFFSET;
    let top = if below + height > window_h - LISTBOX_WINDOW_MARGIN {
        f32::from(select.top()) - LISTBOX_OFFSET - height
    } else {
        below
    };
    top.max(LISTBOX_WINDOW_MARGIN)
}

impl Select {
    pub fn new(
        aria_label: impl Into<SharedString>,
        options: Vec<(SharedString, SharedString)>,
        value: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        Select {
            focus: cx.focus_handle().tab_stop(true),
            aria_label: aria_label.into(),
            options,
            value,
            open: false,
            compact: false,
            highlight: 0,
            bounds: Rc::new(Cell::new(None)),
            motion: MotionState::new(),
            listbox_motion: MotionState::new(),
            placed: None,
            _blur: None,
        }
    }

    /// The toolbar look: a 140 x 36 pill with a `line` ring.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// The label of the chosen option (the value when none matches).
    pub fn label(&self) -> SharedString {
        self.selected_index()
            .map(|i| self.options[i].1.clone())
            .unwrap_or_else(|| self.value.clone())
    }

    pub fn value(&self) -> SharedString {
        self.value.clone()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Shows `value` (no event).
    pub fn set_value(&mut self, value: SharedString, cx: &mut Context<Self>) {
        self.value = value;
        cx.notify();
    }

    pub fn set_options(
        &mut self,
        options: Vec<(SharedString, SharedString)>,
        cx: &mut Context<Self>,
    ) {
        self.options = options;
        self.highlight = self.highlight.min(self.options.len().saturating_sub(1));
        cx.notify();
    }

    fn selected_index(&self) -> Option<usize> {
        self.options.iter().position(|(v, _)| *v == self.value)
    }

    fn open_listbox(&mut self, cx: &mut Context<Self>) {
        if self.options.is_empty() {
            return;
        }
        self.open = true;
        self.highlight = self.selected_index().unwrap_or(0);
        // It enters anew: from nothing, its highlight already in place.
        self.listbox_motion.reset();
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            cx.notify();
        }
    }

    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.open = false;
        if let Some((value, _)) = self.options.get(ix) {
            if *value != self.value {
                self.value = value.clone();
                cx.emit(SelectEvent::Changed(self.value.clone()));
            }
        }
        cx.notify();
    }

    fn listbox_height(&self) -> f32 {
        self.options.len() as f32 * LISTBOX_OPTION_HEIGHT + 2.0 * LISTBOX_PAD + 2.0 * LINE
    }

    /// Option `ix` of the listbox.
    fn option(
        &self,
        ix: usize,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let option_label = &self.options[ix].1;
        let is_selected = self.selected_index() == Some(ix);
        let lit = ix == self.highlight;
        let fg = if lit || is_selected {
            TokenKey::Fg
        } else {
            TokenKey::Fg2
        };
        let fg = look.color(fg);
        let mut option = text::desc(div())
            .id(ElementId::NamedInteger("option".into(), ix as u64))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(SELECT_GAP))
            .h(px(LISTBOX_OPTION_HEIGHT))
            .px(px(10.0))
            .rounded(px(RADIUS_ROW_TIGHT))
            .text_color(fg)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(option_label.clone()),
            )
            .when(is_selected, |el| {
                el.child(icon(Icon::Check, px(ICON_SIZE), fg))
            });
        if self.open {
            option = super::cursor::set(
                option,
                super::cursor::control(false),
                format!("option:{option_label}"),
                window,
            );
            option = option
                .role(Role::ListBoxOption)
                .aria_label(option_label.clone())
                .aria_selected(is_selected)
                .when(lit, |el| el.aria_active_descendant())
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.highlight != ix {
                        this.highlight = ix;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick(ix, cx)));
        }
        option
    }

    fn render_listbox(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let open = self.open;
        let height = self.listbox_height();
        // Open: placed from the box's bounds. Closing: where it was, until
        // its exit has played.
        let (top, above) = if open {
            let Some(select) = self.bounds.get() else {
                // Not drawn yet: the next frame has its bounds.
                window.request_animation_frame();
                return None;
            };
            let top = listbox_top(select, height, f32::from(window.viewport_size().height));
            let above = top < f32::from(select.top());
            self.placed = Some((top, above));
            (top, above)
        } else {
            self.placed?
        };
        let select = self.bounds.get()?;
        let highlight = self.highlight;
        let (presence, lit_y) = {
            let mut f = self.listbox_motion.frame_entering(window, cx);
            let spec = if open { tokens::ENTER } else { tokens::EXIT };
            let presence = f.value_from("presence", 0.0, if open { 1.0 } else { 0.0 }, spec);
            let lit_y = f.value(
                "highlight",
                highlight as f32 * LISTBOX_OPTION_HEIGHT,
                tokens::SLIDE,
            );
            f.finish(window);
            (presence, lit_y)
        };
        if !open && presence <= 0.001 {
            self.placed = None;
            return None;
        }
        let look = current(cx).clone();
        let label = self.aria_label.clone();
        let frame = listbox_frame(presence, height, above);
        // The panel that shows: it grows from the box's edge and fades in,
        // inside the listbox's own (still) bounds.
        let mut panel = floating_layer(
            &look,
            div()
                .debug_selector({
                    let label = label.clone();
                    move || format!("listbox-panel:{label}")
                })
                .probe_bordered(format!("listbox-panel:{label}"), LINE)
                .absolute()
                .left(px(frame.left))
                .top(px(frame.top))
                .w(px(frame.width))
                .h(px(frame.height))
                .overflow_hidden()
                .p(px(LISTBOX_PAD))
                .rounded(px(RADIUS_POPOVER))
                .bg(look.color(TokenKey::Surface)),
        )
        .opacity(frame.opacity);
        let mut options = div().relative().flex().flex_col().flex_none().child(
            // The highlight slides from option to option.
            div()
                .debug_selector({
                    let label = label.clone();
                    move || format!("listbox-highlight:{label}")
                })
                .absolute()
                .left_0()
                .right_0()
                .top(px(lit_y))
                .h(px(LISTBOX_OPTION_HEIGHT))
                .rounded(px(RADIUS_ROW_TIGHT))
                .bg(look.color(TokenKey::Hover)),
        );
        for ix in 0..self.options.len() {
            options = options.child(self.option(ix, &look, window, cx));
        }
        panel = panel.child(options);
        // The listbox's own box: its final place and size from the first
        // frame, so what measures or hits it never waits for the motion.
        let mut list = div()
            .id("listbox")
            .relative()
            .flex_none()
            .w(px(SELECT_WIDTH))
            .h(px(height));
        if open {
            let select_bounds = self.bounds.clone();
            list = swallow_mouse(
                list.debug_selector({
                    let label = label.clone();
                    move || format!("listbox:{label}")
                })
                // No border of its own (the panel inside has it), so the
                // probe measures the box as it is.
                .probe(format!("listbox:{label}"))
                .role(Role::ListBox)
                .aria_label(self.aria_label.clone())
                .occlude(),
            )
            .on_mouse_down_out(cx.listener(
                move |this, event: &MouseDownEvent, _, cx| {
                    // A press on the select itself toggles it there.
                    let on_select = select_bounds
                        .get()
                        .is_some_and(|b| b.contains(&event.position));
                    if !on_select {
                        this.close(cx);
                    }
                },
            ));
        }
        // A closing listbox is only drawn: it takes no press, no hover and
        // no key, so what is under it works at once.
        let list = list.child(panel);
        Some(
            deferred(
                anchored()
                    .position(point(select.left(), px(top)))
                    .snap_to_window_with_margin(px(LISTBOX_WINDOW_MARGIN))
                    .child(list),
            )
            .with_priority(1),
        )
    }
}

/// How a listbox `presence` of the way in (0 to 1) is drawn inside its own
/// box `height` high: its opacity, and the panel's place and size. It
/// grows from [`tokens::ENTER_SCALE`] at the box's edge nearest the
/// select (its top below it, its bottom above it) and moves
/// [`tokens::ENTER_RISE`] toward the select's side as it fades.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListboxFrame {
    pub opacity: f32,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

pub fn listbox_frame(presence: f32, height: f32, above: bool) -> ListboxFrame {
    let p = presence.clamp(0.0, 1.0);
    let scale = tokens::ENTER_SCALE + (1.0 - tokens::ENTER_SCALE) * p;
    let width = SELECT_WIDTH * scale;
    let h = height * scale;
    let rise = tokens::ENTER_RISE * (1.0 - p);
    let top = if above { height - h + rise } else { -rise };
    ListboxFrame {
        opacity: p,
        left: (SELECT_WIDTH - width) / 2.0,
        top,
        width,
        height: h,
    }
}

impl Select {
    /// The select's keys, its hover and its clicks.
    fn answer_input(&self, select: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        select
            .track_focus(&self.focus)
            .key_context(context(if self.open {
                LISTBOX_CONTEXT
            } else {
                SELECT_CONTEXT
            }))
            .on_action(cx.listener(|this, _: &Open, _, cx| this.open_listbox(cx)))
            .on_action(cx.listener(|this, _: &HighlightPrev, _, cx| {
                this.highlight = this.highlight.saturating_sub(1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &HighlightNext, _, cx| {
                this.highlight = (this.highlight + 1).min(this.options.len().saturating_sub(1));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Pick, _, cx| this.pick(this.highlight, cx)))
            .on_action(cx.listener(|this, _: &Close, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| {
                this.close(cx);
                window.focus_next(cx);
            }))
            .on_action(cx.listener(|this, _: &FocusPrev, window, cx| {
                this.close(cx);
                window.focus_prev(cx);
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.motion.hovered = *hovered;
                cx.notify();
            }))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.is_keyboard() {
                    return;
                }
                if this.open {
                    this.close(cx);
                } else {
                    this.open_listbox(cx);
                }
            }))
    }

    /// Keeps the select's own bounds: the wrapper it sits in has no padding
    /// or border.
    fn measure(&self) -> impl IntoElement {
        let cell = self.bounds.clone();
        let open = self.open;
        canvas(
            move |bounds, window, _| {
                if cell.get() != Some(bounds) {
                    cell.set(Some(bounds));
                    if open {
                        // The listbox was placed from the old
                        // bounds: place it again.
                        window.request_animation_frame();
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

impl Render for Select {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._blur.is_none() {
            self._blur = Some(cx.on_blur(&self.focus, window, |this, _, cx| this.close(cx)));
        }
        let look = current(cx).clone();
        let label = self.label();
        let compact = self.compact;
        let aria = self.aria_label.clone();
        let open = self.open;
        let ring_on = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let (hover, opened, ring) = {
            let hovered = self.motion.hovered;
            let mut f = self.motion.frame(window, cx);
            let hover = f.toggle("hover", hovered || open, tokens::COLOUR);
            let opened = f.toggle("open", open, tokens::SLIDE);
            let ring = f.toggle("ring", ring_on, tokens::FOCUS);
            f.finish(window);
            (hover, opened, ring)
        };
        let fill = motion::mix(
            look.color(TokenKey::Raised),
            look.color(TokenKey::Hover),
            hover * 0.6,
        );
        let edge = if compact {
            look.color(TokenKey::Line)
        } else {
            look.color(TokenKey::LineStrong)
        };
        let edge = motion::mix(edge, look.color(TokenKey::Accent), ring.max(opened) * 0.8);
        let mut select = text::desc(div())
            .id("select")
            .debug_selector({
                let aria = aria.clone();
                move || format!("select:{aria}")
            })
            .probe_bordered(format!("select:{aria}"), LINE)
            .role(Role::ComboBox)
            .aria_label(self.aria_label.clone())
            .aria_expanded(open)
            .aria_value(label.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .when(!compact, |el| {
                el.gap(px(SELECT_GAP))
                    .w(px(SELECT_WIDTH))
                    .h(px(SELECT_HEIGHT))
                    .pl(px(SELECT_PAD_LEFT))
                    .pr(px(SELECT_PAD_RIGHT))
                    .rounded(px(RADIUS_ROW_TIGHT))
            })
            .when(compact, |el| {
                el.gap(px(COMPACT_GAP))
                    .w(px(COMPACT_WIDTH))
                    .h(px(COMPACT_HEIGHT))
                    .pl(px(COMPACT_PAD_LEFT))
                    .pr(px(COMPACT_PAD_RIGHT))
                    .rounded(px(RADIUS_PILL))
            })
            .bg(fill)
            .border(px(LINE))
            .border_color(edge)
            .shadow(
                motion::focus_ring(look.color(TokenKey::Accent), ring)
                    .into_iter()
                    .collect(),
            )
            .text_color(look.color(TokenKey::Fg))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label),
            )
            .child(
                // The chevron turns over as the listbox opens.
                svg()
                    .path(Icon::ChevronDown.path())
                    .flex_none()
                    .size(px(ICON_SIZE))
                    .text_color(look.color(TokenKey::Fg3))
                    .with_transformation(Transformation::rotate(radians(
                        std::f32::consts::PI * opened,
                    ))),
            );
        select = super::cursor::set(
            select,
            super::cursor::control(false),
            format!("select:{aria}"),
            window,
        );
        let select = self.answer_input(select, cx);
        let listbox = self.render_listbox(window, cx);
        swallow_mouse(div().relative().flex_none())
            .child(select)
            .child(self.measure())
            .when_some(listbox, |el, lb| el.child(lb))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{bounds, click, click_at, far_away, init};
    use super::*;
    use gpui::{size, Entity, TestAppContext, VisualTestContext};

    actions!(select_tests, [HostEscape]);

    struct Host {
        select: Entity<Select>,
        events: Vec<SharedString>,
        escapes: usize,
        top: f32,
        scroller: bool,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let root = div()
                .key_context("TestHost")
                .on_action(cx.listener(|this, _: &HostEscape, _, _| this.escapes += 1))
                .size_full();
            if self.scroller {
                root.child(
                    div()
                        .id("scroller")
                        .debug_selector(|| "scroller".into())
                        .mt(px(40.0))
                        .h(px(100.0))
                        .overflow_y_scroll()
                        .child(div().pt(px(50.0)).pl(px(20.0)).child(self.select.clone()))
                        .child(div().h(px(300.0))),
                )
            } else {
                root.pt(px(self.top))
                    .pl(px(20.0))
                    .child(self.select.clone())
            }
        }
    }

    fn host(
        cx: &mut TestAppContext,
        top: f32,
        scroller: bool,
    ) -> (Entity<Host>, &mut VisualTestContext) {
        init(cx);
        cx.update(|cx| cx.bind_keys([KeyBinding::new("escape", HostEscape, Some("TestHost"))]));
        let (host, vcx) = cx.add_window_view(|_, cx| {
            let select = cx.new(|cx| {
                Select::new(
                    "Open on launch",
                    vec![
                        ("last".into(), "Last session".into()),
                        ("home".into(), "Home directory".into()),
                        ("workspace".into(), "Last workspace".into()),
                    ],
                    "last".into(),
                    cx,
                )
            });
            cx.subscribe(&select, |h: &mut Host, _, e: &SelectEvent, _| match e {
                SelectEvent::Changed(v) => h.events.push(v.clone()),
            })
            .detach();
            Host {
                select,
                events: Vec::new(),
                escapes: 0,
                top,
                scroller,
            }
        });
        vcx.run_until_parked();
        (host, vcx)
    }

    fn is_open(host: &Entity<Host>, vcx: &mut VisualTestContext) -> bool {
        let s = host.read_with(vcx, |h, _| h.select.clone());
        s.read_with(vcx, |s, _| s.is_open())
    }

    fn events(host: &Entity<Host>, vcx: &mut VisualTestContext) -> Vec<SharedString> {
        host.read_with(vcx, |h, _| h.events.clone())
    }

    const SELECT: &str = "select:Open on launch";
    const LISTBOX: &str = "listbox:Open on launch";

    #[gpui::test]
    fn select_opens_picks_and_closes(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx, 60.0, false);
        click(vcx, SELECT);
        assert!(is_open(&host, vcx));
        vcx.simulate_keystrokes("down down enter");
        assert_eq!(events(&host, vcx), [SharedString::from("workspace")]);
        assert!(!is_open(&host, vcx));
        let s = host.read_with(vcx, |h, _| h.select.clone());
        assert_eq!(s.read_with(vcx, |s, _| s.value()), "workspace");

        click(vcx, SELECT);
        assert!(is_open(&host, vcx));
        vcx.simulate_keystrokes("escape");
        assert!(!is_open(&host, vcx));
        assert_eq!(events(&host, vcx).len(), 1, "escape picks nothing");
        assert_eq!(
            host.read_with(vcx, |h, _| h.escapes),
            0,
            "escape closed the listbox only"
        );
        // Closed, escape is the host's again.
        vcx.simulate_keystrokes("escape");
        assert_eq!(host.read_with(vcx, |h, _| h.escapes), 1);

        // Keys open it too, and picking the same value is no change.
        vcx.simulate_keystrokes("space");
        assert!(is_open(&host, vcx));
        vcx.simulate_keystrokes("enter");
        assert!(!is_open(&host, vcx));
        assert_eq!(events(&host, vcx).len(), 1);
    }

    #[gpui::test]
    fn click_outside_closes_without_change(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx, 60.0, false);
        click(vcx, SELECT);
        assert!(is_open(&host, vcx));
        let lb = bounds(vcx, LISTBOX);
        assert!(lb.size.height > px(0.0));
        click_at(vcx, far_away());
        assert!(!is_open(&host, vcx));
        assert!(events(&host, vcx).is_empty());

        // A click on an option picks it.
        click(vcx, SELECT);
        let lb = bounds(vcx, LISTBOX);
        let second = point(
            lb.center().x,
            lb.top() + px(LINE + LISTBOX_PAD + LISTBOX_OPTION_HEIGHT * 1.5),
        );
        click_at(vcx, second);
        assert_eq!(events(&host, vcx), [SharedString::from("home")]);
        assert!(!is_open(&host, vcx));
    }

    #[gpui::test]
    fn listbox_flips_above_near_the_bottom(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx, 360.0, false);
        vcx.simulate_resize(size(px(600.0), px(400.0)));
        vcx.run_until_parked();
        click(vcx, SELECT);
        let select = bounds(vcx, SELECT);
        let lb = bounds(vcx, LISTBOX);
        assert_eq!(select.top(), px(360.0));
        assert!(
            lb.bottom() <= select.top() - px(LISTBOX_OFFSET),
            "above: {lb:?} vs {select:?}"
        );
        assert!(lb.top() >= px(LISTBOX_WINDOW_MARGIN));

        vcx.simulate_keystrokes("escape");
        host.update(vcx, |h, cx| {
            h.top = 60.0;
            cx.notify();
        });
        click(vcx, SELECT);
        let select = bounds(vcx, SELECT);
        let lb = bounds(vcx, LISTBOX);
        assert_eq!(select.top(), px(60.0));
        assert_eq!(lb.top(), select.bottom() + px(LISTBOX_OFFSET));
    }

    #[gpui::test]
    fn listbox_is_not_clipped_by_a_scrolling_parent(cx: &mut TestAppContext) {
        let (host, vcx) = host(cx, 0.0, true);
        click(vcx, SELECT);
        assert!(is_open(&host, vcx));
        let parent = bounds(vcx, "scroller");
        let lb = bounds(vcx, LISTBOX);
        assert!(
            lb.bottom() > parent.bottom(),
            "listbox {lb:?} inside the scroller {parent:?}"
        );
        // The third option lies below the scroller's bottom edge: a click
        // there picks it (a clipped listbox would not be hit there).
        let third = point(
            lb.center().x,
            lb.top() + px(LINE + LISTBOX_PAD + LISTBOX_OPTION_HEIGHT * 2.5),
        );
        assert!(third.y > parent.bottom(), "{third:?} vs {parent:?}");
        click_at(vcx, third);
        assert_eq!(events(&host, vcx), [SharedString::from("workspace")]);
    }

    #[test]
    fn listbox_top_rule() {
        let b = |y: f32| Bounds::new(point(px(20.0), px(y)), size(px(210.0), px(34.0)));
        assert_eq!(listbox_top(b(60.0), 106.0, 400.0), 100.0);
        assert_eq!(listbox_top(b(360.0), 106.0, 400.0), 248.0);
        // Exactly touching the margin still fits below.
        assert_eq!(listbox_top(b(238.0), 106.0, 400.0), 278.0);
        assert_eq!(listbox_top(b(239.0), 106.0, 400.0), 127.0);
        // No room above either: never past the top margin.
        assert_eq!(listbox_top(b(40.0), 600.0, 400.0), 16.0);
    }
}
