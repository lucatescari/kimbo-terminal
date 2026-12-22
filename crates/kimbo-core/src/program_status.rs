//! What the programs in one pane report about themselves (OSC 7501), kept
//! as one record per id, and what that comes to for the pane.
//!
//! A report is a claim by whatever writes to the pane, a printed file
//! included: it says something about that pane only and starts nothing.

use kimbo_vt::osc::{BlockedOn, ProgramState, ProgramStatus, StatusReport};

use crate::names::is_shown;

/// The most records a pane keeps; the one updated longest ago goes first.
pub const MAX_RECORDS: usize = 256;
/// A record's title and message are kept up to this many characters each.
const MAX_TEXT_CHARS: usize = 200;

/// What a pane's records come to, least to most urgent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Standing {
    Resting,
    Working,
    Blocked,
}

/// Something in a report the user may want to hear of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub kind: TurnKind,
    pub text: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnKind {
    /// It cannot go on without the user.
    Blocked,
    /// It finished, and nothing else in the pane works on.
    Finished,
    /// It failed, and nothing else in the pane works on.
    Failed,
}

/// A pane's records, the one updated longest ago first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusBoard {
    records: Vec<(String, ProgramStatus)>,
}

impl StatusBoard {
    /// Takes a report. Gives what turned with it; the same state again is
    /// no turn.
    pub fn apply(&mut self, report: StatusReport) -> Option<Turn> {
        let (id, mut status) = match report {
            StatusReport::Set { id, status } => (id, status),
            StatusReport::Clear { id } => {
                self.records
                    .retain(|(other, _)| !is_at_or_below(other, &id));
                return None;
            }
        };
        status.title = status.title.as_deref().and_then(cleaned);
        status.message = status.message.as_deref().and_then(cleaned);
        let old = self
            .records
            .iter()
            .position(|(other, _)| *other == id)
            .map(|ix| self.records.remove(ix).1.state);
        if self.records.len() == MAX_RECORDS {
            self.records.remove(0);
        }
        let turned = old != Some(status.state);
        self.records.push((id, status));
        turned.then(|| self.turn()).flatten()
    }

    /// The turn the newest record makes.
    fn turn(&self) -> Option<Turn> {
        let (_, status) = self.records.last()?;
        let kind = match status.state {
            ProgramState::Blocked(_) => TurnKind::Blocked,
            ProgramState::Done => TurnKind::Finished,
            ProgramState::Error => TurnKind::Failed,
            ProgramState::Idle | ProgramState::Working => return None,
        };
        let goes_on = kind != TurnKind::Blocked && self.standing() > Some(Standing::Resting);
        (!goes_on).then(|| Turn {
            kind,
            text: describe(status),
        })
    }

    /// The program that reported is gone, and its records with it.
    pub fn program_ended(&mut self) {
        self.records.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The most urgent state there is; `None` without a record.
    pub fn standing(&self) -> Option<Standing> {
        self.records.iter().map(|(_, s)| standing(s)).max()
    }

    /// What the most urgent record says; the newest of equal ones.
    pub fn reason(&self) -> Option<String> {
        self.records
            .iter()
            .max_by_key(|(_, s)| standing(s))
            .filter(|(_, s)| standing(s) > Standing::Resting)
            .and_then(|(_, s)| describe(s))
    }
}

fn standing(status: &ProgramStatus) -> Standing {
    match status.state {
        ProgramState::Blocked(_) => Standing::Blocked,
        ProgramState::Working => Standing::Working,
        ProgramState::Idle | ProgramState::Done | ProgramState::Error => Standing::Resting,
    }
}

fn is_at_or_below(id: &str, parent: &str) -> bool {
    parent.is_empty()
        || id
            .strip_prefix(parent)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn cleaned(text: &str) -> Option<String> {
    let kept: String = text.chars().filter(|&c| is_shown(c)).collect();
    let kept = kept.trim();
    let cut: String = kept.chars().take(MAX_TEXT_CHARS).collect();
    match (cut.is_empty(), cut.len() < kept.len()) {
        (true, _) => None,
        (false, true) => Some(format!("{}…", cut.trim_end())),
        (false, false) => Some(cut),
    }
}

/// A record in one line, e.g. `US East: Pushing image, 40%`.
fn describe(status: &ProgramStatus) -> Option<String> {
    let blocked_on = match status.state {
        ProgramState::Blocked(on) => Some(match on {
            Some(BlockedOn::Permission) => "needs permission",
            Some(BlockedOn::Question) => "has a question",
            Some(BlockedOn::Auth) => "needs a login",
            None => "waiting for you",
        }),
        _ => None,
    };
    let says = status.message.as_deref().or(blocked_on);
    let mut line = match (status.title.as_deref(), says) {
        (Some(title), Some(says)) => format!("{title}: {says}"),
        (one, other) => one.or(other).unwrap_or_default().to_owned(),
    };
    if let Some(percent) = status.progress {
        if !line.is_empty() {
            line.push_str(", ");
        }
        line.push_str(&format!("{percent}%"));
    }
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERMISSION: ProgramState = ProgramState::Blocked(Some(BlockedOn::Permission));

    fn report(id: &str, state: ProgramState, message: &str) -> StatusReport {
        StatusReport::Set {
            id: id.into(),
            status: ProgramStatus {
                state,
                progress: None,
                app: None,
                title: None,
                message: (!message.is_empty()).then(|| message.into()),
            },
        }
    }

    fn clear(id: &str) -> StatusReport {
        StatusReport::Clear { id: id.into() }
    }

    #[test]
    fn the_most_urgent_record_speaks_for_the_pane() {
        let mut board = StatusBoard::default();
        assert_eq!(board.standing(), None);
        board.apply(report("", ProgramState::Idle, ""));
        assert_eq!(board.standing(), Some(Standing::Resting));
        assert_eq!(board.reason(), None);
        board.apply(report("a", PERMISSION, "Run npm test?"));
        board.apply(report("b", ProgramState::Working, "Reading"));
        assert_eq!(board.standing(), Some(Standing::Blocked));
        assert_eq!(board.reason().as_deref(), Some("Run npm test?"));
        board.apply(report("a", ProgramState::Working, "Testing"));
        assert_eq!(board.standing(), Some(Standing::Working));
        assert_eq!(board.reason().as_deref(), Some("Testing"));
    }

    #[test]
    fn clear_takes_the_record_and_those_below_it() {
        let mut board = StatusBoard::default();
        for id in ["", "build", "build/test", "builder"] {
            board.apply(report(id, ProgramState::Working, id));
        }
        board.apply(clear("build"));
        let left: Vec<&str> = board.records.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(left, ["", "builder"]);
        board.apply(clear(""));
        assert!(board.is_empty());
    }

    #[test]
    fn a_turn_is_told_once() {
        let mut board = StatusBoard::default();
        let blocked = Turn {
            kind: TurnKind::Blocked,
            text: Some("needs permission".into()),
        };
        assert_eq!(board.apply(report("", PERMISSION, "")), Some(blocked));
        assert_eq!(board.apply(report("", PERMISSION, "")), None);
        assert_eq!(board.apply(report("", ProgramState::Working, "")), None);
        let failed = board.apply(report("", ProgramState::Error, "No network"));
        assert_eq!(
            failed,
            Some(Turn {
                kind: TurnKind::Failed,
                text: Some("No network".into())
            })
        );
    }

    #[test]
    fn a_finished_part_is_quiet_while_others_work() {
        let mut board = StatusBoard::default();
        board.apply(report("a", ProgramState::Working, ""));
        board.apply(report("b", ProgramState::Working, ""));
        assert_eq!(board.apply(report("a", ProgramState::Done, "")), None);
        let last = board.apply(report("b", ProgramState::Done, "")).unwrap();
        assert_eq!(last.kind, TurnKind::Finished);
    }

    #[test]
    fn a_flood_of_ids_keeps_the_newest() {
        let mut board = StatusBoard::default();
        for n in 0..300 {
            board.apply(report(&n.to_string(), ProgramState::Working, ""));
        }
        assert_eq!(board.records.len(), 256);
        assert_eq!(board.records[0].0, "44");
        assert_eq!(board.records[255].0, "299");
    }

    #[test]
    fn texts_lose_direction_marks_and_are_cut() {
        let mut board = StatusBoard::default();
        board.apply(report("", ProgramState::Working, " a\u{202e}b "));
        assert_eq!(board.reason().as_deref(), Some("ab"));
        board.apply(report("", ProgramState::Working, &"x".repeat(201)));
        assert_eq!(board.reason().unwrap(), format!("{}…", "x".repeat(200)));
    }

    #[test]
    fn a_record_reads_as_one_line() {
        let line = |state, title: Option<&str>, message: Option<&str>, progress| {
            describe(&ProgramStatus {
                state,
                progress,
                app: None,
                title: title.map(Into::into),
                message: message.map(Into::into),
            })
        };
        let working = ProgramState::Working;
        assert_eq!(
            line(working, Some("US East"), Some("Pushing image"), Some(40)).as_deref(),
            Some("US East: Pushing image, 40%")
        );
        assert_eq!(line(working, None, None, Some(7)).as_deref(), Some("7%"));
        assert_eq!(line(working, None, None, None), None);
        assert_eq!(
            line(PERMISSION, Some("EU"), None, None).as_deref(),
            Some("EU: needs permission")
        );
    }
}
