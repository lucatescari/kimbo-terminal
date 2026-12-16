//! The shared components 1c builds (spec 10.4): key cap, icon, icon button
//! and the floating layer's edge and shadow. The other components of 10.4
//! are only metrics until phase 2.

use gpui::prelude::*;
use gpui::{
    div, point, px, svg, AnyView, App, BoxShadow, Context, Div, ElementId, Hsla, Pixels, Render,
    Role, SharedString, Stateful, Window,
};

use super::metrics::{
    ICON_SIZE, KEY_CAP_HEIGHT, KEY_CAP_MIN_WIDTH, KEY_CAP_PAD_X, LINE, RADIUS_KBD, RADIUS_SM,
    SHADOW_RING_ALPHA,
};
use super::{current, text, Icon, Look, TokenKey};

/// A key cap (`⌘K`): `raised`, a 1 px `line-strong` edge with a 2 px
/// bottom so it reads as a key, `mono_meta` in `fg`. Modifier and arrow
/// symbols are drawn a size up, as they come out small beside letters in
/// Geist Mono. Reads the current [`Look`] when drawn.
#[derive(IntoElement)]
pub struct KeyCap {
    label: SharedString,
    height: f32,
    color: TokenKey,
    hover_group: Option<SharedString>,
}

/// The size of a modifier or arrow symbol in a cap (letters are 11).
const KEY_CAP_SYMBOL_SIZE: f32 = 13.0;

/// Whether `c` is drawn at [`KEY_CAP_SYMBOL_SIZE`].
fn is_key_symbol(c: char) -> bool {
    matches!(
        c,
        '⌘' | '⌥' | '⇧' | '⌃' | '↑' | '↓' | '←' | '→' | '⏎' | '⌫' | '⌦' | '⇥'
    )
}

pub fn key_cap(label: impl Into<SharedString>) -> KeyCap {
    KeyCap {
        label: label.into(),
        height: KEY_CAP_HEIGHT,
        color: TokenKey::Fg,
        hover_group: None,
    }
}

impl KeyCap {
    /// A cap `height` high instead of [`KEY_CAP_HEIGHT`] (the 18 px caps
    /// inside a chip).
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// The label in `color` instead of `fg`.
    pub fn color(mut self, color: TokenKey) -> Self {
        self.color = color;
        self
    }

    /// Brightens (a `hover` fill, an `fg-3` edge) while the pointer is over
    /// the element of gpui group `group`, as on a Keybindings row.
    pub fn hover_group(mut self, group: impl Into<SharedString>) -> Self {
        self.hover_group = Some(group.into());
        self
    }
}

/// `label` cut into runs of symbols and of other characters, each with
/// whether it is symbols.
fn key_cap_runs(label: &str) -> Vec<(String, bool)> {
    let mut runs: Vec<(String, bool)> = Vec::new();
    for c in label.chars() {
        let symbol = is_key_symbol(c);
        match runs.last_mut() {
            Some((run, s)) if *s == symbol => run.push(c),
            _ => runs.push((c.to_string(), symbol)),
        }
    }
    runs
}

impl RenderOnce for KeyCap {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = current(cx);
        text::mono_meta(div())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .min_w(px(KEY_CAP_MIN_WIDTH))
            .h(px(self.height))
            .px(px(KEY_CAP_PAD_X))
            .rounded(px(RADIUS_KBD))
            .bg(look.color(TokenKey::Raised))
            .border(px(LINE))
            .border_b(px(2.0 * LINE))
            .border_color(look.color(TokenKey::LineStrong))
            .text_color(look.color(self.color))
            .when_some(self.hover_group, |el, group| {
                let (fill, edge) = (look.color(TokenKey::Hover), look.color(TokenKey::Fg3));
                el.group_hover(group, move |s| s.bg(fill).border_color(edge))
            })
            .children(key_cap_runs(&self.label).into_iter().map(|(run, symbol)| {
                div()
                    .when(symbol, |el| el.text_size(px(KEY_CAP_SYMBOL_SIZE)))
                    .child(run)
            }))
    }
}

/// `icon` drawn `size` square in `color`.
pub fn icon(icon: Icon, size: Pixels, color: Hsla) -> impl IntoElement {
    svg()
        .path(icon.path())
        .flex_none()
        .size(size)
        .text_color(color)
}

/// A square icon button, `size` wide, corner radius `radius`, a 16 px icon
/// in `fg-2`; hover `hover`, pressed `active`. Labelled for VoiceOver.
pub fn icon_button(
    look: &Look,
    id: impl Into<ElementId>,
    glyph: Icon,
    size: f32,
    radius: f32,
    aria_label: impl Into<SharedString>,
) -> Stateful<Div> {
    let hover = look.color(TokenKey::Hover);
    let active = look.color(TokenKey::Active);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(aria_label)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(radius))
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(active))
        .cursor(crate::ui::cursor::control(false))
        .child(icon(glyph, px(ICON_SIZE), look.color(TokenKey::Fg2)))
}

/// The edge and shadow of a floating layer (dialogs, popovers, find bar,
/// toast): 1 px `line-strong`, a ring in `fg` at 4 %, and the kit's two
/// black shadows (`0 1px 2px` and `0 8px 24px`, both at 0.3).
pub fn floating_layer<E: Styled>(look: &Look, el: E) -> E {
    let mut ring = look.color(TokenKey::Fg);
    ring.a *= SHADOW_RING_ALPHA;
    let mut shadows = vec![BoxShadow {
        color: ring,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(LINE),
        inset: false,
    }];
    shadows.extend(
        crate::ui::tokens::FLOATING_SHADOWS
            .iter()
            .map(|l| l.shadow()),
    );
    el.border(px(LINE))
        .border_color(look.color(TokenKey::LineStrong))
        .shadow(shadows)
}

/// The view of a tooltip: a small floating layer, `surface`, radius `sm`,
/// padding 4 8, `desc` in `fg-2`. Debug selector `tooltip:<text>`.
pub struct Tooltip {
    text: SharedString,
    /// It fades and rises in as a popover does.
    motion: crate::ui::motion::MotionState,
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = {
            let mut f = self.motion.frame_entering(window, cx);
            let p = f.value_from("presence", 0.0, 1.0, crate::ui::tokens::ENTER);
            f.finish(window);
            p
        };
        let look = current(cx).clone();
        let text = self.text.clone();
        let el = floating_layer(
            &look,
            text::desc(div())
                .debug_selector(move || format!("tooltip:{text}"))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(RADIUS_SM))
                .bg(look.color(TokenKey::Surface))
                .text_color(look.color(TokenKey::Fg2)),
        )
        .child(self.text.clone());
        crate::ui::overlay::rise(el, presence, crate::ui::tokens::ENTER_RISE)
    }
}

/// A tooltip showing `text`, for gpui's `.tooltip(...)` builder.
pub fn tooltip(text: SharedString, cx: &mut App) -> AnyView {
    cx.new(|_| Tooltip {
        text,
        motion: Default::default(),
    })
    .into()
}
