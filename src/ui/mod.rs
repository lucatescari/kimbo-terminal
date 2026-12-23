//! The Kimbo UI kit: one source of truth for tokens ([`tokens`]) and
//! motion ([`motion`]), and the reusable components every screen draws
//! with: buttons, the switch, the segmented control, the select and its
//! listbox, the slider, the number field, menus, dialog and toast frames,
//! cards, tags, bullets, the callout tail and the pieces a settings page
//! is laid out with (rows, section labels, nav items, the coming-soon
//! tag).
//!
//! Every component reads the current [`Look`](crate::look::Look) when
//! drawn, so every theme works. Every interactive one is a tab stop,
//! labelled for VoiceOver, and usable from the keyboard: its key bindings
//! sit in [`key_bindings`], under the [`WIDGET_CONTEXT`] plus one context
//! per widget. No widget lets a mouse event through to what is drawn
//! beneath it (the terminal listens on the window, not on a hitbox, so an
//! occluding hitbox alone is not enough).
//!
//! Every state change moves (hover, press, focus, selection, open and
//! close) as [`tokens`] says, and only where [`motion::live`] allows: never
//! with reduced motion, in a window in the back or hidden, or on a
//! component's first frame. Motion never holds input.

pub mod bullet;
mod button;
pub mod callout;
pub mod card;
mod chips;
pub mod cursor;
pub mod field;
pub mod find_bar;
pub mod motion;
pub mod number;
pub mod overlay;
pub mod probe;
mod rows;
mod search_box;
pub mod select;
pub mod slider;
mod switch;
pub mod tag;
pub mod tokens;

#[cfg(test)]
mod motion_tests;

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    actions, div, px, App, BoxShadow, Div, ElementId, FocusHandle, KeyBinding, KeyContext,
    MouseButton, NavigationDirection, Window,
};

use motion::MotionState;

pub use button::{button, icon_button, Button, ButtonKind, IconButton};
pub use card::{active_badge, selectable_card, SelectableCard, ACTIVE};
pub use chips::{chips, segmented, Chips, Segmented};
pub use number::{NumberField, NumberFieldEvent};
pub(crate) use overlay::keep_from_beneath;
pub use overlay::{
    dialog_card, entering, menu_item, menu_panel, menu_separator, scrim, Entering, MenuItem,
    ModalMotion,
};
pub use probe::Probe;
pub use rows::{
    coming_soon, coming_soon_for, density_nav_height, density_row_pad, nav_item, section_label,
    settings_row, settings_row_code,
};
pub use search_box::search_box;
pub use select::{Select, SelectEvent};
pub use slider::{Slider, SliderEvent};
pub use switch::{switch, switch_knob, Switch};

use crate::look::metrics::{DISABLED_OPACITY, LINE};
use crate::look::ui::icon;
use crate::look::{Icon, TokenKey};

/// The key context every widget has, for Tab and Shift-Tab.
pub const WIDGET_CONTEXT: &str = "KimboWidget";
pub const SWITCH_CONTEXT: &str = "Switch";
pub const BUTTON_CONTEXT: &str = "Button";
pub const CHIPS_CONTEXT: &str = "Chips";

actions!(
    widgets,
    [
        FocusNext,
        FocusPrev,
        /// Flip a switch (space, enter).
        Toggle,
        /// Press a button (space, enter).
        Press,
        /// The chip before the selected one (left).
        ChipPrev,
        /// The chip after the selected one (right).
        ChipNext,
    ]
);

/// The widgets' key bindings, each under its widget's context (so the
/// terminal and the palette never see them).
pub fn key_bindings() -> Vec<KeyBinding> {
    let mut b = vec![
        KeyBinding::new("tab", FocusNext, Some(WIDGET_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrev, Some(WIDGET_CONTEXT)),
        KeyBinding::new("space", Toggle, Some(SWITCH_CONTEXT)),
        KeyBinding::new("enter", Toggle, Some(SWITCH_CONTEXT)),
        KeyBinding::new("space", Press, Some(BUTTON_CONTEXT)),
        KeyBinding::new("enter", Press, Some(BUTTON_CONTEXT)),
        KeyBinding::new("left", ChipPrev, Some(CHIPS_CONTEXT)),
        KeyBinding::new("right", ChipNext, Some(CHIPS_CONTEXT)),
    ];
    b.extend(select::key_bindings());
    b.extend(slider::key_bindings());
    b.extend(number::key_bindings());
    b
}

/// `el` keeps every press, release and move inside its bounds to itself:
/// what is drawn beneath (the terminal) never sees one that lands on a
/// widget. Put it on a wrapper *around* the focusable element, so the
/// element's own focus-on-press still runs. The wheel goes on to the
/// scrolling page the widget sits on; the page's host (the Settings
/// dialog) keeps it from the terminal.
pub(crate) fn swallow_mouse<E: InteractiveElement>(el: E) -> E {
    let mut el = el
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .on_mouse_move(|_, _, cx| cx.stop_propagation());
    for button in [
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
        MouseButton::Navigate(NavigationDirection::Back),
        MouseButton::Navigate(NavigationDirection::Forward),
    ] {
        el = el.on_mouse_up(button, |_, _, cx| cx.stop_propagation());
    }
    el
}

/// Tab and Shift-Tab on a focusable widget element.
pub(crate) fn tab_moves<E: InteractiveElement>(el: E) -> E {
    el.on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
        .on_action(|_: &FocusPrev, window, cx| window.focus_prev(cx))
}

/// The key context of a widget: [`WIDGET_CONTEXT`] plus its own.
pub(crate) fn context(own: &str) -> KeyContext {
    KeyContext::parse(&format!("{WIDGET_CONTEXT} {own}")).expect("widget contexts parse")
}

type BoolHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// The small lift of a knob or a pill ([`tokens::Elevation::Raised`]).
pub(crate) fn raised_shadow(_look: &crate::look::Look) -> BoxShadow {
    tokens::RAISED_SHADOW.shadow()
}

/// The focus handle a component keeps for itself when its owner gives it
/// none (so it can tell whether it has the keys and draw its ring).
pub(crate) fn own_focus(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(
            ElementId::Name(format!("kimbo-focus:{id}").into()),
            cx,
            |_, cx| cx.focus_handle(),
        )
        .read(cx)
        .clone()
}

/// `handle` has the keys and the keyboard brought them there (like CSS's
/// `:focus-visible`): the focus ring shows.
pub(crate) fn keyboard_focused(handle: &FocusHandle, window: &Window) -> bool {
    handle.is_focused(window) && window.last_input_was_keyboard()
}

/// Notes hover and the primary button's press on `el` in `state`, for
/// the motion of its next frames.
pub(crate) fn track_pointer<E: StatefulInteractiveElement>(
    el: E,
    state: &gpui::Entity<MotionState>,
) -> E {
    let hover = state.downgrade();
    let down = state.downgrade();
    let up = state.downgrade();
    let out = state.downgrade();
    let set = |s: &gpui::WeakEntity<MotionState>, cx: &mut App, f: &dyn Fn(&mut MotionState)| {
        s.update(cx, |m, cx| {
            f(m);
            cx.notify();
        })
        .ok();
    };
    el.on_hover(move |h, _, cx| {
        let h = *h;
        set(&hover, cx, &|m| m.hovered = h)
    })
    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
        set(&down, cx, &|m| m.pressed = true)
    })
    .on_mouse_up(MouseButton::Left, move |_, _, cx| {
        set(&up, cx, &|m| m.pressed = false)
    })
    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
        set(&out, cx, &|m| m.pressed = false)
    })
}

/// The app's own icon (the bundled [`crate::look::APP_ICON`] PNG) at
/// `size`, corners rounded by `radius`: wherever Kimbo the app is meant.
/// Where the character is meant, the mascot's pictures are used instead.
pub fn app_icon(size: f32, radius: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .child(
            gpui::img(crate::look::APP_ICON)
                .size(px(size))
                .rounded(px(radius)),
        )
}

/// `el` dimmed to [`DISABLED_OPACITY`] when `disabled` (a control that
/// draws no dimming of its own).
pub fn dimmed(el: impl IntoElement, disabled: bool) -> gpui::AnyElement {
    if disabled {
        div()
            .flex_none()
            .opacity(DISABLED_OPACITY)
            .child(el)
            .into_any_element()
    } else {
        el.into_any_element()
    }
}

/// A checkbox's box, 16 square: `on` of the way ticked (its `accent` fill
/// and the check fade in, its edge turns `accent`) and `ring` of the way
/// into its focus ring. The owner keeps the motion and the handlers.
pub fn checkbox_box(look: &crate::look::Look, on: f32, ring: f32) -> Div {
    let accent = look.color(TokenKey::Accent);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(CHECKBOX_SIZE))
        .rounded(px(CHECKBOX_RADIUS))
        .bg(motion::fade(accent, on))
        .border(px(LINE))
        .border_color(motion::mix(look.color(TokenKey::LineStrong), accent, on))
        .shadow(motion::focus_ring(accent, ring).into_iter().collect())
        .child(div().opacity(on).child(icon(
            Icon::Check,
            px(CHECKBOX_SIZE - 2.0 * LINE),
            look.color(TokenKey::OnAccent),
        )))
}

/// A checkbox's size and corner radius.
pub const CHECKBOX_SIZE: f32 = 16.0;
pub const CHECKBOX_RADIUS: f32 = 4.0;

#[cfg(test)]
pub(crate) mod test_support {
    use gpui::{point, Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext};

    /// The look and the whole keymap (the widget bindings included).
    pub(crate) fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::look::init(cx);
            crate::init_keymap(cx);
        });
    }

    pub(crate) fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
        vcx.run_until_parked();
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        vcx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} was not drawn"))
    }

    pub(crate) fn click_at(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();
    }

    pub(crate) fn click(vcx: &mut VisualTestContext, selector: &'static str) {
        let b = bounds(vcx, selector);
        click_at(vcx, b.center());
    }

    pub(crate) fn far_away() -> gpui::Point<Pixels> {
        point(gpui::px(5.0), gpui::px(5.0))
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{click, init};
    use super::*;
    use crate::settings::model::Density;
    use gpui::{Context, Entity, Render, TestAppContext, VisualTestContext};

    struct SwitchHost {
        on: bool,
        disabled: bool,
        calls: Vec<bool>,
    }

    impl Render for SwitchHost {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let host = cx.entity().downgrade();
            div().size_full().p(px(20.0)).child(
                switch("sw", self.on, self.disabled, "Show welcome").on_toggle(
                    move |new, _, cx| {
                        host.update(cx, |h, cx| {
                            h.calls.push(new);
                            h.on = new;
                            cx.notify();
                        })
                        .ok();
                    },
                ),
            )
        }
    }

    fn calls(host: &Entity<SwitchHost>, vcx: &mut VisualTestContext) -> Vec<bool> {
        host.read_with(vcx, |h, _| h.calls.clone())
    }

    #[gpui::test]
    fn switch_toggles_by_click_space_and_enter(cx: &mut TestAppContext) {
        init(cx);
        let (host, vcx) = cx.add_window_view(|_, _| SwitchHost {
            on: false,
            disabled: false,
            calls: Vec::new(),
        });
        click(vcx, "switch:Show welcome");
        assert_eq!(calls(&host, vcx), [true]);
        vcx.simulate_keystrokes("space");
        assert_eq!(calls(&host, vcx), [true, false]);
        vcx.simulate_keystrokes("enter");
        assert_eq!(calls(&host, vcx), [true, false, true]);

        host.update(vcx, |h, cx| {
            h.disabled = true;
            cx.notify();
        });
        click(vcx, "switch:Show welcome");
        vcx.simulate_keystrokes("space enter");
        assert_eq!(
            calls(&host, vcx),
            [true, false, true],
            "a disabled switch ignores clicks and keys"
        );
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Shape {
        Block,
        Underline,
        Bar,
    }

    struct ChipsHost {
        selected: Shape,
        calls: usize,
    }

    impl Render for ChipsHost {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let host = cx.entity().downgrade();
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
                .on_select(move |v, _, cx| {
                    host.update(cx, |h, cx| {
                        h.selected = v;
                        h.calls += 1;
                        cx.notify();
                    })
                    .ok();
                }),
            )
        }
    }

    #[gpui::test]
    fn chips_select_by_click_and_arrows(cx: &mut TestAppContext) {
        init(cx);
        let (host, vcx) = cx.add_window_view(|_, _| ChipsHost {
            selected: Shape::Block,
            calls: 0,
        });
        let state = |vcx: &mut VisualTestContext| host.read_with(vcx, |h, _| (h.selected, h.calls));
        click(vcx, "chip:Bar");
        assert_eq!(state(vcx), (Shape::Bar, 1));
        vcx.simulate_keystrokes("left");
        assert_eq!(state(vcx), (Shape::Underline, 2));
        vcx.simulate_keystrokes("left");
        assert_eq!(state(vcx), (Shape::Block, 3));
        vcx.simulate_keystrokes("left");
        assert_eq!(state(vcx), (Shape::Block, 3), "left at the first stays");
        vcx.simulate_keystrokes("right");
        assert_eq!(state(vcx), (Shape::Underline, 4));
    }

    /// Stands for the terminal: it listens on the window, behind
    /// everything, as `TerminalView` does.
    struct LeakHost {
        presses: Rc<std::cell::Cell<usize>>,
        select: Entity<Select>,
        slider: Entity<Slider>,
        number: Entity<NumberField>,
    }

    impl Render for LeakHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let presses = self.presses.clone();
            div()
                .size_full()
                .relative()
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let p = presses.clone();
                            window.on_mouse_event(move |_: &gpui::MouseDownEvent, phase, _, _| {
                                if phase.bubble() {
                                    p.set(p.get() + 1)
                                }
                            });
                            let p = presses.clone();
                            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, _| {
                                if phase.bubble() {
                                    p.set(p.get() + 1)
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(switch("sw", true, false, "Bell").on_toggle(|_, _, _| {}))
                        .child(chips("c", &[(1, "One"), (2, "Two")], 1).on_select(|_, _, _| {}))
                        .child(
                            button("b", "Reset", ButtonKind::Secondary, 32.0).on_click(|_, _| {}),
                        )
                        .child(self.select.clone())
                        .child(self.slider.clone())
                        .child(self.number.clone()),
                )
        }
    }

    #[gpui::test]
    fn no_widget_lets_the_mouse_through(cx: &mut TestAppContext) {
        use super::test_support::{bounds, click_at};
        init(cx);
        let presses = Rc::new(std::cell::Cell::new(0));
        let p = presses.clone();
        let (_host, vcx) = cx.add_window_view(move |_, cx| LeakHost {
            presses: p,
            select: cx.new(|cx| {
                Select::new(
                    "Shell",
                    vec![("zsh".into(), "zsh".into()), ("bash".into(), "bash".into())],
                    "zsh".into(),
                    cx,
                )
            }),
            slider: cx
                .new(|cx| Slider::new("Opacity", 0.0, 100.0, 1.0, 50.0, |v| format!("{v}%"), cx)),
            number: cx.new(|cx| NumberField::new("Size", 8.0, 40.0, 0.5, 12.5, 1, cx)),
        });
        for sel in [
            "switch:Bell",
            "chip:Two",
            "button:Reset",
            "slider-track:Opacity",
            "number:Size",
            "select:Shell",
        ] {
            click(vcx, sel);
            assert_eq!(presses.get(), 0, "{sel} let a press through");
        }
        // The listbox is open now: a press on an option stays there too.
        let lb = bounds(vcx, "listbox:Shell");
        click_at(vcx, lb.center());
        assert_eq!(presses.get(), 0, "the listbox let a press through");
        // The back and forward buttons stay on the widget too.
        let sw = bounds(vcx, "switch:Bell").center();
        for dir in [
            gpui::NavigationDirection::Back,
            gpui::NavigationDirection::Forward,
        ] {
            vcx.simulate_mouse_down(sw, MouseButton::Navigate(dir), gpui::Modifiers::none());
            vcx.simulate_mouse_up(sw, MouseButton::Navigate(dir), gpui::Modifiers::none());
            vcx.run_until_parked();
            assert_eq!(presses.get(), 0, "{dir:?} let a press through");
        }
        // The probe works: a press on nothing reaches it.
        click_at(vcx, gpui::point(px(700.0), px(500.0)));
        assert_eq!(presses.get(), 2);
    }

    struct ScrollHost {
        scroll: gpui::ScrollHandle,
    }

    impl Render for ScrollHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                div()
                    .id("page")
                    .h(px(200.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .p(px(20.0))
                            .child(switch("sw", true, false, "Bell").on_toggle(|_, _, _| {})),
                    )
                    .child(div().h(px(1000.0))),
            )
        }
    }

    /// T7 review: the wheel over a control scrolls the page it sits on.
    #[gpui::test]
    fn scroll_over_a_widget_scrolls_its_page(cx: &mut TestAppContext) {
        use super::test_support::bounds;
        init(cx);
        let (host, vcx) = cx.add_window_view(|_, _| ScrollHost {
            scroll: gpui::ScrollHandle::new(),
        });
        let at = bounds(vcx, "switch:Bell").center();
        vcx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-60.0))),
            ..Default::default()
        });
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        let offset = host.read_with(vcx, |h, _| h.scroll.offset());
        assert_eq!(offset.y, px(-60.0), "the page scrolled");
    }

    #[test]
    fn density_values() {
        let pads: Vec<f32> = Density::ALL.iter().map(|d| density_row_pad(*d)).collect();
        assert_eq!(pads, [10.0, 14.0, 18.0]);
        let navs: Vec<f32> = Density::ALL
            .iter()
            .map(|d| density_nav_height(*d))
            .collect();
        assert_eq!(navs, [32.0, 36.0, 40.0]);
    }
}
