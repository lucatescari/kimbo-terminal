//! The kit's motion on the gpui test platform: values in flight at
//! moments of the test clock, read back from where the components are
//! drawn (debug bounds), and the rule that makes every change instant
//! (reduced motion, a window in the back).

use std::time::Duration;

use gpui::{
    div, prelude::*, px, Bounds, Context, Pixels, SharedString, TestAppContext, VisualTestContext,
    Window,
};

use super::test_support::init;
use super::{chips, switch, switch_knob, tokens, Select};
use crate::look::metrics::{
    LINE, LISTBOX_OPTION_HEIGHT, LISTBOX_PAD, SELECT_WIDTH, SWITCH_INSET, SWITCH_KNOB, SWITCH_WIDTH,
};

struct SwitchHost {
    on: bool,
}

impl Render for SwitchHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p(px(20.0))
            .child(switch("sw", self.on, false, "Glide").on_toggle(|_, _, _| {}))
    }
}

/// A fresh frame at the clock's current time.
fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    draw(vcx);
}

fn found(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} was not drawn"))
}

fn knob_left(vcx: &mut VisualTestContext) -> f32 {
    let knob = found(vcx, "switch-knob:Glide");
    let track = found(vcx, "switch:Glide");
    f32::from(knob.left() - track.left())
}

fn active(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    draw(vcx);
}

const OFF_LEFT: f32 = SWITCH_INSET;
const ON_LEFT: f32 = SWITCH_WIDTH - SWITCH_KNOB - SWITCH_INSET;

#[gpui::test]
fn switch_knob_glides_through_the_middle(cx: &mut TestAppContext) {
    init(cx);
    let (host, vcx) = cx.add_window_view(|_, _| SwitchHost { on: false });
    active(vcx);
    assert_eq!(knob_left(vcx), OFF_LEFT, "first frame at rest");
    host.update(vcx, |h, cx| {
        h.on = true;
        cx.notify();
    });
    draw(vcx);
    assert_eq!(knob_left(vcx), OFF_LEFT, "the move starts where it was");
    advance(vcx, Duration::from_millis(50));
    let quarter = knob_left(vcx);
    assert!(
        quarter > OFF_LEFT + 1.0 && quarter < ON_LEFT - 1.0,
        "a quarter in, the knob is on its way: {quarter}"
    );
    advance(vcx, Duration::from_millis(50));
    let half = knob_left(vcx);
    assert!(half > quarter, "it keeps going: {half} after {quarter}");
    assert!(
        half > (OFF_LEFT + ON_LEFT) / 2.0,
        "the spring leads: past the middle at half time ({half})"
    );
    advance(vcx, tokens::DURATION_BASE);
    assert_eq!(knob_left(vcx), ON_LEFT, "landed");
}

#[gpui::test]
fn reduced_motion_makes_the_switch_instant(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let (host, vcx) = cx.add_window_view(|_, _| SwitchHost { on: false });
    active(vcx);
    host.update(vcx, |h, cx| {
        h.on = true;
        cx.notify();
    });
    draw(vcx);
    assert_eq!(knob_left(vcx), ON_LEFT, "macOS reduced motion: at once");

    // Kimbo's own setting does the same.
    vcx.update(|_, cx| {
        cx.set_reduce_motion(false);
        cx.set_global(crate::ui::motion::ReduceMotion(true));
    });
    host.update(vcx, |h, cx| {
        h.on = false;
        cx.notify();
    });
    draw(vcx);
    assert_eq!(knob_left(vcx), OFF_LEFT, "Kimbo's reduced motion: at once");
}

#[gpui::test]
fn a_window_in_the_back_moves_nothing(cx: &mut TestAppContext) {
    init(cx);
    let (host, vcx) = cx.add_window_view(|_, _| SwitchHost { on: false });
    // Never activated: motion runs only in a window in front.
    draw(vcx);
    host.update(vcx, |h, cx| {
        h.on = true;
        cx.notify();
    });
    draw(vcx);
    assert_eq!(knob_left(vcx), ON_LEFT);
}

#[test]
fn the_pressed_knob_stretches_toward_its_travel() {
    // Off and pressed: it grows to the right, its left edge stays.
    assert_eq!(
        switch_knob(0.0, 1.0),
        (OFF_LEFT, SWITCH_KNOB + tokens::SWITCH_KNOB_STRETCH)
    );
    // On and pressed: it grows to the left, its right edge stays.
    let (left, width) = switch_knob(1.0, 1.0);
    assert_eq!(left + width, ON_LEFT + SWITCH_KNOB);
    assert_eq!(switch_knob(1.0, 0.0), (ON_LEFT, SWITCH_KNOB));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Block,
    Underline,
    Bar,
}

struct ChipsHost {
    selected: Shape,
}

impl Render for ChipsHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p(px(20.0)).child(
            chips(
                "cursor",
                &[
                    (Shape::Block, "Block"),
                    (Shape::Underline, "Underline"),
                    (Shape::Bar, "Bar"),
                ],
                self.selected,
            )
            .on_select(|_, _, _| {}),
        )
    }
}

#[gpui::test]
fn segmented_pill_slides_to_the_new_segment(cx: &mut TestAppContext) {
    init(cx);
    let (host, vcx) = cx.add_window_view(|_, _| ChipsHost {
        selected: Shape::Block,
    });
    active(vcx);
    // The pill is placed from the segments' bounds of the frame before.
    draw(vcx);
    let block = found(vcx, "chip:Block");
    let bar = found(vcx, "chip:Bar");
    let pill = found(vcx, "segmented-pill:cursor");
    assert_eq!(pill.left(), block.left(), "at rest under Block");
    assert_eq!(pill.size.width, block.size.width);
    host.update(vcx, |h, cx| {
        h.selected = Shape::Bar;
        cx.notify();
    });
    draw(vcx);
    advance(vcx, Duration::from_millis(60));
    let mid = found(vcx, "segmented-pill:cursor");
    assert!(
        mid.left() > block.left() && mid.left() < bar.left(),
        "mid-way between Block and Bar: {mid:?}"
    );
    advance(vcx, tokens::DURATION_BASE);
    let end = found(vcx, "segmented-pill:cursor");
    assert_eq!(end.left(), bar.left(), "landed under Bar");
    assert_eq!(end.size.width, bar.size.width);
}

struct SelectHost {
    select: gpui::Entity<Select>,
}

impl Render for SelectHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .pt(px(40.0))
            .pl(px(20.0))
            .child(self.select.clone())
    }
}

fn select_host(cx: &mut TestAppContext) -> (gpui::Entity<SelectHost>, &mut VisualTestContext) {
    init(cx);
    let (host, vcx) = cx.add_window_view(|_, cx| SelectHost {
        select: cx.new(|cx| {
            Select::new(
                "Shell",
                vec![
                    (SharedString::from("zsh"), SharedString::from("zsh")),
                    ("bash".into(), "bash".into()),
                    ("fish".into(), "fish".into()),
                ],
                "zsh".into(),
                cx,
            )
        }),
    });
    active(vcx);
    (host, vcx)
}

fn click(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    vcx.simulate_click(at, gpui::Modifiers::none());
    vcx.run_until_parked();
    draw(vcx);
}

const LISTBOX_HEIGHT: f32 = 3.0 * LISTBOX_OPTION_HEIGHT + 2.0 * LISTBOX_PAD + 2.0 * LINE;

#[gpui::test]
fn select_menu_opens_from_its_anchor(cx: &mut TestAppContext) {
    let (_host, vcx) = select_host(cx);
    let select = found(vcx, "select:Shell");
    click(vcx, select.center());
    draw(vcx);
    // The listbox's own box is in place from its first frame (hits and
    // measures never wait)...
    let list = found(vcx, "listbox:Shell");
    assert_eq!(f32::from(list.size.height), LISTBOX_HEIGHT);
    // ...its panel starts small and above its place, at the select.
    let first = found(vcx, "listbox-panel:Shell");
    let scale = tokens::ENTER_SCALE;
    assert!(
        (f32::from(first.size.width) - SELECT_WIDTH * scale).abs() < 0.5,
        "starts at {scale} of its width: {first:?}"
    );
    assert!(first.top() < list.top(), "starts raised toward the select");
    advance(vcx, Duration::from_millis(60));
    let mid = found(vcx, "listbox-panel:Shell");
    assert!(mid.size.width > first.size.width && mid.size.width < list.size.width);
    assert!(mid.top() > first.top() && mid.top() <= list.top());
    advance(vcx, tokens::DURATION_ENTER);
    let end = found(vcx, "listbox-panel:Shell");
    assert_eq!(end, list, "landed: the panel fills the listbox");
}

#[gpui::test]
fn select_menu_closes_animated_and_lets_clicks_through(cx: &mut TestAppContext) {
    let (host, vcx) = select_host(cx);
    let select = found(vcx, "select:Shell");
    click(vcx, select.center());
    advance(vcx, tokens::DURATION_ENTER);
    let list = found(vcx, "listbox:Shell");
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    advance(vcx, Duration::from_millis(40));
    assert!(
        vcx.debug_bounds("listbox-panel:Shell").is_some(),
        "the panel plays its exit"
    );
    assert!(
        vcx.debug_bounds("listbox:Shell").is_none(),
        "a closing listbox is no listbox any more (no role, no hits)"
    );
    // A click where the third option was picks nothing.
    let third = gpui::point(
        list.center().x,
        list.top() + px(LINE + LISTBOX_PAD + LISTBOX_OPTION_HEIGHT * 2.5),
    );
    click(vcx, third);
    let value = host.read_with(vcx, |h, cx| h.select.read(cx).value());
    assert_eq!(value, "zsh", "the closing listbox took no click");
    advance(vcx, tokens::DURATION_EXIT * 2);
    assert!(vcx.debug_bounds("listbox-panel:Shell").is_none(), "gone");
}

#[gpui::test]
fn the_highlight_slides_between_options(cx: &mut TestAppContext) {
    let (_host, vcx) = select_host(cx);
    let select = found(vcx, "select:Shell");
    click(vcx, select.center());
    advance(vcx, tokens::DURATION_ENTER);
    let at_rest = found(vcx, "listbox-highlight:Shell");
    vcx.simulate_keystrokes("down down");
    draw(vcx);
    advance(vcx, Duration::from_millis(50));
    let mid = found(vcx, "listbox-highlight:Shell");
    let target = f32::from(at_rest.top()) + 2.0 * LISTBOX_OPTION_HEIGHT;
    assert!(
        f32::from(mid.top()) > f32::from(at_rest.top()) && f32::from(mid.top()) < target,
        "on its way: {mid:?}"
    );
    advance(vcx, tokens::DURATION_BASE);
    assert_eq!(
        f32::from(found(vcx, "listbox-highlight:Shell").top()),
        target
    );
}
