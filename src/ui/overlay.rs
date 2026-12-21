//! The kit's floating things: dialogs (scrim and card), menus and their
//! items, popovers entering, and selectable cards.
//!
//! Every one enters with [`tokens::ENTER`] (a fade and a short rise) where
//! motion may run ([`motion::live`]), and is at rest at once otherwise. A
//! dialog's card and its scrim fade in together; the card rises
//! [`tokens::DIALOG_RISE`]. The motion only changes how they are drawn:
//! a dialog takes its keys and clicks from its first frame.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, ClickEvent, Div, ElementId, Hsla, InteractiveElement, IntoElement,
    MouseButton, Role, ScrollEvent, SharedString, Styled, Window,
};

use super::motion::{self, MotionState};
use super::{swallow_mouse, tokens};
use crate::look::metrics::{LISTBOX_OPTION_HEIGHT, LISTBOX_PAD, RADIUS_POPOVER, RADIUS_ROW_TIGHT};
use crate::look::ui::floating_layer;
use crate::look::{current, text, Look, TokenKey};

/// The entry of a dialog (or any modal layer) a view keeps while it is
/// up. Make one when the dialog opens; [`ModalMotion::presence`] each
/// frame.
#[derive(Default)]
pub struct ModalMotion(MotionState);

impl ModalMotion {
    pub fn new() -> Self {
        Self::default()
    }

    /// How far in the dialog is this frame, 0 to 1 (1 at once where
    /// motion may not run).
    pub fn presence(&mut self, window: &Window, cx: &App) -> f32 {
        let mut f = self.0.frame_entering(window, cx);
        let p = f.value_from("presence", 0.0, 1.0, tokens::ENTER);
        f.finish(window);
        p
    }
}

/// The scrim's colour `presence` of the way in.
pub fn scrim(look: &Look, presence: f32) -> Hsla {
    motion::fade(look.color(TokenKey::Scrim), presence)
}

/// A scrim keeps the other buttons and the wheel from what is under it (a
/// dialog answers the left button and the moves itself).
pub(crate) fn keep_from_beneath<E: InteractiveElement>(el: E) -> E {
    let mut el = el.on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation());
    for button in [MouseButton::Right, MouseButton::Middle] {
        el = el
            .on_mouse_down(button, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(button, |_, _, cx| cx.stop_propagation());
    }
    el
}

/// A dialog's card `presence` of the way in: it fades in and rises
/// [`tokens::DIALOG_RISE`] into its place. Layout is unchanged (the card
/// is drawn shifted, never laid out elsewhere).
pub fn dialog_card<E: Styled>(el: E, presence: f32) -> E {
    rise(el, presence, tokens::DIALOG_RISE)
}

/// `el` drawn `presence` of the way in: faded and `by` px lower until it
/// lands.
pub fn rise<E: Styled>(el: E, presence: f32, by: f32) -> E {
    let p = presence.clamp(0.0, 1.0);
    el.relative().top(px(by * (1.0 - p))).opacity(p)
}

/// A popover (a menu, a tooltip) that fades and rises in when it appears.
/// Wraps the popover's panel; keeps its own motion by `id` while drawn.
#[derive(IntoElement)]
pub struct Entering {
    id: ElementId,
    child: AnyElement,
    rise: f32,
}

/// `child` entering as a popover does.
pub fn entering(id: impl Into<ElementId>, child: impl IntoElement) -> Entering {
    Entering {
        id: id.into(),
        child: child.into_any_element(),
        rise: tokens::ENTER_RISE,
    }
}

impl Entering {
    /// Rises `by` px instead of [`tokens::ENTER_RISE`] (negative: drops).
    pub fn rise(mut self, by: f32) -> Self {
        self.rise = by;
        self
    }
}

impl RenderOnce for Entering {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = motion::state(self.id, window, cx);
        let p = state.update(cx, |m, cx| {
            let mut f = m.frame_entering(window, cx);
            let p = f.value_from("presence", 0.0, 1.0, tokens::ENTER);
            f.finish(window);
            p
        });
        rise(div(), p, self.rise).child(self.child)
    }
}

/// A menu's panel (`Role::Menu`): `surface`, the floating layer's edge
/// and shadow, radius `popover`, padding 4, `width` wide. Add
/// [`MenuItem`]s as children; wrap it in [`entering`] where it appears.
/// It keeps every press to itself.
pub fn menu_panel(
    look: &Look,
    id: impl Into<ElementId>,
    aria_label: impl Into<SharedString>,
) -> gpui::Stateful<Div> {
    swallow_mouse(floating_layer(
        look,
        div()
            .id(id)
            .role(Role::Menu)
            .aria_label(aria_label)
            .occlude()
            .flex()
            .flex_col()
            .p(px(LISTBOX_PAD))
            .rounded(px(RADIUS_POPOVER))
            .bg(look.color(TokenKey::Surface)),
    ))
}

type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A menu item (`Role::MenuItem`): `desc` text, a listbox option's height
/// and radius, its `hover` fill fading in under the pointer. Debug
/// selector as given. An optional shortcut sits on the right in `fg-3`;
/// a disabled item is drawn in `fg-3`, gets no hover fill and ignores
/// clicks.
#[derive(IntoElement)]
pub struct MenuItem {
    id: ElementId,
    label: SharedString,
    selector: Option<String>,
    on_click: Option<ClickHandler>,
    shortcut: Option<SharedString>,
    disabled: bool,
}

pub fn menu_item(id: impl Into<ElementId>, label: impl Into<SharedString>) -> MenuItem {
    MenuItem {
        id: id.into(),
        label: label.into(),
        selector: None,
        on_click: None,
        shortcut: None,
        disabled: false,
    }
}

/// The 1 px `line` between groups of a menu's items, with 4 px above and
/// below.
pub fn menu_separator(look: &Look) -> Div {
    div()
        .flex_none()
        .my(px(4.0))
        .mx(px(6.0))
        .h(px(crate::look::metrics::LINE))
        .bg(look.color(TokenKey::Line))
}

impl MenuItem {
    /// The debug selector tests find it by.
    pub fn selector(mut self, selector: impl Into<String>) -> Self {
        self.selector = Some(selector.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// The key that does the same, shown on the right (`⌘C`).
    pub fn shortcut(mut self, shortcut: Option<impl Into<SharedString>>) -> Self {
        self.shortcut = shortcut.map(Into::into);
        self
    }

    /// Drawn dimmed, and clicks do nothing.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for MenuItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = motion::state(self.id.clone(), window, cx);
        let look = current(cx).clone();
        let (hover, press) = state.update(cx, |m, cx| {
            let (hovered, pressed) = (m.hovered, m.pressed);
            let mut f = m.frame(window, cx);
            let hover = f.toggle("hover", hovered, tokens::COLOUR);
            let press = f.toggle("press", pressed && hovered, tokens::COLOUR);
            f.finish(window);
            (hover, press)
        });
        let fill = if self.disabled {
            gpui::transparent_black()
        } else {
            motion::mix(
                motion::fade(look.color(TokenKey::Hover), hover),
                look.color(TokenKey::Active),
                press,
            )
        };
        let label_color = if self.disabled {
            look.color(TokenKey::Fg3)
        } else {
            look.color(TokenKey::Fg)
        };
        let selector = self.selector.clone();
        let mut el = text::desc(div())
            .id(self.id)
            .role(Role::MenuItem)
            .aria_label(self.label.clone())
            .when_some(selector, |el, s| el.debug_selector(move || s.clone()))
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(24.0))
            .h(px(LISTBOX_OPTION_HEIGHT))
            .px(px(10.0))
            .rounded(px(RADIUS_ROW_TIGHT))
            .whitespace_nowrap()
            .text_color(label_color)
            .bg(fill)
            .child(self.label.clone())
            .when_some(self.shortcut.clone(), |el, keys| {
                el.child(div().text_color(look.color(TokenKey::Fg3)).child(keys))
            });
        el = super::cursor::set(
            el,
            super::cursor::control(self.disabled),
            format!("menu-item:{}", self.label),
            window,
        );
        el = super::track_pointer(el, &state);
        if let Some(f) = self.on_click.filter(|_| !self.disabled) {
            el = el.on_click(move |_: &ClickEvent, window, cx| f(window, cx));
        }
        el
    }
}
