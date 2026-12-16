//! Milestone counters and the bubble and overlay copy (today's
//! `kimbo-milestones.ts` and the lists in `kimbo.ts`).

use super::motion::OverlayKind;
use super::state::Mood;
use super::{KimboEvent, Now};

const BURST_GAP_MS: u64 = 3_000;
const BURST_DURATION_MS: u64 = 20_000;
const BURST_COOLDOWN_MS: u64 = 300_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Milestone {
    pub bubble: &'static str,
    pub mood: Mood,
}

fn m(bubble: &'static str, mood: Mood) -> Option<Milestone> {
    Some(Milestone { bubble, mood })
}

pub struct Milestones {
    surfaces: u32,
    success_streak: u32,
    fail_streak: u32,
    clicks: u32,
    first_command_seen: bool,
    app_started_at: u64,
    last_uptime_hour: u64,
    burst_started_at: Option<u64>,
    last_typed_at: u64,
    last_burst_fired_at: Option<u64>,
}

impl Milestones {
    pub fn new(now: Now) -> Self {
        Self {
            surfaces: 0,
            success_streak: 0,
            fail_streak: 0,
            clicks: 0,
            first_command_seen: false,
            app_started_at: now.ms,
            last_uptime_hour: 0,
            burst_started_at: None,
            last_typed_at: 0,
            last_burst_fired_at: None,
        }
    }

    pub fn reset(&mut self, now: Now) {
        *self = Self::new(now);
    }

    fn check_uptime(&mut self, now: Now) -> Option<Milestone> {
        let hours = now.ms.saturating_sub(self.app_started_at) / 3_600_000;
        if hours > self.last_uptime_hour && hours >= 1 {
            self.last_uptime_hour = hours;
            let lines = [
                "an hour in!",
                "still going strong!",
                "we've been at it a while!",
            ];
            return m(lines[((hours - 1) % 3) as usize], Mood::Happy);
        }
        None
    }

    fn greet(now: Now) -> Option<Milestone> {
        let bubble = match now.hour {
            5..=11 => "good morning!",
            12..=16 => "afternoon!",
            17..=21 => "evening!",
            _ => "late night, huh?",
        };
        m(bubble, Mood::Wave)
    }

    /// Consults the counters for the incoming event (today's `onEvent`).
    pub fn on_event(&mut self, e: KimboEvent, current: Mood, now: Now) -> Option<Milestone> {
        if let Some(up) = self.check_uptime(now) {
            return Some(up);
        }
        match e {
            KimboEvent::AppStart => Self::greet(now),
            KimboEvent::TabCreated | KimboEvent::PaneSplit | KimboEvent::ProjectOpened => {
                self.surfaces += 1;
                match self.surfaces {
                    4 => m("impressive!", Mood::Excited),
                    8 => m("busy bee!", Mood::Excited),
                    16 => m("okay wow", Mood::Excited),
                    _ => None,
                }
            }
            KimboEvent::CommandEnd { exit } => {
                if succeeded(exit) {
                    self.success_streak += 1;
                    self.fail_streak = 0;
                    if !self.first_command_seen {
                        self.first_command_seen = true;
                        return m("let's go!", Mood::Happy);
                    }
                    match self.success_streak {
                        10 => m("you're on fire!", Mood::Love),
                        25 => m("unstoppable!", Mood::Love),
                        _ => None,
                    }
                } else {
                    self.success_streak = 0;
                    self.fail_streak += 1;
                    self.first_command_seen = true;
                    if self.fail_streak == 3 {
                        m("you got this!", Mood::Sad)
                    } else {
                        None
                    }
                }
            }
            KimboEvent::Click => {
                self.clicks += 1;
                match self.clicks {
                    5 => m("hehe", Mood::Love),
                    15 => m("okay okay, I'm flattered!", Mood::Love),
                    _ => None,
                }
            }
            KimboEvent::Typed => {
                let t = now.ms;
                if current == Mood::Sleepy {
                    self.last_typed_at = t;
                    self.burst_started_at = None;
                    return m("welcome back!", Mood::Happy);
                }
                let start = match self.burst_started_at {
                    Some(s) if t.saturating_sub(self.last_typed_at) <= BURST_GAP_MS => s,
                    _ => t,
                };
                self.burst_started_at = Some(start);
                self.last_typed_at = t;
                let cooled = self
                    .last_burst_fired_at
                    .is_none_or(|f| t.saturating_sub(f) >= BURST_COOLDOWN_MS);
                if t.saturating_sub(start) >= BURST_DURATION_MS && cooled {
                    self.last_burst_fired_at = Some(t);
                    self.burst_started_at = Some(t);
                    return m("in the zone!", Mood::Focused);
                }
                None
            }
            _ => None,
        }
    }
}

/// A command's end counts as a success: exit 0, or no readable code.
/// Today's `parseOsc133` reads `D` with no code, or a code that is not a
/// number, as exit 0 (`Number.isFinite(n) ? n : 0`).
pub fn succeeded(exit: Option<i32>) -> bool {
    exit.unwrap_or(0) == 0
}

/// Today's `defaultMoodFor`.
pub fn default_mood(e: KimboEvent) -> Option<Mood> {
    match e {
        KimboEvent::AppStart => Some(Mood::Wave),
        KimboEvent::TabCreated | KimboEvent::PaneSplit | KimboEvent::ProjectOpened => {
            Some(Mood::Excited)
        }
        KimboEvent::PaletteOpened | KimboEvent::SettingsOpened => Some(Mood::Curious),
        KimboEvent::CommandStart => Some(Mood::Focused),
        KimboEvent::CommandEnd { exit } => Some(if succeeded(exit) {
            Mood::Happy
        } else {
            Mood::Sad
        }),
        KimboEvent::Click => Some(Mood::Love),
        KimboEvent::Typed => None,
    }
}

/// Today's random bubble lists, keyed by mood.
pub const BUBBLES: &[(Mood, &[&str])] = &[
    (Mood::Happy, &["nice!", "yay!", "\u{1F44D}"]),
    (Mood::Sad, &["oops", "oof\u{2026}", "aw"]),
    (Mood::Wave, &["hi!", "hello!"]),
    (Mood::Love, &["<3", "you're the best!"]),
    (Mood::Excited, &["fresh tab!", "more room!"]),
    (Mood::Curious, &["ooh", "what's this?"]),
];

pub fn bubbles_for(mood: Mood) -> Option<&'static [&'static str]> {
    BUBBLES.iter().find(|(k, _)| *k == mood).map(|(_, v)| *v)
}

/// Today's `OVERLAY_FOR` (`sparkleB` is never chosen there either).
pub fn overlay_for(mood: Mood) -> Option<OverlayKind> {
    match mood {
        Mood::Happy | Mood::Excited => Some(OverlayKind::SparkleA),
        Mood::Love => Some(OverlayKind::Heart),
        Mood::Sad => Some(OverlayKind::Drop),
        Mood::Sleepy => Some(OverlayKind::Zzz),
        Mood::Curious => Some(OverlayKind::Question),
        Mood::Wave => Some(OverlayKind::Wave),
        Mood::Idle | Mood::Focused => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 3_600_000;

    fn at(ms: u64) -> Now {
        Now { ms, hour: 12 }
    }

    fn end(exit: i32) -> KimboEvent {
        KimboEvent::CommandEnd { exit: Some(exit) }
    }

    #[test]
    fn greeting_by_hour() {
        for (hour, text) in [
            (5, "good morning!"),
            (11, "good morning!"),
            (12, "afternoon!"),
            (16, "afternoon!"),
            (17, "evening!"),
            (21, "evening!"),
            (22, "late night, huh?"),
            (4, "late night, huh?"),
            (0, "late night, huh?"),
        ] {
            let now = Now { ms: 0, hour };
            let r = Milestones::new(now)
                .on_event(KimboEvent::AppStart, Mood::Idle, now)
                .unwrap();
            assert_eq!((r.bubble, r.mood), (text, Mood::Wave), "hour {hour}");
        }
    }

    #[test]
    fn uptime_hours_cycle() {
        let mut ms = Milestones::new(at(0));
        assert!(ms
            .on_event(KimboEvent::Click, Mood::Idle, at(H - 1))
            .is_none());
        let r = ms.on_event(KimboEvent::Click, Mood::Idle, at(H)).unwrap();
        assert_eq!((r.bubble, r.mood), ("an hour in!", Mood::Happy));
        assert!(ms
            .on_event(KimboEvent::Click, Mood::Idle, at(H + 5))
            .is_none());
        let r = ms
            .on_event(KimboEvent::Click, Mood::Idle, at(2 * H))
            .unwrap();
        assert_eq!(r.bubble, "still going strong!");
        let r = ms
            .on_event(KimboEvent::Click, Mood::Idle, at(3 * H))
            .unwrap();
        assert_eq!(r.bubble, "we've been at it a while!");
        let r = ms
            .on_event(KimboEvent::Click, Mood::Idle, at(4 * H))
            .unwrap();
        assert_eq!(r.bubble, "an hour in!");
    }

    #[test]
    fn surfaces_4_8_16() {
        let mut ms = Milestones::new(at(0));
        let mut got = vec![];
        for i in 1..=16 {
            let e = [
                KimboEvent::TabCreated,
                KimboEvent::PaneSplit,
                KimboEvent::ProjectOpened,
            ][i % 3];
            if let Some(r) = ms.on_event(e, Mood::Idle, at(0)) {
                got.push((i, r.bubble, r.mood));
            }
        }
        assert_eq!(
            got,
            vec![
                (4, "impressive!", Mood::Excited),
                (8, "busy bee!", Mood::Excited),
                (16, "okay wow", Mood::Excited)
            ]
        );
    }

    #[test]
    fn first_command_then_streaks() {
        let mut ms = Milestones::new(at(0));
        let r = ms.on_event(end(0), Mood::Idle, at(0)).unwrap();
        assert_eq!((r.bubble, r.mood), ("let's go!", Mood::Happy));
        let mut got = vec![];
        for i in 2..=25 {
            if let Some(r) = ms.on_event(end(0), Mood::Idle, at(0)) {
                got.push((i, r.bubble));
            }
        }
        assert_eq!(got, vec![(10, "you're on fire!"), (25, "unstoppable!")]);
    }

    #[test]
    fn fail_streak_of_three() {
        let mut ms = Milestones::new(at(0));
        assert!(ms.on_event(end(1), Mood::Idle, at(0)).is_none());
        assert!(ms.on_event(end(1), Mood::Idle, at(0)).is_none());
        let r = ms.on_event(end(2), Mood::Idle, at(0)).unwrap();
        assert_eq!((r.bubble, r.mood), ("you got this!", Mood::Sad));
        // A failure first suppresses the first-command bubble.
        assert!(ms.on_event(end(0), Mood::Idle, at(0)).is_none());
    }

    #[test]
    fn success_resets_fail_streak_and_unknown_exit_is_success() {
        let mut ms = Milestones::new(at(0));
        ms.on_event(end(1), Mood::Idle, at(0));
        ms.on_event(end(1), Mood::Idle, at(0));
        ms.on_event(end(0), Mood::Idle, at(0));
        assert!(ms.on_event(end(1), Mood::Idle, at(0)).is_none());
        ms.on_event(end(1), Mood::Idle, at(0));
        // Today's `parseOsc133` reads a bare `D` as exit 0: it ends the
        // failure streak instead of making it three.
        let none = KimboEvent::CommandEnd { exit: None };
        assert!(ms.on_event(none, Mood::Idle, at(0)).is_none());
        assert!(ms.on_event(end(1), Mood::Idle, at(0)).is_none());
        ms.on_event(end(1), Mood::Idle, at(0));
        let r = ms.on_event(end(1), Mood::Idle, at(0)).unwrap();
        assert_eq!(r.bubble, "you got this!");
    }

    #[test]
    fn click_milestones() {
        let mut ms = Milestones::new(at(0));
        let mut got = vec![];
        for i in 1..=15 {
            if let Some(r) = ms.on_event(KimboEvent::Click, Mood::Idle, at(0)) {
                got.push((i, r.bubble, r.mood));
            }
        }
        assert_eq!(
            got,
            vec![
                (5, "hehe", Mood::Love),
                (15, "okay okay, I'm flattered!", Mood::Love)
            ]
        );
    }

    #[test]
    fn welcome_back_when_sleepy() {
        let mut ms = Milestones::new(at(0));
        let r = ms
            .on_event(KimboEvent::Typed, Mood::Sleepy, at(10))
            .unwrap();
        assert_eq!((r.bubble, r.mood), ("welcome back!", Mood::Happy));
    }

    #[test]
    fn typing_burst_with_gap_and_cooldown() {
        let mut ms = Milestones::new(at(0));
        // 20 s of typing every 2 s fires at 20 s.
        let mut fired = vec![];
        for s in (0..=40).step_by(2) {
            if let Some(r) = ms.on_event(KimboEvent::Typed, Mood::Idle, at(1000 + s * 1000)) {
                fired.push((s, r.bubble, r.mood));
            }
        }
        assert_eq!(fired, vec![(20, "in the zone!", Mood::Focused)]);
        // Cooldown: another 20 s run right after does not fire again.
        for s in (42..=70).step_by(2) {
            assert!(ms
                .on_event(KimboEvent::Typed, Mood::Idle, at(1000 + s * 1000))
                .is_none());
        }
    }

    #[test]
    fn typing_gap_restarts_burst() {
        let mut ms = Milestones::new(at(0));
        for s in 0..10 {
            ms.on_event(KimboEvent::Typed, Mood::Idle, at(1000 + s * 2000));
        }
        // A 4 s gap ends the burst; 19 s of typing afterwards does not fire.
        let base = 1000 + 9 * 2000 + 4000;
        for s in 0..=9 {
            assert!(ms
                .on_event(KimboEvent::Typed, Mood::Idle, at(base + s * 2000))
                .is_none());
        }
        let r = ms.on_event(KimboEvent::Typed, Mood::Idle, at(base + 20_000));
        assert_eq!(r.unwrap().bubble, "in the zone!");
    }

    #[test]
    fn default_moods() {
        assert_eq!(default_mood(KimboEvent::AppStart), Some(Mood::Wave));
        assert_eq!(default_mood(KimboEvent::TabCreated), Some(Mood::Excited));
        assert_eq!(default_mood(KimboEvent::PaneSplit), Some(Mood::Excited));
        assert_eq!(default_mood(KimboEvent::ProjectOpened), Some(Mood::Excited));
        assert_eq!(default_mood(KimboEvent::PaletteOpened), Some(Mood::Curious));
        assert_eq!(
            default_mood(KimboEvent::SettingsOpened),
            Some(Mood::Curious)
        );
        assert_eq!(default_mood(KimboEvent::CommandStart), Some(Mood::Focused));
        assert_eq!(default_mood(end(0)), Some(Mood::Happy));
        assert_eq!(default_mood(end(3)), Some(Mood::Sad));
        // Today reads a missing or unreadable code as 0: a success.
        assert_eq!(
            default_mood(KimboEvent::CommandEnd { exit: None }),
            Some(Mood::Happy)
        );
        assert_eq!(default_mood(KimboEvent::Click), Some(Mood::Love));
        assert_eq!(default_mood(KimboEvent::Typed), None);
    }

    /// A clock that steps back between two keystrokes (a burst started
    /// "later" than now) does not panic.
    #[test]
    fn typing_with_a_clock_that_steps_back_does_not_panic() {
        let at = |ms| Now { ms, hour: 12 };
        let mut ms = Milestones::new(at(0));
        assert_eq!(ms.on_event(KimboEvent::Typed, Mood::Idle, at(10_000)), None);
        assert_eq!(ms.on_event(KimboEvent::Typed, Mood::Idle, at(9_000)), None);
    }

    #[test]
    fn overlay_glyphs() {
        let glyph = |m| overlay_for(m).map(|k: OverlayKind| k.spec().glyph);
        assert_eq!(overlay_for(Mood::Happy), Some(OverlayKind::SparkleA));
        assert_eq!(overlay_for(Mood::Excited), Some(OverlayKind::SparkleA));
        assert_eq!(glyph(Mood::Happy), Some("\u{2728}"));
        assert_eq!(glyph(Mood::Love), Some("\u{2764}\u{FE0F}"));
        assert_eq!(glyph(Mood::Sad), Some("\u{1F4A7}"));
        assert_eq!(glyph(Mood::Sleepy), Some("z"));
        assert_eq!(glyph(Mood::Curious), Some("?"));
        assert_eq!(glyph(Mood::Wave), Some("\u{1F44B}"));
        assert_eq!(overlay_for(Mood::Idle), None);
        assert_eq!(overlay_for(Mood::Focused), None);
    }

    #[test]
    fn bubble_lists() {
        assert_eq!(
            bubbles_for(Mood::Happy).unwrap(),
            ["nice!", "yay!", "\u{1F44D}"]
        );
        assert_eq!(
            bubbles_for(Mood::Sad).unwrap(),
            ["oops", "oof\u{2026}", "aw"]
        );
        assert_eq!(bubbles_for(Mood::Love).unwrap(), ["<3", "you're the best!"]);
        assert!(bubbles_for(Mood::Sleepy).is_none());
        assert!(bubbles_for(Mood::Focused).is_none());
    }
}
