//! Kimbo's mascot: moods, milestones and the reaction to an event (pure
//! logic with the clock passed in), and the per-window view that draws
//! them ([`view`]).

pub mod milestones;
pub mod state;
pub mod view;

pub use milestones::{default_mood, overlay_for, Milestones, BUBBLES};
pub use state::{Mood, MoodMachine, IDLE_AFTER};
pub use view::{emit, Mascot};

/// A moment: milliseconds on any monotonic-enough clock the caller picks
/// (but fixed per mascot) and the local hour of day (0 to 23).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    pub ms: u64,
    pub hour: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KimboEvent {
    AppStart,
    TabCreated,
    PaneSplit,
    ProjectOpened,
    PaletteOpened,
    SettingsOpened,
    CommandStart,
    CommandEnd { exit: Option<i32> },
    Click,
    Typed,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Reaction {
    /// The new mood, when the event changed it.
    pub mood: Option<Mood>,
    pub bubble: Option<String>,
    pub overlay: Option<&'static str>,
}

/// Today's `onEvent`: milestones first, then the default mood, then either a
/// random bubble (60 %) or the overlay when the mood changed and no milestone
/// bubble claimed the spot.
pub fn react(
    e: KimboEvent,
    machine: &mut MoodMachine,
    milestones: &mut Milestones,
    rng: &mut impl FnMut() -> f64,
    now: Now,
) -> Reaction {
    let ms = milestones.on_event(e, machine.current(), now);

    if matches!(e, KimboEvent::CommandEnd { .. }) {
        machine.release(Mood::Focused);
    }
    if e == KimboEvent::Typed {
        machine.note_activity(now);
    }

    let before = machine.current();
    if let Some(mood) = ms.as_ref().map(|m| m.mood).or_else(|| default_mood(e)) {
        machine.trigger(mood, now);
    }
    let after = machine.current();

    let mut r = Reaction::default();
    if after != before {
        r.mood = Some(after);
    }
    if let Some(m) = ms {
        r.bubble = Some(m.bubble.to_string());
    } else if after != before {
        let list = milestones::bubbles_for(after);
        match list {
            Some(list) if rng() < 0.6 => {
                let i = ((rng() * list.len() as f64) as usize).min(list.len() - 1);
                r.bubble = Some(list[i].to_string());
            }
            _ => r.overlay = overlay_for(after),
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Now {
        Now { ms, hour: 12 }
    }

    fn setup() -> (MoodMachine, Milestones) {
        (MoodMachine::new(at(0)), Milestones::new(at(0)))
    }

    #[test]
    fn react_bubble_or_overlay() {
        let (mut m, mut ms) = setup();
        let mut lo = || 0.5;
        let r = react(KimboEvent::Click, &mut m, &mut ms, &mut lo, at(10));
        assert_eq!(r.mood, Some(Mood::Love));
        assert_eq!(r.overlay, None);
        assert!(["<3", "you're the best!"].contains(&r.bubble.as_deref().unwrap()));

        let (mut m, mut ms) = setup();
        let mut hi = || 0.7;
        let r = react(KimboEvent::Click, &mut m, &mut ms, &mut hi, at(10));
        assert_eq!(r.bubble, None);
        assert_eq!(r.overlay, Some("\u{2764}\u{FE0F}"));
    }

    #[test]
    fn milestone_bubble_suppresses_both() {
        let (mut m, mut ms) = setup();
        let mut lo = || 0.5;
        let mut last = Reaction::default();
        for i in 0..5 {
            m.tick(at(10 + i * 5000));
            last = react(
                KimboEvent::Click,
                &mut m,
                &mut ms,
                &mut lo,
                at(10 + i * 5000),
            );
        }
        assert_eq!(last.bubble.as_deref(), Some("hehe"));
        assert_eq!(last.overlay, None);
        assert_eq!(last.mood, Some(Mood::Love));
    }

    #[test]
    fn no_mood_change_no_reaction() {
        let (mut m, mut ms) = setup();
        let mut lo = || 0.5;
        react(KimboEvent::Click, &mut m, &mut ms, &mut lo, at(10));
        let r = react(KimboEvent::Click, &mut m, &mut ms, &mut lo, at(20));
        assert_eq!(r, Reaction::default());
    }

    #[test]
    fn focused_has_no_bubble_or_overlay_and_command_end_releases_it() {
        let (mut m, mut ms) = setup();
        let mut lo = || 0.5;
        let r = react(KimboEvent::CommandStart, &mut m, &mut ms, &mut lo, at(10));
        assert_eq!(
            r,
            Reaction {
                mood: Some(Mood::Focused),
                bubble: None,
                overlay: None
            }
        );
        // first command ends: milestone bubble and happy.
        let r = react(
            KimboEvent::CommandEnd { exit: Some(0) },
            &mut m,
            &mut ms,
            &mut lo,
            at(20),
        );
        assert_eq!(r.bubble.as_deref(), Some("let's go!"));
        assert_eq!(m.current(), Mood::Happy);
    }

    #[test]
    fn failure_is_sad() {
        let (mut m, mut ms) = setup();
        let mut hi = || 0.9;
        let r = react(
            KimboEvent::CommandEnd { exit: Some(2) },
            &mut m,
            &mut ms,
            &mut hi,
            at(10),
        );
        assert_eq!(r.mood, Some(Mood::Sad));
        assert_eq!(r.overlay, Some("\u{1F4A7}"));
    }

    #[test]
    fn typing_wakes_a_sleepy_kimbo() {
        let (mut m, mut ms) = setup();
        assert_eq!(m.tick(at(IDLE_AFTER)), Some(Mood::Sleepy));
        let mut lo = || 0.5;
        let r = react(
            KimboEvent::Typed,
            &mut m,
            &mut ms,
            &mut lo,
            at(IDLE_AFTER + 5),
        );
        assert_eq!(r.bubble.as_deref(), Some("welcome back!"));
        assert_eq!(r.mood, Some(Mood::Happy));
    }

    #[test]
    fn typing_alone_changes_nothing() {
        let (mut m, mut ms) = setup();
        let mut lo = || 0.5;
        let r = react(KimboEvent::Typed, &mut m, &mut ms, &mut lo, at(10));
        assert_eq!(r, Reaction::default());
    }
}
