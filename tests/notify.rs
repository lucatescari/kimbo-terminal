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
use kimbo::claude::monitor::{ClaudeMonitor, HUD_POLL};
use kimbo::claude::notify::{alert_sounds, deliver, NotifyEvent, NotifyKind, SYSTEM_ALERT_GAP};
use kimbo::claude::probe::ProcessTable;
use kimbo::claude::{ClaudeEnv, ClaudeHome};
use kimbo::panes::{PaneId, SplitDirection};
use kimbo::settings::{self, model::Tri};
use kimbo::tabs::Badge;
use kimbo::toast::{ToastInfo, ToastKind};
use kimbo::{open_main_window, KimboWindow, TerminalLaunch};

const PERM: &str = "Claude needs your permission to use Bash";

struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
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
        "kimbo-test-notify-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::remove_dir_all(&home).ok();
    std::fs::create_dir_all(home.join("bin")).unwrap();
    let rows: Arc<Mutex<Vec<(u32, u32, String)>>> = Arc::default();
    let source = rows.clone();
    let h = home.clone();
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TempHome(h.clone()));
        cx.set_global(TerminalLaunch::isolated_sh(h.clone()));
        kimbo::claude::install(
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
        kimbo::settings_apply::install(cx, Some(kimbo::data::DataPaths::for_home(&h)));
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
        about: None,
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
    assert_eq!(shown[0].kind, ToastKind::Finished);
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
    assert_eq!(shown[0].kind, ToastKind::NeedsPermission);
}

/// The pane the user looks at needs no message; the same pane does once the
/// focus is elsewhere.
#[gpui::test]
async fn the_watched_pane_gets_no_message(cx: &mut TestAppContext) {
    let fx = install(cx, true);
    let (handle, mut vcx) = open(cx).await;
    let (_, pid) = panes(&mut vcx, handle, 0)[0];
    let session = fx.claude_in(pid);
    tick(&mut vcx);
    send(&mut vcx, event(&session, NotifyKind::Notification, 1000));
    send(&mut vcx, event(&session, NotifyKind::Stop, 5000));
    assert!(toasts(&mut vcx, handle).is_empty());

    handle
        .update(&mut vcx, |root, window, cx| {
            root.split(SplitDirection::Right, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    send(&mut vcx, event(&session, NotifyKind::Stop, 9000));
    assert_eq!(toasts(&mut vcx, handle).len(), 1);
}

/// Claude's own type decides, not the words of the message.
#[gpui::test]
async fn the_type_of_a_notification_decides(cx: &mut TestAppContext) {
    let (_fx, handle, mut vcx, _, session) =
        hidden_session_in(cx, false, Some("pinned-proj")).await;
    let typed = |about: &str, ts| NotifyEvent {
        about: Some(about.into()),
        ..event(&session, NotifyKind::Notification, ts)
    };
    send(&mut vcx, typed("idle_prompt", 1000));
    assert!(toasts(&mut vcx, handle).is_empty(), "PERM says permission");
    send(&mut vcx, typed("elicitation_dialog", 2000));
    let tab = label(&mut vcx, handle, 0);
    let shown = toasts(&mut vcx, handle);
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0].message,
        format!("Claude is waiting for you in {tab}")
    );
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
    // B runs Claude too, a session of its own, in the pane without the focus.
    b.update(&mut bvcx, |root, window, cx| {
        root.split(SplitDirection::Right, window, cx)
    })
    .unwrap();
    bvcx.run_until_parked();
    let (b_pane, b_pid) = panes(&mut bvcx, b, 0)[0];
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
    assert!(pane_badges(&mut bvcx, b).contains(&(b_pane, Some(Badge::Stop))));
    b.update(&mut bvcx, |root, window, cx| {
        root.focus_pane(b_pane, window, cx)
    })
    .unwrap();
    bvcx.run_until_parked();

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

/// Types `command` into pane `pane` of tab `tab` and waits until it ran: it
/// then names its tab `mark`.
fn run_in(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    (tab, pane): (usize, PaneId),
    command: &str,
    mark: &str,
) {
    let line = format!("{command}; printf '\\033]0;{mark}\\007'\n");
    handle
        .update(vcx, |root, _, cx| {
            let view = root.tabs().panes(tab).view(pane).unwrap().clone();
            view.update(cx, |view, cx| view.send_input(line.as_bytes(), cx))
        })
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while label(vcx, handle, tab) != mark {
        assert!(std::time::Instant::now() < deadline, "{command} never ran");
        std::thread::sleep(Duration::from_millis(10));
        vcx.run_until_parked();
    }
}

fn notify777(title: &str, body: &str) -> String {
    format!("printf '\\033]777;notify;{title};{body}\\007'")
}

/// A program in a hidden tab sends notifications: a badge and a toast in
/// its own window only, the text cleaned, at most one a second and the same
/// one not again at once.
#[gpui::test]
async fn program_notification_from_a_hidden_tab(cx: &mut TestAppContext) {
    let _fx = install(cx, false);
    let (b, mut bvcx) = open(cx).await;
    let (a, mut vcx) = open(cx).await;
    let pane = panes(&mut vcx, a, 0)[0].0;
    a.update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();

    // U+202E, which would show the rest right to left.
    let sent = notify777("Build", "all \\342\\200\\256done");
    let tab = label(&mut vcx, a, 0);
    run_in(&mut vcx, a, (0, pane), &sent, "one");
    let shown = toasts(&mut vcx, a);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].message, "Build");
    assert_eq!(
        shown[0].detail,
        Some(format!("From a program in tab {tab}: all done"))
    );
    assert_eq!(shown[0].kind, ToastKind::Info);
    assert_eq!(tab_badges(&mut vcx, a), vec![Some(Badge::Bell), None]);
    assert!(cx.shown_system_notifications().is_empty(), "active window");
    assert!(toasts(&mut bvcx, b).is_empty(), "window B got a toast");
    assert_eq!(tab_badges(&mut bvcx, b), vec![None]);

    run_in(&mut vcx, a, (0, pane), &notify777("Build", "again"), "two");
    assert_eq!(toasts(&mut vcx, a).len(), 1, "within the same second");
    vcx.executor().advance_clock(Duration::from_secs(2));
    run_in(&mut vcx, a, (0, pane), &sent, "three");
    assert_eq!(toasts(&mut vcx, a).len(), 1, "the same text again");
    run_in(&mut vcx, a, (0, pane), &notify777("Build", "again"), "four");
    assert_eq!(toasts(&mut vcx, a).len(), 2, "another text");
}

/// With the window not in front the system shows it, headed by where it
/// comes from when the program gave no title, and a click brings the pane forward.
/// With the setting off nothing shows.
#[gpui::test]
async fn program_notification_reaches_the_system(cx: &mut TestAppContext) {
    let fx = install(cx, false);
    let (handle, mut vcx) = open(cx).await;
    let pane = panes(&mut vcx, handle, 0)[0].0;
    handle
        .update(&mut vcx, |root, window, cx| {
            root.set_tab_names(0, None, Some("Build tab".into()), cx);
            root.new_tab(window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    vcx.deactivate_window();
    let send_osc = |vcx: &mut VisualTestContext, osc: &str, text: &str| {
        let line = format!("printf '\\033]{osc}\\007'; : > \"$HOME/{text}\"\n");
        handle
            .update(vcx, |root, _, cx| {
                let view = root.tabs().panes(0).view(pane).unwrap().clone();
                view.update(cx, |view, cx| view.send_input(line.as_bytes(), cx))
            })
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !fx.home.join(text).exists() {
            assert!(std::time::Instant::now() < deadline, "{text} never ran");
            std::thread::sleep(Duration::from_millis(10));
        }
        // The file came after the text; give the reader a moment too.
        std::thread::sleep(Duration::from_millis(200));
        vcx.run_until_parked();
    };
    let send = |vcx: &mut VisualTestContext, text: &str| send_osc(vcx, &format!("9;{text}"), text);
    send(&mut vcx, "Done");
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].title.as_ref(), "From a program in tab Build tab");
    assert_eq!(shown[0].body.as_ref(), "Done");
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag: shown[0].tag.clone(),
        action_id: None,
    });
    vcx.run_until_parked();
    assert_eq!(front(&mut vcx, handle), (0, pane), "the pane came forward");
    assert_eq!(vcx.update(|_, cx| cx.active_window()), Some(handle.into()));

    // A program that calls itself Kimbo is still a program in that tab.
    vcx.deactivate_window();
    vcx.executor().advance_clock(Duration::from_secs(6));
    send_osc(&mut vcx, "777;notify;Kimbo;Update-failed", "Failed");
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_eq!(shown[1].title.as_ref(), "Kimbo");
    assert_eq!(
        shown[1].body.as_ref(),
        "From a program in tab Build tab: Update-failed"
    );

    vcx.executor().advance_clock(Duration::from_secs(6));
    vcx.update(|_, cx| settings::update(cx, |s| s.prefs.notify_programs = false));
    send(&mut vcx, "Off");
    assert_eq!(cx.shown_system_notifications().len(), 2, "setting off");
}

/// The pane the user is looking at shows nothing: they see the program.
#[gpui::test]
async fn program_notification_from_the_watched_pane_is_quiet(cx: &mut TestAppContext) {
    let _fx = install(cx, false);
    let (handle, mut vcx) = open(cx).await;
    let pane = panes(&mut vcx, handle, 0)[0].0;
    run_in(
        &mut vcx,
        handle,
        (0, pane),
        &notify777("Build", "done"),
        "ran",
    );
    assert!(toasts(&mut vcx, handle).is_empty());
    assert_eq!(tab_badges(&mut vcx, handle), vec![None]);
    assert!(cx.shown_system_notifications().is_empty());
}

/// OSC 52 with the base64 of a text.
fn osc52(base64: &str) -> String {
    format!("printf '\\033]52;c;{base64}\\007'")
}

fn clipboard(vcx: &mut VisualTestContext) -> Option<String> {
    vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
}

/// A copy from a pane out of sight says so, in its own window, at most once
/// in a while; the copies all arrive. One from the pane in front is quiet.
#[gpui::test]
async fn a_copy_from_a_hidden_tab_is_announced(cx: &mut TestAppContext) {
    let _fx = install(cx, false);
    let (b, mut bvcx) = open(cx).await;
    let (a, mut vcx) = open(cx).await;
    let pane = panes(&mut vcx, a, 0)[0].0;
    // "one" in base64.
    run_in(&mut vcx, a, (0, pane), &osc52("b25l"), "build");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("one"));
    assert!(toasts(&mut vcx, a).is_empty(), "the user is looking at it");

    a.update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();
    // "two" and "three" in base64.
    run_in(&mut vcx, a, (0, pane), &osc52("dHdv"), "ran");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("two"));
    let shown = toasts(&mut vcx, a);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].kind, ToastKind::Info);
    assert_eq!(shown[0].message, "A program copied to the clipboard");
    assert_eq!(shown[0].detail.as_deref(), Some("In tab build"));
    assert!(toasts(&mut bvcx, b).is_empty(), "window B got a toast");
    assert_eq!(tab_badges(&mut vcx, a), vec![None, None]);

    let last = shown[0].id.0;
    vcx.executor().advance_clock(Duration::from_secs(20));
    run_in(&mut vcx, a, (0, pane), &osc52("dGhyZWU="), "again");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("three"));
    let newer = |vcx: &mut VisualTestContext| toasts(vcx, a).iter().any(|t| t.id.0 > last);
    assert!(!newer(&mut vcx), "said again within 30 seconds");
    vcx.executor().advance_clock(Duration::from_secs(11));
    run_in(&mut vcx, a, (0, pane), &osc52("dHdv"), "later");
    assert!(newer(&mut vcx), "a later copy is announced");
    assert!(cx.shown_system_notifications().is_empty());

    // Switched off, a copy changes nothing and says nothing.
    let last = toasts(&mut vcx, a).iter().map(|t| t.id.0).max();
    vcx.executor().advance_clock(Duration::from_secs(31));
    vcx.update(|_, cx| settings::update(cx, |s| s.prefs.programs_copy = false));
    run_in(&mut vcx, a, (0, pane), &osc52("b25l"), "off");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("two"));
    assert!(toasts(&mut vcx, a).iter().all(|t| Some(t.id.0) <= last));
}
