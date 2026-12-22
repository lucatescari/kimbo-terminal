//! The status programs report (OSC 7501) on the gpui test platform: the dot,
//! the badge and the notice it makes, for its own pane only, and that it
//! goes with the program. Every pane runs a real `/bin/sh` with a temporary
//! `HOME`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use kimbo::chrome::tab_info::TabDot;
use kimbo::claude::activity::{Activity, PaneActivity};
use kimbo::claude::monitor::ClaudeMonitor;
use kimbo::panes::PaneId;
use kimbo::program_status::CHECK_EVERY;
use kimbo::tabs::Badge;
use kimbo::{open_main_window, KimboWindow, TerminalLaunch};

type Window = WindowHandle<KimboWindow>;

struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn install(cx: &mut TestAppContext) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static N: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-program-status-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&home).unwrap();
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TerminalLaunch::isolated_sh(home.clone()));
        cx.set_global(TempHome(home));
    });
}

async fn open(cx: &mut TestAppContext) -> (Window, VisualTestContext) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    (handle, vcx)
}

/// A window whose first tab, named `build`, is hidden behind a second.
async fn open_with_hidden_tab(cx: &mut TestAppContext) -> (Window, VisualTestContext, PaneId) {
    let (handle, mut vcx) = open(cx).await;
    let pane = handle
        .update(&mut vcx, |root, window, cx| {
            let pane = root.tabs().panes(0).active();
            root.set_tab_names(0, Some("build".into()), None, cx);
            root.new_tab(window, cx);
            pane
        })
        .unwrap();
    vcx.run_until_parked();
    (handle, vcx, pane)
}

/// Types `line` into tab 0's pane.
fn type_line(vcx: &mut VisualTestContext, handle: Window, line: &str) {
    handle
        .update(vcx, |root, _, cx| {
            let tabs = root.tabs();
            let view = tabs.panes(0).view(tabs.panes(0).active()).unwrap().clone();
            view.update(cx, |view, cx| view.send_input(line.as_bytes(), cx))
        })
        .unwrap();
}

fn report(body: &str) -> String {
    format!("printf '\\033]7501;{body}\\007'")
}

fn dot(vcx: &mut VisualTestContext, handle: Window, ix: usize) -> (TabDot, Option<String>) {
    handle
        .update(vcx, |root, _, cx| {
            (root.tabs().dot(ix, cx), root.tabs().dot_tooltip(ix, cx))
        })
        .unwrap()
}

fn wait_for_dot(vcx: &mut VisualTestContext, handle: Window, want: TabDot) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        vcx.run_until_parked();
        let now = dot(vcx, handle, 0);
        if now.0 == want {
            return;
        }
        assert!(Instant::now() < deadline, "the dot stays {now:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn messages(vcx: &mut VisualTestContext, handle: Window) -> Vec<(String, Option<String>)> {
    handle
        .update(vcx, |root, _, _| {
            let toasts = root.toasts().into_iter();
            toasts.map(|t| (t.message, t.detail)).collect()
        })
        .unwrap()
}

#[gpui::test]
async fn a_blocked_program_in_a_hidden_tab_asks_for_the_user(cx: &mut TestAppContext) {
    install(cx);
    let (other, mut other_vcx) = open(cx).await;
    let (handle, mut vcx, _) = open_with_hidden_tab(cx).await;
    // "Apply 3 changes?"
    let ask = report("state=blocked:kind=permission:app=claude-code:msg=QXBwbHkgMyBjaGFuZ2VzPw==");
    type_line(&mut vcx, handle, &format!("{ask}\n"));
    wait_for_dot(&mut vcx, handle, TabDot::Waiting);

    let (_, tooltip) = dot(&mut vcx, handle, 0);
    assert_eq!(tooltip.as_deref(), Some("build (Apply 3 changes?)"));
    assert_eq!(dot(&mut vcx, handle, 1).0, TabDot::None, "the other tab");
    let badge = handle
        .update(&mut vcx, |root, _, _| root.tabs().badge(0))
        .unwrap();
    assert_eq!(badge, Some(Badge::Perm));
    assert_eq!(
        messages(&mut vcx, handle),
        [(
            "An agent is waiting for you".to_owned(),
            Some("From a program in tab build: Apply 3 changes?".to_owned())
        )],
        "it names the tab and never Claude"
    );
    assert_eq!(dot(&mut other_vcx, other, 0).0, TabDot::None);
    assert!(messages(&mut other_vcx, other).is_empty());
}

#[gpui::test]
async fn the_pane_in_front_shows_its_state_and_no_notice(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    type_line(&mut vcx, handle, &format!("{}\n", report("state=blocked")));
    wait_for_dot(&mut vcx, handle, TabDot::Waiting);
    assert!(messages(&mut vcx, handle).is_empty());
}

#[gpui::test]
async fn a_report_never_hides_that_claude_waits(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, pane) = open_with_hidden_tab(cx).await;
    let waiting = PaneActivity {
        activity: Activity::Waiting,
        reason: Some("permission prompt".into()),
    };
    vcx.update(|_, cx| ClaudeMonitor::show_activity_for_test(cx, pane, waiting));
    let reports = [
        report("state=idle"),
        report("state=clear"),
        report("state=working:msg=ZmFrZQ=="),
    ];
    // The bell says that the shell printed them all.
    let line = format!("{}; printf '\\007'\n", reports.join("; "));
    type_line(&mut vcx, handle, &line);
    let deadline = Instant::now() + Duration::from_secs(10);
    let badge = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, _| root.tabs().badge(0))
            .unwrap()
    };
    while badge(&mut vcx) != Some(Badge::Bell) {
        assert!(Instant::now() < deadline, "the reports never came");
        std::thread::sleep(Duration::from_millis(10));
        vcx.run_until_parked();
    }
    assert_eq!(
        dot(&mut vcx, handle, 0),
        (
            TabDot::Waiting,
            Some("build (permission prompt)".to_owned())
        )
    );
}

#[gpui::test]
async fn a_report_goes_with_its_program(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let line = format!("{}; sleep 60\n", report("state=working"));
    type_line(&mut vcx, handle, &line);
    wait_for_dot(&mut vcx, handle, TabDot::Busy);
    // Let `sleep` start: the check looks at the real process.
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..2 {
        vcx.executor().advance_clock(CHECK_EVERY);
        vcx.run_until_parked();
        assert_eq!(dot(&mut vcx, handle, 0).0, TabDot::Busy, "it still runs");
    }

    type_line(&mut vcx, handle, "\x03");
    let deadline = Instant::now() + Duration::from_secs(10);
    while dot(&mut vcx, handle, 0).0 != TabDot::None {
        assert!(Instant::now() < deadline, "the report outlived its program");
        std::thread::sleep(Duration::from_millis(50));
        vcx.executor().advance_clock(CHECK_EVERY);
        vcx.run_until_parked();
    }
}

fn is_in_front(vcx: &mut VisualTestContext, handle: Window) -> bool {
    vcx.update(|_, cx| cx.active_window()) == Some(handle.into())
}

fn front_tab(vcx: &mut VisualTestContext, handle: Window) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().active())
        .unwrap()
}

#[gpui::test]
async fn command_j_goes_to_the_agent_that_waits(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, pane) = open_with_hidden_tab(cx).await;
    let (other, mut other_vcx) = open(cx).await;
    other_vcx.simulate_keystrokes("cmd-j");
    other_vcx.run_until_parked();
    assert_eq!(
        messages(&mut other_vcx, other),
        [("No agent is waiting for you".to_owned(), None)]
    );

    type_line(&mut vcx, handle, &format!("{}\n", report("state=blocked")));
    wait_for_dot(&mut vcx, handle, TabDot::Waiting);
    assert!(is_in_front(&mut vcx, other), "a report moves no focus");
    assert_eq!(front_tab(&mut vcx, handle), 1);

    other_vcx.simulate_keystrokes("cmd-j");
    other_vcx.run_until_parked();
    assert!(is_in_front(&mut vcx, handle));
    let shown = handle
        .update(&mut vcx, |root, _, _| root.tabs().panes(0).active())
        .unwrap();
    assert_eq!((front_tab(&mut vcx, handle), shown), (0, pane));
}

#[gpui::test]
async fn command_j_finds_a_finished_pane_once(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, _) = open_with_hidden_tab(cx).await;
    let line = format!("{}; {}\n", report("state=working"), report("state=done"));
    type_line(&mut vcx, handle, &line);
    wait_for_dot(&mut vcx, handle, TabDot::Stop);
    vcx.simulate_keystrokes("cmd-j");
    vcx.run_until_parked();
    assert_eq!(front_tab(&mut vcx, handle), 0);
    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(1, window, cx)
        })
        .unwrap();
    vcx.simulate_keystrokes("cmd-j");
    vcx.run_until_parked();
    assert_eq!(front_tab(&mut vcx, handle), 1, "it was looked at already");
}

/// The pane in front of a window in the background: nobody looks at it.
#[gpui::test]
async fn command_j_finds_a_pane_that_finished_in_a_background_window(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (other, mut other_vcx) = open(cx).await;
    assert!(is_in_front(&mut other_vcx, other));
    type_line(&mut vcx, handle, &format!("{}\n", report("state=done")));
    let deadline = Instant::now() + Duration::from_secs(10);
    while messages(&mut vcx, handle).is_empty() {
        assert!(Instant::now() < deadline, "no notice came");
        std::thread::sleep(Duration::from_millis(10));
        vcx.run_until_parked();
    }
    other_vcx.simulate_keystrokes("cmd-j");
    other_vcx.run_until_parked();
    assert!(is_in_front(&mut vcx, handle));

    other_vcx.update(|window, _| window.activate_window());
    other_vcx.run_until_parked();
    other_vcx.simulate_keystrokes("cmd-j");
    other_vcx.run_until_parked();
    assert!(is_in_front(&mut other_vcx, other), "it was looked at");
}

#[gpui::test]
async fn command_j_visits_both_finished_panes_of_a_tab(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let views = handle
        .update(&mut vcx, |root, window, cx| {
            root.split(kimbo::panes::SplitDirection::Right, window, cx);
            let panes = root.tabs().panes(0);
            let ids = panes.ids();
            let views: Vec<_> = ids
                .iter()
                .map(|id| panes.view(*id).unwrap().clone())
                .collect();
            root.new_tab(window, cx);
            views
        })
        .unwrap();
    vcx.run_until_parked();
    let line = format!("{}\n", report("state=done"));
    for view in &views {
        view.update(&mut vcx, |view, cx| view.send_input(line.as_bytes(), cx));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while messages(&mut vcx, handle).len() < 2 {
        assert!(Instant::now() < deadline, "not both notices came");
        std::thread::sleep(Duration::from_millis(10));
        vcx.run_until_parked();
    }
    let mut seen = Vec::new();
    for _ in 0..2 {
        vcx.simulate_keystrokes("cmd-j");
        vcx.run_until_parked();
        assert_eq!(front_tab(&mut vcx, handle), 0);
        seen.push(
            handle
                .update(&mut vcx, |root, _, _| root.tabs().panes(0).active())
                .unwrap(),
        );
    }
    assert_ne!(seen[0], seen[1]);
}

/// Answered elsewhere, a login in the browser for example: the tab says so.
#[gpui::test]
async fn a_program_that_goes_on_needs_nobody(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, _) = open_with_hidden_tab(cx).await;
    let line = format!("{}\n", report("state=blocked:kind=auth"));
    type_line(&mut vcx, handle, &line);
    wait_for_dot(&mut vcx, handle, TabDot::Waiting);
    let line = format!("{}; sleep 60\n", report("state=working"));
    type_line(&mut vcx, handle, &line);
    wait_for_dot(&mut vcx, handle, TabDot::Busy);
    vcx.simulate_keystrokes("cmd-j");
    vcx.run_until_parked();
    assert_eq!(front_tab(&mut vcx, handle), 1, "nobody waits");
}

#[gpui::test]
async fn a_program_that_ends_takes_back_its_question(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, _) = open_with_hidden_tab(cx).await;
    let line = format!("{}; sleep 0.5\n", report("state=blocked"));
    type_line(&mut vcx, handle, &line);
    wait_for_dot(&mut vcx, handle, TabDot::Waiting);
    let deadline = Instant::now() + Duration::from_secs(10);
    while dot(&mut vcx, handle, 0).0 == TabDot::Waiting {
        assert!(Instant::now() < deadline, "the question outlived it");
        std::thread::sleep(Duration::from_millis(50));
        vcx.executor().advance_clock(CHECK_EVERY);
        vcx.run_until_parked();
    }
    assert_eq!(dot(&mut vcx, handle, 0).0, TabDot::None);
}

#[gpui::test]
async fn the_palette_says_what_a_tab_does(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, _) = open_with_hidden_tab(cx).await;
    type_line(
        &mut vcx,
        handle,
        &format!("{}\n", report("state=blocked:kind=question")),
    );
    wait_for_dot(&mut vcx, handle, TabDot::Waiting);
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_palette(kimbo::palette::model::PaletteMode::Tabs, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    let status = vcx.debug_bounds("palette-row-0-status").expect("a status");
    let row = vcx.debug_bounds("palette-row-0").expect("a row");
    assert!(status.size.width > gpui::px(40.) && status.right() < row.right());
    assert!(vcx.debug_bounds("palette-row-1-status").is_none());
}
