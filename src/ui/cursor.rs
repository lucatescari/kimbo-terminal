//! The mouse cursor of every kit part, in one place, as today's CSS gives
//! it: a pointing hand over anything clickable (`cursor: pointer`), "not
//! allowed" over a disabled control (`cursor: not-allowed`), an I-beam
//! over text fields, the arrow elsewhere.
//!
//! Test seam: with [`super::probe`] on, every cursor a kit part asks for
//! is recorded by window and name ([`requested`]): gpui keeps the cursor
//! its hitboxes ask for to itself, and only its own tests can read it.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{CursorStyle, Styled, Window, WindowId};

thread_local! {
    static ASKED: RefCell<HashMap<(WindowId, String), CursorStyle>> =
        RefCell::new(HashMap::new());
}

/// A clickable control's cursor: the pointing hand, or "not allowed" when
/// it is disabled.
pub fn control(disabled: bool) -> CursorStyle {
    if disabled {
        CursorStyle::OperationNotAllowed
    } else {
        CursorStyle::PointingHand
    }
}

/// A text field's cursor.
pub const FIELD: CursorStyle = CursorStyle::IBeam;

/// `el` with the cursor `style` over it (gpui gives the element a hitbox
/// for it, so a disabled control that takes no input still shows it),
/// recorded as `name` when probing is on.
pub fn set<E: Styled>(el: E, style: CursorStyle, name: impl Into<String>, window: &Window) -> E {
    if super::probe::enabled() {
        let key = (window.window_handle().window_id(), name.into());
        ASKED.with(|a| a.borrow_mut().insert(key, style));
    }
    el.cursor(style)
}

/// The cursor the kit part `name` last asked for in `window` (probing on).
pub fn requested(window: WindowId, name: &str) -> Option<CursorStyle> {
    ASKED.with(|a| a.borrow().get(&(window, name.to_string())).copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::init;
    use crate::ui::{button, switch, ButtonKind, NumberField};
    use gpui::{div, prelude::*, px, Context, Entity, TestAppContext};

    struct Host {
        number: Entity<NumberField>,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .gap(px(8.0))
                .child(button("save", "Save", ButtonKind::Primary, 28.0).on_click(|_, _| {}))
                .child(
                    button("nope", "Nope", ButtonKind::Secondary, 28.0)
                        .disabled(true)
                        .on_click(|_, _| {}),
                )
                .child(switch("off", false, true, "Locked"))
                .child(self.number.clone())
        }
    }

    /// Hovering a button gives the pointing hand, a disabled control "not
    /// allowed", a field the I-beam: what each part asks gpui for.
    #[gpui::test]
    fn kit_parts_ask_for_todays_cursors(cx: &mut TestAppContext) {
        init(cx);
        crate::ui::probe::enable();
        let (_, vcx) = cx.add_window_view(|_, cx| Host {
            number: cx.new(|cx| NumberField::new("Size", 8.0, 40.0, 0.5, 12.5, 1, cx)),
        });
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        let id = vcx.update(|window, _| window.window_handle().window_id());
        assert_eq!(
            requested(id, "button:Save"),
            Some(CursorStyle::PointingHand)
        );
        assert_eq!(
            requested(id, "button:Nope"),
            Some(CursorStyle::OperationNotAllowed)
        );
        assert_eq!(
            requested(id, "switch:Locked"),
            Some(CursorStyle::OperationNotAllowed)
        );
        assert_eq!(requested(id, "number:Size"), Some(CursorStyle::IBeam));
    }

    #[test]
    fn controls_point_and_disabled_ones_refuse() {
        assert_eq!(control(false), CursorStyle::PointingHand);
        assert_eq!(control(true), CursorStyle::OperationNotAllowed);
        assert_eq!(FIELD, CursorStyle::IBeam);
    }
}
