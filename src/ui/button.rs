//! Buttons: the pill with a label and the square icon button.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    div, px, App, ClickEvent, ElementId, FocusHandle, FontWeight, Role, SharedString, Window,
};

use super::{
    context, keyboard_focused, own_focus, swallow_mouse, tab_moves, track_pointer, ClickHandler,
    Press, BUTTON_CONTEXT,
};
use super::{cursor, motion, tokens};
use crate::look::metrics::{
    BUTTON_HEIGHTS, BUTTON_PADS_X, DISABLED_OPACITY, ICON_SIZE, LINE, RADIUS_PILL,
};
use crate::look::ui::icon;
use crate::look::{current, text, Icon, TokenKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// `accent` fill, `on-accent` text, weight 500.
    Primary,
    /// 1 px `line-strong` ring, `fg` text.
    Secondary,
    /// No ring, `fg-2` text, `hover` fill on hover.
    Ghost,
    /// Secondary with `red` text.
    Danger,
}

/// A pill button. Click, Space or Enter presses it. Debug selector
/// `button:<label>`.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    kind: ButtonKind,
    height: f32,
    disabled: bool,
    leading_icon: Option<Icon>,
    on_click: Option<ClickHandler>,
    focus: Option<FocusHandle>,
    pad_x: Option<f32>,
    text_color: Option<TokenKey>,
    ring_always: bool,
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    height: f32,
) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        kind,
        height,
        disabled: false,
        leading_icon: None,
        on_click: None,
        focus: None,
        pad_x: None,
        text_color: None,
        ring_always: false,
    }
}

impl Button {
    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Drawn at [`DISABLED_OPACITY`], ignores clicks and keys, no tab stop.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn leading_icon(mut self, glyph: Icon) -> Self {
        self.leading_icon = Some(glyph);
        self
    }

    /// Tracks `handle` (made a tab stop), so its owner can focus the
    /// button and tell whether it has the keys.
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// Horizontal padding other than the height's own.
    pub fn pad_x(mut self, pad: f32) -> Self {
        self.pad_x = Some(pad);
        self
    }

    /// Its focus ring shows whenever it has the keys, not only when the
    /// keyboard brought them: a dialog's default button, so it is clear
    /// what Enter presses.
    pub fn ring_on_focus(mut self) -> Self {
        self.ring_always = true;
        self
    }

    /// Label colour other than the kind's own.
    pub fn text_color(mut self, token: TokenKey) -> Self {
        self.text_color = Some(token);
        self
    }
}

/// The horizontal padding of a button `height` high (the board's three
/// sizes; 16 otherwise).
fn button_pad(height: f32) -> f32 {
    BUTTON_HEIGHTS
        .iter()
        .position(|h| *h == height)
        .map_or(BUTTON_PADS_X[1], |i| BUTTON_PADS_X[i])
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let motion = motion::state(self.id.clone(), window, cx);
        let focus = self
            .focus
            .clone()
            .unwrap_or_else(|| own_focus(&self.id, window, cx));
        let ring_on = !self.disabled
            && if self.ring_always {
                focus.is_focused(window)
            } else {
                keyboard_focused(&focus, window)
            };
        let look = current(cx).clone();
        let (hover, press, ring) = motion.update(cx, |m, cx| {
            let hovered = m.hovered && !self.disabled;
            let pressed = m.pressed && hovered;
            let mut f = m.frame(window, cx);
            let hover = f.toggle("hover", hovered, tokens::COLOUR);
            let press = f.toggle("press", pressed, tokens::COLOUR);
            let ring = f.toggle("ring", ring_on, tokens::FOCUS);
            f.finish(window);
            (hover, press, ring)
        });
        let (fg, ring_line) = match self.kind {
            ButtonKind::Primary => (TokenKey::OnAccent, false),
            ButtonKind::Secondary => (TokenKey::Fg, true),
            ButtonKind::Ghost => (TokenKey::Fg2, false),
            ButtonKind::Danger => (TokenKey::Red, true),
        };
        let fg = look.color(self.text_color.unwrap_or(fg));
        let fill = button_fill(&look, self.kind, hover, press);
        let label = self.label.clone();
        let cursor_name = format!("button:{}", self.label);
        let mut el = text::desc(div())
            .id(self.id)
            .debug_selector(move || format!("button:{label}"))
            .role(Role::Button)
            .aria_label(self.label.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(tokens::space::SM))
            .h(px(self.height))
            .px(px(self.pad_x.unwrap_or_else(|| button_pad(self.height))))
            .rounded(px(RADIUS_PILL))
            .text_color(fg)
            .whitespace_nowrap()
            .when(self.kind == ButtonKind::Primary, |el| {
                el.font_weight(FontWeight::MEDIUM)
            })
            .when_some(fill, |el, fill| el.bg(fill))
            .when(ring_line, |el| {
                el.border(px(LINE))
                    .border_color(look.color(TokenKey::LineStrong))
            })
            .shadow(
                motion::focus_ring(look.color(TokenKey::Accent), ring)
                    .into_iter()
                    .collect(),
            )
            .when_some(self.leading_icon, |el, glyph| {
                el.child(icon(glyph, px(ICON_SIZE), fg))
            })
            .child(self.label);
        el = cursor::set(el, cursor::control(self.disabled), cursor_name, window);
        if self.disabled {
            el = el.opacity(DISABLED_OPACITY);
        } else {
            // gpui gives a tracked handle no tab stop of its own.
            el = el.track_focus(&focus.tab_stop(true));
            el = tab_moves(el.tab_index(0).key_context(context(BUTTON_CONTEXT)));
            el = track_pointer(el, &motion);
            if let Some(f) = self.on_click {
                let g = f.clone();
                el = el
                    .on_action(move |_: &Press, window, cx| f(window, cx))
                    .on_click(move |event: &ClickEvent, window, cx| {
                        if !event.is_keyboard() {
                            g(window, cx)
                        }
                    });
            }
        }
        swallow_mouse(div().flex_none()).child(el)
    }
}

/// A button's fill, `hover` and `press` of the way in: primary keeps its
/// `accent` and leans toward `on-accent`; the others fade the `hover`
/// fill in, then `active` while pressed.
fn button_fill(
    look: &crate::look::Look,
    kind: ButtonKind,
    hover: f32,
    press: f32,
) -> Option<gpui::Hsla> {
    match kind {
        ButtonKind::Primary => {
            let accent = look.color(TokenKey::Accent);
            let on = look.color(TokenKey::OnAccent);
            Some(motion::mix(accent, on, 0.10 * hover + 0.08 * press))
        }
        _ if hover <= 0.0 && press <= 0.0 => None,
        _ => {
            let hovered = motion::fade(look.color(TokenKey::Hover), hover);
            Some(motion::mix(hovered, look.color(TokenKey::Active), press))
        }
    }
}

/// A square icon button: a 16 px icon in `fg-2`, its `hover` and `active`
/// fills fading in, the focus ring for keyboard focus. Click, Space or
/// Enter presses it; disabled it is drawn at [`DISABLED_OPACITY`], takes
/// nothing and is no tab stop. The debug selector is the id.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    glyph: Icon,
    size: f32,
    radius: f32,
    aria_label: SharedString,
    disabled: bool,
    focus: Option<FocusHandle>,
    on_click: Option<ClickHandler>,
}

pub fn icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    size: f32,
    aria_label: impl Into<SharedString>,
) -> IconButton {
    IconButton {
        id: id.into(),
        glyph,
        size,
        radius: crate::look::metrics::RADIUS_SM,
        aria_label: aria_label.into(),
        disabled: false,
        focus: None,
        on_click: None,
    }
}

impl IconButton {
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let motion = motion::state(self.id.clone(), window, cx);
        let focus = self
            .focus
            .clone()
            .unwrap_or_else(|| own_focus(&self.id, window, cx));
        let ring_on = !self.disabled && keyboard_focused(&focus, window);
        let look = current(cx).clone();
        let (hover, press, ring) = motion.update(cx, |m, cx| {
            let hovered = m.hovered && !self.disabled;
            let pressed = m.pressed && hovered;
            let mut f = m.frame(window, cx);
            let hover = f.toggle("hover", hovered, tokens::COLOUR);
            let press = f.toggle("press", pressed, tokens::COLOUR);
            let ring = f.toggle("ring", ring_on, tokens::FOCUS);
            f.finish(window);
            (hover, press, ring)
        });
        let fill = motion::mix(
            motion::fade(look.color(TokenKey::Hover), hover),
            look.color(TokenKey::Active),
            press,
        );
        let selector = self.id.to_string();
        let cursor_name = selector.clone();
        let mut el = div()
            .id(self.id)
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(self.aria_label)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(self.size))
            .rounded(px(self.radius))
            .bg(fill)
            .shadow(
                motion::focus_ring(look.color(TokenKey::Accent), ring)
                    .into_iter()
                    .collect(),
            )
            .child(icon(self.glyph, px(ICON_SIZE), look.color(TokenKey::Fg2)));
        el = cursor::set(
            el,
            cursor::control(self.disabled),
            cursor_name.clone(),
            window,
        );
        if self.disabled {
            el = el.opacity(DISABLED_OPACITY);
        } else {
            el = tab_moves(
                el.track_focus(&focus.tab_stop(true))
                    .tab_index(0)
                    .key_context(context(BUTTON_CONTEXT)),
            );
            el = track_pointer(el, &motion);
            if let Some(f) = self.on_click {
                let g = f.clone();
                el = el
                    .on_action(move |_: &Press, window, cx| f(window, cx))
                    .on_click(move |event: &ClickEvent, window, cx| {
                        if !event.is_keyboard() {
                            g(window, cx)
                        }
                    });
            }
        }
        swallow_mouse(div().flex_none()).child(el)
    }
}
