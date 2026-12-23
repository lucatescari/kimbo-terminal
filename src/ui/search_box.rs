//! The pill a search field sits in on a settings page.

use gpui::prelude::*;
use gpui::{div, px, App, Div, Entity, Focusable, Role, SharedString, Stateful};

use super::field::QueryField;
use super::swallow_mouse;
use crate::look::metrics::{LINE, RADIUS_PILL};
use crate::look::ui::icon;
use crate::look::{current, Icon, TokenKey};

const HEIGHT: f32 = 36.0;
const PAD_X: f32 = 14.0;
const GAP: f32 = 10.0;
const ICON: f32 = 16.0;

/// `field` after a magnifying glass, labelled for VoiceOver. A press
/// anywhere in it puts the caret in.
pub fn search_box(
    id: &'static str,
    label: &'static str,
    field: &Entity<QueryField>,
    cx: &App,
) -> Stateful<Div> {
    let look = current(cx);
    let query = field.read(cx);
    let focus = query.focus_handle(cx);
    swallow_mouse(
        div()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::TextInput)
            .aria_label(label)
            .aria_value(SharedString::from(query.text().to_string()))
            .aria_placeholder(query.placeholder().clone())
            .flex()
            .min_w_0()
            .items_center()
            .h(px(HEIGHT))
            .px(px(PAD_X))
            .gap(px(GAP))
            .rounded(px(RADIUS_PILL))
            .bg(look.color(TokenKey::Raised))
            .border(px(LINE))
            .border_color(look.color(TokenKey::Line))
            .on_any_mouse_down(move |_, window, cx| window.focus(&focus, cx))
            .child(icon(Icon::Search, px(ICON), look.color(TokenKey::Fg3)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(field.clone()),
            ),
    )
}
