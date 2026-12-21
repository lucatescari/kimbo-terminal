//! The What's new bubble: after an update, Kimbo says what changed in a
//! small card next to the badge, with a tail pointing at it. With the
//! badge off the card sits where the badge would be, with no tail, in the
//! app's voice instead of Kimbo's ([`super::placement`]).
//!
//! It shows the newest entry's short version ([`Entry::summary`]): a
//! heading, the version, and the first points (or the lead when the entry
//! has no list). "Read all notes" asks for the full dialog
//! ([`super::view`]).
//!
//! It is not modal: no scrim, it never takes the keys, and the terminal
//! under it keeps working. Its window closes it on the OK button, and on a
//! key press once it has been up for [`KEY_GRACE`] (the key still goes to
//! the terminal).

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, Context, Div, EventEmitter, MouseButton, Role, ScrollEvent, Stateful,
    Window,
};

use crate::look::metrics::{LINE, RADIUS_POPOVER};
use crate::look::ui::floating_layer;
use crate::look::{self, text, Look, TokenKey};
use crate::release_notes::notes::{Entry, Summary};
use crate::ui::callout::{callout_tail, tail_overlap, Pointing, TAIL_H};
use crate::ui::overlay::rise;
use crate::ui::{button, ButtonKind, ModalMotion, Probe};
use crate::whats_new::parts::points;
use crate::whats_new::placement::{placement, Placement};
use crate::whats_new::rich::rich;

/// The heading with no Kimbo line, and with the badge off.
pub const HEADING: &str = "What's new in Kimbo";
pub const READ_ALL: &str = "Read all notes";
/// The OK button in Kimbo's voice, and in the app's.
pub const OK_KIMBO: &str = "Nice";
pub const OK_PLAIN: &str = "Got it";
/// At most this many points of the entry's list.
pub const MAX_POINTS: usize = 3;
/// A key press closes it only after it has been up this long, so typing
/// that was going on when it came does not close it unseen.
pub const KEY_GRACE: Duration = Duration::from_secs(2);
const PAD_LEFT: f32 = 18.0;
const PAD_RIGHT: f32 = 16.0;
const BUTTON_HEIGHT: f32 = 28.0;
/// How far it moves as it enters, away from the badge.
const RISE: f32 = 6.0;

/// What the bubble asks its window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BubbleEvent {
    /// Its OK button, or a key press: read.
    Dismiss,
    /// Read all notes: the full dialog instead.
    ReadAll,
}

pub struct WhatsNewBubble {
    entry: Entry,
    /// How many entries are unread (the newest is shown).
    unread: usize,
    /// The badge is drawn (the window sets it each frame).
    mascot: bool,
    motion: ModalMotion,
    shown_at: Instant,
}

impl EventEmitter<BubbleEvent> for WhatsNewBubble {}

impl WhatsNewBubble {
    /// The bubble for `entries`, newest first (not empty).
    pub fn new(entries: &[Entry]) -> Self {
        WhatsNewBubble {
            entry: entries[0].clone(),
            unread: entries.len(),
            mascot: true,
            motion: ModalMotion::new(),
            shown_at: Instant::now(),
        }
    }

    /// Whether the badge is drawn this frame.
    pub fn set_mascot(&mut self, shown: bool) {
        self.mascot = shown;
    }

    /// The version it shows (a test seam).
    pub fn version(&self) -> &str {
        &self.entry.version
    }

    /// Whether a key press closes it now.
    pub fn keys_close(&self) -> bool {
        self.shown_at.elapsed() >= KEY_GRACE
    }

    /// Kimbo's line when the badge is drawn and the entry has one, else
    /// [`HEADING`].
    pub fn heading(&self) -> String {
        match (&self.entry.kimbo, self.mascot) {
            (Some(line), true) => line.clone(),
            _ => HEADING.to_string(),
        }
    }

    pub fn ok_label(&self) -> &'static str {
        if self.mascot {
            OK_KIMBO
        } else {
            OK_PLAIN
        }
    }

    /// Read all notes, with the count when more than one is unread.
    pub fn read_all_label(&self) -> String {
        if self.unread > 1 {
            format!("{READ_ALL} ({})", self.unread)
        } else {
            READ_ALL.to_string()
        }
    }

    /// The heading and the version on one line.
    fn head(&self, look: &Look) -> Div {
        div()
            .flex()
            .flex_row()
            .items_baseline()
            .gap(px(8.0))
            .child(
                text::body_medium(div())
                    .flex_1()
                    .min_w_0()
                    .text_color(look.color(TokenKey::Fg))
                    .child(self.heading()),
            )
            .child(
                text::mono_meta(div())
                    .flex_none()
                    .text_color(look.color(TokenKey::Fg3))
                    .child(self.entry.version.clone()),
            )
    }

    /// The points, or the lead when the entry has no list.
    fn summary(look: &Look, summary: &Summary) -> Option<AnyElement> {
        if !summary.points.is_empty() {
            let list = points(look, "whats-new-bubble-point", &summary.points);
            return Some(list.into_any_element());
        }
        let lead = summary.lead.as_ref()?;
        Some(
            text::desc(div())
                .text_color(look.color(TokenKey::Fg2))
                .child(rich("whats-new-bubble-lead".into(), lead, look))
                .into_any_element(),
        )
    }

    /// Read all notes and the OK button, over a line.
    fn foot(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let emit = move |event: BubbleEvent| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, |_, cx| cx.emit(event)).ok();
            }
        };
        let read_all = button(
            "whats-new-bubble-read-all",
            self.read_all_label(),
            ButtonKind::Ghost,
            BUTTON_HEIGHT,
        )
        .pad_x(10.0)
        .on_click(emit(BubbleEvent::ReadAll));
        let ok = button(
            "whats-new-bubble-ok",
            self.ok_label(),
            ButtonKind::Primary,
            BUTTON_HEIGHT,
        )
        .pad_x(14.0)
        .on_click(emit(BubbleEvent::Dismiss));
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .pt(px(10.0))
            .pb(px(12.0))
            // The ghost button's own padding lines its text up with the
            // heading.
            .pl(px(PAD_LEFT - 10.0))
            .pr(px(12.0))
            .border_t(px(LINE))
            .border_color(look.color(TokenKey::Line))
            // A row, so the button keeps its own width at the start.
            .child(div().flex_1().flex().flex_row().child(read_all))
            .child(ok)
    }

    /// The card: head and summary, then the foot.
    fn card(&self, look: &Look, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pt(px(16.0))
            .pb(px(12.0))
            .pl(px(PAD_LEFT))
            .pr(px(PAD_RIGHT))
            .child(self.head(look))
            .children(Self::summary(look, &self.entry.summary(MAX_POINTS)));
        floating_layer(
            look,
            div()
                .id("whats-new-bubble")
                .debug_selector(|| "whats-new-bubble".into())
                .probe_bordered("whats-new-bubble", LINE)
                .role(Role::Dialog)
                .aria_label(HEADING)
                .flex()
                .flex_col()
                .w(px(width))
                .rounded(px(RADIUS_POPOVER))
                .bg(look.color(TokenKey::Surface)),
        )
        .child(body)
        .child(self.foot(look, cx))
    }
}

/// `card` and its tail where `place` says, in a window `viewport_h` high:
/// laid out from its top below a top badge, from the tail's tip above a
/// bottom one. Presses, moves and scrolls stop at it.
fn placed(card: impl IntoElement, look: &Look, place: Placement, viewport_h: f32) -> Stateful<Div> {
    let pointing = if place.above {
        Pointing::Down
    } else {
        Pointing::Up
    };
    let tail = place.tail.map(|tip| {
        let centre = f32::from(tip.x) - f32::from(place.origin.x);
        tail_overlap(
            callout_tail(look, TokenKey::Surface, pointing),
            centre,
            pointing,
        )
    });
    let tail_room = if tail.is_some() { TAIL_H } else { 0.0 };
    // The tail is drawn after the card in both cases, so it covers the
    // card's edge where they overlap: below a top badge the column is
    // reversed to put it on top.
    let stack = match pointing {
        Pointing::Up => div().flex().flex_col_reverse().child(card).children(tail),
        Pointing::Down => div().flex().flex_col().child(card).children(tail),
    };
    let column = div()
        .id("whats-new-bubble-place")
        .absolute()
        .left(place.origin.x)
        .w(px(place.width))
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
        .child(stack);
    let y = f32::from(place.origin.y);
    match pointing {
        Pointing::Up => column.top(px(y - tail_room)),
        Pointing::Down => column.bottom(px(viewport_h - y - tail_room)),
    }
}

impl Render for WhatsNewBubble {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = self.motion.presence(window, cx);
        let look = look::current(cx).clone();
        let viewport = window.viewport_size();
        let place = placement(look.mascot.corner, self.mascot, viewport);
        // It enters moving away from the badge: down out of a top one, up
        // out of a bottom one (`rise` draws it `by` px lower until it
        // lands).
        let by = if place.above { RISE } else { -RISE };
        let card = rise(self.card(&look, place.width, cx), presence, by);
        placed(card, &look, place, f32::from(viewport.height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kimbo: Option<&str>) -> Entry {
        Entry {
            version: "2.0.0-unstable.7".into(),
            date: None,
            kimbo: kimbo.map(str::to_string),
            blocks: Vec::new(),
        }
    }

    /// Kimbo's line only while Kimbo is there to say it.
    #[test]
    fn the_heading_is_kimbos_only_with_the_badge() {
        let mut b = WhatsNewBubble::new(&[entry(Some("I got a new look!"))]);
        assert_eq!(b.heading(), "I got a new look!");
        assert_eq!(b.ok_label(), OK_KIMBO);
        b.set_mascot(false);
        assert_eq!(b.heading(), HEADING);
        assert_eq!(b.ok_label(), OK_PLAIN);
        let b = WhatsNewBubble::new(&[entry(None)]);
        assert_eq!(b.heading(), HEADING);
    }

    #[test]
    fn read_all_counts_the_unread() {
        let one = WhatsNewBubble::new(&[entry(None)]);
        assert_eq!(one.read_all_label(), READ_ALL);
        let two = WhatsNewBubble::new(&[entry(None), entry(None)]);
        assert_eq!(two.read_all_label(), "Read all notes (2)");
    }
}
