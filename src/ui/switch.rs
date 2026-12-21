//! The switch.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{div, px, App, ClickEvent, ElementId, FocusHandle, Role, SharedString, Toggled, Window};

use super::Probe;
use super::{
    context, keyboard_focused, own_focus, raised_shadow, swallow_mouse, tab_moves, track_pointer,
    BoolHandler, Toggle, SWITCH_CONTEXT,
};
use super::{cursor, motion, tokens};
use crate::look::metrics::{RADIUS_PILL, SWITCH_HEIGHT, SWITCH_INSET, SWITCH_KNOB, SWITCH_WIDTH};
use crate::look::{current, TokenKey};

/// A 36 x 20 switch. Click, Space or Enter flips it; a disabled one does
/// nothing and is no tab stop. Debug selector `switch:<aria label>`.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    disabled: bool,
    aria_label: SharedString,
    on_toggle: Option<BoolHandler>,
    focus: Option<FocusHandle>,
}

pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    disabled: bool,
    aria_label: impl Into<SharedString>,
) -> Switch {
    Switch {
        id: id.into(),
        on,
        disabled,
        aria_label: aria_label.into(),
        on_toggle: None,
        focus: None,
    }
}

impl Switch {
    /// Tracks `handle` (made a tab stop), so its owner can focus the
    /// switch and tell whether it has the keys.
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// Called with the new state.
    pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let motion = motion::state(self.id.clone(), window, cx);
        let focus = self
            .focus
            .clone()
            .unwrap_or_else(|| own_focus(&self.id, window, cx));
        let ring_on = !self.disabled && keyboard_focused(&focus, window);
        let look = current(cx).clone();
        let (pos, colour, squish, hover, ring) = motion.update(cx, |m, cx| {
            let hovered = m.hovered && !self.disabled;
            let pressed = m.pressed && !self.disabled;
            let mut f = m.frame(window, cx);
            let pos = f.toggle("pos", self.on, tokens::SLIDE);
            let colour = f.toggle("colour", self.on, tokens::TRACK);
            let squish = f.toggle("squish", pressed, tokens::GROW);
            let hover = f.toggle("hover", hovered, tokens::COLOUR);
            let ring = f.toggle("ring", ring_on, tokens::FOCUS);
            f.finish(window);
            (pos, colour, squish, hover, ring)
        });
        let track = motion::mix(
            look.color(TokenKey::Active),
            look.color(TokenKey::Accent),
            colour,
        );
        // Hovered, the track leans a little toward the text colour.
        let track = motion::mix(track, look.color(TokenKey::Fg), 0.08 * hover);
        let knob = motion::mix(
            look.color(TokenKey::Fg3),
            look.color(TokenKey::OnAccent),
            colour,
        );
        let (left, width) = switch_knob(pos, squish);
        let label = self.aria_label.clone();
        let knob_label = self.aria_label.clone();
        let mut el = div()
            .id(self.id)
            .debug_selector({
                let label = label.clone();
                move || format!("switch:{label}")
            })
            .probe(format!("switch:{label}"))
            .role(Role::Switch)
            .aria_label(self.aria_label)
            .aria_toggled(if self.on {
                Toggled::True
            } else {
                Toggled::False
            })
            .relative()
            .flex_none()
            .w(px(SWITCH_WIDTH))
            .h(px(SWITCH_HEIGHT))
            .rounded(px(RADIUS_PILL))
            .bg(track)
            .shadow(
                motion::focus_ring(look.color(TokenKey::Accent), ring)
                    .into_iter()
                    .collect(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(SWITCH_INSET))
                    .left(px(left))
                    .probe(format!("switch-knob:{knob_label}"))
                    .debug_selector(move || format!("switch-knob:{knob_label}"))
                    .w(px(width))
                    .h(px(SWITCH_KNOB))
                    .rounded(px(RADIUS_PILL))
                    .bg(knob)
                    .shadow(vec![raised_shadow(&look)]),
            );
        el = cursor::set(
            el,
            cursor::control(self.disabled),
            format!("switch:{label}"),
            window,
        );
        if !self.disabled {
            let on = self.on;
            // gpui gives a tracked handle no tab stop of its own.
            el = el.track_focus(&focus.tab_stop(true));
            el = tab_moves(el.tab_index(0).key_context(context(SWITCH_CONTEXT)));
            el = track_pointer(el, &motion);
            if let Some(f) = self.on_toggle {
                let g = f.clone();
                el = el
                    .on_action(move |_: &Toggle, window, cx| f(!on, window, cx))
                    .on_click(move |event: &ClickEvent, window, cx| {
                        // Keys arrive as `Toggle` (key down); gpui's own
                        // key-up click would flip it a second time.
                        if !event.is_keyboard() {
                            g(!on, window, cx)
                        }
                    });
            }
        }
        swallow_mouse(div().flex_none()).child(el)
    }
}

/// A switch knob's left edge and width, `pos` of the way from off (0) to
/// on (1) and `squish` of the way pressed: pressed, it stretches by
/// [`tokens::SWITCH_KNOB_STRETCH`] toward where it travels next.
pub fn switch_knob(pos: f32, squish: f32) -> (f32, f32) {
    let travel = SWITCH_WIDTH - SWITCH_KNOB - 2.0 * SWITCH_INSET;
    let stretch = tokens::SWITCH_KNOB_STRETCH * squish.clamp(0.0, 1.0);
    let left = SWITCH_INSET + travel * pos - stretch * pos;
    (left, SWITCH_KNOB + stretch)
}
