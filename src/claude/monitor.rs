//! The Claude monitor: one poll for the whole app that fills every
//! window's HUD strips and tab dots.
//!
//! Two ticks share one loop, which wakes every [`HUD_POLL`]:
//! - the HUD tick, for the panes of the tabs in front only and only while
//!   the HUD is on: each pane's session status, then its strip
//!   ([`hud_segments`]) with the account and the rate limits;
//! - the activity tick, for every pane of every window (hidden tabs too):
//!   every [`ACTIVE_POLL`] while any pane runs Claude, else every
//!   [`IDLE_POLL`].
//!
//! A tick takes one process table for all of its panes (their descendants
//! only, from the kernel; nothing is spawned), and every probe (the
//! process walk, Claude's files, `claude auth status`) runs on the background
//! executor: the UI thread only gathers the panes and applies the answer.
//! A probe that fails keeps the last state. The loop lives as long as the
//! global; with no window it sleeps and probes nothing, and a closed pane
//! is forgotten at once ([`ClaudeMonitor::forget_pane`]) or, with its tab
//! or window, at the next tick. Windows observe the global, which changes
//! only when something they show changed.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{App, AppContext as _, AsyncApp, Entity, EventEmitter, Global, Task};
use kimbo_claude::{ClaudeStatus, SessionId};
use kimbo_claude_statusline::RateLimits;

use super::account::{fetch_account_info, AccountCache, AccountInfo, SignalReader};
use super::activity::{pane_activity, tab_activity, Activity, PaneActivity};
use super::hud::{hud_segments, HudPrefs, HudSegment};
use super::limits::read_rate_limits;
use super::probe::{
    read_descendant_table, status_with_cwd, tab_states, PaneClaudeState, ProcessTable,
};
use super::title::classify_title;
use super::transcript::Transcripts;
use super::ClaudeEnv;
use crate::data::DataPaths;
use kimbo_core::panes::PaneId;

/// How often the HUD tick runs (and the loop wakes).
pub const HUD_POLL: Duration = Duration::from_secs(2);
/// The activity tick while any pane runs Claude.
pub const ACTIVE_POLL: Duration = Duration::from_secs(2);
/// The activity tick while none does: a `claude` started anywhere still
/// shows within this.
pub const IDLE_POLL: Duration = Duration::from_secs(10);

/// One pane's Claude session, for its HUD strip.
#[derive(Clone, Debug)]
pub struct PaneClaude {
    pub status: ClaudeStatus,
    /// The strip; `None` when it is hidden.
    pub segments: Option<Vec<HudSegment>>,
}

impl PartialEq for PaneClaude {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&self.status, &other.status);
        a.session_id == b.session_id
            && a.model == b.model
            && a.started_at_ms == b.started_at_ms
            && a.input_tokens == b.input_tokens
            && a.output_tokens == b.output_tokens
            && a.permission_mode == b.permission_mode
            && a.message_count == b.message_count
            && a.tool_count == b.tool_count
            && self.segments == other.segments
    }
}

/// What the monitor tells later features.
#[derive(Clone, Debug, PartialEq)]
pub enum MonitorEvent {
    /// A pane runs a Claude session it did not run at the last tick.
    SessionSeen {
        pane: PaneId,
        session: String,
        cwd: Option<PathBuf>,
    },
    /// A HUD tick ran: every front pane running a session, with the
    /// session and the folder from its session file (changed or not).
    HudTick {
        sessions: Vec<(PaneId, String, Option<PathBuf>)>,
    },
}

/// A session status and the folder from its session file.
type StatusAndCwd = (ClaudeStatus, Option<PathBuf>);
/// The process table under the given pane pids (their descendants only).
type TableSource = Arc<dyn Fn(&[u32]) -> Option<ProcessTable> + Send + Sync>;

/// What windows show, compared before each update so an unchanged tick
/// redraws nothing.
#[derive(Clone, Default, PartialEq)]
struct Shown {
    huds: HashMap<PaneId, PaneClaude>,
    activity: HashMap<PaneId, PaneActivity>,
    /// Panes whose title shows Codex's spinner.
    title_busy: HashSet<PaneId>,
    sessions: HashMap<PaneId, String>,
    account: AccountCache,
}

/// The app's Claude monitor (a gpui global). [`ClaudeMonitor::start`]
/// installs it and starts the poll.
pub struct ClaudeMonitor {
    shown: Shown,
    /// Background job ids seen on the last activity tick. Behind a
    /// `RefCell`, like the counters, so the monitor's own bookkeeping does
    /// not make every window redraw.
    seen_jobs: RefCell<HashSet<String>>,
    table_source: TableSource,
    /// `.claude.json`'s account signal, parsed again only when it changed.
    signals: Arc<SignalReader>,
    /// The sessions' totals, so a tick reads only what was added.
    transcripts: Arc<Transcripts>,
    ticks: Cell<u64>,
    hud_probes: Cell<u64>,
    _poll: Option<Task<()>>,
}

impl Global for ClaudeMonitor {}

impl Default for ClaudeMonitor {
    fn default() -> Self {
        Self {
            shown: Shown::default(),
            seen_jobs: RefCell::default(),
            table_source: Arc::new(|roots| Some(read_descendant_table(roots))),
            signals: Arc::default(),
            transcripts: Arc::default(),
            ticks: Cell::new(0),
            hud_probes: Cell::new(0),
            _poll: None,
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl ClaudeMonitor {
    /// Installs the monitor and starts its poll; again does nothing.
    pub fn start(cx: &mut App) {
        if cx
            .try_global::<ClaudeMonitor>()
            .is_some_and(|m| m._poll.is_some())
        {
            return;
        }
        if !cx.has_global::<ClaudeMonitor>() {
            cx.set_global(ClaudeMonitor::default());
        }
        let poll = cx.spawn(async move |cx: &mut AsyncApp| poll_loop(cx).await);
        cx.global_mut::<ClaudeMonitor>()._poll = Some(poll);
    }

    /// The Claude session that runs in pane `id`.
    pub fn session_of(cx: &App, id: PaneId) -> Option<SessionId> {
        let monitor = cx.try_global::<ClaudeMonitor>()?;
        SessionId::parse(monitor.shown.sessions.get(&id)?)
    }

    /// Test seam: shows `session` as the one that runs in pane `id`.
    #[doc(hidden)]
    pub fn show_session_for_test(cx: &mut App, id: PaneId, session: &str) {
        if !cx.has_global::<ClaudeMonitor>() {
            cx.set_global(ClaudeMonitor::default());
        }
        update_shown(cx, |shown| {
            shown.sessions.insert(id, session.to_string());
        });
    }

    /// The monitor; an empty one when none was started.
    pub fn global(cx: &App) -> &ClaudeMonitor {
        static_empty(cx)
    }

    /// Test seam: where the process table comes from (by default the
    /// kernel's list of each pane's descendants). Called on the background
    /// executor.
    pub fn set_table_source(
        cx: &mut App,
        source: Box<dyn Fn() -> Option<ProcessTable> + Send + Sync>,
    ) {
        if !cx.has_global::<ClaudeMonitor>() {
            cx.set_global(ClaudeMonitor::default());
        }
        cx.global_mut::<ClaudeMonitor>().table_source = Arc::new(move |_| source());
    }

    /// Calls `f` with every [`MonitorEvent`] from now on, for as long as
    /// the app runs.
    pub fn subscribe(cx: &mut App, mut f: impl FnMut(&MonitorEvent, &mut App) + 'static) {
        let events = MonitorEvents::get(cx);
        cx.subscribe(&events, move |_, event, cx| f(event, cx))
            .detach();
    }

    /// Pane `id`'s Claude session as the HUD tick last saw it.
    pub fn pane(&self, id: PaneId) -> Option<&PaneClaude> {
        self.shown.huds.get(&id)
    }

    /// The tab dot for a tab of `panes`: the most urgent pane's activity,
    /// where a pane whose title shows Codex's spinner counts as busy.
    pub fn tab_activity_for(&self, panes: &[PaneId]) -> PaneActivity {
        let each: Vec<PaneActivity> = panes
            .iter()
            .map(|id| {
                let a = self
                    .shown
                    .activity
                    .get(id)
                    .cloned()
                    .unwrap_or(PaneActivity::NONE);
                if a.activity < Activity::Busy && self.shown.title_busy.contains(id) {
                    PaneActivity {
                        activity: Activity::Busy,
                        reason: None,
                    }
                } else {
                    a
                }
            })
            .collect();
        tab_activity(&each)
    }

    /// The pane running Claude session `session`.
    pub fn pane_for_session(&self, session: &str) -> Option<PaneId> {
        self.shown
            .sessions
            .iter()
            .find(|(_, s)| s.as_str() == session)
            .map(|(p, _)| *p)
    }

    /// Pane `id` runs a Claude session.
    pub fn runs_claude(&self, id: PaneId) -> bool {
        self.shown.sessions.contains_key(&id)
    }

    /// The account from the last `claude auth status`.
    pub fn account(&self) -> Option<&AccountInfo> {
        self.shown.account.info()
    }

    /// Completed poll rounds (test seam): one per [`HUD_POLL`], however
    /// many windows there are.
    pub fn ticks(&self) -> u64 {
        self.ticks.get()
    }

    /// HUD ticks that probed session status (test seam).
    pub fn hud_probes(&self) -> u64 {
        self.hud_probes.get()
    }

    /// Runs `claude auth status` again in the background when the account
    /// may have changed, or always with `force` (Settings' Refresh), and
    /// gives the account.
    pub fn refresh_account(cx: &mut App, force: bool) -> Task<Option<AccountInfo>> {
        let env = super::env(cx).clone();
        let (cache, signals) = cx
            .try_global::<ClaudeMonitor>()
            .map(|m| (m.shown.account.clone(), m.signals.clone()))
            .unwrap_or_default();
        let now = cx.background_executor().now();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let check = cx
                .background_executor()
                .spawn(async move { check_account(&env, &signals, &cache, force, now) })
                .await;
            let info = check.info.clone();
            if let Some(fetched) = check.fetched {
                cx.update(|cx| {
                    update_shown(cx, |shown| {
                        store_fetch(&mut shown.account, fetched, check.signal, now)
                    });
                });
            }
            info
        })
    }

    /// Test seam: shows `claude` as pane `id`'s session (`None`: none),
    /// as a HUD tick would, so the Metal tests can draw fixture strips
    /// without `ps`. The next tick replaces it.
    #[doc(hidden)]
    pub fn show_for_test(cx: &mut App, id: PaneId, claude: Option<PaneClaude>) {
        if !cx.has_global::<ClaudeMonitor>() {
            cx.set_global(ClaudeMonitor::default());
        }
        update_shown(cx, |shown| match claude {
            Some(c) => {
                shown.huds.insert(id, c);
            }
            None => {
                shown.huds.remove(&id);
            }
        });
    }

    /// Test seam: shows `activity` as pane `id`'s, as an activity tick
    /// would, for the Metal tests' tab dots. The next tick replaces it.
    #[doc(hidden)]
    pub fn show_activity_for_test(cx: &mut App, id: PaneId, activity: PaneActivity) {
        if !cx.has_global::<ClaudeMonitor>() {
            cx.set_global(ClaudeMonitor::default());
        }
        update_shown(cx, |shown| {
            shown.activity.insert(id, activity);
        });
    }

    /// Forgets pane `id` (it closed): no HUD, no dot, no session.
    pub fn forget_pane(cx: &mut App, id: PaneId) {
        update_shown(cx, |shown| {
            shown.huds.remove(&id);
            shown.activity.remove(&id);
            shown.title_busy.remove(&id);
            shown.sessions.remove(&id);
        });
    }

    /// Pane `id`'s terminal title changed: Codex's spinner makes its tab
    /// busy.
    pub fn note_title(cx: &mut App, id: PaneId, title: &str) {
        let busy = classify_title(title).busy;
        let Some(m) = cx.try_global::<ClaudeMonitor>() else {
            return;
        };
        if m.shown.title_busy.contains(&id) == busy {
            return;
        }
        update_shown(cx, |shown| {
            if busy {
                shown.title_busy.insert(id);
            } else {
                shown.title_busy.remove(&id);
            }
        });
    }
}

fn static_empty(cx: &App) -> &ClaudeMonitor {
    thread_local! {
        static EMPTY: &'static ClaudeMonitor = Box::leak(Box::new(ClaudeMonitor::default()));
    }
    match cx.try_global::<ClaudeMonitor>() {
        Some(m) => m,
        None => EMPTY.with(|e| *e),
    }
}

/// Applies `f` to a copy of what windows show and updates the global (so
/// they redraw) only when the copy differs.
fn update_shown(cx: &mut App, f: impl FnOnce(&mut Shown)) {
    let Some(m) = cx.try_global::<ClaudeMonitor>() else {
        return;
    };
    let mut next = m.shown.clone();
    f(&mut next);
    if next != m.shown {
        cx.global_mut::<ClaudeMonitor>().shown = next;
    }
}

/// What [`check_account`] found.
struct AccountCheck {
    /// The account to show (`None`: unknown, or logged out).
    info: Option<AccountInfo>,
    /// The account signal in `.claude.json` now.
    signal: Option<String>,
    /// When `claude auth status` ran: its answer, `None` for no answer.
    fetched: Option<Option<AccountInfo>>,
}

/// The account: refetched when `cache` says so at `now` (or `force`).
/// Blocking.
fn check_account(
    env: &ClaudeEnv,
    signals: &SignalReader,
    cache: &AccountCache,
    force: bool,
    now: Instant,
) -> AccountCheck {
    let signal = env.home.as_ref().and_then(|home| signals.read(home));
    if cache.should_refetch(signal.as_deref(), force, now) {
        let fetched = fetch_account_info(env);
        AccountCheck {
            info: fetched.clone(),
            signal,
            fetched: Some(fetched),
        }
    } else {
        AccountCheck {
            info: cache.info().cloned(),
            signal,
            fetched: None,
        }
    }
}

/// Records a fetch in `cache`: an answer, or a failure that leaves the
/// account unknown and backs off.
fn store_fetch(
    cache: &mut AccountCache,
    fetched: Option<AccountInfo>,
    signal: Option<String>,
    now: Instant,
) {
    match fetched {
        Some(info) => cache.store(info, signal),
        None => cache.store_failure(signal, now),
    }
}

/// What a tick asks the background executor to find out.
struct Plan {
    env: ClaudeEnv,
    data: Option<DataPaths>,
    source: TableSource,
    signals: Arc<SignalReader>,
    transcripts: Arc<Transcripts>,
    account: AccountCache,
    /// Panes of the tabs in front; empty with the HUD off.
    hud: Option<Vec<(PaneId, u32)>>,
    /// Every pane, when the activity tick is due.
    activity: Option<Vec<(PaneId, u32)>>,
    /// Every pane alive now.
    live: HashSet<PaneId>,
    prefs: HudPrefs,
    /// When the tick was planned (the executor's clock, fake in tests).
    now: Instant,
}

/// What the background executor found.
#[derive(Default)]
struct Found {
    /// `None`: the HUD tick did not run, or its probe failed.
    statuses: Option<Vec<(PaneId, Option<StatusAndCwd>)>>,
    limits: Option<RateLimits>,
    /// `claude auth status` ran: its answer (`None`: none) and the signal
    /// it ran under.
    account: Option<(Option<AccountInfo>, Option<String>)>,
    /// The account signal in `.claude.json` (read with a session shown).
    signal: Option<String>,
    /// `None`: the activity tick did not run, or its probe failed.
    states: Option<Vec<PaneClaudeState>>,
    activity_ran: bool,
}

impl Plan {
    /// Gathers the panes of every window. `activity_due`: the activity
    /// tick runs this round.
    fn gather(cx: &App, activity_due: bool) -> Plan {
        let monitor = ClaudeMonitor::global(cx);
        let settings = crate::settings::current(cx);
        let prefs = HudPrefs {
            enabled: settings.prefs.claude_hud_enabled,
            extended: settings.prefs.claude_hud_extended,
            show_plan: settings.prefs.claude_hud_show_plan,
        };
        let mut front = Vec::new();
        let mut all = Vec::new();
        for pane in crate::host::panes(cx) {
            all.push((pane.id, pane.pid));
            if pane.front {
                front.push((pane.id, pane.pid));
            }
        }
        Plan {
            env: super::env(cx).clone(),
            data: crate::settings::data(cx).cloned(),
            source: monitor.table_source.clone(),
            signals: monitor.signals.clone(),
            transcripts: monitor.transcripts.clone(),
            account: monitor.shown.account.clone(),
            hud: prefs.enabled.then_some(front),
            live: all.iter().map(|(id, _)| *id).collect(),
            activity: activity_due.then_some(all),
            prefs,
            now: cx.background_executor().now(),
        }
    }

    /// Runs the probes. Blocking: on the background executor only.
    fn run(&self) -> Found {
        let mut found = Found::default();
        let Some(home) = self.env.home.as_ref() else {
            return found;
        };
        let hud = self.hud.as_ref().filter(|p| !p.is_empty());
        let activity = self.activity.as_ref();
        // Only the panes' own process trees are walked.
        let mut roots: Vec<u32> = hud
            .into_iter()
            .chain(activity)
            .flatten()
            .map(|&(_, pid)| pid)
            .collect();
        roots.sort_unstable();
        roots.dedup();
        let table = (!roots.is_empty()).then(|| (self.source)(&roots)).flatten();
        if let (Some(panes), Some(table)) = (hud, table.as_ref()) {
            let statuses: Vec<_> = panes
                .iter()
                .map(|&(id, pid)| (id, status_with_cwd(home, table, pid, &self.transcripts)))
                .collect();
            self.transcripts.forget_unread();
            // The account and limits matter only with a session to show.
            if statuses.iter().any(|(_, s)| s.is_some()) {
                let check = check_account(&self.env, &self.signals, &self.account, false, self.now);
                if let Some(fetched) = check.fetched {
                    found.account = Some((fetched, check.signal.clone()));
                }
                found.signal = check.signal;
                found.limits = self.data.as_ref().and_then(read_rate_limits);
            }
            found.statuses = Some(statuses);
        }
        if let Some(panes) = activity {
            found.activity_ran = true;
            found.states = if panes.is_empty() {
                Some(Vec::new())
            } else {
                table.as_ref().map(|t| tab_states(home, t, panes))
            };
        }
        found
    }
}

/// Applies a tick's findings; gives the events to send and whether any
/// pane runs Claude (for the activity cadence; `None`: the activity tick
/// did not run or failed).
fn apply(cx: &mut App, plan: &Plan, found: Found) -> (Vec<MonitorEvent>, Option<bool>) {
    let mut events = Vec::new();
    let now = now_ms();
    let monitor = cx.global::<ClaudeMonitor>();
    monitor.ticks.set(monitor.ticks.get() + 1);
    if found.statuses.is_some() {
        monitor.hud_probes.set(monitor.hud_probes.get() + 1);
    }
    let mut seen_jobs = monitor.seen_jobs.borrow().clone();
    let mut any_claude = None;
    let mut hud_tick = None;
    update_shown(cx, |shown| {
        // Panes that closed with their tab or window.
        shown.huds.retain(|id, _| plan.live.contains(id));
        shown.activity.retain(|id, _| plan.live.contains(id));
        shown.title_busy.retain(|id| plan.live.contains(id));
        shown.sessions.retain(|id, _| plan.live.contains(id));
        if !plan.prefs.enabled {
            shown.huds.clear();
        }
        if let Some((fetched, signal)) = found.account {
            store_fetch(&mut shown.account, fetched, signal, plan.now);
        }
        // While the account is unknown (no answer yet, or the last fetch
        // failed), limits show only when they are stamped for the account
        // `.claude.json` names; no signal, no limits. Known accounts get
        // `hud_segments`' own email gate.
        let limits = found.limits.as_ref().filter(|l| {
            shown.account.known() || (found.signal.is_some() && l.account_email == found.signal)
        });
        let mut seen = |shown: &mut Shown, pane: PaneId, session: &str, cwd: Option<PathBuf>| {
            if shown.sessions.get(&pane).map(String::as_str) != Some(session) {
                shown.sessions.insert(pane, session.to_string());
                events.push(MonitorEvent::SessionSeen {
                    pane,
                    session: session.to_string(),
                    cwd,
                });
            }
        };
        if let Some(statuses) = found.statuses {
            let mut polled = Vec::new();
            for (pane, status) in statuses {
                match status {
                    Some((status, cwd)) => {
                        polled.push((pane, status.session_id.clone(), cwd.clone()));
                        seen(shown, pane, &status.session_id, cwd);
                        let segments = hud_segments(
                            Some(&status),
                            shown.account.info(),
                            limits,
                            plan.prefs,
                            now,
                        );
                        shown.huds.insert(pane, PaneClaude { status, segments });
                    }
                    None => {
                        shown.huds.remove(&pane);
                    }
                }
            }
            if !polled.is_empty() {
                hud_tick = Some(MonitorEvent::HudTick { sessions: polled });
            }
        }
        if let Some(states) = found.states {
            // A job counts once it was seen on an earlier tick.
            let previously = seen_jobs.clone();
            let by_pane: HashMap<PaneId, &PaneClaudeState> =
                states.iter().map(|s| (s.pane, s)).collect();
            for &(pane, _) in plan.activity.iter().flatten() {
                let state = by_pane.get(&pane).copied();
                let a = pane_activity(state, &previously, now);
                if a.activity == Activity::None {
                    shown.activity.remove(&pane);
                    shown.sessions.remove(&pane);
                } else {
                    shown.activity.insert(pane, a);
                }
                if let Some(s) = state {
                    seen(shown, pane, &s.session_id, s.cwd.clone());
                }
            }
            seen_jobs = states
                .iter()
                .flat_map(|s| s.background.iter().map(|j| j.session_id.clone()))
                .collect();
            any_claude = Some(!states.is_empty());
        }
    });
    *cx.global::<ClaudeMonitor>().seen_jobs.borrow_mut() = seen_jobs;
    events.extend(hud_tick);
    (events, any_claude)
}

/// What the monitor's [`MonitorEvent`]s are emitted from.
struct MonitorEvents;

impl EventEmitter<MonitorEvent> for MonitorEvents {}

/// The app's one [`MonitorEvents`].
struct MonitorEventsHandle(Entity<MonitorEvents>);

impl Global for MonitorEventsHandle {}

impl MonitorEvents {
    fn get(cx: &mut App) -> Entity<MonitorEvents> {
        if let Some(handle) = cx.try_global::<MonitorEventsHandle>() {
            return handle.0.clone();
        }
        let events = cx.new(|_| MonitorEvents);
        cx.set_global(MonitorEventsHandle(events.clone()));
        events
    }
}

fn send(cx: &mut App, events: Vec<MonitorEvent>) {
    if events.is_empty() {
        return;
    }
    let emitter = MonitorEvents::get(cx);
    emitter.update(cx, |_, cx| {
        for event in events {
            cx.emit(event);
        }
    });
}

async fn poll_loop(cx: &mut AsyncApp) {
    // The first round runs both ticks.
    let mut activity_every = HUD_POLL;
    let mut since_activity = Duration::ZERO;
    loop {
        cx.background_executor().timer(HUD_POLL).await;
        since_activity += HUD_POLL;
        let due = since_activity >= activity_every;
        let plan = cx.update(|cx| Plan::gather(cx, due));
        let plan = Arc::new(plan);
        let job = plan.clone();
        let found = cx
            .background_executor()
            .spawn(async move { job.run() })
            .await;
        let activity_ran = found.activity_ran;
        let any_claude = cx.update(|cx| {
            let (events, any_claude) = apply(cx, &plan, found);
            send(cx, events);
            any_claude
        });
        if activity_ran {
            since_activity = Duration::ZERO;
            // A failed probe waits the idle interval.
            activity_every = match any_claude {
                Some(true) => ACTIVE_POLL,
                _ => IDLE_POLL,
            };
        }
    }
}
