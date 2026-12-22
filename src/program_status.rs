//! The status programs report for their pane (OSC 7501), and the tab dot it
//! makes together with what Kimbo reads of Claude itself.
//!
//! A report is a claim by the pane's output. It never lowers or replaces
//! what [`ClaudeMonitor`] found, and it counts for its own pane only. The
//! reports of a pane go when no program runs in it any more: a program that
//! crashed clears nothing, and many shells mark no prompts. That is checked
//! every [`CHECK_EVERY`], only while a pane has a report.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use gpui::{App, AppContext as _, AsyncApp, Global, Task};
use kimbo_core::attention::Need;
use kimbo_core::panes::PaneId;
use kimbo_core::program_status::{Standing, StatusBoard, Turn};
use kimbo_vt::osc::StatusReport;

use crate::claude::activity::{tab_activity, Activity, PaneActivity};
use crate::claude::monitor::ClaudeMonitor;
use crate::claude::probe::program_running;
use crate::host;

pub const CHECK_EVERY: Duration = Duration::from_secs(2);

/// The app's reported statuses. Windows observe it; it changes only when
/// something they show does.
#[derive(Default)]
pub struct ProgramStatuses {
    shown: HashMap<PaneId, PaneActivity>,
    /// Behind a `RefCell` so a report that changes nothing shown redraws
    /// nothing.
    boards: RefCell<HashMap<PaneId, StatusBoard>>,
    check: RefCell<Option<Task<()>>>,
}

impl Global for ProgramStatuses {}

/// Takes `report` from pane `pane`. Gives what turned with it, for the
/// caller to tell the user.
pub fn take(cx: &mut App, pane: PaneId, report: StatusReport) -> Option<Turn> {
    if !cx.has_global::<ProgramStatuses>() {
        cx.set_global(ProgramStatuses::default());
    }
    let turn = change(cx, pane, |board| board.apply(report));
    start_check(cx);
    turn
}

/// Pane `pane` closed.
pub fn forget_pane(cx: &mut App, pane: PaneId) {
    if cx.has_global::<ProgramStatuses>() {
        change(cx, pane, StatusBoard::program_ended);
    }
}

/// The activity of a tab of `panes`: its most urgent pane's, from Claude's
/// own state or, where that says less, from what the pane reported.
pub fn activity_of_tab(cx: &App, panes: &[PaneId]) -> PaneActivity {
    let found = ClaudeMonitor::global(cx).tab_activity_for(panes);
    let Some(statuses) = cx.try_global::<ProgramStatuses>() else {
        return found;
    };
    let claims = panes
        .iter()
        .filter_map(|pane| statuses.shown.get(pane).cloned());
    let each: Vec<PaneActivity> = std::iter::once(found).chain(claims).collect();
    tab_activity(&each)
}

/// A program in pane `pane` says that it waits for the user.
pub fn waits(cx: &App, pane: PaneId) -> bool {
    let shown = cx.try_global::<ProgramStatuses>().map(|s| &s.shown);
    shown
        .and_then(|shown| shown.get(&pane))
        .is_some_and(|a| a.activity == Activity::Waiting)
}

/// Why pane `pane` wants the user, if it does; `unseen` is what it raised
/// and they have not looked at since.
pub fn need_of(cx: &App, pane: PaneId, unseen: Option<Need>) -> Option<Need> {
    if ClaudeMonitor::global(cx).tab_activity_for(&[pane]).activity == Activity::Waiting {
        return Some(Need::Waiting);
    }
    if activity_of_tab(cx, &[pane]).activity == Activity::Waiting {
        return Some(Need::Reported);
    }
    unseen
}

fn shown_as(board: &StatusBoard) -> Option<PaneActivity> {
    let activity = match board.standing()? {
        Standing::Resting => Activity::Idle,
        Standing::Working => Activity::Busy,
        Standing::Blocked => Activity::Waiting,
    };
    Some(PaneActivity {
        activity,
        reason: board.reason(),
    })
}

/// Applies `f` to pane `pane`'s board and tells the windows only when what
/// they show of it changed.
fn change<R>(cx: &mut App, pane: PaneId, f: impl FnOnce(&mut StatusBoard) -> R) -> R {
    let statuses = cx.global::<ProgramStatuses>();
    let (result, now) = {
        let mut boards = statuses.boards.borrow_mut();
        let board = boards.entry(pane).or_default();
        let result = f(board);
        let now = shown_as(board);
        if board.is_empty() {
            boards.remove(&pane);
        }
        (result, now)
    };
    if statuses.shown.get(&pane) != now.as_ref() {
        let shown = &mut cx.global_mut::<ProgramStatuses>().shown;
        match now {
            Some(now) => shown.insert(pane, now),
            None => shown.remove(&pane),
        };
    }
    result
}

/// Starts looking for panes whose program is gone, unless that runs.
fn start_check(cx: &mut App) {
    let statuses = cx.global::<ProgramStatuses>();
    if statuses.check.borrow().is_some() || statuses.boards.borrow().is_empty() {
        return;
    }
    let task = cx.spawn(async move |cx: &mut AsyncApp| loop {
        cx.background_executor().timer(CHECK_EVERY).await;
        let shells = cx.update(|cx| shells_with_reports(cx));
        let gone = cx
            .background_spawn(async move {
                let ended = |&(_, pid): &(PaneId, u32)| !program_running(pid);
                shells.into_iter().filter(ended).collect::<Vec<_>>()
            })
            .await;
        let done = cx.update(|cx| {
            for (pane, _) in gone {
                change(cx, pane, StatusBoard::program_ended);
            }
            let statuses = cx.global::<ProgramStatuses>();
            let done = statuses.boards.borrow().is_empty();
            if done {
                if let Some(this) = statuses.check.take() {
                    this.detach();
                }
            }
            done
        });
        if done {
            break;
        }
    });
    *cx.global::<ProgramStatuses>().check.borrow_mut() = Some(task);
}

fn shells_with_reports(cx: &App) -> Vec<(PaneId, u32)> {
    let boards = cx.global::<ProgramStatuses>().boards.borrow();
    host::panes(cx)
        .into_iter()
        .filter(|pane| boards.contains_key(&pane.id))
        .map(|pane| (pane.id, pane.pid))
        .collect()
}
