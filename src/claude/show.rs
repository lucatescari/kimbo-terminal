//! `kimbo show` on the app's side: finds the terminal the command runs in
//! and has the shell show the file beside it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::{App, AppContext as _};
use kimbo_core::panes::PaneId;
use kimbo_core::reading::Target;
use kimbo_core::showing::{Refusal, Reply, Request};

use super::monitor::ClaudeMonitor;
use super::notify_socket::Asked;
use super::probe::{read_descendant_table, ProcessTable};
use crate::documents;
use crate::host::{self, HostPane};
use crate::links::open::PathResolver;

/// Shows the file, or tells the asking program why not. Call it outside
/// any window update, as the socket's drain does.
pub fn answer(asked: Asked, cx: &mut App) {
    let request = asked.request.clone();
    let panes = host::panes(cx);
    let home = cx
        .try_global::<PathResolver>()
        .and_then(|resolver| resolver.home.clone());
    let found = cx.background_spawn(async move { find(&request, &panes, home) });
    cx.spawn(async move |cx| {
        let found = found.await;
        cx.update(|cx| {
            let shown = found.and_then(|(path, pane)| {
                let session = asked.request.session.as_deref();
                let pane = pane
                    .or_else(|| ClaudeMonitor::global(cx).pane_for_session(session?))
                    .ok_or(Refusal::NoPane)?;
                let line = asked.request.target.line;
                host::show_file(cx, pane, Target { path, line })
            });
            asked.answer(Reply(shown));
        })
    })
    .detach();
}

/// The file by its real path, and the pane the request comes from. Blocks.
fn find(
    request: &Request,
    panes: &[HostPane],
    home: Option<PathBuf>,
) -> Result<(PathBuf, Option<PaneId>), Refusal> {
    let path = documents::may_show(&request.target.path, home.as_deref())?;
    let shells: Vec<u32> = panes.iter().map(|pane| pane.pid).collect();
    let table = read_descendant_table(&shells);
    Ok((path, pane_above(request.pid, panes, &table)))
}

/// The pane whose shell is `pid` or the closest one above it.
fn pane_above(pid: u32, panes: &[HostPane], table: &ProcessTable) -> Option<PaneId> {
    let parents: HashMap<u32, u32> = table.0.iter().map(|(pid, up, _)| (*pid, *up)).collect();
    let mut seen = HashSet::new();
    let mut at = pid;
    while seen.insert(at) {
        if let Some(pane) = panes.iter().find(|pane| pane.pid == at) {
            return Some(pane.id);
        }
        at = *parents.get(&at)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(id: u32, pid: u32) -> HostPane {
        HostPane {
            id: PaneId(id),
            pid,
            front: false,
            unseen: None,
        }
    }

    #[test]
    fn a_process_belongs_to_the_closest_shell_above_it() {
        let rows = [(11, 10), (12, 11), (21, 20), (30, 31), (31, 30)];
        let table = ProcessTable(rows.map(|(pid, up)| (pid, up, String::new())).to_vec());
        let panes = [pane(1, 10), pane(2, 20), pane(3, 11)];
        let of = |pid| pane_above(pid, &panes, &table);
        assert_eq!(of(12), Some(PaneId(3)), "a shell inside another's");
        assert_eq!(of(21), Some(PaneId(2)));
        assert_eq!(of(20), Some(PaneId(2)), "the pane's own process");
        assert_eq!(of(99), None);
        assert_eq!(of(30), None, "a loop ends");
    }
}
