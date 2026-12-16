//! Claude's hook events on the gpui test platform: which badge, toast and
//! system notification an event paints, where a click goes, and that an
//! unknown or closed session paints nothing in any window.
//!
//! Every pane runs a real `/bin/sh` with a temporary `HOME`. Which pane
//! runs which Claude session comes from a fixture process table
//! (`ClaudeMonitor::set_table_source`) and a session file in that temp
//! home, never the user's `~/.claude`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    Modifiers, SystemNotificationResponse, TestAppContext, VisualTestContext, WindowHandle,
};
use kimbo_next::claude::monitor::{ClaudeMonitor, HUD_POLL};
use kimbo_next::claude::notify::{
    alert_sounds, deliver, NotifyEvent, NotifyKind, SYSTEM_ALERT_GAP,
};
use kimbo_next::claude::probe::ProcessTable;
use kimbo_next::claude::{ClaudeEnv, ClaudeHome};
use kimbo_next::panes::{PaneId, SplitDirection};
use kimbo_next::settings::{self, model::Tri};
use kimbo_next::tabs::Badge;
use kimbo_next::toast::{ToastAccent, ToastInfo};
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch};

const PERM: &str = "Claude needs your permission to use Bash";

struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    home: PathBuf,
    rows: Arc<Mutex<Vec<(u32, u32, String)>>>,
}

impl Fixture {
    /// Claude in the pane whose shell pid is `shell`; returns its session.
    fn claude_in(&self, shell: u32) -> String {
        static NEXT: AtomicU32 = AtomicU32::new(800_000);
        let pid = NEXT.fetch_add(1, Ordering::SeqCst);
        let session = format!("6523937f-34ba-4eec-b5f8-{pid:012}");
        let dir = self.home.join(".claude/sessions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{pid}.json")),
            format!(
                r#"{{"pid":{pid},"sessionId":"{session}","cwd":"/work/proj","startedAt":{},"status":"idle"}}"#,
                now_ms() - 60_000
            ),
        )
        .unwrap();
        self.rows
            .lock()
            .unwrap()
            .push((pid, shell, "claude".into()));
        session
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// The app with a temp home, the monitor on a fixture table, and the
/// notification settings on (sound as `sound`).
fn install(cx: &mut TestAppContext, sound: bool) -> Fixture {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static N: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-notify-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("bin")).unwrap();
    let rows: Arc<Mutex<Vec<(u32, u32, String)>>> = Arc::default();
    let source = rows.clone();
    let h = home.clone();
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(TempHome(h.clone()));
        cx.set_global(TerminalLaunch::isolated_sh(h.clone()));
        kimbo_next::claude::install(
            cx,
            ClaudeEnv {
                home: Some(ClaudeHome::new(&h)),
                path: h.join("bin").into_os_string(),
                shell: "/bin/sh".into(),
            },
        );
        ClaudeMonitor::start(cx);
        ClaudeMonitor::set_table_source(
            cx,
            Box::new(move || Some(ProcessTable(source.lock().unwrap().clone()))),
        );
        // A store over the temp home: without one the settings stay the
        // defaults.
        settings::store::install(cx, Some(kimbo_next::data::DataPaths::from_home(&h)));
        settings::update(cx, |s| {
            s.prefs.notify_on_stop = Tri::On;
            s.prefs.notify_on_permission = Tri::On;
            s.prefs.notify_sound_enabled = sound;
        });
    });
    Fixture { home, rows }
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    (handle, vcx)
}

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

fn tick(vcx: &mut VisualTestContext) {
    vcx.executor().advance_clock(HUD_POLL);
    vcx.run_until_parked();
}

fn event(session: &str, kind: NotifyKind, ts: u64) -> NotifyEvent {
    NotifyEvent {
        session_id: session.into(),
        kind,
        ts,
        message: match kind {
            NotifyKind::Notification => Some(PERM.into()),
            NotifyKind::Stop => None,
        },
    }
}

fn send(vcx: &mut VisualTestContext, ev: NotifyEvent) {
    // As the socket drain does: outside any window update.
    vcx.cx.update(|cx| deliver(cx, ev));
    vcx.run_until_parked();
}

fn toasts(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<ToastInfo> {
    handle.update(vcx, |root, _, _| root.toasts()).unwrap()
}

fn tab_badges(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<Option<Badge>> {
    handle
        .update(vcx, |root, _, _| {
            let tabs = root.tabs();
            (0..tabs.len()).map(|ix| tabs.badge(ix)).collect()
        })
        .unwrap()
}

/// Every pane badge of every tab of `handle`.
fn pane_badges(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<(PaneId, Option<Badge>)> {
    handle
        .update(vcx, |root, _, _| {
            let tabs = root.tabs();
            (0..tabs.len())
                .flat_map(|ix| {
                    let g = tabs.panes(ix);
                    g.ids().into_iter().map(move |id| (id, g.pane_badge(id)))
                })
                .collect()
        })
        .unwrap()
}

fn label(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) -> String {
    handle
        .update(vcx, |root, _, _| root.tabs().label(ix))
        .unwrap()
}

/// (tab in front, focused pane of it).
fn front(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> (usize, PaneId) {
    handle
        .update(vcx, |root, _, _| {
            let tabs = root.tabs();
            (tabs.active(), tabs.panes(tabs.active()).active())
        })
        .unwrap()
}

/// A window whose tab 0 (hidden behind tab 1) runs Claude in pane P.
async fn hidden_session(
    cx: &mut TestAppContext,
    sound: bool,
) -> (
    Fixture,
    WindowHandle<KimboWindow>,
    VisualTestContext,
    PaneId,
    String,
) {
    hidden_session_in(cx, sound, None).await
}

/// [`hidden_session`], the first pane's shell started in `<home>/<cwd>`
/// when `cwd` is given.
async fn hidden_session_in(
    cx: &mut TestAppContext,
    sound: bool,
    cwd: Option<&str>,
) -> (
    Fixture,
    WindowHandle<KimboWindow>,
    VisualTestContext,
    PaneId,
    String,
) {
    let fx = install(cx, sound);
    if let Some(cwd) = cwd {
        let dir = fx.home.join(cwd);
        std::fs::create_dir_all(&dir).unwrap();
        cx.update(|cx| {
            let mut launch = cx.global::<TerminalLaunch>().clone();
            launch.pane.cwd = Some(dir);
            cx.set_global(launch);
        });
    }
    let (handle, mut vcx) = open(cx).await;
    let (pane, pid) = panes(&mut vcx, handle, 0)[0];
    handle
        .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();
    let session = fx.claude_in(pid);
    tick(&mut vcx);
    assert_eq!(
        vcx.update(|_, cx| ClaudeMonitor::global(cx).pane_for_session(&session)),
        Some(pane),
        "the monitor maps the session"
    );
    (fx, handle, vcx, pane, session)
}

#[gpui::test]
async fn stop_in_hidden_tab_badges_and_toasts(cx: &mut TestAppContext) {
    let (_fx, a, mut vcx, _pane, session) = hidden_session(cx, false).await;
    // A second window, untouched.
    let (b, mut bvcx) = open(cx).await;
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();

    send(&mut vcx, event(&session, NotifyKind::Stop, 1000));
    assert_eq!(tab_badges(&mut vcx, a), vec![Some(Badge::Stop), None]);
    let tab = label(&mut vcx, a, 0);
    let shown = toasts(&mut vcx, a);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].message, format!("Claude finished in {tab}"));
    assert_eq!(shown[0].detail, None);
    assert_eq!(shown[0].accent, Some(ToastAccent::Stop));
    let durations = a
        .update(&mut vcx, |root, _, _| root.toast_durations())
        .unwrap();
    assert_eq!(durations, vec![Some(Duration::from_secs(15))]);
    assert!(
        cx.shown_system_notifications().is_empty(),
        "the window is active: no system notification"
    );
    assert!(toasts(&mut bvcx, b).is_empty(), "window B got a toast");
    assert!(tab_badges(&mut bvcx, b).iter().all(Option::is_none));
}

#[gpui::test]
async fn permission_in_front_tab_badges_the_pane(cx: &mut TestAppContext) {
    let fx = install(cx, false);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| {
            root.split(SplitDirection::Right, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    let both = panes(&mut vcx, handle, 0);
    let (p, pid) = both[0];
    let other = both[1].0;
    assert_eq!(
        front(&mut vcx, handle).1,
        other,
        "the new pane has the focus"
    );
    let session = fx.claude_in(pid);
    tick(&mut vcx);

    send(&mut vcx, event(&session, NotifyKind::Notification, 1000));
    assert_eq!(tab_badges(&mut vcx, handle), vec![None], "no tab badge");
    let badges = pane_badges(&mut vcx, handle);
    assert!(badges.contains(&(p, Some(Badge::Perm))), "{badges:?}");
    assert!(badges.contains(&(other, None)), "{badges:?}");
    let tab = label(&mut vcx, handle, 0);
    let shown = toasts(&mut vcx, handle);
    assert_eq!(
        shown[0].message,
        format!("Claude needs permission in {tab}")
    );
    assert_eq!(shown[0].detail.as_deref(), Some(PERM));
    assert_eq!(shown[0].accent, Some(ToastAccent::Perm));
}

#[gpui::test]
async fn unfocused_window_gets_a_system_notification(cx: &mut TestAppContext) {
    // A known folder for the pane and a known tab name: the body is a
    // literal.
    let (_fx, handle, mut vcx, pane, session) =
        hidden_session_in(cx, false, Some("pinned-proj")).await;
    handle
        .update(&mut vcx, |root, _, cx| {
            root.set_tab_names(0, Some("Agent".into()), None, cx)
        })
        .unwrap();
    vcx.deactivate_window();
    send(&mut vcx, event(&session, NotifyKind::Notification, 1000));
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].title.as_ref(), "Claude needs permission");
    assert_eq!(shown[0].body.as_ref(), "Agent · pinned-proj");
    assert_eq!(shown[0].tag.as_ref(), format!("claude-{}-1000", pane.0));
    assert!(shown[0].actions.is_empty());
}

#[gpui::test]
async fn notification_click_focuses_the_pane(cx: &mut TestAppContext) {
    let (_fx, handle, mut vcx, pane, session) = hidden_session(cx, false).await;
    vcx.deactivate_window();
    send(&mut vcx, event(&session, NotifyKind::Stop, 1000));
    let tag = cx.shown_system_notifications()[0].tag.clone();
    assert_eq!(front(&mut vcx, handle).0, 1);
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag,
        action_id: None,
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| cx.active_window()),
        Some(handle.into()),
        "the window came forward"
    );
    assert_eq!(front(&mut vcx, handle), (0, pane), "tab and pane in front");

    // After the 30 s, a click changes nothing.
    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(1, window, cx)
        })
        .unwrap();
    vcx.deactivate_window();
    // Past the per-pane gap, so this one gets its own notification.
    vcx.executor()
        .advance_clock(SYSTEM_ALERT_GAP + Duration::from_secs(1));
    send(&mut vcx, event(&session, NotifyKind::Stop, 5000));
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 2, "{shown:?}");
    let tag = shown.last().unwrap().tag.clone();
    vcx.executor().advance_clock(Duration::from_secs(31));
    vcx.run_until_parked();
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag,
        action_id: None,
    });
    vcx.run_until_parked();
    assert_eq!(
        front(&mut vcx, handle).0,
        1,
        "a late click focused the pane"
    );
    assert_eq!(vcx.update(|_, cx| cx.active_window()), None);
}

#[gpui::test]
async fn toast_click_focuses_the_pane(cx: &mut TestAppContext) {
    let (_fx, handle, mut vcx, pane, session) = hidden_session(cx, false).await;
    send(&mut vcx, event(&session, NotifyKind::Stop, 1000));
    let id = toasts(&mut vcx, handle)[0].id;
    // The toast slides in over 200 ms.
    vcx.executor().advance_clock(Duration::from_millis(300));
    vcx.run_until_parked();
    let name: &'static str = Box::leak(format!("toast-{}", id.0).into_boxed_str());
    let bounds = vcx.debug_bounds(name).expect("the toast is drawn");
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(front(&mut vcx, handle), (0, pane));
}

#[gpui::test]
async fn unknown_and_recycled_sessions_are_dropped(cx: &mut TestAppContext) {
    let fx = install(cx, false);
    let (a, mut avcx) = open(cx).await;
    let (b, mut bvcx) = open(cx).await;
    a.update(&mut avcx, |root, window, cx| {
        root.split(SplitDirection::Right, window, cx)
    })
    .unwrap();
    avcx.run_until_parked();
    let both = panes(&mut avcx, a, 0);
    let (p, pid) = both[0];
    let session = fx.claude_in(pid);
    // B runs Claude too, a session of its own.
    let (_, b_pid) = panes(&mut bvcx, b, 0)[0];
    let b_session = fx.claude_in(b_pid);
    tick(&mut avcx);

    send(
        &mut avcx,
        event("6523937f-0000-0000-0000-000000000000", NotifyKind::Stop, 1),
    );
    assert!(
        toasts(&mut avcx, a).is_empty(),
        "unknown session toasted in A"
    );
    assert!(
        toasts(&mut bvcx, b).is_empty(),
        "unknown session toasted in B"
    );
    // A live session paints, in its own window only.
    send(&mut avcx, event(&b_session, NotifyKind::Stop, 1));
    assert_eq!(toasts(&mut bvcx, b).len(), 1, "B's own session");
    assert!(toasts(&mut avcx, a).is_empty(), "B's session toasted in A");

    a.update(&mut avcx, |root, window, cx| {
        root.close_pane(0, p, window, cx)
    })
    .unwrap();
    avcx.run_until_parked();
    for kind in [NotifyKind::Stop, NotifyKind::Notification] {
        send(&mut avcx, event(&session, kind, 10_000));
    }
    assert_eq!(toasts(&mut bvcx, b).len(), 1, "B got another toast");
    assert!(toasts(&mut avcx, a).is_empty(), "A got a toast");
    for (who, h, vcx) in [("A", a, &mut avcx), ("B", b, &mut bvcx)] {
        assert!(
            tab_badges(vcx, h).iter().all(Option::is_none),
            "{who} got a tab badge"
        );
        assert!(
            pane_badges(vcx, h).iter().all(|(_, b)| b.is_none()),
            "{who} got a pane badge"
        );
    }
    assert!(cx.shown_system_notifications().is_empty());
}

#[gpui::test]
async fn sound_only_when_unfocused_and_enabled(cx: &mut TestAppContext) {
    let (_fx, _handle, mut vcx, _pane, session) = hidden_session(cx, true).await;
    send(&mut vcx, event(&session, NotifyKind::Stop, 1000));
    assert_eq!(vcx.update(|_, cx| alert_sounds(cx)), 0, "window active");
    vcx.deactivate_window();
    send(&mut vcx, event(&session, NotifyKind::Stop, 2000));
    assert_eq!(vcx.update(|_, cx| alert_sounds(cx)), 1);
    vcx.update(|_, cx| settings::update(cx, |s| s.prefs.notify_sound_enabled = false));
    // Past the per-pane gap, so only the setting can keep it quiet.
    vcx.executor()
        .advance_clock(SYSTEM_ALERT_GAP + Duration::from_secs(1));
    send(&mut vcx, event(&session, NotifyKind::Stop, 9000));
    assert_eq!(vcx.update(|_, cx| alert_sounds(cx)), 1, "sound off");
}

#[gpui::test]
async fn system_alerts_are_spaced_per_pane_and_kind(cx: &mut TestAppContext) {
    let (_fx, handle, mut vcx, _pane, session) = hidden_session(cx, true).await;
    vcx.deactivate_window();
    send(&mut vcx, event(&session, NotifyKind::Stop, 1000));
    send(&mut vcx, event(&session, NotifyKind::Stop, 3000));
    send(&mut vcx, event(&session, NotifyKind::Stop, 5000));
    assert_eq!(
        toasts(&mut vcx, handle).len(),
        3,
        "every event still toasts"
    );
    assert_eq!(
        cx.shown_system_notifications().len(),
        1,
        "one within the gap"
    );
    assert_eq!(
        vcx.update(|_, cx| alert_sounds(cx)),
        1,
        "one sound within the gap"
    );
    // Another kind has its own gap.
    send(&mut vcx, event(&session, NotifyKind::Notification, 6000));
    assert_eq!(cx.shown_system_notifications().len(), 2);
    assert_eq!(vcx.update(|_, cx| alert_sounds(cx)), 2);
    // Once the gap is over, the next one alerts again.
    vcx.executor()
        .advance_clock(SYSTEM_ALERT_GAP + Duration::from_secs(1));
    send(&mut vcx, event(&session, NotifyKind::Stop, 20_000));
    assert_eq!(cx.shown_system_notifications().len(), 3);
    assert_eq!(vcx.update(|_, cx| alert_sounds(cx)), 3);
}
