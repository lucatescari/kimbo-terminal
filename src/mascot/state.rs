//! The mood machine: priorities, reaction timers and the sleepy timer, with
//! the clock passed in.

use super::Now;

/// Inactivity before Kimbo gets sleepy.
pub const IDLE_AFTER: u64 = 120_000;
/// Consecutive happy triggers that promote to love.
const HAPPY_STREAK: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Idle,
    Sleepy,
    Focused,
    Curious,
    Happy,
    Excited,
    Love,
    Sad,
    Wave,
}

impl Mood {
    pub fn priority(self) -> u8 {
        match self {
            Mood::Idle => 0,
            Mood::Sleepy => 1,
            Mood::Focused => 2,
            Mood::Curious => 3,
            Mood::Happy | Mood::Excited => 4,
            Mood::Love | Mood::Sad | Mood::Wave => 5,
        }
    }

    /// How long a reaction lasts in ms; `None` holds until released.
    pub fn duration_ms(self) -> Option<u64> {
        match self {
            Mood::Idle | Mood::Sleepy | Mood::Focused => None,
            Mood::Curious => Some(1600),
            Mood::Happy | Mood::Excited => Some(1200),
            Mood::Love | Mood::Sad | Mood::Wave => Some(1800),
        }
    }
}

pub struct MoodMachine {
    current: Mood,
    reaction_deadline: Option<u64>,
    idle_deadline: Option<u64>,
    happy_streak: u32,
}

impl MoodMachine {
    pub fn new(now: Now) -> Self {
        Self {
            current: Mood::Idle,
            reaction_deadline: None,
            idle_deadline: Some(now.ms + IDLE_AFTER),
            happy_streak: 0,
        }
    }

    pub fn current(&self) -> Mood {
        self.current
    }

    pub fn trigger(&mut self, raw: Mood, now: Now) {
        let mut mood = raw;
        if raw == Mood::Happy {
            self.happy_streak += 1;
            if self.happy_streak >= HAPPY_STREAK {
                mood = Mood::Love;
                self.happy_streak = 0;
            }
        } else if raw != Mood::Idle {
            self.happy_streak = 0;
        }
        if mood.priority() < self.current.priority() {
            return;
        }
        self.reaction_deadline = None;
        self.current = mood;
        self.reaction_deadline = mood.duration_ms().map(|d| now.ms + d);
        self.sleep_again_later(now);
    }

    /// Restarts the sleepy timer when it already ran out: whatever woke
    /// Kimbo without a keystroke must not keep it awake for good.
    fn sleep_again_later(&mut self, now: Now) {
        if self.current != Mood::Sleepy && self.idle_deadline.is_none() {
            self.idle_deadline = Some(now.ms + IDLE_AFTER);
        }
    }

    pub fn release(&mut self, mood: Mood) {
        if self.current == mood {
            self.reaction_deadline = None;
            self.current = Mood::Idle;
        }
    }

    /// When [`Self::tick`] next has something to do (ms on the caller's
    /// clock): the reaction ending or Kimbo getting sleepy.
    pub fn next_deadline(&self) -> Option<u64> {
        match (self.reaction_deadline, self.idle_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// A keystroke: leaves sleepy and restarts the sleepy timer.
    pub fn note_activity(&mut self, now: Now) {
        if self.current == Mood::Sleepy {
            self.current = Mood::Idle;
        }
        self.idle_deadline = Some(now.ms + IDLE_AFTER);
    }

    /// Fires due timers, in the order their deadlines passed (the sleepy
    /// timer goes first on a tie). Returns
    /// the new mood when it changed.
    pub fn tick(&mut self, now: Now) -> Option<Mood> {
        let before = self.current;
        let idle = self.idle_deadline.filter(|&d| now.ms >= d);
        let reaction = self.reaction_deadline.filter(|&d| now.ms >= d);
        let fire_sleepy = |m: &mut Self| {
            m.idle_deadline = None;
            m.current = Mood::Sleepy;
        };
        let fire_reaction = |m: &mut Self| {
            m.reaction_deadline = None;
            m.current = Mood::Idle;
        };
        match (idle, reaction) {
            (Some(i), Some(r)) if r < i => {
                fire_reaction(self);
                fire_sleepy(self);
            }
            (i, r) => {
                if i.is_some() {
                    fire_sleepy(self);
                }
                if r.is_some() {
                    fire_reaction(self);
                }
            }
        }
        self.sleep_again_later(now);
        (self.current != before).then_some(self.current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Now {
        Now { ms, hour: 12 }
    }

    #[test]
    fn starts_idle() {
        assert_eq!(MoodMachine::new(at(0)).current(), Mood::Idle);
    }

    #[test]
    fn reaction_expires_to_idle() {
        let mut m = MoodMachine::new(at(0));
        m.trigger(Mood::Happy, at(0));
        assert_eq!(m.current(), Mood::Happy);
        assert_eq!(m.tick(at(1199)), None);
        assert_eq!(m.tick(at(1200)), Some(Mood::Idle));
        m.trigger(Mood::Curious, at(2000));
        assert_eq!(m.tick(at(3599)), None);
        assert_eq!(m.tick(at(3600)), Some(Mood::Idle));
        m.trigger(Mood::Love, at(4000));
        assert_eq!(m.tick(at(5799)), None);
        assert_eq!(m.tick(at(5800)), Some(Mood::Idle));
    }

    #[test]
    fn lower_priority_is_dropped() {
        let mut m = MoodMachine::new(at(0));
        m.trigger(Mood::Love, at(0));
        m.trigger(Mood::Happy, at(10));
        assert_eq!(m.current(), Mood::Love);
        m.trigger(Mood::Focused, at(20));
        assert_eq!(m.current(), Mood::Love);
        m.trigger(Mood::Sad, at(30));
        assert_eq!(m.current(), Mood::Sad);
    }

    #[test]
    fn focused_holds_until_released() {
        let mut m = MoodMachine::new(at(0));
        m.trigger(Mood::Focused, at(0));
        assert_eq!(m.tick(at(60_000)), None);
        assert_eq!(m.current(), Mood::Focused);
        m.release(Mood::Happy);
        assert_eq!(m.current(), Mood::Focused);
        m.release(Mood::Focused);
        assert_eq!(m.current(), Mood::Idle);
    }

    #[test]
    fn goes_sleepy_after_idle_and_activity_wakes() {
        let mut m = MoodMachine::new(at(0));
        assert_eq!(m.tick(at(119_999)), None);
        assert_eq!(m.tick(at(120_000)), Some(Mood::Sleepy));
        m.note_activity(at(121_000));
        assert_eq!(m.current(), Mood::Idle);
        assert_eq!(m.tick(at(240_999)), None);
        assert_eq!(m.tick(at(241_000)), Some(Mood::Sleepy));
    }

    /// One late tick past both deadlines fires them in time order: the
    /// later one decides the mood.
    #[test]
    fn late_tick_fires_timers_in_time_order() {
        // The reaction ends (119 200) before Kimbo gets sleepy (120 000).
        let mut m = MoodMachine::new(at(0));
        m.trigger(Mood::Happy, at(118_000));
        assert_eq!(m.tick(at(121_000)), Some(Mood::Sleepy));
        // Sleepy (120 000) before the reaction ends (120 700).
        let mut m = MoodMachine::new(at(0));
        m.trigger(Mood::Happy, at(119_500));
        assert_eq!(m.tick(at(121_000)), Some(Mood::Idle));
    }

    /// A command that ends while Kimbo sleeps wakes it; with no key
    /// pressed it falls asleep again two minutes later.
    #[test]
    fn falls_asleep_again_after_a_reaction_woke_it() {
        let mut m = MoodMachine::new(at(0));
        assert_eq!(m.tick(at(120_000)), Some(Mood::Sleepy));
        m.trigger(Mood::Happy, at(200_000));
        assert_eq!(m.tick(at(201_200)), Some(Mood::Idle));
        assert_eq!(m.tick(at(319_999)), None);
        assert_eq!(m.tick(at(320_000)), Some(Mood::Sleepy));
    }

    /// The same for a running program, and when it ends.
    #[test]
    fn falls_asleep_again_after_focus_woke_it() {
        let mut m = MoodMachine::new(at(0));
        m.tick(at(120_000));
        m.trigger(Mood::Focused, at(200_000));
        m.release(Mood::Focused);
        assert_eq!(m.current(), Mood::Idle);
        assert_eq!(m.tick(at(320_000)), Some(Mood::Sleepy));
    }

    /// Getting sleepy in the middle of a reaction does not leave it awake
    /// for good once the reaction ends.
    #[test]
    fn falls_asleep_after_a_reaction_that_outlived_the_timer() {
        let mut m = MoodMachine::new(at(0));
        m.trigger(Mood::Happy, at(119_500));
        assert_eq!(m.tick(at(120_000)), Some(Mood::Sleepy));
        assert_eq!(m.tick(at(120_700)), Some(Mood::Idle));
        assert_eq!(m.tick(at(240_700)), Some(Mood::Sleepy));
    }

    #[test]
    fn next_deadline_is_the_earliest_timer() {
        let mut m = MoodMachine::new(at(0));
        assert_eq!(m.next_deadline(), Some(IDLE_AFTER));
        m.trigger(Mood::Happy, at(1000));
        assert_eq!(m.next_deadline(), Some(2200));
        m.tick(at(IDLE_AFTER));
        assert_eq!(m.next_deadline(), None, "sleepy and no reaction");
    }

    #[test]
    fn activity_postpones_sleepy() {
        let mut m = MoodMachine::new(at(0));
        m.note_activity(at(100_000));
        assert_eq!(m.tick(at(150_000)), None);
        assert_eq!(m.tick(at(220_000)), Some(Mood::Sleepy));
    }

    #[test]
    fn twenty_happies_promote_to_love() {
        let mut m = MoodMachine::new(at(0));
        for i in 0..19 {
            m.trigger(Mood::Happy, at(i * 2000));
            assert_eq!(m.current(), Mood::Happy);
            m.tick(at(i * 2000 + 1200));
        }
        m.trigger(Mood::Happy, at(40_000));
        assert_eq!(m.current(), Mood::Love);
    }

    #[test]
    fn other_mood_resets_streak() {
        let mut m = MoodMachine::new(at(0));
        for i in 0..19 {
            m.trigger(Mood::Happy, at(i * 2000));
            m.tick(at(i * 2000 + 1200));
        }
        m.trigger(Mood::Excited, at(40_000));
        m.tick(at(41_300));
        m.trigger(Mood::Happy, at(50_000));
        assert_eq!(m.current(), Mood::Happy);
    }
}
