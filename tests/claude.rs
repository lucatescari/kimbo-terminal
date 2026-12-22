//! The Claude monitor on the gpui test platform: one poll for every
//! window, the HUD for the panes in front, tab activity for every pane,
//! the account following `.claude.json`, and panes forgotten on close.
//!
//! Every pane runs a real `/bin/sh` with a temporary `HOME`. Claude's
//! files live in that temp home (never the user's `~/.claude`). Which
//! pane runs Claude is decided by a fixture process table
//! (`ClaudeMonitor::set_table_source`): a fake child of the pane's real
//! shell pid, with a `sessions/<pid>.json` in the temp home. A fake
//! `claude` in a temp `bin/` answers `claude auth status`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{px, Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext, WindowHandle};
use kimbo::claude::activity::{Activity, PaneActivity};
use kimbo::claude::hud::CopyTarget;
use kimbo::claude::monitor::{ClaudeMonitor, MonitorEvent, HUD_POLL};
use kimbo::claude::probe::ProcessTable;
use kimbo::claude::{ClaudeEnv, ClaudeHome};
use kimbo::panes::{PaneId, SplitDirection};
use kimbo::tabs::{tab_dot, Badge, TabDot};
use kimbo::toast::{ToastInfo, ToastKind};
use kimbo::{open_main_window, KimboWindow, TerminalLaunch};

/// Deletes the test's temp home when the app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// The fixture process table and how often it was asked for.
#[derive(Clone, Default)]
struct Table {
    rows: Arc<Mutex<Vec<(u32, u32, String)>>>,
    calls: Arc<AtomicUsize>,
    fail: Arc<AtomicBool>,
}

impl Table {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

struct Fixture {
    home: PathBuf,
    table: Table,
}

impl Fixture {
    /// Claude in pane `shell` (its real shell pid): a fake child process
    /// with a session file. Returns the session id.
    fn claude_in(&self, shell: u32, status: &str) -> String {
        static NEXT: AtomicU32 = AtomicU32::new(900_000);
        let pid = NEXT.fetch_add(1, Ordering::SeqCst);
        let session = format!("6523937f-34ba-4eec-b5f8-{pid:012}");
        let dir = self.home.join(".claude/sessions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{pid}.json")),
            format!(
                r#"{{"pid":{pid},"sessionId":"{session}","cwd":"/work/proj","startedAt":{},"status":"{status}","waitingFor":"approve Bash"}}"#,
                now_ms() - 60_000
            ),
        )
        .unwrap();
        self.table
            .rows
            .lock()
            .unwrap()
            .push((pid, shell, "claude".into()));
        session
    }

    fn put(&self, rel: &str, body: &str) {
        let path = self.home.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// A fake `claude` that answers `auth status` with the email in
/// `$HOME/.claude.json` and counts its runs in `$HOME/claude-calls`.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
echo run >> "$HOME/claude-calls"
if [ -e "$HOME/claude-slow" ]; then /bin/sleep 30; fi
e=$(/usr/bin/sed -n 's/.*"emailAddress":"\([^"]*\)".*/\1/p' "$HOME/.claude.json" 2>/dev/null)
if [ -z "$e" ]; then echo '{"loggedIn":false}'; exit 0; fi
echo "{\"loggedIn\":true,\"email\":\"$e\",\"subscriptionType\":\"max\"}"
"#;

fn install(cx: &mut TestAppContext) -> Fixture {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler, and the account probe runs a real process. Cost: gpui's
    // non-determinism check is off for this test.
    cx.executor().allow_parking();
    static N: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-claude-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::remove_dir_all(&home).ok();
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, FAKE_CLAUDE).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let table = Table::default();
    let source = table.clone();
    let h = home.clone();
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TempHome(h.clone()));
        cx.set_global(TerminalLaunch::isolated_sh(h.clone()));
        kimbo::claude::install(
            cx,
            ClaudeEnv {
                home: Some(ClaudeHome::new(&h)),
                path: bin.into_os_string(),
                shell: "/bin/sh".into(),
            },
        );
        ClaudeMonitor::start(cx);
        ClaudeMonitor::set_table_source(
            cx,
            Box::new(move || {
                source.calls.fetch_add(1, Ordering::SeqCst);
                if source.fail.load(Ordering::SeqCst) {
                    return None;
                }
                Some(ProcessTable(source.rows.lock().unwrap().clone()))
            }),
        );
    });
    Fixture { home, table }
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    let tabs = handle
        .update(&mut vcx, |root, _, _| root.tabs().len())
        .unwrap();
    assert_eq!(tabs, 1, "the first pane failed to spawn (see log)");
    vcx.run_until_parked();
    (handle, vcx)
}

/// `(pane, shell pid)` for every pane of tab `tab`, in tree order.
fn panes(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    tab: usize,
) -> Vec<(PaneId, u32)> {
    handle
        .update(vcx, |root, _, cx| {
            let group = root.tabs().panes(tab);
            group
                .ids()
                .into_iter()
                .map(|id| (id, group.view(id).unwrap().read(cx).pane().pid()))
                .collect()
        })
        .unwrap()
}

/// One HUD interval passes.
fn tick(vcx: &mut VisualTestContext) {
    vcx.executor().advance_clock(HUD_POLL);
    vcx.run_until_parked();
}

fn segments(vcx: &mut VisualTestContext, pane: PaneId) -> Option<Vec<String>> {
    vcx.update(|_, cx| {
        ClaudeMonitor::global(cx)
            .pane(pane)
            .and_then(|p| p.segments.as_ref())
            .map(|s| s.iter().map(|s| s.text.clone()).collect())
    })
}

fn activity(vcx: &mut VisualTestContext, panes: &[PaneId]) -> Activity {
    vcx.update(|_, cx| ClaudeMonitor::global(cx).tab_activity_for(panes).activity)
}

fn ticks(vcx: &mut VisualTestContext) -> u64 {
    vcx.update(|_, cx| ClaudeMonitor::global(cx).ticks())
}

#[gpui::test]
async fn hud_tick_fills_only_visible_panes(cx: &mut TestAppContext) {
    let fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();
    let (back, back_pid) = panes(&mut vcx, handle, 0)[0];
    let (front, front_pid) = panes(&mut vcx, handle, 1)[0];
    fx.claude_in(back_pid, "idle");
    let front_session = fx.claude_in(front_pid, "idle");

    tick(&mut vcx);
    let shown = segments(&mut vcx, front).expect("the front pane has a HUD");
    assert_eq!(shown[0], "◉");
    assert!(shown.contains(&front_session[..8].to_string()), "{shown:?}");
    assert_eq!(segments(&mut vcx, back), None, "a hidden tab was probed");

    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .unwrap();
    tick(&mut vcx);
    assert!(segments(&mut vcx, back).is_some());
    assert!(segments(&mut vcx, front).is_some(), "the last HUD stays");
}

#[gpui::test]
async fn activity_covers_hidden_tabs(cx: &mut TestAppContext) {
    let fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();
    let (hidden, hidden_pid) = panes(&mut vcx, handle, 0)[0];
    let (front, _) = panes(&mut vcx, handle, 1)[0];
    fx.claude_in(hidden_pid, "waiting");

    tick(&mut vcx);
    assert_eq!(activity(&mut vcx, &[hidden]), Activity::Waiting);
    let reason = vcx.update(|_, cx| ClaudeMonitor::global(cx).tab_activity_for(&[hidden]).reason);
    assert_eq!(reason.as_deref(), Some("approve Bash"));
    assert_eq!(activity(&mut vcx, &[front]), Activity::None);
    // The hidden pane got no HUD.
    assert_eq!(segments(&mut vcx, hidden), None);
}

#[gpui::test]
async fn email_follows_claude_json_within_one_poll(cx: &mut TestAppContext) {
    let fx = install(cx);
    // Rate limits stamped for a@x, in the data folder.
    let data = kimbo::data::DataPaths::for_home(&fx.home);
    cx.update(|cx| {
        kimbo::settings_apply::install(cx, Some(data.clone()));
    });
    fx.put(
        "Library/Application Support/kimbo/claude-rate-limits.json",
        &format!(
            r#"{{"five_hour":{{"used_percentage":47,"resets_at":{}}},"seven_day":null,"captured_at_ms":{},"version_too_old":false,"account_email":"a@x"}}"#,
            now_ms() / 1000 + 7200,
            now_ms()
        ),
    );
    fx.put(".claude.json", r#"{"oauthAccount":{"emailAddress":"a@x"}}"#);
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    fx.claude_in(pid, "idle");

    tick(&mut vcx);
    let email = vcx.update(|_, cx| {
        ClaudeMonitor::global(cx)
            .account()
            .and_then(|a| a.email.clone())
    });
    assert_eq!(email.as_deref(), Some("a@x"));
    let shown = segments(&mut vcx, pane).unwrap();
    assert!(shown.contains(&"a@x".to_string()), "{shown:?}");
    assert!(
        shown.contains(&"47%".to_string()),
        "a@x's own limits: {shown:?}"
    );
    // Same signal: `claude auth status` does not run again.
    tick(&mut vcx);
    let runs = || {
        std::fs::read_to_string(fx.home.join("claude-calls"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(runs(), 1);

    // The login switch.
    fx.put(".claude.json", r#"{"oauthAccount":{"emailAddress":"b@x"}}"#);
    tick(&mut vcx);
    let email = vcx.update(|_, cx| {
        ClaudeMonitor::global(cx)
            .account()
            .and_then(|a| a.email.clone())
    });
    assert_eq!(email.as_deref(), Some("b@x"));
    let shown = segments(&mut vcx, pane).unwrap();
    assert!(shown.contains(&"b@x".to_string()), "{shown:?}");
    assert!(!shown.contains(&"a@x".to_string()), "{shown:?}");
    // a@x's usage is never shown while b@x is logged in.
    assert!(
        !shown.iter().any(|s| s.contains("47%")),
        "a@x's limits shown for b@x: {shown:?}"
    );
    assert_eq!(runs(), 2);
}

/// After a login switch `claude auth status` times out: the account is
/// unknown, so the old account's limits stay hidden (their email is not
/// the one in `.claude.json`), the failure is not remembered as an answer
/// and the fetch is tried again after a backoff, not on every tick.
#[gpui::test]
async fn a_timed_out_fetch_hides_the_old_limits_and_retries(cx: &mut TestAppContext) {
    let fx = install(cx);
    let data = kimbo::data::DataPaths::for_home(&fx.home);
    cx.update(|cx| {
        kimbo::settings_apply::install(cx, Some(data.clone()));
    });
    fx.put(
        "Library/Application Support/kimbo/claude-rate-limits.json",
        &format!(
            r#"{{"five_hour":{{"used_percentage":47,"resets_at":{}}},"seven_day":null,"captured_at_ms":{},"version_too_old":false,"account_email":"a@x"}}"#,
            now_ms() / 1000 + 7200,
            now_ms()
        ),
    );
    fx.put(".claude.json", r#"{"oauthAccount":{"emailAddress":"a@x"}}"#);
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    fx.claude_in(pid, "idle");
    tick(&mut vcx);
    let shown = segments(&mut vcx, pane).unwrap();
    assert!(shown.contains(&"47%".to_string()), "{shown:?}");
    let runs = || {
        std::fs::read_to_string(fx.home.join("claude-calls"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(runs(), 1);

    // The switch, and `claude auth status` sleeps past its deadline.
    fx.put("claude-slow", "");
    fx.put(".claude.json", r#"{"oauthAccount":{"emailAddress":"b@x"}}"#);
    tick(&mut vcx);
    assert_eq!(runs(), 2);
    let shown = segments(&mut vcx, pane).unwrap();
    assert!(
        !shown.iter().any(|s| s.contains('%')),
        "a@x's limits shown while the account is unknown: {shown:?}"
    );
    assert!(!shown.contains(&"a@x".to_string()), "{shown:?}");

    // Not again on the next tick: it backs off.
    tick(&mut vcx);
    assert_eq!(runs(), 2, "the fetch ran again at once");
    let shown = segments(&mut vcx, pane).unwrap();
    assert!(!shown.iter().any(|s| s.contains('%')), "{shown:?}");

    // After the backoff, with Claude answering again, b@x shows; a@x's
    // limits still do not.
    std::fs::remove_file(fx.home.join("claude-slow")).unwrap();
    for _ in 0..6 {
        tick(&mut vcx);
    }
    assert_eq!(runs(), 3, "tried again after the backoff");
    let shown = segments(&mut vcx, pane).unwrap();
    assert!(shown.contains(&"b@x".to_string()), "{shown:?}");
    assert!(!shown.iter().any(|s| s.contains("47%")), "{shown:?}");
}

/// While the account is unknown, limits stamped for the account in
/// `.claude.json` still show.
#[gpui::test]
async fn unknown_account_shows_limits_for_the_signalled_email(cx: &mut TestAppContext) {
    let fx = install(cx);
    let data = kimbo::data::DataPaths::for_home(&fx.home);
    cx.update(|cx| {
        kimbo::settings_apply::install(cx, Some(data.clone()));
    });
    fx.put(
        "Library/Application Support/kimbo/claude-rate-limits.json",
        &format!(
            r#"{{"five_hour":{{"used_percentage":47,"resets_at":{}}},"seven_day":null,"captured_at_ms":{},"version_too_old":false,"account_email":"a@x"}}"#,
            now_ms() / 1000 + 7200,
            now_ms()
        ),
    );
    fx.put(".claude.json", r#"{"oauthAccount":{"emailAddress":"a@x"}}"#);
    fx.put("claude-slow", "");
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    fx.claude_in(pid, "idle");
    tick(&mut vcx);
    let shown = segments(&mut vcx, pane).unwrap();
    assert!(shown.contains(&"47%".to_string()), "{shown:?}");
    // No signal at all: no limits.
    std::fs::remove_file(fx.home.join(".claude.json")).unwrap();
    for _ in 0..6 {
        tick(&mut vcx);
    }
    let shown = segments(&mut vcx, pane).unwrap();
    assert!(!shown.iter().any(|s| s.contains('%')), "{shown:?}");
}

#[gpui::test]
async fn failed_probe_keeps_last_state(cx: &mut TestAppContext) {
    let fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    let session = fx.claude_in(pid, "busy");

    tick(&mut vcx);
    assert_eq!(activity(&mut vcx, &[pane]), Activity::Busy);
    let before = segments(&mut vcx, pane).expect("HUD after the first tick");

    fx.table.fail.store(true, Ordering::SeqCst);
    let calls = fx.table.calls();
    tick(&mut vcx);
    assert!(fx.table.calls() > calls, "the second tick did not probe");
    assert_eq!(activity(&mut vcx, &[pane]), Activity::Busy);
    assert_eq!(segments(&mut vcx, pane), Some(before));
    let mapped = vcx.update(|_, cx| ClaudeMonitor::global(cx).pane_for_session(&session));
    assert_eq!(mapped, Some(pane));

    // A probe that works and finds no Claude does clear it (the next
    // activity tick is the idle one, ten seconds on).
    fx.table.fail.store(false, Ordering::SeqCst);
    fx.table.rows.lock().unwrap().clear();
    for _ in 0..5 {
        tick(&mut vcx);
    }
    assert_eq!(activity(&mut vcx, &[pane]), Activity::None);
    assert_eq!(segments(&mut vcx, pane), None);
}

#[gpui::test]
async fn two_windows_share_one_poll(cx: &mut TestAppContext) {
    let fx = install(cx);
    let (a, mut avcx) = open(cx).await;
    let (b, mut bvcx) = open(cx).await;
    let (a_pane, a_pid) = panes(&mut avcx, a, 0)[0];
    let (b_pane, _) = panes(&mut bvcx, b, 0)[0];
    fx.claude_in(a_pid, "busy");

    tick(&mut avcx);
    assert_eq!(ticks(&mut avcx), 1, "one poll for both windows");
    assert_eq!(fx.table.calls(), 1, "one process table per tick");
    assert!(segments(&mut avcx, a_pane).is_some());
    assert_eq!(segments(&mut bvcx, b_pane), None);
    assert_eq!(activity(&mut bvcx, &[b_pane]), Activity::None);
    assert_eq!(activity(&mut avcx, &[a_pane]), Activity::Busy);

    tick(&mut bvcx);
    assert_eq!(ticks(&mut bvcx), 2);
    assert_eq!(fx.table.calls(), 2);

    // Window B redraws on a monitor change: its pane now runs Claude too.
    let (_, b_pid) = panes(&mut bvcx, b, 0)[0];
    fx.claude_in(b_pid, "idle");
    tick(&mut bvcx);
    assert!(segments(&mut bvcx, b_pane).is_some());
    assert_eq!(activity(&mut bvcx, &[b_pane]), Activity::Idle);
    assert_eq!(activity(&mut avcx, &[a_pane]), Activity::Busy);
}

#[gpui::test]
async fn closing_a_pane_forgets_its_session(cx: &mut TestAppContext) {
    let fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| {
            root.split(SplitDirection::Right, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    let both = panes(&mut vcx, handle, 0);
    assert_eq!(both.len(), 2);
    let (keep, keep_pid) = both[0];
    let (gone, gone_pid) = both[1];
    let kept = fx.claude_in(keep_pid, "idle");
    let closed = fx.claude_in(gone_pid, "busy");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    vcx.update(|_, cx| {
        ClaudeMonitor::subscribe(cx, move |event, _| {
            let MonitorEvent::SessionSeen { pane, session, cwd } = event else {
                return;
            };
            log.lock()
                .unwrap()
                .push((*pane, session.clone(), cwd.clone()));
        })
    });

    tick(&mut vcx);
    let lookup = |vcx: &mut VisualTestContext, s: &str| {
        vcx.update(|_, cx| ClaudeMonitor::global(cx).pane_for_session(s))
    };
    assert_eq!(lookup(&mut vcx, &closed), Some(gone));
    assert_eq!(lookup(&mut vcx, &kept), Some(keep));
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "one SessionSeen per session: {seen:?}");
        assert!(seen.contains(&(gone, closed.clone(), Some(Path::new("/work/proj").into()))));
    }
    tick(&mut vcx);
    assert_eq!(seen.lock().unwrap().len(), 2, "seen again on a later tick");

    handle
        .update(&mut vcx, |root, window, cx| {
            root.close_pane(0, gone, window, cx)
        })
        .unwrap();
    // At once, not at the next tick.
    assert_eq!(lookup(&mut vcx, &closed), None);
    assert_eq!(segments(&mut vcx, gone), None);
    assert_eq!(lookup(&mut vcx, &kept), Some(keep));
    assert!(segments(&mut vcx, keep).is_some());
}

#[gpui::test]
async fn hud_disabled_runs_no_status_probe(cx: &mut TestAppContext) {
    let fx = install(cx);
    // A store over the temp home: without one the settings stay the
    // defaults.
    let data = kimbo::data::DataPaths::for_home(&fx.home);
    cx.update(|cx| {
        kimbo::settings_apply::install(cx, Some(data));
        kimbo::settings::update(cx, |s| s.prefs.claude_hud_enabled = false);
    });
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    fx.claude_in(pid, "busy");

    tick(&mut vcx);
    tick(&mut vcx);
    let probes = vcx.update(|_, cx| ClaudeMonitor::global(cx).hud_probes());
    assert_eq!(probes, 0, "the HUD probed with the HUD off");
    assert_eq!(segments(&mut vcx, pane), None);
    // The activity tick still runs, every 2 s while Claude runs.
    assert_eq!(activity(&mut vcx, &[pane]), Activity::Busy);
    assert_eq!(fx.table.calls(), 2);

    vcx.update(|_, cx| kimbo::settings::update(cx, |s| s.prefs.claude_hud_enabled = true));
    tick(&mut vcx);
    let probes = vcx.update(|_, cx| ClaudeMonitor::global(cx).hud_probes());
    assert_eq!(probes, 1);
    assert!(segments(&mut vcx, pane).is_some());
    // One table for both ticks.
    assert_eq!(fx.table.calls(), 3);
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn leak(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

/// Where `name` was laid out in the last frame.
fn laid_out(vcx: &mut VisualTestContext, name: String) -> Option<Bounds<Pixels>> {
    draw(vcx);
    vcx.debug_bounds(leak(name))
}

fn strip(vcx: &mut VisualTestContext, pane: PaneId) -> Option<Bounds<Pixels>> {
    laid_out(vcx, format!("hud-{}", pane.0))
}

/// The strip's texts as the window last drew them.
fn drawn(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    pane: PaneId,
) -> Option<Vec<String>> {
    handle
        .update(vcx, |root, _, _| root.hud_shown(pane))
        .unwrap()
}

fn grid(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    pane: PaneId,
) -> (u16, u16) {
    handle
        .update(vcx, |root, _, cx| {
            let tabs = root.tabs();
            let view = (0..tabs.len())
                .find_map(|ix| tabs.panes(ix).view(pane).cloned())
                .unwrap();
            let size = view.read(cx).pane().engine().size();
            size
        })
        .unwrap()
}

/// The index of the segment that copies an email (`email`) or the resume
/// command.
fn copy_index(vcx: &mut VisualTestContext, pane: PaneId, email: bool) -> usize {
    vcx.update(|_, cx| {
        let segs = ClaudeMonitor::global(cx)
            .pane(pane)
            .and_then(|p| p.segments.clone())
            .expect("a strip");
        segs.iter()
            .position(|s| match &s.copy {
                Some(CopyTarget::Email(_)) => email,
                Some(CopyTarget::Resume(_)) => !email,
                None => false,
            })
            .expect("a copyable segment")
    })
}

fn toasts(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<ToastInfo> {
    handle.update(vcx, |root, _, _| root.toasts()).unwrap()
}

/// Claude logged in as a@x, in the first pane of a fresh window.
async fn logged_in(
    cx: &mut TestAppContext,
) -> (
    Fixture,
    WindowHandle<KimboWindow>,
    VisualTestContext,
    PaneId,
    String,
) {
    let fx = install(cx);
    fx.put(".claude.json", r#"{"oauthAccount":{"emailAddress":"a@x"}}"#);
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    let session = fx.claude_in(pid, "idle");
    tick(&mut vcx);
    (fx, handle, vcx, pane, session)
}

#[gpui::test]
async fn strip_shows_the_segments(cx: &mut TestAppContext) {
    let fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    assert_eq!(strip(&mut vcx, pane), None, "a strip before Claude ran");
    fx.claude_in(pid, "idle");

    tick(&mut vcx);
    let bar = strip(&mut vcx, pane).expect("the strip is drawn");
    assert_eq!(bar.size.height, px(24.0));
    let head = laid_out(&mut vcx, format!("pane-head-{}", pane.0)).expect("the head");
    assert_eq!(
        bar.origin.y,
        head.origin.y + head.size.height,
        "under the head"
    );
    let want = segments(&mut vcx, pane).unwrap();
    assert_eq!(drawn(&mut vcx, handle, pane), Some(want.clone()));
    // Each span inside the strip, left to right.
    let mut left = bar.origin.x;
    for (i, text) in want.iter().enumerate() {
        let seg = laid_out(&mut vcx, format!("hud-{}-seg-{i}", pane.0))
            .unwrap_or_else(|| panic!("segment {i} {text:?} was not laid out"));
        assert!(seg.origin.x >= left, "segment {i} {text:?} is out of order");
        assert!(
            bar.contains(&seg.center()),
            "segment {i} is outside the strip"
        );
        left = seg.origin.x;
    }
}

#[gpui::test]
async fn click_email_copies_and_toasts(cx: &mut TestAppContext) {
    let (_fx, handle, mut vcx, pane, _) = logged_in(cx).await;
    let i = copy_index(&mut vcx, pane, true);
    let seg = laid_out(&mut vcx, format!("hud-{}-seg-{i}", pane.0)).expect("the email");
    vcx.simulate_click(seg.center(), Modifiers::none());
    draw(&mut vcx);
    let copied = vcx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("a@x"));
    let shown = toasts(&mut vcx, handle);
    assert!(
        shown.iter().any(|t| t.kind == ToastKind::Success
            && t.message == "Copied email"
            && t.detail.as_deref() == Some("a@x")),
        "{shown:?}"
    );
}

#[gpui::test]
async fn click_session_copies_resume(cx: &mut TestAppContext) {
    let (_fx, handle, mut vcx, pane, session) = logged_in(cx).await;
    let i = copy_index(&mut vcx, pane, false);
    let seg = laid_out(&mut vcx, format!("hud-{}-seg-{i}", pane.0)).expect("the session");
    vcx.simulate_click(seg.center(), Modifiers::none());
    draw(&mut vcx);
    let resume = format!("claude --resume {session}");
    let copied = vcx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some(resume.as_str()));
    let shown = toasts(&mut vcx, handle);
    assert!(
        shown.iter().any(|t| t.kind == ToastKind::Success
            && t.message == "Copied resume command"
            && t.detail.as_deref() == Some(resume.as_str())),
        "{shown:?}"
    );
}

#[gpui::test]
async fn hidden_tab_keeps_its_strip_and_grid(cx: &mut TestAppContext) {
    let fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    fx.claude_in(pid, "idle");
    tick(&mut vcx);
    assert!(strip(&mut vcx, pane).is_some());
    // Past the resize debounce: the grid fits the strip.
    tick(&mut vcx);
    let before = grid(&mut vcx, handle, pane);

    handle
        .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();
    tick(&mut vcx);
    tick(&mut vcx);
    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .unwrap();
    draw(&mut vcx);
    assert!(
        strip(&mut vcx, pane).is_some(),
        "the strip came back at once"
    );
    // Past the resize debounce, before the next HUD tick.
    vcx.executor()
        .advance_clock(kimbo::term_view::RESIZE_DEBOUNCE * 4);
    draw(&mut vcx);
    assert_eq!(grid(&mut vcx, handle, pane), before, "the grid changed");
}

#[gpui::test]
async fn hud_off_removes_every_strip(cx: &mut TestAppContext) {
    let fx = install(cx);
    let data = kimbo::data::DataPaths::for_home(&fx.home);
    cx.update(|cx| {
        kimbo::settings_apply::install(cx, Some(data));
    });
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| {
            root.split(SplitDirection::Right, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    let both = panes(&mut vcx, handle, 0);
    for (_, pid) in &both {
        fx.claude_in(*pid, "idle");
    }
    tick(&mut vcx);
    for (pane, _) in &both {
        assert!(
            strip(&mut vcx, *pane).is_some(),
            "pane {pane:?} has a strip"
        );
    }

    vcx.update(|_, cx| kimbo::settings::update(cx, |s| s.prefs.claude_hud_enabled = false));
    draw(&mut vcx);
    for (pane, _) in &both {
        assert_eq!(strip(&mut vcx, *pane), None, "pane {pane:?} kept its strip");
        assert_eq!(drawn(&mut vcx, handle, *pane), None);
    }
}

#[test]
fn dot_priority_matches_the_table() {
    let a = |activity| PaneActivity {
        activity,
        reason: None,
    };
    assert_eq!(
        tab_dot(&a(Activity::Waiting), Some(Badge::Perm)),
        TabDot::Waiting
    );
    assert_eq!(tab_dot(&a(Activity::Busy), Some(Badge::Stop)), TabDot::Stop);
    assert_eq!(tab_dot(&a(Activity::Busy), Some(Badge::Bell)), TabDot::Busy);
    assert_eq!(tab_dot(&a(Activity::Idle), None), TabDot::Idle);
    assert_eq!(tab_dot(&a(Activity::None), None), TabDot::None);
    assert_eq!(tab_dot(&a(Activity::Idle), Some(Badge::Bell)), TabDot::Bell);
    assert_eq!(tab_dot(&a(Activity::None), Some(Badge::Perm)), TabDot::Perm);
    assert!(Badge::Bell < Badge::Stop && Badge::Stop < Badge::Perm);
}

fn badge(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    ix: usize,
) -> Option<Badge> {
    handle
        .update(vcx, |root, _, _| root.tabs().badge(ix))
        .unwrap()
}

fn dot(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) -> TabDot {
    handle
        .update(vcx, |root, _, cx| root.tabs().dot(ix, cx))
        .unwrap()
}

fn label(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) -> String {
    handle
        .update(vcx, |root, _, _| root.tabs().label(ix))
        .unwrap()
}

#[gpui::test]
async fn badge_keeps_the_highest_and_clears_on_select(cx: &mut TestAppContext) {
    let _fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();
    // Tab 0 is hidden now.
    for b in [Badge::Bell, Badge::Perm, Badge::Stop] {
        handle
            .update(&mut vcx, |root, _, cx| root.set_tab_badge(0, b, cx))
            .unwrap();
    }
    assert_eq!(badge(&mut vcx, handle, 0), Some(Badge::Perm));
    assert_eq!(dot(&mut vcx, handle, 0), TabDot::Perm);
    assert_eq!(badge(&mut vcx, handle, 1), None, "the other tab");
    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .unwrap();
    assert_eq!(badge(&mut vcx, handle, 0), None);
    assert_eq!(dot(&mut vcx, handle, 0), TabDot::None);
}

/// Pane `view` prints `text` as written (the shell's printf).
fn print(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, text: &str) {
    let view = handle
        .update(vcx, |root, _, _| root.tabs().active_view().cloned())
        .unwrap()
        .unwrap();
    let line = format!("printf '{text}'\n");
    let wrote = vcx.update(|_, cx| view.read(cx).pane().write(line.as_bytes()));
    assert!(wrote, "the pane took the input");
}

/// Runs the test clock in small steps until `f` holds (the shell answers
/// on its own thread).
fn wait_for(
    vcx: &mut VisualTestContext,
    what: &str,
    mut f: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !f(vcx) {
        assert!(std::time::Instant::now() < deadline, "never: {what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

#[gpui::test]
async fn spinner_title_labels_and_busies(cx: &mut TestAppContext) {
    let _fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    print(&mut vcx, handle, "\\033]2;⠙ codex\\007");
    wait_for(&mut vcx, "the codex label", |vcx| {
        label(vcx, handle, 0) == "codex"
    });
    assert_eq!(dot(&mut vcx, handle, 0), TabDot::Busy);

    print(&mut vcx, handle, "\\033]2;✳ Claude\\007");
    wait_for(&mut vcx, "the Claude label", |vcx| {
        label(vcx, handle, 0) == "Claude"
    });
    assert_eq!(
        dot(&mut vcx, handle, 0),
        TabDot::None,
        "Claude's glyph is not busy"
    );
}

/// The busy dot redraws the whole window with each step, so it steps on a
/// timer of its own and not with every frame of the display. A second
/// window without a busy tab draws nothing.
#[gpui::test]
async fn busy_dot_redraws_at_most_30_times_a_second(cx: &mut TestAppContext) {
    let _fx = install(cx);
    cx.update(|cx| {
        let mut look = kimbo::look::current(cx).clone();
        look.mascot.enabled = false;
        kimbo::look::install(cx, look);
    });
    let (other, mut other_vcx) = open(cx).await;
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|window, _| window.activate_window());
    print(&mut vcx, handle, "\\033]2;⠙ codex\\007");
    wait_for(&mut vcx, "the busy dot", |vcx| {
        dot(vcx, handle, 0) == TabDot::Busy
    });
    let drawn = |vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>| {
        handle
            .update(vcx, |root, _, cx| {
                root.tabs().view(0).read(cx).frames_drawn()
            })
            .expect("window open")
    };
    let (before, other_before) = (drawn(&mut vcx, handle), drawn(&mut other_vcx, other));
    for _ in 0..120 {
        vcx.executor()
            .advance_clock(std::time::Duration::from_micros(8_333));
        vcx.run_until_parked();
    }
    let steps = drawn(&mut vcx, handle) - before;
    assert!(
        (15..=32).contains(&steps),
        "{steps} redraws in one second of a busy dot"
    );
    assert_eq!(drawn(&mut other_vcx, other) - other_before, 0);
}

#[gpui::test]
async fn waiting_tooltip_cut_at_120(cx: &mut TestAppContext) {
    let fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    let reason: String = (0..200)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    let pid_session = fx.claude_in(pid, "waiting");
    // The fixture's reason, replaced by a long one.
    let dir = fx.home.join(".claude/sessions");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let body = std::fs::read_to_string(&path).unwrap();
        if body.contains(&pid_session) {
            std::fs::write(&path, body.replace("approve Bash", &reason)).unwrap();
        }
    }
    tick(&mut vcx);
    assert_eq!(activity(&mut vcx, &[pane]), Activity::Waiting);
    assert_eq!(dot(&mut vcx, handle, 0), TabDot::Waiting);
    let tip = handle
        .update(&mut vcx, |root, _, cx| root.tabs().dot_tooltip(0, cx))
        .unwrap();
    let want = format!("{} ({})", label(&mut vcx, handle, 0), &reason[..120]);
    assert_eq!(tip.as_deref(), Some(want.as_str()));
}

#[gpui::test]
async fn pane_badge_clears_on_focus(cx: &mut TestAppContext) {
    let _fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| {
            root.split(SplitDirection::Right, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    let both = panes(&mut vcx, handle, 0);
    let (first, second) = (both[0].0, both[1].0);
    // The new pane took the focus; badge the other one.
    handle
        .update(&mut vcx, |root, _, cx| {
            root.set_pane_badge(0, first, Some(Badge::Stop), cx)
        })
        .unwrap();
    let pane_badge = |vcx: &mut VisualTestContext, id: PaneId| {
        handle
            .update(vcx, |root, _, _| root.tabs().panes(0).pane_badge(id))
            .unwrap()
    };
    assert_eq!(pane_badge(&mut vcx, first), Some(Badge::Stop));
    assert!(
        laid_out(&mut vcx, format!("pane-badge-{}", first.0)).is_some(),
        "the head shows the badge dot"
    );
    assert!(laid_out(&mut vcx, format!("pane-badge-{}", second.0)).is_none());

    handle
        .update(&mut vcx, |root, window, cx| {
            root.focus_pane(first, window, cx)
        })
        .unwrap();
    assert_eq!(pane_badge(&mut vcx, first), None);
    assert!(laid_out(&mut vcx, format!("pane-badge-{}", first.0)).is_none());
    assert_eq!(
        pane_badge(&mut vcx, second),
        None,
        "the other pane untouched"
    );
}

// Branches and forks. The fake `claude` answers `agents --json`
// from `$HOME/agents.json`; run any other way (as the new pane's command)
// it writes its argv, one per line, to `$HOME/claude-argv`.

const LINEAGE_CLAUDE: &str = r#"#!/bin/sh
case "$1 $2" in
  "agents --json") cat "$HOME/agents.json" 2>/dev/null || echo '[]'; exit 0 ;;
  "auth status") echo '{"loggedIn":false}'; exit 0 ;;
esac
: > "$HOME/claude-argv.tmp"
for a in "$@"; do printf '%s\n' "$a" >> "$HOME/claude-argv.tmp"; done
mv "$HOME/claude-argv.tmp" "$HOME/claude-argv"
"#;

/// [`install`] with the lineage fake `claude` (also first on the panes'
/// `PATH`), a settings store in the temp home and the watcher started.
fn install_lineage(
    cx: &mut TestAppContext,
    prefs: impl FnOnce(&mut kimbo::settings::model::Settings),
) -> Fixture {
    let fx = install(cx);
    let bin = fx.home.join("bin");
    std::fs::write(bin.join("claude"), LINEAGE_CLAUDE).unwrap();
    let h = fx.home.clone();
    cx.update(|cx| {
        let mut launch = TerminalLaunch::isolated_sh(h.clone());
        launch
            .pane
            .env
            .push(("PATH".into(), format!("{}:/usr/bin:/bin", bin.display())));
        cx.set_global(launch);
        kimbo::settings_apply::install(cx, Some(kimbo::data::DataPaths::for_home(&h)));
        kimbo::settings::update(cx, prefs);
        kimbo::claude::lineage::start(cx);
    });
    fx
}

/// A fake Claude process under shell `shell` running `session`: returns
/// its pid, whose session file [`switch_session`] rewrites.
fn claude_session(fx: &Fixture, shell: u32, session: &str) -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(950_000);
    let pid = NEXT.fetch_add(1, Ordering::SeqCst);
    switch_session(fx, pid, session);
    fx.table
        .rows
        .lock()
        .unwrap()
        .push((pid, shell, "claude".into()));
    pid
}

fn switch_session(fx: &Fixture, pid: u32, session: &str) {
    fx.put(
        &format!(".claude/sessions/{pid}.json"),
        &format!(
            r#"{{"pid":{pid},"sessionId":"{session}","cwd":"/work/proj","startedAt":{},"status":"idle"}}"#,
            now_ms() - 60_000
        ),
    );
}

/// `new`'s transcript, its first line naming `origin` in `forkedFrom`.
fn branched(fx: &Fixture, new: &str, origin: &str) {
    fx.put(
        &format!(".claude/projects/-work-proj/{new}.jsonl"),
        &format!(
            "{}\n",
            serde_json::json!({"type":"user","forkedFrom":{"sessionId":origin}})
        ),
    );
}

fn argv(fx: &Fixture) -> Option<Vec<String>> {
    std::fs::read_to_string(fx.home.join("claude-argv"))
        .ok()
        .map(|s| s.lines().map(String::from).collect())
}

fn focused(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, tab: usize) -> PaneId {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(tab).active())
        .unwrap()
}

const SESSION_A: &str = "6523937f-34ba-4eec-b5f8-00000000000a";
const SESSION_B: &str = "6523937f-34ba-4eec-b5f8-00000000000b";

#[gpui::test]
async fn branch_opens_the_original_in_a_split(cx: &mut TestAppContext) {
    let fx = install_lineage(cx, |_| {});
    let (a, mut avcx) = open(cx).await;
    let (b, mut bvcx) = open(cx).await;
    let (pane, shell) = panes(&mut avcx, a, 0)[0];
    let (b_pane, b_shell) = panes(&mut bvcx, b, 0)[0];
    let pid = claude_session(&fx, shell, SESSION_A);
    // Window B runs a session too, which never changes.
    claude_session(&fx, b_shell, "6523937f-34ba-4eec-b5f8-0000000000bb");
    tick(&mut avcx);
    assert_eq!(panes(&mut avcx, a, 0).len(), 1, "a first sighting split");

    switch_session(&fx, pid, SESSION_B);
    branched(&fx, SESSION_B, SESSION_A);
    tick(&mut avcx);
    let now = panes(&mut avcx, a, 0);
    assert_eq!(now.len(), 2, "the branch opened no split");
    assert_eq!(now[0].0, pane, "the pane keeps the first half");
    assert_eq!(focused(&mut avcx, a, 0), pane, "the focus moved");
    let shown: Vec<_> = toasts(&mut avcx, a)
        .into_iter()
        .map(|t| (t.kind, t.message))
        .collect();
    assert_eq!(
        shown,
        [(
            ToastKind::Info,
            "Branched. Opened the original conversation in a split.".to_string()
        )]
    );
    wait_for(&mut avcx, "the new pane ran claude", |_| {
        argv(&fx).is_some()
    });
    assert_eq!(argv(&fx).unwrap(), ["--resume", SESSION_A]);
    // The split is right of the pane.
    let root_node = a
        .update(&mut avcx, |root, _, _| {
            root.tabs().panes(0).tree().root().clone()
        })
        .unwrap();
    match root_node {
        kimbo::panes::Node::Split(s) => assert_eq!(s.direction, SplitDirection::Right),
        other => panic!("no split: {other:?}"),
    }

    // The other window is untouched.
    assert_eq!(panes(&mut bvcx, b, 0), [(b_pane, b_shell)]);
    assert!(toasts(&mut bvcx, b).is_empty());

    // Acted on once.
    tick(&mut avcx);
    tick(&mut avcx);
    assert_eq!(panes(&mut avcx, a, 0).len(), 2);
}

/// A branch's split that lands after the user moved to another tab (the
/// lineage job ended late) still opens in the pane's tab, but drawn
/// hidden, as every pane of a tab in the back; it shows when the tab
/// comes back. The tab in front is untouched.
#[gpui::test]
async fn a_late_split_into_a_tab_in_the_back_is_hidden(cx: &mut TestAppContext) {
    let _fx = install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (pane, _) = panes(&mut vcx, handle, 0)[0];
    handle
        .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();
    let (front, _) = panes(&mut vcx, handle, 1)[0];
    let opened = handle
        .update(&mut vcx, |root, window, cx| {
            root.open_lineage(
                pane,
                vec!["/bin/cat".into()],
                kimbo::settings::model::SplitTarget::Vertical,
                window,
                cx,
            )
        })
        .unwrap();
    assert!(opened, "the split opens");
    vcx.run_until_parked();
    let back = panes(&mut vcx, handle, 0);
    assert_eq!(back.len(), 2);
    let visible = |vcx: &mut VisualTestContext, tab: usize, id: PaneId| {
        handle
            .update(vcx, |root, _, cx| {
                root.tabs()
                    .panes(tab)
                    .view(id)
                    .unwrap()
                    .read(cx)
                    .is_visible()
            })
            .unwrap()
    };
    let new = back[1].0;
    assert!(
        !visible(&mut vcx, 0, new),
        "the new pane of a tab in the back is drawn"
    );
    assert!(!visible(&mut vcx, 0, pane));
    assert!(visible(&mut vcx, 1, front), "the tab in front was touched");
    assert_eq!(
        handle
            .update(&mut vcx, |root, _, _| root.tabs().active())
            .unwrap(),
        1
    );
    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(visible(&mut vcx, 0, new), "back in front, the split shows");
}

/// The branch watcher forgets a pane that closes with its tab or its
/// window, even with no Claude session left in view (no tick batch runs
/// then); a second window's pane is kept.
#[gpui::test]
async fn lineage_forgets_panes_of_closed_tabs_and_windows(cx: &mut TestAppContext) {
    let fx = install_lineage(cx, |_| {});
    let (a, mut avcx) = open(cx).await;
    let (b, mut bvcx) = open(cx).await;
    let (a_pane, a_shell) = panes(&mut avcx, a, 0)[0];
    let (b_pane, b_shell) = panes(&mut bvcx, b, 0)[0];
    claude_session(&fx, a_shell, SESSION_A);
    claude_session(&fx, b_shell, "6523937f-34ba-4eec-b5f8-0000000000bb");
    tick(&mut avcx);
    let watcher = |vcx: &mut VisualTestContext, pane: PaneId| {
        vcx.update(|_, cx| kimbo::claude::lineage::pending_forgets(cx, pane))
    };
    assert_eq!(watcher(&mut avcx, a_pane), (0, true));
    assert_eq!(watcher(&mut avcx, b_pane), (0, true));

    // A's tab closes behind a new one; B's session ends, so no tick batch
    // runs from here on.
    a.update(&mut avcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    avcx.run_until_parked();
    fx.table.rows.lock().unwrap().clear();
    a.update(&mut avcx, |root, window, cx| root.close_tab(0, window, cx))
        .unwrap();
    avcx.run_until_parked();
    tick(&mut avcx);
    assert_eq!(
        watcher(&mut avcx, a_pane),
        (0, false),
        "the closed tab's pane"
    );
    assert_eq!(
        watcher(&mut bvcx, b_pane),
        (0, true),
        "the other window's pane"
    );

    // B's window closes.
    b.update(&mut bvcx, |_, window, _| window.remove_window())
        .unwrap();
    avcx.run_until_parked();
    assert_eq!(
        watcher(&mut avcx, b_pane),
        (0, false),
        "the closed window's pane"
    );
}

#[gpui::test]
async fn fork_target_tab(cx: &mut TestAppContext) {
    let fx = install_lineage(cx, |s| {
        s.prefs.claude_split_target = kimbo::settings::model::SplitTarget::Tab
    });
    let (a, mut avcx) = open(cx).await;
    let (_, shell) = panes(&mut avcx, a, 0)[0];
    fx.put(
        "agents.json",
        r#"[{"sessionId":"old-bg","kind":"background","cwd":"/work/proj","name":null,"state":"running"}]"#,
    );
    claude_session(&fx, shell, SESSION_A);
    tick(&mut avcx);
    fx.put(
        "agents.json",
        r#"[{"sessionId":"old-bg","kind":"background","cwd":"/work/proj","name":null,"state":"running"},
            {"sessionId":"elsewhere","kind":"background","cwd":"/other","name":null,"state":"running"},
            {"sessionId":"new-bg","kind":"background","cwd":"/work/proj","name":null,"state":"running"}]"#,
    );
    // As `/fork` does, the new background session's job file lands; the
    // watcher lists again only when Claude's sessions or jobs changed.
    fx.put(
        ".claude/jobs/newbg000/state.json",
        r#"{"sessionId":"new-bg","state":"running"}"#,
    );
    // The listing is asked again once AGENTS_MIN_INTERVAL passed.
    for _ in 0..4 {
        tick(&mut avcx);
    }
    let (count, front) = a
        .update(&mut avcx, |root, _, _| {
            (root.tabs().len(), root.tabs().active())
        })
        .unwrap();
    assert_eq!(count, 2, "the fork opened no tab");
    assert_eq!(front, 1, "the new tab is in front");
    assert_eq!(panes(&mut avcx, a, 0).len(), 1, "the first tab split");
    let shown: Vec<_> = toasts(&mut avcx, a)
        .into_iter()
        .map(|t| t.message)
        .collect();
    assert_eq!(
        shown,
        ["Forked. Opened the background session in a new tab."]
    );
    wait_for(&mut avcx, "the new tab ran claude", |_| argv(&fx).is_some());
    assert_eq!(argv(&fx).unwrap(), ["agents"]);
    for _ in 0..4 {
        tick(&mut avcx);
    }
    let count = a.update(&mut avcx, |root, _, _| root.tabs().len()).unwrap();
    assert_eq!(count, 2, "the fork opened twice");
}

#[gpui::test]
async fn pref_off_never_splits(cx: &mut TestAppContext) {
    let fx = install_lineage(cx, |s| s.prefs.claude_auto_split_branches = false);
    let (a, mut avcx) = open(cx).await;
    let (_, shell) = panes(&mut avcx, a, 0)[0];
    let pid = claude_session(&fx, shell, SESSION_A);
    tick(&mut avcx);
    switch_session(&fx, pid, SESSION_B);
    branched(&fx, SESSION_B, SESSION_A);
    tick(&mut avcx);
    tick(&mut avcx);
    assert_eq!(panes(&mut avcx, a, 0).len(), 1);
    assert!(toasts(&mut avcx, a).is_empty());
    // Turned on later, the branch seen while off is not a fresh one.
    avcx.update(|_, cx| kimbo::settings::update(cx, |s| s.prefs.claude_auto_split_branches = true));
    tick(&mut avcx);
    tick(&mut avcx);
    assert_eq!(panes(&mut avcx, a, 0).len(), 1);
    assert_eq!(argv(&fx), None);
}

#[gpui::test]
async fn hostile_session_ids_are_quoted(cx: &mut TestAppContext) {
    let fx = install_lineage(cx, |_| {});
    let (a, mut avcx) = open(cx).await;
    let (pane, shell) = panes(&mut avcx, a, 0)[0];
    let hostile = "x'; touch pwned #";
    // A transcript naming a hostile origin is not a branch.
    let pid = claude_session(&fx, shell, SESSION_A);
    tick(&mut avcx);
    switch_session(&fx, pid, SESSION_B);
    branched(&fx, SESSION_B, hostile);
    for _ in 0..5 {
        tick(&mut avcx);
    }
    assert_eq!(panes(&mut avcx, a, 0).len(), 1);
    // A command holding it reaches the program as one literal argument.
    let opened = a
        .update(&mut avcx, |root, window, cx| {
            root.open_lineage(
                pane,
                vec!["claude".into(), "--resume".into(), hostile.into()],
                kimbo::settings::model::SplitTarget::Horizontal,
                window,
                cx,
            )
        })
        .unwrap();
    assert!(opened);
    wait_for(&mut avcx, "the new pane ran claude", |_| {
        argv(&fx).is_some()
    });
    assert_eq!(argv(&fx).unwrap(), ["--resume", hostile]);
    assert!(!fx.home.join("pwned").exists(), "the id ran as shell code");
    assert_eq!(focused(&mut avcx, a, 0), pane);
}
