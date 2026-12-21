//! The segmented control.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{div, px, App, ClickEvent, Div, ElementId, Role, SharedString, Stateful, Window};

use super::Probe;
use super::{
    context, keyboard_focused, own_focus, raised_shadow, swallow_mouse, tab_moves, ChipNext,
    ChipPrev, CHIPS_CONTEXT,
};
use super::{cursor, motion, tokens};
use crate::look::metrics::{CHIP_HEIGHT, CHIP_PAD_X, LINE, RADIUS_PILL};
use crate::look::{current, text, TokenKey};

type SelectHandler<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// A segmented control, one segment selected
/// (`Role::RadioGroup`): a `raised` pill track with a 1 px `line`, the
/// segments in it, and an `accent` pill under the selected one that slides
/// to the next selection on a spring while the labels cross-fade. Click a
/// segment, or Left and Right while the control has focus. Debug
/// selectors `chips:<id>` and `chip:<label>` (its older name).
#[derive(IntoElement)]
pub struct Chips<T: Copy + PartialEq + 'static> {
    id: ElementId,
    /// What VoiceOver calls the group (the id until set).
    label: Option<SharedString>,
    options: Vec<(T, &'static str)>,
    selected: T,
    on_select: Option<SelectHandler<T>>,
    disabled: bool,
}

pub fn chips<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: &[(T, &'static str)],
    selected: T,
) -> Chips<T> {
    Chips {
        id: id.into(),
        label: None,
        options: options.to_vec(),
        selected,
        on_select: None,
        disabled: false,
    }
}

impl<T: Copy + PartialEq + 'static> Chips<T> {
    /// The group's VoiceOver label (normally the row's title).
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn on_select(mut self, f: impl Fn(T, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    /// Shows the selection only: no tab stop, keys and clicks do nothing
    /// (pair it with [`super::coming_soon`] for the dimming and the tag).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// [`Chips`] under the kit's name.
pub type Segmented<T> = Chips<T>;

/// [`chips`] under the kit's name.
pub fn segmented<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: &[(T, &'static str)],
    selected: T,
) -> Chips<T> {
    chips(id, options, selected)
}

/// Where a segmented control's segments were last drawn: the strip's
/// bounds and each segment's, in window coordinates.
#[derive(Default)]
struct SegmentBounds {
    strip: Option<gpui::Bounds<gpui::Pixels>>,
    segments: Vec<Option<gpui::Bounds<gpui::Pixels>>>,
}

/// A segment's height inside the [`CHIP_HEIGHT`] track.
const SEGMENT_HEIGHT: f32 = CHIP_HEIGHT - 2.0 * LINE - 2.0 * tokens::SEGMENTED_INSET;

const SEGMENT_PAD_X: f32 = CHIP_PAD_X - tokens::SEGMENTED_INSET;

/// Calls `f` with the bounds of the element it is laid over, each frame.
fn measure(f: impl FnOnce(gpui::Bounds<gpui::Pixels>) + 'static) -> impl IntoElement {
    gpui::canvas(move |bounds, _, _| f(bounds), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

impl<T: Copy + PartialEq + 'static> Chips<T> {
    /// The owner's handler, unless the group is disabled.
    fn picks(&self) -> Option<SelectHandler<T>> {
        self.on_select.clone().filter(|_| !self.disabled)
    }

    /// The arrow keys pick the segment before or after the one at `at`.
    fn step_with_keys(&self, mut group: Stateful<Div>, at: Option<usize>) -> Stateful<Div> {
        if let Some(f) = self.picks() {
            let opts = self.options.clone();
            let step = move |delta: isize, window: &mut Window, cx: &mut App| {
                let Some(at) = at else { return };
                let next = (at as isize + delta).clamp(0, opts.len() as isize - 1) as usize;
                if next != at {
                    f(opts[next].0, window, cx);
                }
            };
            let step = Rc::new(step);
            let back = step.clone();
            group = group
                .on_action(move |_: &ChipPrev, window, cx| back(-1, window, cx))
                .on_action(move |_: &ChipNext, window, cx| step(1, window, cx));
        }
        group
    }

    /// Segment `ix`, its text `weight` of the way to the selected colour.
    /// The selected one has its own fill until the sliding `pill` shows.
    fn segment(
        &self,
        ix: usize,
        weight: f32,
        pill: bool,
        measured: &Rc<std::cell::RefCell<SegmentBounds>>,
        look: &crate::look::Look,
        window: &mut Window,
    ) -> Stateful<Div> {
        let (value, label) = self.options[ix];
        let hover = look.color(TokenKey::Hover);
        let selected = value == self.selected;
        let fg = motion::mix(
            look.color(TokenKey::Fg),
            look.color(TokenKey::OnAccent),
            weight,
        );
        let cell = measured.clone();
        let mut seg = text::desc(div())
            .id(ElementId::NamedInteger("chip".into(), ix as u64))
            .debug_selector(move || format!("chip:{label}"))
            .probe(format!("chip:{label}"))
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_selected(selected)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(SEGMENT_HEIGHT))
            .px(px(SEGMENT_PAD_X))
            .rounded(px(RADIUS_PILL))
            .text_color(fg)
            .whitespace_nowrap()
            .when(selected && !pill, |el| el.bg(look.color(TokenKey::Accent)))
            .when(!selected && !self.disabled, |el| {
                el.hover(move |s| s.bg(hover))
            })
            // From the padding box's corner, not the padded content's.
            .child(measure(move |bounds| {
                if let Some(slot) = cell.borrow_mut().segments.get_mut(ix) {
                    *slot = Some(bounds);
                }
            }))
            .child(label);
        seg = cursor::set(
            seg,
            cursor::control(self.disabled),
            format!("chip:{label}"),
            window,
        );
        if let Some(f) = self.picks() {
            seg = seg.on_click(move |event: &ClickEvent, window, cx| {
                if !event.is_keyboard() && !selected {
                    f(value, window, cx)
                }
            });
        }
        seg
    }
}

impl<T: Copy + PartialEq + 'static> RenderOnce for Chips<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let motion = motion::state(self.id.clone(), window, cx);
        let measured = window
            .use_keyed_state(
                ElementId::Name(format!("kimbo-segments:{}", self.id).into()),
                cx,
                |_, _| Rc::new(std::cell::RefCell::new(SegmentBounds::default())),
            )
            .read(cx)
            .clone();
        let focus = own_focus(&self.id, window, cx);
        let ring_on = !self.disabled && keyboard_focused(&focus, window);
        let look = current(cx).clone();
        let at = self.options.iter().position(|(v, _)| *v == self.selected);
        // The selected segment's place in the strip, as last drawn.
        let place = {
            let m = measured.borrow();
            match (
                m.strip,
                at.and_then(|i| m.segments.get(i).copied().flatten()),
            ) {
                (Some(strip), Some(seg)) => Some((
                    f32::from(seg.left() - strip.left()),
                    f32::from(seg.size.width),
                )),
                _ => None,
            }
        };
        let n = self.options.len();
        let (pill, weights, ring) = motion.update(cx, |m, cx| {
            let mut f = m.frame(window, cx);
            let pill = place.map(|(x, w)| {
                (
                    f.value("pill-x", x, tokens::SLIDE),
                    f.value("pill-w", w, tokens::SLIDE),
                )
            });
            let weights: Vec<f32> = (0..n)
                .map(|i| {
                    f.indexed(
                        "selected",
                        i,
                        if at == Some(i) { 1.0 } else { 0.0 },
                        tokens::TRACK,
                    )
                })
                .collect();
            let ring = f.toggle("ring", ring_on, tokens::FOCUS);
            f.finish(window);
            (pill, weights, ring)
        });
        let id = self.id.clone();
        let mut group = div()
            .id(self.id.clone())
            .debug_selector(move || format!("chips:{id}"))
            .role(Role::RadioGroup)
            .aria_label(
                self.label
                    .clone()
                    .unwrap_or_else(|| self.id.to_string().into()),
            )
            .flex()
            .flex_none()
            .items_center()
            .h(px(CHIP_HEIGHT))
            .p(px(tokens::SEGMENTED_INSET))
            .rounded(px(RADIUS_PILL))
            .bg(look.color(TokenKey::Raised))
            .border(px(LINE))
            .border_color(look.color(TokenKey::LineStrong))
            .shadow(
                motion::focus_ring(look.color(TokenKey::Accent), ring)
                    .into_iter()
                    .collect(),
            );
        if !self.disabled {
            group = tab_moves(
                group
                    .track_focus(&focus.tab_stop(true))
                    .tab_index(0)
                    .key_context(context(CHIPS_CONTEXT)),
            );
        }
        group = self.step_with_keys(group, at);
        let strip_cell = measured.clone();
        let mut strip = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(SEGMENT_HEIGHT))
            .child(measure(move |bounds| {
                strip_cell.borrow_mut().strip = Some(bounds)
            }));
        if let Some((x, w)) = pill {
            let pill_id = self.id.clone();
            strip = strip.child(
                div()
                    .probe(format!("segmented-pill:{pill_id}"))
                    .debug_selector(move || format!("segmented-pill:{pill_id}"))
                    .absolute()
                    .top_0()
                    .left(px(x))
                    .w(px(w))
                    .h(px(SEGMENT_HEIGHT))
                    .rounded(px(RADIUS_PILL))
                    .bg(look.color(TokenKey::Accent))
                    .shadow(vec![raised_shadow(&look)]),
            );
        } else if place.is_none() && at.is_some() {
            // Not measured yet: the next frame places the pill.
            window.request_animation_frame();
        }
        measured.borrow_mut().segments.resize(n, None);
        for (ix, weight) in weights.into_iter().enumerate() {
            strip = strip.child(self.segment(ix, weight, pill.is_some(), &measured, &look, window));
        }
        swallow_mouse(div().flex_none()).child(group.child(strip))
    }
}
