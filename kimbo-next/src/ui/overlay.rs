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
    div, px, AnyElement, App, ClickEvent, Div, ElementId, Hsla, IntoElement, MouseButton, Role,
    SharedString, Styled, Window,
};

use super::motion::{self, MotionState};
use super::{swallow_mouse, tokens};
use crate::look::metrics::{
    LINE, LISTBOX_OPTION_HEIGHT, LISTBOX_PAD, RADIUS_CARD, RADIUS_POPOVER, RADIUS_ROW_TIGHT,
};
use crate::look::ui::floating_layer;
use crate::look::{current, text, Look, TokenKey};

// ---- Dialogs -----------------------------------------------------------------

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

// ---- Popovers and menus -------------------------------------------------------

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
/// selector as given.
#[derive(IntoElement)]
pub struct MenuItem {
    id: ElementId,
    label: SharedString,
    selector: Option<String>,
    on_click: Option<ClickHandler>,
}

pub fn menu_item(id: impl Into<ElementId>, label: impl Into<SharedString>) -> MenuItem {
    MenuItem {
        id: id.into(),
        label: label.into(),
        selector: None,
        on_click: None,
    }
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
        let fill = motion::mix(
            motion::fade(look.color(TokenKey::Hover), hover),
            look.color(TokenKey::Active),
            press,
        );
        let selector = self.selector.clone();
        let mut el = text::desc(div())
            .id(self.id)
            .role(Role::MenuItem)
            .aria_label(self.label.clone())
            .when_some(selector, |el, s| el.debug_selector(move || s.clone()))
            .flex()
            .flex_none()
            .items_center()
            .h(px(LISTBOX_OPTION_HEIGHT))
            .px(px(10.0))
            .rounded(px(RADIUS_ROW_TIGHT))
            .whitespace_nowrap()
            .text_color(look.color(TokenKey::Fg))
            .bg(fill)
            .child(self.label);
        el = super::track_pointer(el, &state);
        if let Some(f) = self.on_click {
            el = el.on_click(move |_: &ClickEvent, window, cx| f(window, cx));
        }
        el
    }
}

// ---- Cards -------------------------------------------------------------------

/// A card that can be picked (a mascot skin): `raised`, radius `card`,
/// a 1 px `line` that leans toward `line-strong` on hover, and an
/// `accent` ring that grows in when it is the selected one. Click,
/// Space or Enter picks it (`Role::RadioButton`). Debug selector as
/// given.
#[derive(IntoElement)]
pub struct PickCard {
    id: ElementId,
    label: SharedString,
    selected: bool,
    selector: Option<String>,
    on_pick: Option<ClickHandler>,
    focus: Option<gpui::FocusHandle>,
    children: Vec<AnyElement>,
}

pub fn pick_card(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
) -> PickCard {
    PickCard {
        id: id.into(),
        label: label.into(),
        selected,
        selector: None,
        on_pick: None,
        focus: None,
        children: Vec::new(),
    }
}

/// How wide the selected card's ring is.
pub const PICK_RING: f32 = 2.0;

impl PickCard {
    pub fn selector(mut self, selector: impl Into<String>) -> Self {
        self.selector = Some(selector.into());
        self
    }

    pub fn on_pick(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }

    /// Takes the keys through `handle` (the owner's Tab order) instead of
    /// a handle of its own.
    pub fn track_focus(mut self, handle: &gpui::FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }
}

impl ParentElement for PickCard {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for PickCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = motion::state(self.id.clone(), window, cx);
        let focus = self
            .focus
            .clone()
            .unwrap_or_else(|| super::own_focus(&self.id, window, cx));
        let ring_on = super::keyboard_focused(&focus, window);
        let look = current(cx).clone();
        let (hover, picked, ring) = state.update(cx, |m, cx| {
            let hovered = m.hovered;
            let mut f = m.frame(window, cx);
            let hover = f.toggle("hover", hovered, tokens::COLOUR);
            let picked = f.toggle("picked", self.selected, tokens::SLIDE);
            let ring = f.toggle("ring", ring_on, tokens::FOCUS);
            f.finish(window);
            (hover, picked, ring)
        });
        let edge = motion::mix(
            look.color(TokenKey::Line),
            look.color(TokenKey::LineStrong),
            hover,
        );
        let accent = look.color(TokenKey::Accent);
        let mut shadows: Vec<gpui::BoxShadow> = Vec::new();
        if picked > 0.001 {
            shadows.push(gpui::BoxShadow {
                color: motion::fade(accent, picked),
                offset: gpui::point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(PICK_RING * picked),
                inset: false,
            });
        }
        if let Some(r) = motion::focus_ring(accent, ring) {
            let mut r = r;
            r.spread_radius += px(PICK_RING * picked);
            shadows.push(r);
        }
        let selector = self.selector.clone();
        let on_pick = self.on_pick.clone();
        let key = self.on_pick.clone();
        let mut el = div()
            .id(self.id)
            .role(Role::RadioButton)
            .aria_label(self.label)
            .aria_selected(self.selected)
            .when_some(selector, |el, s| el.debug_selector(move || s.clone()))
            .track_focus(&focus.tab_stop(true))
            .tab_index(0)
            .key_context(super::context(super::BUTTON_CONTEXT))
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(px(tokens::space::SM))
            .p(px(tokens::space::MD))
            .rounded(px(RADIUS_CARD))
            .bg(look.color(TokenKey::Raised))
            .border(px(LINE))
            .border_color(edge)
            .shadow(shadows)
            .children(self.children);
        el = super::tab_moves(super::track_pointer(el, &state));
        if let Some(f) = on_pick {
            el = el.on_click(move |event: &ClickEvent, window, cx| {
                if !event.is_keyboard() {
                    f(window, cx)
                }
            });
        }
        if let Some(f) = key {
            el = el.on_action(move |_: &super::Press, window, cx| f(window, cx));
        }
        swallow_mouse(div().flex_none())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(el)
    }
}
