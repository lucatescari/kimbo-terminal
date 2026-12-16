//! Claude branches and forks, opened beside the pane (today's
//! `claude-lineage.ts` and `claude-lineage-split.ts`).
//!
//! The two commands leave different traces:
//! - `/branch` moves the pane's own session from A to B, and B's
//!   transcript names A in `forkedFrom`. A is no longer running, so it is
//!   reopened with `claude --resume A`.
//! - `/fork` leaves the pane's session as it is and starts a background
//!   session; both keep running, so the other side is attached to through
//!   `claude agents` (there is no attach flag).
//!
//! The monitor's HUD tick hands every session it saw to the watcher
//! ([`MonitorEvent::HudTick`]); the watcher's file reads and the
//! `claude agents --json` listing run on the background executor, and
//! only the split, tab and toast happen on the UI thread. The first
//! sighting of a pane never splits, an event is acted on once, and with
//! "Open branches and forks automatically" off the watcher only records
//! the session.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, Global};
use kimbo_terminal::run_shell_with_deadline;
use serde::Deserialize;

use super::monitor::{ClaudeMonitor, MonitorEvent};
use super::probe::session_origin;
use super::ClaudeEnv;
use crate::panes::PaneId;
use crate::settings::model::SplitTarget;
use crate::toast::Toast;
use crate::KimboWindow;

/// Longest `claude agents --json` may take, login shell included, before
/// its process group is killed (today's `AGENTS_PROBE_BUDGET`).
pub const AGENTS_BUDGET: Duration = Duration::from_secs(5);
/// Shortest gap between two agents listings: fork detection may lag a few
/// seconds, a login shell on every poll may not.
pub const AGENTS_MIN_INTERVAL: Duration = Duration::from_secs(6);
/// Polls a changed session's `forkedFrom` is looked for again before it
/// counts as not a branch (its transcript is written by another process
/// and can land after the poll that sees the new id).
pub const ORIGIN_RETRIES: u32 = 3;
/// Most bytes of `claude agents --json` output parsed.
const AGENTS_CAP: usize = 1024 * 1024;

/// What one observed transition means for a pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineageEvent {
    None,
    /// The pane moved from `origin` onto its branch `new`.
    Branch {
        origin: String,
        new: String,
    },
    /// A background session `fork` appeared beside the pane's.
    Fork {
        fork: String,
    },
}

/// Today's `classifyTransition`. `prev`: the session last seen in the
/// pane (`None`: no opinion yet, so never a transition);
/// `new_background`: background sessions that appeared since, already
/// filtered to the pane's folder, oldest first.
pub fn classify_transition(
    prev: Option<&str>,
    current: &str,
    forked_from: Option<&str>,
    new_background: &[String],
) -> LineageEvent {
    let Some(prev) = prev else {
        return LineageEvent::None;
    };
    if current != prev {
        // Only a session that descends from the one just running is a
        // branch; any other change is a restart or an unrelated resume.
        if forked_from == Some(prev) {
            return LineageEvent::Branch {
                origin: prev.to_string(),
                new: current.to_string(),
            };
        }
        return LineageEvent::None;
    }
    match new_background.last() {
        Some(fork) => LineageEvent::Fork { fork: fork.clone() },
        None => LineageEvent::None,
    }
}

/// One session from `claude agents --json`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct AgentInfo {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// `"background"` for a session `/fork` started.
    pub kind: Option<String>,
    pub cwd: Option<String>,
    pub name: Option<String>,
    pub state: Option<String>,
}

/// `claude agents --json` through `<shell> -ilc` from `env`'s `PATH` and
/// home, killed with its process group after [`AGENTS_BUDGET`]; `None` on
/// any failure (no home, a timeout, output that does not parse).
/// Blocks: call it off the UI thread.
fn try_list_agents(env: &ClaudeEnv) -> Option<Vec<AgentInfo>> {
    let home = env.home.as_ref()?.home().to_str()?;
    let path = env.path.to_str()?;
    let path = format!("PATH={path}");
    let home = format!("HOME={home}");
    let out = run_shell_with_deadline(
        "/usr/bin/env",
        &[&path, &home, &env.shell, "-ilc"],
        "claude agents --json",
        AGENTS_BUDGET,
    )?;
    if out.len() > AGENTS_CAP {
        return None;
    }
    serde_json::from_str(out.trim()).ok()
}

/// Every session Claude knows of; empty on any failure. Blocks: call it
/// off the UI thread.
pub fn list_agents(env: &ClaudeEnv) -> Vec<AgentInfo> {
    try_list_agents(env).unwrap_or_default()
}

/// What the watcher reads, behind a trait so its rules are tested
/// without a shell or Claude's files. Both block.
pub trait LineageDeps {
    /// `forkedFrom.sessionId` of `session`'s transcript.
    fn session_origin(&self, session: &str) -> Option<String>;
    /// The agents listing; `None` when it failed.
    fn list_agents(&self) -> Option<Vec<AgentInfo>>;
}

/// The real reads, from a Claude environment.
pub struct EnvDeps(pub ClaudeEnv);

impl LineageDeps for EnvDeps {
    fn session_origin(&self, session: &str) -> Option<String> {
        session_origin(self.0.home.as_ref()?, session)
    }

    fn list_agents(&self) -> Option<Vec<AgentInfo>> {
        try_list_agents(&self.0)
    }
}

/// Today's lineage watcher state.
#[derive(Default)]
pub struct LineageWatcher {
    last_seen: HashMap<PaneId, String>,
    /// Background sessions already known, seeded by the first listing that
    /// worked (sessions running at launch are not forks just made).
    known_background: Option<HashSet<String>>,
    /// `branch:<id>` and `fork:<id>`: events acted on (or tried) once.
    handled: HashSet<String>,
    /// Panes whose session changed without a `forkedFrom` yet: the
    /// session they changed from and the polls spent.
    pending_origin: HashMap<PaneId, (String, u32)>,
    last_agents_at: Option<Instant>,
    agents: Vec<AgentInfo>,
}

impl LineageWatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pane `pane` runs `session` in `cwd`, seen at `now`. Gives the
    /// event to act on (a branch or fork not acted on before); `enabled`
    /// off only records the session. Blocking reads through `deps`: call
    /// it off the UI thread.
    pub fn observe(
        &mut self,
        deps: &dyn LineageDeps,
        now: Instant,
        enabled: bool,
        pane: PaneId,
        session: &str,
        cwd: Option<&Path>,
    ) -> Option<LineageEvent> {
        if !enabled {
            // Tracked still, so turning the pref on later does not take a
            // long running session for a fresh branch.
            self.last_seen.insert(pane, session.to_string());
            return None;
        }
        // A pane mid-retry keeps comparing against the session it changed
        // from.
        let pending = self.pending_origin.get(&pane).cloned();
        let prev = match &pending {
            Some((from, _)) if from != session => Some(from.clone()),
            _ => self.last_seen.get(&pane).cloned(),
        };
        self.last_seen.insert(pane, session.to_string());

        if let Some(prev) = prev.as_deref().filter(|p| *p != session) {
            // A branch needs no listing: the id change and the new
            // transcript's forkedFrom describe it.
            let forked_from = deps.session_origin(session);
            let event = classify_transition(Some(prev), session, forked_from.as_deref(), &[]);
            if event == LineageEvent::None && forked_from.is_none() {
                let attempts = pending.map_or(0, |(_, n)| n) + 1;
                if attempts <= ORIGIN_RETRIES {
                    self.pending_origin
                        .insert(pane, (prev.to_string(), attempts));
                    return None;
                }
            }
            self.pending_origin.remove(&pane);
            // An id change cannot also be a fork.
            return self.act(event);
        }

        self.refresh_agents(deps, now);
        let new_background: Vec<String> = self
            .agents
            .iter()
            .filter(|a| a.kind.as_deref() == Some("background"))
            .filter(|a| {
                self.known_background
                    .as_ref()
                    .is_none_or(|k| !k.contains(&a.session_id))
            })
            .filter(|a| match (cwd, a.cwd.as_deref()) {
                (Some(cwd), Some(theirs)) => Path::new(theirs) == cwd,
                _ => true,
            })
            .map(|a| a.session_id.clone())
            .collect();
        let event = classify_transition(prev.as_deref(), session, None, &new_background);
        if let Some(known) = self.known_background.as_mut() {
            known.extend(new_background);
        }
        self.act(event)
    }

    /// Lists the agents again when [`AGENTS_MIN_INTERVAL`] passed. A
    /// failed listing keeps the last one.
    fn refresh_agents(&mut self, deps: &dyn LineageDeps, now: Instant) {
        if self
            .last_agents_at
            .is_some_and(|at| now.saturating_duration_since(at) < AGENTS_MIN_INTERVAL)
        {
            return;
        }
        self.last_agents_at = Some(now);
        let Some(agents) = deps.list_agents() else {
            return;
        };
        self.agents = agents;
        if self.known_background.is_none() {
            self.known_background = Some(
                self.agents
                    .iter()
                    .filter(|a| a.kind.as_deref() == Some("background"))
                    .map(|a| a.session_id.clone())
                    .collect(),
            );
        }
    }

    /// `event`, once: marked handled before it is acted on, so a split
    /// that fails is not tried every poll.
    fn act(&mut self, event: LineageEvent) -> Option<LineageEvent> {
        let key = match &event {
            LineageEvent::None => return None,
            LineageEvent::Branch { new, .. } => format!("branch:{new}"),
            LineageEvent::Fork { fork } => format!("fork:{fork}"),
        };
        self.handled.insert(key).then_some(event)
    }

    /// Whether pane `pane` has state here (test seam).
    pub fn knows(&self, pane: PaneId) -> bool {
        self.last_seen.contains_key(&pane) || self.pending_origin.contains_key(&pane)
    }

    /// Pane `pane` closed.
    pub fn forget(&mut self, pane: PaneId) {
        self.last_seen.remove(&pane);
        self.pending_origin.remove(&pane);
    }
}

/// The argv the other side runs: the original resumed, or Claude's agent
/// picker for a fork.
pub fn lineage_command(event: &LineageEvent) -> Option<Vec<String>> {
    match event {
        LineageEvent::None => None,
        LineageEvent::Branch { origin, .. } => {
            Some(vec!["claude".into(), "--resume".into(), origin.clone()])
        }
        LineageEvent::Fork { .. } => Some(vec!["claude".into(), "agents".into()]),
    }
}

/// The info toast after the other side opened (today's copy).
pub fn lineage_toast(event: &LineageEvent, target: SplitTarget) -> Option<String> {
    let place = match target {
        SplitTarget::Tab => "a new tab",
        SplitTarget::Vertical | SplitTarget::Horizontal => "a split",
    };
    match event {
        LineageEvent::None => None,
        LineageEvent::Branch { .. } => Some(format!(
            "Branched. Opened the original conversation in {place}."
        )),
        LineageEvent::Fork { .. } => {
            Some(format!("Forked. Opened the background session in {place}."))
        }
    }
}

/// The app's watcher (a gpui global).
struct Lineage {
    watcher: Arc<Mutex<LineageWatcher>>,
    /// A batch is running on the background executor: the next tick's
    /// waits for the one after.
    busy: bool,
    /// Panes closed since the last batch, forgotten at its start (the UI
    /// thread never waits on the watcher's lock).
    closed: Vec<PaneId>,
}

impl Global for Lineage {}

/// Starts the watcher: every HUD tick's sessions are observed in the
/// background, and a branch or fork opens in the window holding its
/// pane. Again does nothing.
pub fn start(cx: &mut App) {
    if cx.has_global::<Lineage>() {
        return;
    }
    cx.set_global(Lineage {
        watcher: Arc::default(),
        busy: false,
        closed: Vec::new(),
    });
    ClaudeMonitor::subscribe(cx, |event, cx| {
        if let MonitorEvent::HudTick { sessions } = event {
            on_tick(cx, sessions.clone());
        }
    });
}

/// Pane `pane` closed (alone, with its tab or with its window): the
/// watcher forgets it before its next batch, or at once in the background
/// when no batch runs (a tick runs a batch only with a Claude session in
/// view, so the list never waits on one).
pub fn forget(cx: &mut App, pane: PaneId) {
    if !cx.has_global::<Lineage>() {
        return;
    }
    let state = cx.global_mut::<Lineage>();
    state.closed.push(pane);
    if state.busy {
        return;
    }
    let closed = std::mem::take(&mut state.closed);
    let watcher = state.watcher.clone();
    cx.background_executor()
        .spawn(async move {
            let mut w = watcher.lock().unwrap_or_else(|e| e.into_inner());
            for pane in closed {
                w.forget(pane);
            }
        })
        .detach();
}

/// Test seam: panes closed and not yet forgotten by the watcher, and
/// whether the watcher still knows pane `pane` (blocks on its lock).
#[doc(hidden)]
pub fn pending_forgets(cx: &App, pane: PaneId) -> (usize, bool) {
    let Some(state) = cx.try_global::<Lineage>() else {
        return (0, false);
    };
    let knows = state
        .watcher
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .knows(pane);
    (state.closed.len(), knows)
}

fn on_tick(cx: &mut App, sessions: Vec<(PaneId, String, Option<PathBuf>)>) {
    let Some(state) = cx.try_global::<Lineage>() else {
        return;
    };
    if state.busy || sessions.is_empty() {
        return;
    }
    let watcher = state.watcher.clone();
    let enabled = crate::settings::current(cx)
        .prefs
        .claude_auto_split_branches;
    let deps = EnvDeps(super::env(cx).clone());
    let now = cx.background_executor().now();
    let state = cx.global_mut::<Lineage>();
    state.busy = true;
    let closed = std::mem::take(&mut state.closed);
    let job = cx.background_executor().spawn(async move {
        let mut w = watcher.lock().unwrap_or_else(|e| e.into_inner());
        for pane in closed {
            w.forget(pane);
        }
        sessions
            .iter()
            .filter_map(|(pane, session, cwd)| {
                w.observe(&deps, now, enabled, *pane, session, cwd.as_deref())
                    .map(|e| (*pane, e))
            })
            .collect::<Vec<_>>()
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let events = job.await;
        cx.update(|cx| {
            cx.global_mut::<Lineage>().busy = false;
            for (pane, event) in events {
                open_other_side(cx, pane, &event);
            }
        });
    })
    .detach();
}

/// Opens `event`'s other side by the pane's window, as the pref says,
/// then the toast. Nothing when the pane is gone.
fn open_other_side(cx: &mut App, pane: PaneId, event: &LineageEvent) {
    let Some(command) = lineage_command(event) else {
        return;
    };
    let target = crate::settings::current(cx).prefs.claude_split_target;
    for handle in cx.windows() {
        let Some(handle) = handle.downcast::<KimboWindow>() else {
            continue;
        };
        let holds = handle
            .read(cx)
            .is_ok_and(|root| root.tabs().tab_of_pane(pane).is_some());
        if !holds {
            continue;
        }
        let message = lineage_toast(event, target);
        let _ = handle.update(cx, |root, window, cx| {
            if root.open_lineage(pane, command, target, window, cx) {
                if let Some(message) = message {
                    root.show_toast(Toast::info(message), cx);
                }
            }
        });
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn bg(id: &str, cwd: Option<&str>) -> AgentInfo {
        AgentInfo {
            session_id: id.into(),
            kind: Some("background".into()),
            cwd: cwd.map(Into::into),
            name: None,
            state: None,
        }
    }

    #[derive(Default)]
    struct Fake {
        origins: RefCell<HashMap<String, String>>,
        agents: RefCell<Option<Vec<AgentInfo>>>,
        list_calls: Cell<u32>,
        origin_calls: Cell<u32>,
    }

    impl Fake {
        fn new() -> Self {
            let f = Fake::default();
            *f.agents.borrow_mut() = Some(Vec::new());
            f
        }
        fn origin(&self, session: &str, from: &str) {
            self.origins
                .borrow_mut()
                .insert(session.into(), from.into());
        }
        fn set_agents(&self, a: Option<Vec<AgentInfo>>) {
            *self.agents.borrow_mut() = a;
        }
    }

    impl LineageDeps for Fake {
        fn session_origin(&self, session: &str) -> Option<String> {
            self.origin_calls.set(self.origin_calls.get() + 1);
            self.origins.borrow().get(session).cloned()
        }
        fn list_agents(&self) -> Option<Vec<AgentInfo>> {
            self.list_calls.set(self.list_calls.get() + 1);
            self.agents.borrow().clone()
        }
    }

    fn w() -> Option<&'static Path> {
        Some(Path::new("/w"))
    }

    struct H {
        w: LineageWatcher,
        f: Fake,
        now: Instant,
        enabled: bool,
    }

    impl H {
        fn new() -> Self {
            H {
                w: LineageWatcher::new(),
                f: Fake::new(),
                now: Instant::now(),
                enabled: true,
            }
        }
        fn see(&mut self, pane: u32, session: &str) -> Option<LineageEvent> {
            self.w
                .observe(&self.f, self.now, self.enabled, PaneId(pane), session, w())
        }
        fn advance(&mut self, d: Duration) {
            self.now += d;
        }
    }

    fn branch(origin: &str, new: &str) -> Option<LineageEvent> {
        Some(LineageEvent::Branch {
            origin: origin.into(),
            new: new.into(),
        })
    }

    // Today's classifyTransition cases.

    #[test]
    fn classify_first_sighting_says_nothing() {
        assert_eq!(
            classify_transition(None, "aaaa", None, &[]),
            LineageEvent::None
        );
        assert_eq!(
            classify_transition(None, "aaaa", None, &["bg".into()]),
            LineageEvent::None
        );
    }

    #[test]
    fn classify_unchanged_and_nothing_new_says_nothing() {
        assert_eq!(
            classify_transition(Some("aaaa"), "aaaa", None, &[]),
            LineageEvent::None
        );
    }

    #[test]
    fn classify_branch_needs_forked_from_the_old_session() {
        assert_eq!(
            classify_transition(Some("aaaa"), "bbbb", Some("aaaa"), &[]),
            branch("aaaa", "bbbb").unwrap()
        );
        assert_eq!(
            classify_transition(Some("aaaa"), "bbbb", None, &[]),
            LineageEvent::None
        );
        assert_eq!(
            classify_transition(Some("aaaa"), "bbbb", Some("zzzz"), &[]),
            LineageEvent::None
        );
    }

    #[test]
    fn classify_fork_picks_the_last_new_background_session() {
        assert_eq!(
            classify_transition(Some("aaaa"), "aaaa", None, &["n1".into(), "n2".into()]),
            LineageEvent::Fork { fork: "n2".into() }
        );
    }

    #[test]
    fn classify_prefers_the_branch_and_never_self() {
        assert_eq!(
            classify_transition(Some("aaaa"), "bbbb", Some("aaaa"), &["n1".into()]),
            branch("aaaa", "bbbb").unwrap()
        );
        assert_eq!(
            classify_transition(Some("aaaa"), "aaaa", Some("aaaa"), &[]),
            LineageEvent::None
        );
    }

    // Today's watcher cases.

    #[test]
    fn first_sighting_never_splits() {
        let mut h = H::new();
        assert_eq!(h.see(1, "aaaa"), None);
    }

    #[test]
    fn a_branch_is_acted_on_once() {
        let mut h = H::new();
        h.see(1, "aaaa");
        h.f.origin("bbbb", "aaaa");
        assert_eq!(h.see(1, "bbbb"), branch("aaaa", "bbbb"));
        h.advance(Duration::from_secs(10));
        assert_eq!(h.see(1, "bbbb"), None);
        h.advance(Duration::from_secs(10));
        assert_eq!(h.see(1, "bbbb"), None);
    }

    #[test]
    fn background_sessions_at_launch_are_not_forks() {
        let mut h = H::new();
        h.f.set_agents(Some(vec![bg("old-1", Some("/w")), bg("old-2", Some("/w"))]));
        h.see(1, "aaaa");
        h.advance(AGENTS_MIN_INTERVAL + Duration::from_millis(1));
        assert_eq!(h.see(1, "aaaa"), None);
    }

    #[test]
    fn a_new_background_session_is_a_fork_once() {
        let mut h = H::new();
        h.f.set_agents(Some(vec![bg("old-1", Some("/w"))]));
        h.see(1, "aaaa");
        h.f.set_agents(Some(vec![bg("old-1", Some("/w")), bg("new-1", Some("/w"))]));
        h.advance(AGENTS_MIN_INTERVAL + Duration::from_millis(1));
        assert_eq!(
            h.see(1, "aaaa"),
            Some(LineageEvent::Fork {
                fork: "new-1".into()
            })
        );
        h.advance(AGENTS_MIN_INTERVAL + Duration::from_millis(1));
        assert_eq!(h.see(1, "aaaa"), None);
    }

    #[test]
    fn background_sessions_in_another_folder_are_ignored() {
        let mut h = H::new();
        h.see(1, "aaaa");
        h.f.set_agents(Some(vec![bg("elsewhere", Some("/other"))]));
        h.advance(AGENTS_MIN_INTERVAL + Duration::from_millis(1));
        assert_eq!(h.see(1, "aaaa"), None);
    }

    #[test]
    fn the_agents_listing_is_throttled() {
        let mut h = H::new();
        h.see(1, "aaaa");
        let after1 = h.f.list_calls.get();
        h.see(2, "bbbb");
        h.see(3, "cccc");
        assert_eq!(h.f.list_calls.get(), after1);
        h.advance(AGENTS_MIN_INTERVAL + Duration::from_millis(1));
        h.see(1, "aaaa");
        assert_eq!(h.f.list_calls.get(), after1 + 1);
    }

    #[test]
    fn no_origin_lookup_while_the_id_stays() {
        let mut h = H::new();
        h.see(1, "aaaa");
        h.advance(Duration::from_secs(10));
        h.see(1, "aaaa");
        assert_eq!(h.f.origin_calls.get(), 0);
    }

    #[test]
    fn pref_off_records_and_never_splits() {
        let mut h = H::new();
        h.enabled = false;
        h.see(1, "aaaa");
        h.f.origin("bbbb", "aaaa");
        assert_eq!(h.see(1, "bbbb"), None);
        h.enabled = true;
        h.advance(Duration::from_secs(10));
        assert_eq!(h.see(1, "bbbb"), None);
    }

    #[test]
    fn a_failed_listing_neither_splits_nor_seeds() {
        let mut h = H::new();
        h.f.set_agents(None);
        assert_eq!(h.see(1, "aaaa"), None);
        assert!(h.w.known_background.is_none());
        // The first listing that works seeds: a session already there is
        // not a fork.
        h.f.set_agents(Some(vec![bg("old", Some("/w"))]));
        h.advance(AGENTS_MIN_INTERVAL + Duration::from_millis(1));
        assert_eq!(h.see(1, "aaaa"), None);
    }

    #[test]
    fn a_branch_needs_no_listing() {
        let mut h = H::new();
        h.see(1, "aaaa");
        let baseline = h.f.list_calls.get();
        h.f.origin("bbbb", "aaaa");
        h.advance(Duration::from_secs(60));
        assert_eq!(h.see(1, "bbbb"), branch("aaaa", "bbbb"));
        assert_eq!(h.f.list_calls.get(), baseline);
    }

    #[test]
    fn a_late_transcript_is_retried() {
        let mut h = H::new();
        h.see(1, "aaaa");
        assert_eq!(h.see(1, "bbbb"), None);
        h.f.origin("bbbb", "aaaa");
        assert_eq!(h.see(1, "bbbb"), branch("aaaa", "bbbb"));
    }

    #[test]
    fn retries_stop() {
        let mut h = H::new();
        h.see(1, "aaaa");
        for _ in 0..ORIGIN_RETRIES + 4 {
            assert_eq!(h.see(1, "bbbb"), None);
        }
        assert!(h.f.origin_calls.get() <= ORIGIN_RETRIES + 1);
    }

    #[test]
    fn a_forgotten_pane_starts_over() {
        let mut h = H::new();
        h.see(1, "aaaa");
        h.w.forget(PaneId(1));
        h.f.origin("bbbb", "aaaa");
        assert_eq!(h.see(1, "bbbb"), None);
    }

    #[test]
    fn panes_are_kept_apart() {
        let mut h = H::new();
        h.see(1, "aaaa");
        h.see(2, "cccc");
        h.f.origin("bbbb", "aaaa");
        assert_eq!(h.see(2, "bbbb"), None, "pane 2 never ran aaaa");
        assert_eq!(h.see(1, "aaaa"), None, "pane 1 did not change");
    }

    #[test]
    fn commands_and_toasts_are_todays() {
        let b = branch("aaaa", "bbbb").unwrap();
        let f = LineageEvent::Fork { fork: "n".into() };
        assert_eq!(lineage_command(&b).unwrap(), ["claude", "--resume", "aaaa"]);
        assert_eq!(lineage_command(&f).unwrap(), ["claude", "agents"]);
        assert_eq!(lineage_command(&LineageEvent::None), None);
        assert_eq!(
            lineage_toast(&b, SplitTarget::Vertical).unwrap(),
            "Branched. Opened the original conversation in a split."
        );
        assert_eq!(
            lineage_toast(&b, SplitTarget::Tab).unwrap(),
            "Branched. Opened the original conversation in a new tab."
        );
        assert_eq!(
            lineage_toast(&f, SplitTarget::Horizontal).unwrap(),
            "Forked. Opened the background session in a split."
        );
        assert_eq!(
            lineage_toast(&f, SplitTarget::Tab).unwrap(),
            "Forked. Opened the background session in a new tab."
        );
    }

    #[test]
    fn agents_json_parses() {
        let v: Vec<AgentInfo> = serde_json::from_str(
            r#"[{"sessionId":"s1","kind":"background","cwd":"/w","name":null,"state":"running"},{"sessionId":"s2"}]"#,
        )
        .unwrap();
        assert_eq!(v[0], bg_with_state("s1"));
        assert_eq!(v[1].kind, None);
    }

    fn bg_with_state(id: &str) -> AgentInfo {
        AgentInfo {
            state: Some("running".into()),
            ..bg(id, Some("/w"))
        }
    }
}
