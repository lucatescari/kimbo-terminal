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
//!
//! The listing is the costly part, so it runs `claude` directly (found
//! once with a login shell, [`ClaudeResolver`]) and only when Claude's
//! sessions or jobs changed since the last one ([`agents_stamp`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, Global};
use kimbo_terminal::run_shell_with_deadline;
use serde::Deserialize;

use super::monitor::{ClaudeMonitor, MonitorEvent};
use super::probe::session_origin;
use super::{ClaudeEnv, ClaudeHome};
use crate::panes::PaneId;
use crate::settings::model::SplitTarget;
use crate::toast::Toast;
use crate::KimboWindow;

/// Longest `claude agents --json`, or the login shell that looks `claude`
/// up, may take before its process group is killed (today's
/// `AGENTS_PROBE_BUDGET`).
pub const AGENTS_BUDGET: Duration = Duration::from_secs(5);
/// Shortest gap between two agents listings: fork detection may lag a few
/// seconds, a listing on every poll may not.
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
fn try_list_agents_in_shell(env: &ClaudeEnv) -> Option<Vec<AgentInfo>> {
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
    parse_agents(&out)
}

/// `claude agents --json` output; `None` when it is longer than 1 MiB or
/// does not parse.
fn parse_agents(out: &str) -> Option<Vec<AgentInfo>> {
    if out.len() > AGENTS_CAP {
        return None;
    }
    serde_json::from_str(out.trim()).ok()
}

/// Every session Claude knows of; empty on any failure. Runs a login
/// shell every call: the watcher uses a [`ClaudeResolver`] instead.
/// Blocks: call it off the UI thread.
pub fn list_agents(env: &ClaudeEnv) -> Vec<AgentInfo> {
    try_list_agents_in_shell(env).unwrap_or_default()
}

/// `claude` as the user's login shell finds it, and that shell's `PATH`
/// (a `claude` installed through npm needs its `node`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct ClaudeExe {
    exe: String,
    path: String,
}

const EXE_MARK: &str = "__kimbo_claude_exe=";
const PATH_MARK: &str = "__kimbo_claude_path=";

/// Asks `<shell> -ilc` (from `env`'s `PATH` and home, as the listing did)
/// where `claude` is. `None` when it is not an executable file by an
/// absolute path (an alias or a function stays with the shell), or the
/// shell failed. Lines the shell's startup files print are skipped.
fn resolve_claude(env: &ClaudeEnv) -> Option<ClaudeExe> {
    use std::os::unix::fs::PermissionsExt as _;
    let home = env.home.as_ref()?.home().to_str()?;
    let path = env.path.to_str()?;
    let out = run_shell_with_deadline(
        "/usr/bin/env",
        &[
            &format!("PATH={path}"),
            &format!("HOME={home}"),
            &env.shell,
            "-ilc",
        ],
        &format!("printf '\\n{EXE_MARK}%s\\n{PATH_MARK}%s\\n' \"$(command -v claude)\" \"$PATH\""),
        AGENTS_BUDGET,
    )?;
    let line = |mark: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(mark))
            .map(str::to_string)
    };
    let exe = line(EXE_MARK)?;
    let path = line(PATH_MARK)?;
    // `/usr/bin/env` would take a name with `=` for an assignment.
    if !exe.starts_with('/') || exe.contains('=') {
        return None;
    }
    let meta = std::fs::metadata(&exe).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(ClaudeExe { exe, path })
}

/// Where `claude` is, found once with a login shell and kept, so each
/// listing runs `claude` directly instead of starting a login shell. It
/// is looked up again after a listing through it failed (Claude moved or
/// was updated), and for another environment. Shared by every tick.
#[derive(Debug, Default)]
pub struct ClaudeResolver {
    /// The environment it was looked up for, and the answer (`None`: not
    /// a plain executable, so the listing goes through the shell).
    cached: Mutex<Option<(ClaudeEnv, Option<ClaudeExe>)>>,
    resolves: AtomicU32,
}

impl ClaudeResolver {
    /// `claude agents --json`: run directly once `claude` is found, else
    /// through the login shell as before; `None` on any failure. Blocks.
    pub fn list_agents(&self, env: &ClaudeEnv) -> Option<Vec<AgentInfo>> {
        let exe = {
            let mut cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
            if cached.as_ref().is_none_or(|(for_env, _)| for_env != env) {
                self.resolves.fetch_add(1, Ordering::Relaxed);
                *cached = Some((env.clone(), resolve_claude(env)));
            }
            cached.as_ref().and_then(|(_, exe)| exe.clone())
        };
        let Some(exe) = exe else {
            return try_list_agents_in_shell(env);
        };
        let home = env.home.as_ref()?.home().to_str()?;
        let out = run_shell_with_deadline(
            "/usr/bin/env",
            &[
                &format!("PATH={}", exe.path),
                &format!("HOME={home}"),
                &exe.exe,
                "agents",
            ],
            "--json",
            AGENTS_BUDGET,
        );
        let agents = out.as_deref().and_then(parse_agents);
        if agents.is_none() {
            // Looked up again next time.
            *self.cached.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        agents
    }

    /// Login-shell lookups so far (test seam).
    pub fn resolves(&self) -> u32 {
        self.resolves.load(Ordering::Relaxed)
    }
}

/// Most job folders stamped.
const MAX_STAMPED_JOBS: usize = 512;

/// One file's or folder's identity and version: inode, size and mtime.
type FileStamp = (u64, u64, i64, i64);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    use std::os::unix::fs::MetadataExt as _;
    let m = std::fs::metadata(path).ok()?;
    Some((m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
}

/// What `claude agents` lists from, stamped without reading it: the
/// `sessions` folder (a session started or ended), the `jobs` folder and
/// each job's folder and `state.json` (a background session made or
/// changed). Taken before a listing: equal stamps mean the listing would
/// say the same, so it is skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentsStamp(Vec<(PathBuf, Option<FileStamp>)>);

/// `home`'s [`AgentsStamp`] now. Blocking file I/O: a few `stat`s.
pub fn agents_stamp(home: &ClaudeHome) -> AgentsStamp {
    let mut stamps = Vec::new();
    let mut add = |path: PathBuf| {
        let stamp = file_stamp(&path);
        stamps.push((path, stamp));
    };
    add(home.sessions_dir());
    let jobs = home.jobs_dir();
    add(jobs.clone());
    let mut names: Vec<_> = std::fs::read_dir(&jobs)
        .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    names.sort();
    for name in names.into_iter().take(MAX_STAMPED_JOBS) {
        let dir = jobs.join(name);
        add(dir.join("state.json"));
        add(dir);
    }
    AgentsStamp(stamps)
}

/// What the watcher reads, behind a trait so its rules are tested
/// without a shell or Claude's files. Both block.
pub trait LineageDeps {
    /// `forkedFrom.sessionId` of `session`'s transcript.
    fn session_origin(&self, session: &str) -> Option<String>;
    /// The agents listing; `None` when it failed.
    fn list_agents(&self) -> Option<Vec<AgentInfo>>;
    /// A cheap stamp of what the listing is made from; `None`: unknown,
    /// so the listing always runs.
    fn agents_stamp(&self) -> Option<AgentsStamp> {
        None
    }
}

/// The real reads, from a Claude environment, with `claude` found once.
pub struct EnvDeps {
    pub env: ClaudeEnv,
    pub claude: Arc<ClaudeResolver>,
}

impl LineageDeps for EnvDeps {
    fn session_origin(&self, session: &str) -> Option<String> {
        session_origin(self.env.home.as_ref()?, session)
    }

    fn list_agents(&self) -> Option<Vec<AgentInfo>> {
        self.claude.list_agents(&self.env)
    }

    fn agents_stamp(&self) -> Option<AgentsStamp> {
        self.env.home.as_ref().map(agents_stamp)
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
    /// The stamp taken before the last listing that worked.
    listed_stamp: Option<AgentsStamp>,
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

    /// Lists the agents again when [`AGENTS_MIN_INTERVAL`] passed and
    /// what the listing is made from changed since the last listing that
    /// worked (always when that cannot be told). A failed listing keeps
    /// the last one.
    fn refresh_agents(&mut self, deps: &dyn LineageDeps, now: Instant) {
        if self
            .last_agents_at
            .is_some_and(|at| now.saturating_duration_since(at) < AGENTS_MIN_INTERVAL)
        {
            return;
        }
        self.last_agents_at = Some(now);
        let stamp = deps.agents_stamp();
        if stamp.is_some() && stamp == self.listed_stamp {
            return;
        }
        let Some(agents) = deps.list_agents() else {
            return;
        };
        self.listed_stamp = stamp;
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
    /// Where `claude` is, kept between ticks.
    claude: Arc<ClaudeResolver>,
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
        claude: Arc::default(),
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
    let deps = EnvDeps {
        env: super::env(cx).clone(),
        claude: state.claude.clone(),
    };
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
        stamp: RefCell<Option<AgentsStamp>>,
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
        fn agents_stamp(&self) -> Option<AgentsStamp> {
            self.stamp.borrow().clone()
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

    /// With a stamp, the listing runs again only when the stamp moved: an
    /// unchanged stamp keeps the last listing (and a fork still shows
    /// once its job file lands); a failed listing is tried again at the
    /// next interval even with the same stamp.
    #[test]
    fn an_unchanged_stamp_skips_the_listing() {
        let stamp = |n: u64| {
            Some(AgentsStamp(vec![(
                PathBuf::from("jobs"),
                Some((n, 0, 0, 0)),
            )]))
        };
        let tick = AGENTS_MIN_INTERVAL + Duration::from_millis(1);
        let mut h = H::new();
        *h.f.stamp.borrow_mut() = stamp(1);
        assert_eq!(h.see(1, "aaaa"), None);
        assert_eq!(h.f.list_calls.get(), 1);
        for _ in 0..5 {
            h.advance(tick);
            assert_eq!(h.see(1, "aaaa"), None);
        }
        assert_eq!(h.f.list_calls.get(), 1, "listed with nothing changed");
        // A fork lands: its job file moves the stamp.
        h.f.set_agents(Some(vec![bg("fork1", Some("/w"))]));
        *h.f.stamp.borrow_mut() = stamp(2);
        h.advance(tick);
        assert_eq!(
            h.see(1, "aaaa"),
            Some(LineageEvent::Fork {
                fork: "fork1".into()
            })
        );
        assert_eq!(h.f.list_calls.get(), 2);
        // A failed listing is retried, the stamp unchanged.
        h.f.set_agents(None);
        *h.f.stamp.borrow_mut() = stamp(3);
        h.advance(tick);
        assert_eq!(h.see(1, "aaaa"), None);
        h.f.set_agents(Some(vec![bg("fork1", Some("/w")), bg("fork2", Some("/w"))]));
        h.advance(tick);
        assert_eq!(
            h.see(1, "aaaa"),
            Some(LineageEvent::Fork {
                fork: "fork2".into()
            })
        );
        assert_eq!(h.f.list_calls.get(), 4);
        h.advance(tick);
        assert_eq!(h.see(1, "aaaa"), None);
        assert_eq!(h.f.list_calls.get(), 4);
        // No stamp (unknown): listed every interval, as before.
        *h.f.stamp.borrow_mut() = None;
        h.advance(tick);
        h.see(1, "aaaa");
        h.advance(tick);
        h.see(1, "aaaa");
        assert_eq!(h.f.list_calls.get(), 6);
    }

    /// A temp folder, removed on drop. Never the user's home.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Self {
            use std::sync::atomic::AtomicUsize;
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kimbo-next-lineage-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Tmp(dir)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The stamp moves with what `claude agents` lists from (a job made,
    /// its state written, a session started) and stays put otherwise.
    #[test]
    fn the_agents_stamp_follows_claudes_files() {
        let tmp = Tmp::new();
        let home = ClaudeHome::new(&tmp.0);
        let jobs = home.jobs_dir();
        let a = agents_stamp(&home);
        assert_eq!(agents_stamp(&home), a, "nothing there, nothing moved");
        std::fs::create_dir_all(jobs.join("aaaa1111")).unwrap();
        let b = agents_stamp(&home);
        assert_ne!(b, a, "a job folder appeared");
        std::fs::write(jobs.join("aaaa1111/state.json"), br#"{"state":"running"}"#).unwrap();
        let c = agents_stamp(&home);
        assert_ne!(c, b, "its state file landed");
        assert_eq!(agents_stamp(&home), c);
        // Written in place, the same size: the mtime moves.
        let f = std::fs::File::options()
            .write(true)
            .open(jobs.join("aaaa1111/state.json"))
            .unwrap();
        f.set_modified(std::time::SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        let d = agents_stamp(&home);
        assert_ne!(d, c, "its state changed");
        std::fs::create_dir_all(home.sessions_dir()).unwrap();
        let e = agents_stamp(&home);
        assert_ne!(e, d, "the sessions folder appeared");
        std::fs::write(home.sessions_dir().join("123.json"), b"{}").unwrap();
        assert_ne!(agents_stamp(&home), e, "a session started");
        // Unrelated files do not move it.
        let f = agents_stamp(&home);
        std::fs::write(home.claude_json(), b"{}").unwrap();
        std::fs::create_dir_all(home.projects_dir()).unwrap();
        assert_eq!(agents_stamp(&home), f);
    }

    /// A fake `claude` in `bin` that counts its runs in `runs` and lists
    /// one background session; the shell is `/bin/sh`.
    fn fake_claude(tmp: &Tmp, bin: &Path) -> ClaudeEnv {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(bin).unwrap();
        let claude = bin.join("claude");
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\n[ \"$1 $2\" = \"agents --json\" ] || exit 3\n\
                 echo run >> '{}'\n\
                 echo '[{{\"sessionId\":\"s1\",\"kind\":\"background\",\"cwd\":\"/w\"}}]'\n",
                tmp.0.join("runs").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        ClaudeEnv {
            home: Some(ClaudeHome::new(&tmp.0)),
            path: bin.as_os_str().to_owned(),
            shell: "/bin/sh".into(),
        }
    }

    fn runs(tmp: &Tmp) -> usize {
        std::fs::read_to_string(tmp.0.join("runs"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }

    /// `claude` is looked up with the login shell once, then run directly
    /// every listing; when it moves, the failed listing makes the next
    /// one look it up again.
    #[test]
    fn claude_is_looked_up_once_and_again_after_a_failure() {
        let tmp = Tmp::new();
        let bin = tmp.0.join("bin");
        let env = fake_claude(&tmp, &bin);
        let resolver = ClaudeResolver::default();
        let want = vec![bg("s1", Some("/w"))];
        for n in 1..=3 {
            assert_eq!(resolver.list_agents(&env), Some(want.clone()));
            assert_eq!(runs(&tmp), n);
        }
        assert_eq!(resolver.resolves(), 1, "one lookup for three listings");
        // Claude moves (an update): the listing fails once, then the
        // lookup runs again and finds it on the shell's PATH.
        let moved = tmp.0.join("bin2");
        std::fs::rename(&bin, &moved).unwrap();
        let mut env2 = env.clone();
        env2.path = std::ffi::OsString::from(format!("{}:{}", bin.display(), moved.display()));
        let resolver = ClaudeResolver::default();
        std::fs::rename(&moved, &bin).unwrap();
        assert!(resolver.list_agents(&env2).is_some());
        std::fs::rename(&bin, &moved).unwrap();
        assert_eq!(resolver.list_agents(&env2), None);
        assert_eq!(resolver.list_agents(&env2), Some(want.clone()));
        assert_eq!(resolver.resolves(), 2);
        assert_eq!(resolver.list_agents(&env2), Some(want));
        assert_eq!(resolver.resolves(), 2);
    }

    /// No `claude` at all: no listing, and no home: nothing runs.
    #[test]
    fn no_claude_lists_nothing() {
        let tmp = Tmp::new();
        let empty = tmp.0.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let env = ClaudeEnv {
            home: Some(ClaudeHome::new(&tmp.0)),
            path: empty.into_os_string(),
            shell: "/bin/sh".into(),
        };
        let resolver = ClaudeResolver::default();
        assert_eq!(resolver.list_agents(&env), None);
        let mut no_home = env;
        no_home.home = None;
        assert_eq!(resolver.list_agents(&no_home), None);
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
