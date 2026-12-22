//! Which pane the user goes to next when several want them.

use crate::panes::PaneId;

/// Why a pane wants the user, least to most urgent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    /// Something finished there and the user has not looked since.
    Finished,
    /// Its program says that it waits for the user.
    Reported,
    /// Claude waits for the user, as Kimbo read from Claude itself.
    Waiting,
}

/// Who raised a [`Need`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Raiser {
    Claude,
    /// A program, by what it reports of itself.
    Program,
}

/// What a pane raised while the user looked elsewhere: the latest of each
/// [`Raiser`]. The default is nothing, as once they looked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unseen {
    claude: Option<Need>,
    program: Option<Need>,
}

impl Unseen {
    pub fn raise(&mut self, by: Raiser, need: Need) {
        match by {
            Raiser::Claude => self.claude = Some(need),
            Raiser::Program => self.program = Some(need),
        }
    }

    /// The program does not wait for the user: what it asked is void. Gives
    /// whether it had asked. That it finished stays, and so does all of
    /// Claude's.
    pub fn program_goes_on(&mut self) -> bool {
        let asked = self.program > Some(Need::Finished);
        if asked {
            self.program = None;
        }
        asked
    }

    pub fn need(&self) -> Option<Need> {
        self.claude.max(self.program)
    }
}

/// The pane to go to from `from`: the most urgent one, and of equal ones
/// the first after `from` in the order of `panes` (all of them, window by
/// window), so that going on visits each in turn. Never `from` itself.
pub fn next_pane(panes: &[(PaneId, Option<Need>)], from: Option<PaneId>) -> Option<PaneId> {
    let start = from
        .and_then(|from| panes.iter().position(|(pane, _)| *pane == from))
        .map_or(0, |ix| ix + 1);
    let (before, after) = panes.split_at(start);
    let mut best: Option<(PaneId, Need)> = None;
    for &(pane, need) in after.iter().chain(before) {
        let Some(need) = need.filter(|_| Some(pane) != from) else {
            continue;
        };
        if best.is_none_or(|(_, most)| need > most) {
            best = Some((pane, need));
        }
    }
    best.map(|(pane, _)| pane)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Need::*;

    fn next(needs: &[Option<Need>], from: Option<u32>) -> Option<u32> {
        let panes: Vec<_> = (1..).map(PaneId).zip(needs.iter().copied()).collect();
        next_pane(&panes, from.map(PaneId)).map(|pane| pane.0)
    }

    #[test]
    fn the_most_urgent_pane_comes_first() {
        let needs = [None, Some(Finished), Some(Reported), Some(Waiting)];
        assert_eq!(next(&needs, Some(1)), Some(4));
        assert_eq!(next(&needs[..3], Some(1)), Some(3));
        assert_eq!(next(&needs[..2], Some(1)), Some(2));
    }

    #[test]
    fn going_on_visits_every_waiting_pane() {
        let needs = [Some(Waiting), None, Some(Waiting), Some(Waiting)];
        assert_eq!(next(&needs, Some(1)), Some(3));
        assert_eq!(next(&needs, Some(3)), Some(4));
        assert_eq!(next(&needs, Some(4)), Some(1));
    }

    #[test]
    fn a_program_takes_back_only_what_it_asked() {
        let mut unseen = Unseen::default();
        assert!(!unseen.program_goes_on());
        unseen.raise(Raiser::Program, Reported);
        assert_eq!(unseen.need(), Some(Reported));
        assert!(unseen.program_goes_on());
        assert_eq!(unseen.need(), None);

        unseen.raise(Raiser::Program, Finished);
        assert!(!unseen.program_goes_on());
        assert_eq!(unseen.need(), Some(Finished));
        unseen.raise(Raiser::Claude, Reported);
        assert!(!unseen.program_goes_on());
        assert_eq!(unseen.need(), Some(Reported), "Claude still asks");
        unseen.raise(Raiser::Claude, Finished);
        assert_eq!(unseen.need(), Some(Finished), "it was answered");
    }

    #[test]
    fn it_never_stays_and_can_find_nothing() {
        assert_eq!(next(&[Some(Waiting), None], Some(1)), None);
        assert_eq!(next(&[Some(Waiting), Some(Finished)], Some(1)), Some(2));
        assert_eq!(next(&[None, None], Some(2)), None);
        assert_eq!(next(&[], None), None);
        assert_eq!(next(&[None, Some(Finished)], None), Some(2));
    }
}
