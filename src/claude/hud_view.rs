//! The HUD strip: a pane's Claude session under its head (spike 1c
//! section 10). [`HUD_HEIGHT`] high, padding 0 14, gap 6, Geist Mono 11,
//! on the pane ground with a 1 px `line` at the bottom. Each span takes its
//! colour from its [`HudRole`]; the email and the session id copy on click
//! (the email, or `claude --resume <id>`) and say so in a toast.
//!
//! Spans that read as one phrase sit together without the gap: the input
//! and output tokens with their arrows, and the rate-limit run (`5h 47% ·
//! Wk 96%` and its stale suffix).
//!
//! Test lookup keys (`debug_bounds`, and [`probe`] for the Metal tests):
//! `hud-<pane>` on the strip, `hud-<pane>-seg-<i>` on span `i`.
//!
//! [`probe`]: crate::look::widgets::probe

use gpui::prelude::*;
use gpui::{div, px, AnyElement, ClipboardItem, CursorStyle, ElementId, FontWeight, Role};

use super::hud::{CopyTarget, HudRole, HudSegment};
use crate::look::metrics::{
    HUD_COPY_PAD_X, HUD_COPY_RADIUS, HUD_GAP, HUD_HEIGHT, HUD_PAD_X, HUD_PILL_HEIGHT,
    HUD_PILL_MARGIN, HUD_PILL_PAD_X, HUD_PILL_TEXT, HUD_STALE_OPACITY, LINE, RADIUS_PILL,
    UNFOCUSED_PANE_OPACITY,
};
use crate::look::ui::tooltip;
use crate::look::widgets::probe::Probe;
use crate::look::{text, Look, TokenKey};
use crate::panes::PaneId;
use crate::toast::Toast;
use crate::KimboWindow;

/// The strip's accessible name.
pub const HUD_LABEL: &str = "Claude Code session";

/// Test lookup key of pane `pane`'s strip.
pub fn hud_selector(pane: PaneId) -> String {
    format!("hud-{}", pane.0)
}

/// Test lookup key of span `i` of pane `pane`'s strip.
pub fn hud_segment_selector(pane: PaneId, i: usize) -> String {
    format!("hud-{}-seg-{i}", pane.0)
}

/// The colour of a span.
fn colour(role: HudRole) -> TokenKey {
    match role {
        HudRole::Badge | HudRole::Session => TokenKey::Fg2,
        HudRole::Email | HudRole::Tokens | HudRole::Limit => TokenKey::Fg,
        HudRole::Model
        | HudRole::Sep
        | HudRole::Arrow
        | HudRole::Duration
        | HudRole::Count
        | HudRole::LimitLabel
        | HudRole::Stale => TokenKey::Fg3,
        HudRole::Cost | HudRole::Mode | HudRole::LimitWarn | HudRole::Upgrade => TokenKey::Yellow,
        HudRole::LimitDanger => TokenKey::Red,
    }
}

/// Which phrase a span belongs to: spans of one phrase sit together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phrase {
    Tokens,
    Limits,
}

fn phrase(s: &HudSegment) -> Option<Phrase> {
    match s.role {
        HudRole::Arrow | HudRole::Tokens => Some(Phrase::Tokens),
        HudRole::LimitLabel
        | HudRole::Limit
        | HudRole::LimitWarn
        | HudRole::LimitDanger
        | HudRole::Stale => Some(Phrase::Limits),
        // The ` · ` between the two limit windows; the strip's own
        // separators are a bare `·`.
        HudRole::Sep if s.text != "·" => Some(Phrase::Limits),
        _ => None,
    }
}

/// What a click on a copyable span copies, and the toast it shows.
fn copy_of(target: &CopyTarget) -> (&'static str, &'static str, String) {
    match target {
        CopyTarget::Email(email) => ("Copy email", "Copied email", email.clone()),
        CopyTarget::Resume(command) => (
            "Copy resume command",
            "Copied resume command",
            command.clone(),
        ),
    }
}

fn segment(pane: PaneId, i: usize, s: &HudSegment, look: &Look, dimmed: bool) -> AnyElement {
    let name = hud_segment_selector(pane, i);
    let alpha = if dimmed { UNFOCUSED_PANE_OPACITY } else { 1.0 };
    let tint = |key: TokenKey| {
        let mut c = look.color(key);
        c.a *= alpha;
        c
    };
    let key = name.clone();
    let el = div()
        .id(ElementId::Name(name.clone().into()))
        .debug_selector(move || key)
        .probe(name)
        .flex_none()
        .whitespace_nowrap()
        .when(s.dim, |el| el.opacity(HUD_STALE_OPACITY))
        .when(
            matches!(s.role, HudRole::LimitWarn | HudRole::LimitDanger),
            |el| el.font_weight(FontWeight::SEMIBOLD),
        )
        .when_some(s.tooltip.clone(), |el, tip| {
            el.tooltip(move |_, cx| tooltip(tip.clone().into(), cx))
        });
    let el = if s.role == HudRole::Upgrade {
        el.flex()
            .items_center()
            .h(px(HUD_PILL_HEIGHT))
            .ml(px(HUD_PILL_MARGIN))
            .px(px(HUD_PILL_PAD_X))
            .rounded(px(RADIUS_PILL))
            .bg(tint(TokenKey::Yellow))
            .text_size(px(HUD_PILL_TEXT))
            .line_height(px(HUD_PILL_HEIGHT))
            .text_color(tint(TokenKey::Bg))
    } else {
        el.text_color(tint(colour(s.role)))
    };
    let el = match &s.copy {
        Some(target) => {
            let (label, _, _) = copy_of(target);
            let target = target.clone();
            let hover = tint(TokenKey::Hover);
            el.role(Role::Button)
                .aria_label(label)
                .px(px(HUD_COPY_PAD_X))
                .rounded(px(HUD_COPY_RADIUS))
                .cursor(CursorStyle::PointingHand)
                .hover(move |style| style.bg(hover))
                .on_click(move |_, window, cx| {
                    let (_, done, value) = copy_of(&target);
                    cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                    let toast = Toast::success(done).detail(value);
                    match window.root::<KimboWindow>() {
                        Some(Some(root)) => {
                            root.update(cx, |root, cx| root.show_toast(toast, cx));
                        }
                        _ => {
                            crate::toast::show(cx, toast);
                        }
                    }
                    cx.stop_propagation();
                })
        }
        None => el,
    };
    el.child(s.text.clone()).into_any_element()
}

/// Pane `pane`'s strip showing `segments`. `dimmed`: the pane is not its
/// tab's focused one, so its colours are multiplied like its terminal's.
pub fn hud_strip(pane: PaneId, segments: &[HudSegment], look: &Look, dimmed: bool) -> AnyElement {
    // Consecutive spans of one phrase share a box with no gap.
    let mut items: Vec<(Option<Phrase>, Vec<AnyElement>)> = Vec::new();
    for (i, s) in segments.iter().enumerate() {
        let p = phrase(s);
        let el = segment(pane, i, s, look, dimmed);
        match items.last_mut() {
            Some((Some(last), run)) if p == Some(*last) => run.push(el),
            _ => items.push((p, vec![el])),
        }
    }
    let name = hud_selector(pane);
    let key = name.clone();
    text::mono_meta(div())
        .id(ElementId::Name(name.clone().into()))
        .debug_selector(move || key)
        .probe(name)
        .role(Role::Group)
        .aria_label(HUD_LABEL)
        .flex_none()
        .w_full()
        .h(px(HUD_HEIGHT))
        .px(px(HUD_PAD_X))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(HUD_GAP))
        .overflow_hidden()
        .bg(look.color(TokenKey::Bg))
        .relative()
        .children(items.into_iter().map(|(_, run)| {
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .children(run)
        }))
        // The bottom line, over the ground like the other hairlines. A
        // child rather than a border, so the strip's box (and its probe)
        // is the whole 24 px.
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(LINE))
                .bg(look.color(TokenKey::Line)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str, role: HudRole) -> HudSegment {
        HudSegment {
            text: text.into(),
            role,
            copy: None,
            tooltip: None,
            dim: false,
        }
    }

    #[test]
    fn phrases_group_tokens_and_limits_only() {
        assert!(phrase(&s("↑", HudRole::Arrow)) == Some(Phrase::Tokens));
        assert!(phrase(&s(" · ", HudRole::Sep)) == Some(Phrase::Limits));
        assert!(phrase(&s("·", HudRole::Sep)).is_none());
        assert!(phrase(&s("a@x", HudRole::Email)).is_none());
        assert!(phrase(&s(" · stale 6m", HudRole::Stale)) == Some(Phrase::Limits));
    }

    #[test]
    fn colours_follow_the_look() {
        assert_eq!(colour(HudRole::Email), TokenKey::Fg);
        assert_eq!(colour(HudRole::Badge), TokenKey::Fg2);
        assert_eq!(colour(HudRole::Model), TokenKey::Fg3);
        assert_eq!(colour(HudRole::Cost), TokenKey::Yellow);
        assert_eq!(colour(HudRole::LimitDanger), TokenKey::Red);
    }
}
