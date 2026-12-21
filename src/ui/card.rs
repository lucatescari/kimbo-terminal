//! The kit's selectable card: one look for every card that can be the
//! chosen one (theme cards, the gallery's cards, the mascot's skins).
//!
//! A media slot on top (a theme preview, a skin's picture: the caller
//! rounds its top corners, gpui clips children to the box and not to its
//! curve), then the title with the `Active` badge when selected, then an
//! optional meta line. A ring is drawn over the card: `line-strong` at
//! rest, leaning toward `fg-2` on hover and press, and the theme accent
//! (`panel.activeBorder`), [`CARD_SELECTED_RING`] wide, when selected.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, ClickEvent, Div, ElementId, Entity, FocusHandle, FontWeight,
    MouseButton, Role, SharedString, Stateful, Window,
};

use super::motion::{self, MotionState};
use super::{swallow_mouse, tokens, Probe};
use crate::look::metrics::{CARD_SELECTED_RING, LINE, RADIUS_CARD, RADIUS_PILL};
use crate::look::{current, text, Look, TokenKey};

pub const CARD_META_PAD_TOP: f32 = 10.0;
pub const CARD_META_PAD_X: f32 = 14.0;
pub const CARD_META_PAD_BOTTOM: f32 = 12.0;
pub const CARD_META_GAP: f32 = 2.0;
pub const CARD_TITLE_SIZE: f32 = 14.0;
const TITLE_GAP: f32 = 8.0;
pub const BADGE_HEIGHT: f32 = 18.0;
const BADGE_PAD_X: f32 = 7.0;
const BADGE_TEXT: f32 = 11.0;
/// The badge's text everywhere something is the chosen one.
pub const ACTIVE: &str = "Active";

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type HoverHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type Extend = Box<dyn FnOnce(Stateful<gpui::Div>) -> Stateful<gpui::Div>>;

/// The `Active` badge: an accent pill, `on-accent` text 11 px. Debug
/// selector `selector`. The palette's Themes rows show it too.
pub fn active_badge(selector: impl Into<String>, look: &Look) -> gpui::Div {
    let selector = selector.into();
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .h(px(BADGE_HEIGHT))
        .px(px(BADGE_PAD_X))
        .rounded(px(RADIUS_PILL))
        .bg(look.color(TokenKey::Accent))
        .text_color(look.color(TokenKey::OnAccent))
        .text_size(px(BADGE_TEXT))
        .line_height(px(BADGE_HEIGHT))
        .child(ACTIVE)
}

/// See the module doc. Built with [`selectable_card`].
#[derive(IntoElement)]
pub struct SelectableCard {
    id: ElementId,
    selector: String,
    label: SharedString,
    title: SharedString,
    /// `None`: a card that is never the chosen one (a gallery card): a
    /// group, no tab stop of its own, no ring change.
    selected: Option<bool>,
    badge_selector: Option<String>,
    media: Option<AnyElement>,
    meta: Option<AnyElement>,
    overlays: Vec<AnyElement>,
    focus: Option<FocusHandle>,
    key_context: Option<gpui::KeyContext>,
    on_pick: Option<Handler>,
    on_hover: Option<HoverHandler>,
    extend: Option<Extend>,
}

/// A card `id` (also its debug selector and probe name), read as `label`,
/// titled `title`.
pub fn selectable_card(
    id: impl Into<String>,
    label: impl Into<SharedString>,
    title: impl Into<SharedString>,
) -> SelectableCard {
    let selector = id.into();
    SelectableCard {
        id: ElementId::Name(selector.clone().into()),
        selector,
        label: label.into(),
        title: title.into(),
        selected: None,
        badge_selector: None,
        media: None,
        meta: None,
        overlays: Vec::new(),
        focus: None,
        key_context: None,
        on_pick: None,
        on_hover: None,
        extend: None,
    }
}

impl SelectableCard {
    /// A card that can be the chosen one: a radio button, ringed in accent
    /// with the `Active` badge (debug selector `badge`) when `selected`.
    pub fn selected(mut self, selected: bool, badge: impl Into<String>) -> Self {
        self.selected = Some(selected);
        self.badge_selector = Some(badge.into());
        self
    }

    pub fn media(mut self, media: impl IntoElement) -> Self {
        self.media = Some(media.into_any_element());
        self
    }

    pub fn meta(mut self, meta: Option<AnyElement>) -> Self {
        self.meta = meta;
        self
    }

    /// Drawn over the card, after the ring (an Install pill, an X).
    pub fn overlay(mut self, el: impl IntoElement) -> Self {
        self.overlays.push(el.into_any_element());
        self
    }

    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    pub fn key_context(mut self, context: gpui::KeyContext) -> Self {
        self.key_context = Some(context);
        self
    }

    /// Click, Space or Enter picks it.
    pub fn on_pick(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }

    /// Called as the pointer enters and leaves (the card follows hover
    /// itself; this is for the owner's own state).
    pub fn on_hover(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(Rc::new(f));
        self
    }

    /// Anything else on the card's element: more actions, an accessible
    /// description.
    pub fn extend(
        mut self,
        f: impl FnOnce(Stateful<gpui::Div>) -> Stateful<gpui::Div> + 'static,
    ) -> Self {
        self.extend = Some(Box::new(f));
        self
    }
}

/// The ring's width and colour: `line-strong` at rest, toward `fg-2` by
/// hover and press, the accent [`CARD_SELECTED_RING`] wide by `picked`.
pub fn card_ring(look: &Look, hover: f32, press: f32, picked: f32) -> (f32, gpui::Hsla) {
    let lean = (0.35 * hover + 0.25 * press).min(0.6);
    let edge = motion::mix(
        look.color(TokenKey::LineStrong),
        look.color(TokenKey::Fg2),
        lean,
    );
    let colour = motion::mix(edge, look.color(TokenKey::Accent), picked);
    (LINE + (CARD_SELECTED_RING - LINE) * picked, colour)
}

/// Keeps `state` told whether the pointer is over `el` and pressed on it;
/// `on_hover` is the owner's own handler.
fn follow_pointer(
    mut el: Stateful<Div>,
    state: &Entity<MotionState>,
    on_hover: Option<HoverHandler>,
) -> Stateful<Div> {
    let hover_state = state.downgrade();
    el = el.on_hover(move |h, window, cx| {
        let h = *h;
        hover_state
            .update(cx, |m, cx| {
                m.hovered = h;
                cx.notify();
            })
            .ok();
        if let Some(f) = &on_hover {
            f(h, window, cx);
        }
    });
    let (down, up, out) = (state.downgrade(), state.downgrade(), state.downgrade());
    el.on_mouse_down(MouseButton::Left, move |_, _, cx| {
        down.update(cx, |m, cx| {
            m.pressed = true;
            cx.notify();
        })
        .ok();
    })
    .on_mouse_up(MouseButton::Left, move |_, _, cx| {
        up.update(cx, |m, cx| {
            m.pressed = false;
            cx.notify();
        })
        .ok();
    })
    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
        out.update(cx, |m, cx| {
            m.pressed = false;
            cx.notify();
        })
        .ok();
    })
}

impl RenderOnce for SelectableCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = motion::state(self.id.clone(), window, cx);
        let selectable = self.selected.is_some();
        let selected = self.selected.unwrap_or(false);
        let focus = self.focus.clone().filter(|_| selectable);
        let ring_on = focus
            .as_ref()
            .is_some_and(|f| super::keyboard_focused(f, window));
        let look = current(cx).clone();
        let (hover, press, picked, ring) = state.update(cx, |m, cx| {
            let pressed = m.pressed && m.hovered;
            let hovered = m.hovered;
            let mut f = m.frame(window, cx);
            let hover = f.toggle("hover", hovered, tokens::COLOUR);
            let press = f.toggle("press", pressed, tokens::COLOUR);
            let picked = f.toggle("picked", selected, tokens::SLIDE);
            let ring = f.toggle("ring", ring_on, tokens::FOCUS);
            f.finish(window);
            (hover, press, picked, ring)
        });
        let (ring_width, ring_colour) = card_ring(&look, hover, press, picked);
        let mut title = div().flex().items_center().gap(px(TITLE_GAP)).child(
            text::body(div())
                .text_size(px(CARD_TITLE_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(look.color(TokenKey::Fg))
                .child(self.title),
        );
        if let (true, Some(badge)) = (selected, self.badge_selector) {
            title = title.child(active_badge(badge, &look).opacity(picked.max(0.0)));
        }
        let selector = self.selector.clone();
        let mut el = div()
            .id(self.id)
            .debug_selector(move || selector)
            .probe(self.selector)
            .aria_label(self.label)
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(px(RADIUS_CARD))
            .overflow_hidden()
            .bg(look.color(TokenKey::Surface))
            .shadow(
                motion::focus_ring(look.color(TokenKey::Accent), ring)
                    .into_iter()
                    .collect(),
            )
            .children(self.media)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(CARD_META_GAP))
                    .pt(px(CARD_META_PAD_TOP))
                    .px(px(CARD_META_PAD_X))
                    .pb(px(CARD_META_PAD_BOTTOM))
                    .child(title)
                    .children(self.meta),
            )
            // The ring over the card, so the media does not cover it.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(RADIUS_CARD))
                    .border(px(ring_width))
                    .border_color(ring_colour),
            )
            .children(self.overlays);
        el = if selectable {
            el.role(Role::RadioButton).aria_selected(selected)
        } else {
            el.role(Role::Group)
        };
        if let Some(focus) = focus {
            el = el.track_focus(&focus).tab_index(0);
        }
        if let Some(context) = self.key_context {
            el = el.key_context(context);
        } else if selectable {
            el = el.key_context(super::context(super::BUTTON_CONTEXT));
        }
        el = follow_pointer(el, &state, self.on_hover.clone());
        if let Some(f) = self.on_pick.filter(|_| selectable) {
            let g = f.clone();
            el = el
                .cursor(super::cursor::control(false))
                .on_action(move |_: &super::Press, window, cx| f(window, cx))
                .on_click(move |event: &ClickEvent, window, cx| {
                    if !event.is_keyboard() {
                        g(window, cx)
                    }
                });
        }
        if let Some(f) = self.extend {
            el = f(el);
        }
        if selectable {
            el = super::tab_moves(el);
        }
        // A grid item that clips collapses to no height; the wrapper does
        // not.
        swallow_mouse(div().min_w_0()).child(el)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_line_strong_at_rest_and_accent_when_picked() {
        let look = Look::builtin_default();
        let (w, c) = card_ring(&look, 0.0, 0.0, 0.0);
        assert_eq!(w, LINE);
        assert_eq!(c, look.color(TokenKey::LineStrong));
        let (w, c) = card_ring(&look, 1.0, 1.0, 1.0);
        assert_eq!(w, CARD_SELECTED_RING);
        assert_eq!(
            c,
            look.color(TokenKey::Accent),
            "hover does not tint the selected ring"
        );
    }
}
