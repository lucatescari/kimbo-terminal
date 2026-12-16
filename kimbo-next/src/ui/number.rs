//! The number field: a 96 x 34 box like the select, Geist Mono 12, around
//! the palette's [`QueryField`]. Enter commits, Up and Down add or
//! subtract one step and commit, Escape puts the shown value back, losing
//! focus commits.
//!
//! A commit parses the text (a comma counts as the decimal point), clamps
//! it to the range, snaps it to the step from `min` and shows it with at
//! most `decimals` decimals. Text that does not parse puts the last value
//! back and emits nothing; an unchanged value emits nothing.

use gpui::prelude::*;
use gpui::{
    actions, div, px, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding,
    MouseButton, Render, Role, SharedString, Subscription, Window,
};
use kimbo_config::look::GEIST_MONO;

use super::motion::{self, MotionState};
use super::{context, swallow_mouse, tab_moves, tokens};
use crate::look::metrics::{
    LINE, NUMBER_FIELD_WIDTH, RADIUS_ROW_TIGHT, SELECT_HEIGHT, SELECT_PAD_LEFT, SELECT_PAD_RIGHT,
};
use crate::look::{current, TokenKey};
use crate::palette::field::QueryField;

pub const NUMBER_FIELD_CONTEXT: &str = "NumberField";

actions!(
    number_field,
    [
        /// Commit the text (enter).
        Commit,
        /// One step up and commit (up).
        StepUp,
        /// One step down and commit (down).
        StepDown,
        /// Put the shown value back (escape).
        Revert,
    ]
);

pub(super) fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("enter", Commit, Some(NUMBER_FIELD_CONTEXT)),
        KeyBinding::new("up", StepUp, Some(NUMBER_FIELD_CONTEXT)),
        KeyBinding::new("down", StepDown, Some(NUMBER_FIELD_CONTEXT)),
        KeyBinding::new("escape", Revert, Some(NUMBER_FIELD_CONTEXT)),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumberFieldEvent {
    Committed(f64),
}

/// `text` as a value of the range: parsed (comma or point), clamped,
/// snapped to `step` from `min`. `None`: not a finite number.
pub fn parse_value(text: &str, min: f64, max: f64, step: f64) -> Option<f64> {
    let v: f64 = text.trim().replace(',', ".").parse().ok()?;
    if !v.is_finite() {
        return None;
    }
    let v = v.clamp(min, max);
    let v = if step > 0.0 {
        min + ((v - min) / step).round() * step
    } else {
        v
    };
    Some(((v * 1e9).round() / 1e9).clamp(min, max))
}

/// `v` with at most `decimals` decimals, trailing zeros dropped (`40`,
/// `13.5`, `1.25`).
pub fn format_value(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn mono_12(el: Div) -> Div {
    el.font_family(GEIST_MONO)
        .text_size(px(12.0))
        .line_height(px(18.0))
}

/// A number field. Debug selector `number:<aria label>`.
pub struct NumberField {
    field: Entity<QueryField>,
    aria_label: SharedString,
    min: f64,
    max: f64,
    step: f64,
    decimals: usize,
    value: f64,
    /// The focus ring and the edge's colour.
    motion: MotionState,
    _blur: Option<Subscription>,
    _focus: Option<Subscription>,
}

impl EventEmitter<NumberFieldEvent> for NumberField {}

impl Focusable for NumberField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl NumberField {
    pub fn new(
        aria_label: impl Into<SharedString>,
        min: f64,
        max: f64,
        step: f64,
        value: f64,
        decimals: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        let value = parse_value(&value.to_string(), min, max, step).unwrap_or(min);
        let shown = format_value(value, decimals);
        let field = cx.new(|cx| {
            let mut f = QueryField::new(SharedString::default(), cx);
            f.set_text_style(mono_12, cx);
            f.set_tab_stop(true);
            f.set_text(&shown, cx);
            f
        });
        NumberField {
            field,
            aria_label: aria_label.into(),
            min,
            max,
            step,
            decimals,
            value,
            motion: MotionState::new(),
            _blur: None,
            _focus: None,
        }
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    /// Shows `value` (no event).
    pub fn set_value(&mut self, value: f64, cx: &mut Context<Self>) {
        if let Some(v) = parse_value(&value.to_string(), self.min, self.max, self.step) {
            self.value = v;
        }
        self.show(cx);
    }

    /// The text in the field.
    pub fn text(&self, cx: &App) -> String {
        self.field.read(cx).text().to_string()
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let shown = format_value(self.value, self.decimals);
        self.field.update(cx, |f, cx| f.set_text(&shown, cx));
        cx.notify();
    }

    /// Takes `v` (already in range): shows it, and emits it when it differs.
    fn take(&mut self, v: f64, cx: &mut Context<Self>) {
        let changed = v != self.value;
        self.value = v;
        self.show(cx);
        if changed {
            cx.emit(NumberFieldEvent::Committed(v));
        }
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        match parse_value(&text, self.min, self.max, self.step) {
            Some(v) => self.take(v, cx),
            None => self.show(cx),
        }
    }

    fn step_by(&mut self, steps: f64, cx: &mut Context<Self>) {
        let base = parse_value(&self.text(cx), self.min, self.max, self.step).unwrap_or(self.value);
        if let Some(v) = parse_value(
            &(base + steps * self.step).to_string(),
            self.min,
            self.max,
            self.step,
        ) {
            self.take(v, cx);
        }
    }
}

impl Render for NumberField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._blur.is_none() {
            let handle = self.field.focus_handle(cx);
            self._blur = Some(cx.on_blur(&handle, window, |this, _, cx| {
                this.commit(cx);
                cx.notify();
            }));
            self._focus = Some(cx.on_focus(&handle, window, |_, _, cx| cx.notify()));
        }
        // A text field rings whenever it has the keys (Bitforge's
        // `focus:`, not only `focus-visible`): the caret is there.
        let focused = self.field.focus_handle(cx).is_focused(window);
        let ring = {
            let mut f = self.motion.frame(window, cx);
            let ring = f.toggle("ring", focused, tokens::FOCUS);
            f.finish(window);
            ring
        };
        let look = current(cx);
        let edge = motion::mix(
            look.color(TokenKey::LineStrong),
            look.color(TokenKey::Accent),
            ring,
        );
        let label = self.aria_label.clone();
        let cursor_name = format!("number:{label}");
        let field = self.field.clone();
        let el = div()
            .id("number")
            .debug_selector(move || format!("number:{label}"))
            .role(Role::SpinButton)
            .aria_label(self.aria_label.clone())
            .aria_numeric_value(self.value)
            .aria_min_numeric_value(self.min)
            .aria_max_numeric_value(self.max)
            .aria_numeric_value_step(self.step)
            .key_context(context(NUMBER_FIELD_CONTEXT))
            .on_action(cx.listener(|this, _: &Commit, _, cx| this.commit(cx)))
            .on_action(cx.listener(|this, _: &StepUp, _, cx| this.step_by(1.0, cx)))
            .on_action(cx.listener(|this, _: &StepDown, _, cx| this.step_by(-1.0, cx)))
            .on_action(cx.listener(|this, _: &Revert, _, cx| {
                // Nothing to put back: Escape is the host's (it closes
                // Settings).
                if this.text(cx) == format_value(this.value, this.decimals) {
                    cx.propagate();
                } else {
                    this.show(cx);
                }
            }))
            // A press on the padding focuses the text too.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&field.focus_handle(cx), cx)
            })
            .flex()
            .flex_none()
            .items_center()
            .w(px(NUMBER_FIELD_WIDTH))
            .h(px(SELECT_HEIGHT))
            .pl(px(SELECT_PAD_LEFT))
            .pr(px(SELECT_PAD_RIGHT))
            .rounded(px(RADIUS_ROW_TIGHT))
            .bg(look.color(TokenKey::Raised))
            .border(px(LINE))
            .border_color(edge)
            .shadow(
                motion::focus_ring(look.color(TokenKey::Accent), ring)
                    .into_iter()
                    .collect(),
            )
            .overflow_hidden()
            .child(self.field.clone());
        let el = super::cursor::set(el, super::cursor::FIELD, cursor_name, window);
        swallow_mouse(div().flex_none()).child(tab_moves(el))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{click, init};
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    struct Host {
        number: Entity<NumberField>,
        events: Vec<f64>,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(40.0)).child(self.number.clone())
        }
    }

    #[test]
    fn parse_and_format() {
        assert_eq!(parse_value("13.3", 8.0, 40.0, 0.5), Some(13.5));
        assert_eq!(parse_value(" 14,5 ", 8.0, 40.0, 0.5), Some(14.5));
        assert_eq!(parse_value("99", 8.0, 40.0, 0.5), Some(40.0));
        assert_eq!(parse_value("-3", 8.0, 40.0, 0.5), Some(8.0));
        assert_eq!(parse_value("abc", 8.0, 40.0, 0.5), None);
        assert_eq!(parse_value("NaN", 8.0, 40.0, 0.5), None);
        assert_eq!(parse_value("1.63", 1.0, 2.5, 0.05), Some(1.65));
        assert_eq!(
            parse_value("12345", 1000.0, 200000.0, 1000.0),
            Some(12000.0)
        );
        assert_eq!(format_value(40.0, 1), "40");
        assert_eq!(format_value(13.5, 1), "13.5");
        assert_eq!(format_value(1.6, 2), "1.6");
        assert_eq!(format_value(10000.0, 0), "10000");
    }

    #[gpui::test]
    fn number_field_commits_clamped_snapped_values(cx: &mut TestAppContext) {
        init(cx);
        let (host, vcx) = cx.add_window_view(|_, cx| {
            let number = cx.new(|cx| NumberField::new("Size", 8.0, 40.0, 0.5, 12.5, 1, cx));
            cx.subscribe(
                &number,
                |h: &mut Host, _, e: &NumberFieldEvent, _| match e {
                    NumberFieldEvent::Committed(v) => h.events.push(*v),
                },
            )
            .detach();
            Host {
                number,
                events: Vec::new(),
            }
        });
        let events = |vcx: &mut VisualTestContext| host.read_with(vcx, |h, _| h.events.clone());
        let text = |vcx: &mut VisualTestContext| {
            let n = host.read_with(vcx, |h, _| h.number.clone());
            n.read_with(vcx, |n, cx| n.text(cx))
        };
        let retype = |vcx: &mut VisualTestContext, s: &str| {
            vcx.simulate_keystrokes("cmd-a");
            vcx.simulate_input(s);
        };
        // Focus events (the blur commit) need an active window.
        vcx.update(|window, _| window.activate_window());
        vcx.run_until_parked();
        click(vcx, "number:Size");
        assert_eq!(text(vcx), "12.5");

        retype(vcx, "13.3");
        vcx.simulate_keystrokes("enter");
        assert_eq!(events(vcx), [13.5]);
        assert_eq!(text(vcx), "13.5");

        retype(vcx, "99");
        vcx.simulate_keystrokes("enter");
        assert_eq!(events(vcx), [13.5, 40.0]);
        assert_eq!(text(vcx), "40");

        retype(vcx, "abc");
        vcx.simulate_keystrokes("enter");
        assert_eq!(
            events(vcx),
            [13.5, 40.0],
            "no event for text that is no number"
        );
        assert_eq!(text(vcx), "40");

        retype(vcx, "14,5");
        vcx.simulate_keystrokes("enter");
        assert_eq!(events(vcx), [13.5, 40.0, 14.5]);

        vcx.simulate_keystrokes("up");
        assert_eq!(events(vcx), [13.5, 40.0, 14.5, 15.0]);
        assert_eq!(text(vcx), "15");

        retype(vcx, "2");
        vcx.simulate_keystrokes("escape");
        assert_eq!(text(vcx), "15");
        assert_eq!(events(vcx).len(), 4);

        retype(vcx, "15.0");
        vcx.simulate_keystrokes("enter");
        assert_eq!(events(vcx).len(), 4, "an unchanged value emits nothing");

        retype(vcx, "16");
        vcx.update(|window, cx| window.blur(cx));
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        assert_eq!(events(vcx), [13.5, 40.0, 14.5, 15.0, 16.0], "blur commits");
        assert_eq!(text(vcx), "16");
    }

    gpui::actions!(number_tests, [HostEscape]);

    struct EscHost {
        number: Entity<NumberField>,
        escapes: usize,
    }

    impl Render for EscHost {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context("TestHost")
                .on_action(cx.listener(|this, _: &HostEscape, _, _| this.escapes += 1))
                .size_full()
                .p(px(40.0))
                .child(self.number.clone())
        }
    }

    /// T7 review: Escape with nothing to put back is the host's (it closes
    /// Settings); with typed text it only reverts.
    #[gpui::test]
    fn escape_with_nothing_to_revert_reaches_the_host(cx: &mut TestAppContext) {
        init(cx);
        cx.update(|cx| cx.bind_keys([KeyBinding::new("escape", HostEscape, Some("TestHost"))]));
        let (host, vcx) = cx.add_window_view(|_, cx| EscHost {
            number: cx.new(|cx| NumberField::new("Size", 8.0, 40.0, 0.5, 12.5, 1, cx)),
            escapes: 0,
        });
        vcx.update(|window, _| window.activate_window());
        vcx.run_until_parked();
        click(vcx, "number:Size");
        let escapes = |vcx: &mut VisualTestContext| host.read_with(vcx, |h, _| h.escapes);
        vcx.simulate_keystrokes("cmd-a");
        vcx.simulate_input("20");
        vcx.simulate_keystrokes("escape");
        assert_eq!(escapes(vcx), 0, "escape reverted the typed text only");
        let n = host.read_with(vcx, |h, _| h.number.clone());
        assert_eq!(n.read_with(vcx, |n, cx| n.text(cx)), "12.5");
        vcx.simulate_keystrokes("escape");
        assert_eq!(escapes(vcx), 1, "nothing to revert: the host's escape");
    }
}
