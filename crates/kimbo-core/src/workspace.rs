//! What a window does next, decided without a UI: [`Workspace::update`]
//! takes what happened ([`Msg`]) and answers with what to do ([`Cmd`]).
//! The app crate runs the commands against gpui and reports back.

use crate::closed_tabs::ClosedTabs;
use crate::panes::PaneId;
use crate::session_record::SessionRecord;

/// A tab's identity for the life of its window (indices move when a tab
/// before it closes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

/// What a close request closes. Pane and tab by identity: the busy check
/// may answer a moment later, when indices have moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseTarget {
    Pane(PaneId),
    Tab(TabId),
    Window,
    /// Every window, and the app with them.
    App,
}

/// A pane with a program running in the foreground.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BusyPane {
    pub pane: PaneId,
    /// The label of the pane's tab, as the questions name it.
    pub tab_label: String,
}

/// What a confirmation is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmKind {
    /// Closing one pane of a split.
    ClosePane,
    /// Closing a tab (or its only pane) with `busy` busy panes.
    CloseTab { busy: usize },
    /// Closing a window.
    CloseWindow,
    /// Quitting the app.
    Quit,
}

/// What happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    CloseRequested {
        target: CloseTarget,
        /// "Confirm before quitting" is on.
        confirm: bool,
        /// A question is up in this window, or a quit is pending anywhere.
        blocked: bool,
    },
    /// The answer to [`Cmd::CheckBusy`].
    BusyFound {
        busy: Vec<BusyPane>,
        /// The pane to close shares its tab with others.
        split: bool,
        blocked: bool,
    },
    /// The answer to [`Cmd::Ask`].
    Answered {
        target: CloseTarget,
        confirmed: bool,
        dont_ask_again: bool,
    },
}

/// What to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// Find which panes of the target run a program, then send
    /// [`Msg::BusyFound`].
    CheckBusy(CloseTarget),
    /// Ask before closing the target, then send [`Msg::Answered`].
    Ask {
        target: CloseTarget,
        kind: ConfirmKind,
        busy: Vec<BusyPane>,
    },
    /// Turn "Confirm before quitting" off.
    StopConfirming,
    /// Close the target, if it is still there.
    Close(CloseTarget),
    /// The quit was asked about and turned down.
    DropQuit,
}

/// One window's state, as far as the core decides on it.
#[derive(Debug, Default)]
pub struct Workspace {
    /// The target whose busy check runs.
    checking: Option<CloseTarget>,
    /// The tabs ⌘⇧T brings back.
    pub closed: ClosedTabs,
    /// What of this window the session holds.
    pub record: SessionRecord,
}

impl Workspace {
    pub fn update(&mut self, msg: Msg) -> Vec<Cmd> {
        match msg {
            Msg::CloseRequested {
                target,
                confirm,
                blocked,
            } => self.close_requested(target, confirm, blocked),
            Msg::BusyFound {
                busy,
                split,
                blocked,
            } => self.busy_found(busy, split, blocked),
            Msg::Answered {
                target,
                confirmed,
                dont_ask_again,
            } => answered(target, confirmed, dont_ask_again),
        }
    }

    /// While a check runs or a question is up a new request is dropped, so
    /// there is one question at a time.
    fn close_requested(&mut self, target: CloseTarget, confirm: bool, blocked: bool) -> Vec<Cmd> {
        if blocked || self.checking.is_some() {
            return Vec::new();
        }
        if !confirm {
            return vec![Cmd::Close(target)];
        }
        self.checking = Some(target);
        vec![Cmd::CheckBusy(target)]
    }

    fn busy_found(&mut self, busy: Vec<BusyPane>, split: bool, blocked: bool) -> Vec<Cmd> {
        let Some(target) = self.checking.take() else {
            return Vec::new();
        };
        // A quit under check is itself what blocks the others.
        if blocked && target != CloseTarget::App {
            return Vec::new();
        }
        if busy.is_empty() {
            return vec![Cmd::Close(target)];
        }
        let kind = match target {
            CloseTarget::Pane(_) if split => ConfirmKind::ClosePane,
            CloseTarget::Pane(_) | CloseTarget::Tab(_) => {
                ConfirmKind::CloseTab { busy: busy.len() }
            }
            CloseTarget::Window => ConfirmKind::CloseWindow,
            CloseTarget::App => ConfirmKind::Quit,
        };
        vec![Cmd::Ask { target, kind, busy }]
    }
}

/// "Don't ask again" counts whatever the answer was.
fn answered(target: CloseTarget, confirmed: bool, dont_ask_again: bool) -> Vec<Cmd> {
    let mut cmds = Vec::new();
    if dont_ask_again {
        cmds.push(Cmd::StopConfirming);
    }
    if confirmed {
        cmds.push(Cmd::Close(target));
    } else if target == CloseTarget::App {
        cmds.push(Cmd::DropQuit);
    }
    cmds
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANE: CloseTarget = CloseTarget::Pane(PaneId(7));

    fn request(target: CloseTarget) -> Msg {
        Msg::CloseRequested {
            target,
            confirm: true,
            blocked: false,
        }
    }

    fn found(names: &[&str]) -> Msg {
        Msg::BusyFound {
            busy: busy(names),
            split: false,
            blocked: false,
        }
    }

    fn busy(names: &[&str]) -> Vec<BusyPane> {
        (1..)
            .zip(names)
            .map(|(id, name)| BusyPane {
                pane: PaneId(id),
                tab_label: name.to_string(),
            })
            .collect()
    }

    #[test]
    fn an_idle_target_closes_without_a_question() {
        let mut w = Workspace::default();
        assert_eq!(w.update(request(PANE)), [Cmd::CheckBusy(PANE)]);
        assert_eq!(w.update(found(&[])), [Cmd::Close(PANE)]);
    }

    #[test]
    fn with_the_setting_off_nothing_is_checked() {
        let mut w = Workspace::default();
        let msg = Msg::CloseRequested {
            target: CloseTarget::App,
            confirm: false,
            blocked: false,
        };
        assert_eq!(w.update(msg), [Cmd::Close(CloseTarget::App)]);
    }

    #[test]
    fn the_question_names_what_really_closes() {
        for (target, split, kind) in [
            (PANE, true, ConfirmKind::ClosePane),
            (PANE, false, ConfirmKind::CloseTab { busy: 2 }),
            (CloseTarget::Window, false, ConfirmKind::CloseWindow),
            (CloseTarget::App, false, ConfirmKind::Quit),
        ] {
            let mut w = Workspace::default();
            w.update(request(target));
            let asked = w.update(Msg::BusyFound {
                busy: busy(&["a", "b"]),
                split,
                blocked: false,
            });
            let busy = busy(&["a", "b"]);
            assert_eq!(asked, [Cmd::Ask { target, kind, busy }]);
        }
    }

    #[test]
    fn a_second_request_waits_for_no_one() {
        let mut w = Workspace::default();
        w.update(request(PANE));
        assert_eq!(w.update(request(CloseTarget::Window)), []);
        assert_eq!(w.update(found(&[])), [Cmd::Close(PANE)], "the first one's");
        assert_eq!(
            w.update(request(CloseTarget::Window)),
            [Cmd::CheckBusy(CloseTarget::Window)],
            "the check is over"
        );
    }

    #[test]
    fn a_question_that_came_up_meanwhile_wins() {
        let blocked = |busy| Msg::BusyFound {
            busy,
            split: false,
            blocked: true,
        };
        let mut w = Workspace::default();
        w.update(request(PANE));
        assert_eq!(w.update(blocked(Vec::new())), []);
        assert_eq!(w.update(request(PANE)), [Cmd::CheckBusy(PANE)]);

        let mut w = Workspace::default();
        w.update(request(CloseTarget::App));
        assert_eq!(
            w.update(blocked(Vec::new())),
            [Cmd::Close(CloseTarget::App)],
            "a quit blocks the others, not itself"
        );
    }

    #[test]
    fn an_answer_nobody_waits_for_does_nothing() {
        assert_eq!(Workspace::default().update(found(&["a"])), []);
    }

    #[test]
    fn dont_ask_again_counts_with_either_answer() {
        let answer = |target, confirmed, dont_ask_again| {
            Workspace::default().update(Msg::Answered {
                target,
                confirmed,
                dont_ask_again,
            })
        };
        assert_eq!(answer(PANE, false, false), []);
        assert_eq!(answer(PANE, false, true), [Cmd::StopConfirming]);
        assert_eq!(
            answer(PANE, true, true),
            [Cmd::StopConfirming, Cmd::Close(PANE)]
        );
        assert_eq!(answer(CloseTarget::App, false, false), [Cmd::DropQuit]);
    }
}
