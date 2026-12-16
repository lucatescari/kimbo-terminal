//! The pane head, the status bar, the badge and the cwd poll under the
//! gpui test platform. Layout is read through
//! `VisualTestContext::debug_bounds` (the `debug_selector` names of
//! `chrome::pane_head`, `chrome::status_bar` and `chrome::mascot`); what
//! they look like is checked in pixels in `tests/look_pixels.rs`.
//!
//! Every tab runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`. The cwd poll runs on gpui's test clock, which the
//! tests move with `advance_clock`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{point, px, size, Bounds, Pixels, TestAppContext, VisualTestContext, WindowHandle};
use kimbo_config::look::Corner;
use kimbo_next::chrome::mascot::badge_origin;
use kimbo_next::look::metrics::{
    status_line_y, BADGE_HEIGHT, BADGE_WIDTH, LINE, PANE_HEAD_HEIGHT, PANE_TOP, STATUS_BAR_HEIGHT,
    TERMINAL_PAD_TOP, TERMINAL_PAD_X, WINDOW_HEIGHT, WINDOW_WIDTH,
};
use kimbo_next::tabs::CWD_POLL;
use kimbo_next::{open_main_window, KimboWindow, PaneInfo, TerminalLaunch};

const WAIT: Duration = Duration::from_secs(10);

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Windows and tabs opened from now on run an interactive `/bin/sh`, or
/// `/bin/sh -c script` when `script` is given, started in the temporary
/// `HOME` (see [`launch_folder`]).
fn install(cx: &mut TestAppContext, script: Option<&str>) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-pane-chrome-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.command = script.map(|s| vec!["/bin/sh".into(), "-c".into(), s.into()]);
    launch.pane.cwd = Some(home.clone());
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home));
    });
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

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Option<Bounds<Pixels>> {
    draw(vcx);
    vcx.debug_bounds(selector)
}

/// The folder the shells start in, as the OS reports it (`/var` is
/// `/private/var` on macOS).
fn launch_folder(vcx: &mut VisualTestContext) -> PathBuf {
    let home = vcx.update(|_, cx| cx.global::<TempHome>().0.clone());
    std::fs::canonicalize(home).expect("the HOME exists")
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

fn info(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) -> PaneInfo {
    handle
        .update(vcx, |root, _, _| root.tabs().pane_info(ix))
        .expect("window open")
}

fn set_info(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, info: PaneInfo) {
    handle
        .update(vcx, |root, _, cx| root.override_pane_info(Some(info), cx))
        .expect("window open");
}

/// The default 900 x 600 window: the head under the tab row, the terminal
/// grid inside its padding, the status bar at the bottom, the badge's
/// 56 x 56 box 16 px from the right and 14 above the status bar.
#[gpui::test]
async fn pane_head_status_bar_grid_and_badge_are_laid_out(cx: &mut TestAppContext) {
    install(cx, Some("exec cat >/dev/null"));
    let (handle, mut vcx) = open(cx).await;
    assert_eq!(
        bounds(&mut vcx, "pane-head"),
        Some(rect(0.0, PANE_TOP, WINDOW_WIDTH, PANE_HEAD_HEIGHT))
    );
    let bar_top = status_line_y(WINDOW_HEIGHT) + LINE;
    assert_eq!(
        bounds(&mut vcx, "status-bar"),
        Some(rect(0.0, bar_top, WINDOW_WIDTH, STATUS_BAR_HEIGHT))
    );
    let origin = badge_origin(
        Corner::BottomRight,
        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
    );
    assert_eq!(
        bounds(&mut vcx, "mascot-badge"),
        Some(Bounds::new(origin, size(px(BADGE_WIDTH), px(BADGE_HEIGHT))))
    );

    // The first cell: 14 px in, 2 px under the head.
    let view = handle
        .update(&mut vcx, |root, _, _| root.terminal().cloned())
        .unwrap()
        .expect("a terminal");
    let cell = vcx
        .update(|_, cx| view.read(cx).cell_bounds(0, 0))
        .expect("drawn");
    assert_eq!(
        cell.origin,
        point(
            px(TERMINAL_PAD_X),
            px(PANE_TOP + PANE_HEAD_HEIGHT + TERMINAL_PAD_TOP)
        )
    );
    // The fitted grid stays inside the padded box, above the status line.
    let (cols, rows) = vcx.update(|_, cx| view.read(cx).pane().engine().size());
    let last = vcx
        .update(|_, cx| view.read(cx).cell_bounds(cols - 1, rows - 1))
        .expect("drawn");
    assert!(
        last.right() <= px(WINDOW_WIDTH - TERMINAL_PAD_X),
        "the last column ends at {:?}",
        last.right()
    );
    assert!(
        last.bottom() <= px(status_line_y(WINDOW_HEIGHT)),
        "the last row ends at {:?}",
        last.bottom()
    );
    // One more row or column would not fit.
    assert!(last.right() + cell.size.width > px(WINDOW_WIDTH - TERMINAL_PAD_X));
    assert!(last.bottom() + cell.size.height > px(status_line_y(WINDOW_HEIGHT)));
}

/// The head of a focused pane has its dot and, once known, the cwd; an
/// unfocused one has no dot.
#[gpui::test]
async fn pane_head_shows_dot_when_focused_and_cwd_when_known(cx: &mut TestAppContext) {
    install(cx, Some("exec cat >/dev/null"));
    let (handle, mut vcx) = open(cx).await;
    let base = PaneInfo {
        number: 3,
        shell: "zsh".into(),
        pid: 4242,
        cwd: None,
    };
    set_info(&mut vcx, handle, base.clone());
    assert!(
        bounds(&mut vcx, "pane-head-dot").is_some(),
        "focused: a dot"
    );
    assert!(bounds(&mut vcx, "pane-head-name").is_some());
    assert_eq!(bounds(&mut vcx, "pane-head-cwd"), None, "no cwd yet");

    set_info(
        &mut vcx,
        handle,
        PaneInfo {
            cwd: Some(PathBuf::from("/tmp/demo-app")),
            ..base
        },
    );
    let name = bounds(&mut vcx, "pane-head-name").expect("pty3");
    let cwd = bounds(&mut vcx, "pane-head-cwd").expect("the cwd is shown");
    assert!(cwd.left() > name.right(), "the cwd follows the name");

    vcx.deactivate_window();
    assert_eq!(bounds(&mut vcx, "pane-head-dot"), None, "unfocused: no dot");
    assert!(bounds(&mut vcx, "pane-head-cwd").is_some());
}

/// `number` is the pane's process-wide id (plan decision 8): each new pane
/// gets a higher one, it is the id of the tab's focused pane, and closing
/// a tab does not renumber the others. Each info carries its own shell's
/// pid. (Other tests in this process open panes at the same time, so the
/// ids need not be consecutive.)
#[gpui::test]
async fn pane_numbers_follow_creation_order(cx: &mut TestAppContext) {
    install(cx, Some("exec cat >/dev/null"));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let numbers: Vec<u32> = (0..3).map(|ix| info(&mut vcx, handle, ix).number).collect();
    assert!(
        numbers[0] >= 1 && numbers[0] < numbers[1] && numbers[1] < numbers[2],
        "each new pane gets a higher number: {numbers:?}"
    );
    for (ix, number) in numbers.iter().enumerate() {
        let id = handle
            .update(&mut vcx, |root, _, _| root.tabs().panes(ix).active())
            .unwrap();
        assert_eq!(*number, id.0, "tab {ix}: the focused pane's id");
    }
    for ix in 0..3 {
        let pid = handle
            .update(&mut vcx, |root, _, cx| {
                root.tabs().view(ix).read(cx).pane().pid()
            })
            .unwrap();
        let info = info(&mut vcx, handle, ix);
        assert_eq!(info.pid, pid, "tab {ix}: its own shell's pid");
        assert_eq!(info.shell, "sh");
    }
    handle
        .update(&mut vcx, |root, window, cx| root.close_tab(1, window, cx))
        .unwrap();
    vcx.run_until_parked();
    let after: Vec<u32> = (0..2).map(|ix| info(&mut vcx, handle, ix).number).collect();
    assert_eq!(
        after,
        [numbers[0], numbers[2]],
        "the third tab keeps its number"
    );
}

/// Right after a tab opens, with the clock not moved (no poll yet), the
/// head and the status bar show the folder the shell started in.
#[gpui::test]
async fn head_and_status_show_the_launch_folder_at_once(cx: &mut TestAppContext) {
    install(cx, Some("exec cat >/dev/null"));
    let (handle, mut vcx) = open(cx).await;
    let folder = launch_folder(&mut vcx);
    let name = folder.file_name().unwrap().to_string_lossy().into_owned();
    for tab in 0..2 {
        if tab == 1 {
            vcx.simulate_keystrokes("cmd-t");
            vcx.run_until_parked();
        }
        let shown = handle
            .update(&mut vcx, |root, _, _| root.pane_info())
            .unwrap()
            .expect("a terminal");
        assert_eq!(
            shown.cwd.as_ref(),
            Some(&folder),
            "tab {tab}: the head's cwd"
        );
        assert!(
            bounds(&mut vcx, "pane-head-cwd").is_some_and(|b| b.size.width > px(0.0)),
            "tab {tab}: the head draws the cwd"
        );
        let (_, right) = handle
            .update(&mut vcx, |root, _, _| root.status_text().cloned())
            .unwrap()
            .expect("the status bar was drawn");
        assert!(
            right.starts_with(&format!("pid {} · ", shown.pid)) && right.ends_with(&name),
            "tab {tab}: the status bar shows the folder: {right:?}"
        );
    }
}

/// The poll reads the folder of the tab in front only, every `CWD_POLL`; a
/// tab coming to the front is read at once.
#[gpui::test]
async fn cwd_poll_reads_the_front_tab_only(cx: &mut TestAppContext) {
    install(cx, None);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let start = launch_folder(&mut vcx);
    let target = std::fs::canonicalize("/tmp").expect("/tmp exists");
    assert_ne!(start, target);
    let cwd = |vcx: &mut VisualTestContext, ix| info(vcx, handle, ix).cwd;
    assert_eq!(
        cwd(&mut vcx, 0).as_ref(),
        Some(&start),
        "read when it opened"
    );
    assert_eq!(
        cwd(&mut vcx, 1).as_ref(),
        Some(&start),
        "read when it opened"
    );
    for ix in 0..2 {
        let wrote = handle
            .update(&mut vcx, |root, _, cx| {
                root.tabs().view(ix).read(cx).pane().write(b"cd /tmp\n")
            })
            .unwrap();
        assert!(wrote);
    }

    let deadline = Instant::now() + WAIT;
    while cwd(&mut vcx, 1).as_ref() != Some(&target) {
        assert!(
            Instant::now() < deadline,
            "the front tab's cwd stayed {:?}",
            cwd(&mut vcx, 1)
        );
        std::thread::sleep(Duration::from_millis(20));
        vcx.executor().advance_clock(CWD_POLL);
        vcx.run_until_parked();
    }
    assert_eq!(
        cwd(&mut vcx, 0).as_ref(),
        Some(&start),
        "the hidden tab is not read"
    );

    // Its shell has moved (asked of the OS directly, not of the app); it
    // is read the moment it comes to the front, with the clock not moved.
    let deadline = Instant::now() + WAIT;
    while handle
        .update(&mut vcx, |root, _, cx| {
            root.tabs().view(0).read(cx).pane().cwd()
        })
        .unwrap()
        .as_ref()
        != Some(&target)
    {
        assert!(Instant::now() < deadline, "tab 1's shell never moved");
        std::thread::sleep(Duration::from_millis(20));
    }
    vcx.simulate_keystrokes("cmd-1");
    assert_eq!(
        cwd(&mut vcx, 0).as_ref(),
        Some(&target),
        "read on activation"
    );
}
