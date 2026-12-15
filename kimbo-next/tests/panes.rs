//! Split panes on the gpui test platform: ⌘D and ⌘⇧D, one shell per pane,
//! where each pane is laid out, the folder and grid a new pane starts
//! with.
//!
//! Every pane runs a real `/bin/sh` with an empty `ENV` and a temporary
//! `HOME`. Most run a script that prints every line the test writes to it
//! as a `printf` format, with echo off. Keys go in through
//! `simulate_keystrokes` (the keymap and gpui's dispatch, no System
//! Events). The assertions read what the user sees: the rows a view drew,
//! where each pane was laid out (`debug_bounds` of `pane-<id>`), the
//! shells' processes and the grid each engine holds.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    px, size, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, WindowHandle,
};
use kimbo_next::engine::conformance::row_text;
use kimbo_next::panes::{PaneId, SplitDirection};
use kimbo_next::term_view::RESIZE_DEBOUNCE;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// No echo, the first format (`$0`), then each line written to the pane
/// as a format of its own.
const SCRIPT: &str = "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn install(cx: &mut TestAppContext) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-panes-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(TempHome(home));
    });
}

fn home(cx: &gpui::App) -> PathBuf {
    cx.global::<TempHome>().0.clone()
}

/// Panes run the printf script; the grid follows the pane's bounds.
fn script_launch(cx: &mut gpui::App) {
    let mut launch = TerminalLaunch::isolated_sh(home(cx));
    launch.pane.cols = 80;
    launch.pane.rows = 24;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        SCRIPT.into(),
        "ready\\n".into(),
    ]);
    cx.set_global(launch);
}

/// Panes run a plain interactive `/bin/sh`.
fn shell_launch(cx: &mut gpui::App) {
    let launch = TerminalLaunch::isolated_sh(home(cx));
    cx.set_global(launch);
}

async fn open_with(
    cx: &mut TestAppContext,
    launch: fn(&mut gpui::App),
) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    cx.update(launch);
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    draw(&mut vcx);
    (handle, vcx)
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    open_with(cx, script_launch).await
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

/// Lets a pane's wake (at most every 8 ms, once more after a burst) reach
/// the app.
fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

/// Draws, then lets every pending resize debounce run.
fn settle_grid(vcx: &mut VisualTestContext) {
    draw(vcx);
    vcx.executor().advance_clock(RESIZE_DEBOUNCE * 2);
    vcx.run_until_parked();
    draw(vcx);
    vcx.executor().advance_clock(RESIZE_DEBOUNCE * 2);
    vcx.run_until_parked();
}

fn write(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, line: &str) {
    let ok = vcx.update(|_, cx| view.read(cx).pane().write(format!("{line}\n").as_bytes()));
    assert!(ok, "the pane took the input");
}

fn shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| view.read(cx).visible_text())
}

/// Draws frames until the rows `view` drew satisfy `pred`.
fn wait_shown(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        let rows = shown(vcx, view);
        if pred(&rows) {
            return rows;
        }
        assert!(
            Instant::now() < deadline,
            "the view never showed {what}; it shows: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The pane's screen as its engine holds it (also for a pane laid out
/// outside the window).
fn engine_screen(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| {
        let engine = view.read(cx).pane().engine();
        let (_, rows) = engine.size();
        (0..rows as isize)
            .map(|y| row_text(&**engine, y).unwrap_or_default())
            .collect()
    })
}

fn wait_engine(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        vcx.run_until_parked();
        let rows = engine_screen(vcx, view);
        if pred(&rows) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the engine never held {what}; screen: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn has(rows: &[String], text: &str) -> bool {
    rows.iter().any(|r| r.contains(text))
}

/// `text` is on screen, perhaps wrapped over rows (narrow panes wrap).
fn has_wrapped(rows: &[String], text: &str) -> bool {
    rows.iter()
        .map(|r| r.trim_end())
        .collect::<String>()
        .contains(text)
}

fn ids(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<PaneId> {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(0).ids())
        .expect("window open")
}

fn active(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> PaneId {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(0).active())
        .expect("window open")
}

fn view(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    id: PaneId,
) -> Entity<TerminalView> {
    handle
        .update(vcx, |root, _, _| {
            root.tabs().panes(0).view(id).expect("pane exists").clone()
        })
        .expect("window open")
}

fn pid(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> u32 {
    vcx.update(|_, cx| view.read(cx).pane().pid())
}

fn grid(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> (u16, u16) {
    vcx.update(|_, cx| view.read(cx).pane().engine().size())
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success())
}

fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

fn pane_bounds(vcx: &mut VisualTestContext, id: PaneId) -> Bounds<Pixels> {
    draw(vcx);
    vcx.debug_bounds(selector(format!("pane-{}", id.0)))
        .unwrap_or_else(|| panic!("pane-{} was not laid out", id.0))
}

fn close(a: Pixels, b: Pixels) -> bool {
    (f32::from(a) - f32::from(b)).abs() <= 1.0
}

/// Splits with `keys` and checks the shells: two panes, the new one
/// second and focused, each with its own live shell, and a line written
/// to the new one shows only there.
fn split_and_check_shells(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    keys: &str,
) -> (PaneId, PaneId) {
    let first = active(vcx, handle);
    let a = view(vcx, handle, first);
    wait_shown(vcx, &a, "ready", |r| has(r, "ready"));
    vcx.simulate_keystrokes(keys);
    vcx.run_until_parked();
    let all = ids(vcx, handle);
    assert_eq!(all.len(), 2, "{keys}: two panes, got {all:?}");
    assert_eq!(all[0], first, "the focused pane keeps the first slot");
    let second = all[1];
    assert_eq!(active(vcx, handle), second, "the new pane takes focus");
    let (a, b) = (view(vcx, handle, first), view(vcx, handle, second));
    let (pa, pb) = (pid(vcx, &a), pid(vcx, &b));
    assert_ne!(pa, pb, "each pane runs its own shell");
    assert!(alive(pa) && alive(pb), "both shells run ({pa}, {pb})");
    wait_shown(vcx, &b, "ready in the new pane", |r| has(r, "ready"));
    write(vcx, &b, "only-second\\n");
    wait_shown(vcx, &b, "only-second", |r| has(r, "only-second"));
    settle(vcx);
    assert!(
        !has(&shown(vcx, &a), "only-second"),
        "the first pane does not show the second's output: {:#?}",
        shown(vcx, &a)
    );
    (first, second)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[gpui::test]
async fn cmd_d_splits_right_with_its_own_shell(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (first, second) = split_and_check_shells(&mut vcx, handle, "cmd-d");
    let (a, b) = (pane_bounds(&mut vcx, first), pane_bounds(&mut vcx, second));
    assert!(a.right() <= b.left(), "first {a:?} is left of second {b:?}");
    assert_eq!(a.top(), b.top(), "same top");
    assert_eq!(a.size.height, b.size.height, "same height");
    assert!(
        close(a.size.width, b.size.width),
        "equal widths: {a:?} {b:?}"
    );
}

#[gpui::test]
async fn cmd_shift_d_splits_down(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (first, second) = split_and_check_shells(&mut vcx, handle, "cmd-shift-d");
    let (a, b) = (pane_bounds(&mut vcx, first), pane_bounds(&mut vcx, second));
    assert!(b.top() > a.bottom(), "second {b:?} is below first {a:?}");
    assert_eq!(a.left(), b.left(), "same left");
    assert_eq!(a.size.width, b.size.width, "same width");
    assert!(
        close(a.size.height, b.size.height),
        "equal heights: {a:?} {b:?}"
    );
}

#[gpui::test]
async fn split_of_a_split_nests_under_the_focused_pane(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let first = active(&mut vcx, handle);
    let before = pane_bounds(&mut vcx, first);
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("cmd-shift-d");
    vcx.run_until_parked();
    let all = ids(&mut vcx, handle);
    assert_eq!(all.len(), 3, "three panes: {all:?}");
    let (a, b, c) = (
        pane_bounds(&mut vcx, all[0]),
        pane_bounds(&mut vcx, all[1]),
        pane_bounds(&mut vcx, all[2]),
    );
    assert_eq!(active(&mut vcx, handle), all[2], "the newest has focus");
    assert_eq!(a.top(), before.top(), "A starts at the pane area's top");
    assert_eq!(
        a.size.height, before.size.height,
        "A spans the full pane-area height"
    );
    assert!(
        b.left() >= a.right() && c.left() >= a.right(),
        "B, C right of A"
    );
    assert_eq!(b.left(), c.left(), "B and C share the right half");
    assert!(c.top() > b.bottom(), "B {b:?} above C {c:?}");
    assert_eq!(b.top(), a.top());
}

#[gpui::test]
async fn new_pane_starts_in_focused_pane_cwd(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open_with(cx, shell_launch).await;
    let dir = vcx.update(|_, cx| home(cx)).join("start-dir");
    std::fs::create_dir_all(&dir).unwrap();
    let canonical = std::fs::canonicalize(&dir).unwrap();
    let first = active(&mut vcx, handle);
    let a = view(&mut vcx, handle, first);
    write(&mut vcx, &a, &format!("cd {}", dir.display()));
    settle(&mut vcx);
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let second = active(&mut vcx, handle);
    assert_ne!(second, first, "split happened");
    let b = view(&mut vcx, handle, second);
    write(&mut vcx, &b, "pwd");
    let want = canonical.display().to_string();
    wait_shown(&mut vcx, &b, &want, |rows| has_wrapped(rows, &want));
}

#[gpui::test]
async fn osc7_cwd_wins_over_process_cwd(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open_with(cx, shell_launch).await;
    let dir = vcx.update(|_, cx| home(cx)).join("osc-dir");
    std::fs::create_dir_all(&dir).unwrap();
    let canonical = std::fs::canonicalize(&dir).unwrap();
    let first = active(&mut vcx, handle);
    let a = view(&mut vcx, handle, first);
    write(
        &mut vcx,
        &a,
        &format!("printf '\\033]7;file://host{}\\007'", dir.display()),
    );
    settle(&mut vcx);
    draw(&mut vcx);
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let second = active(&mut vcx, handle);
    assert_ne!(second, first, "split happened");
    let b = view(&mut vcx, handle, second);
    write(&mut vcx, &b, "pwd");
    let want = canonical.display().to_string();
    wait_shown(&mut vcx, &b, &want, |rows| has_wrapped(rows, &want));
}

/// The new pane's shell starts at the grid its half settles at, so it is
/// not resized (and nothing reflows) just after the split. The split runs
/// and the grid is read in one update, before any frame is drawn: a frame
/// would fit the new pane by itself and hide a wrong starting size.
#[gpui::test]
async fn new_pane_starts_at_its_settled_grid(cx: &mut TestAppContext) {
    install(cx);
    for direction in [SplitDirection::Right, SplitDirection::Down] {
        let (handle, mut vcx) = open(cx).await;
        vcx.simulate_resize(size(px(1280.0), px(800.0)));
        settle_grid(&mut vcx);
        let (second, at_spawn, frames) = handle
            .update(&mut vcx, |root, window, cx| {
                root.split(direction, window, cx);
                let panes = root.tabs().panes(0);
                let view = panes.active_view().read(cx);
                (
                    panes.active(),
                    view.pane().engine().size(),
                    view.frames_drawn(),
                )
            })
            .unwrap();
        assert_eq!(frames, 0, "read before the new pane's first frame");
        let b = view(&mut vcx, handle, second);
        settle_grid(&mut vcx);
        let settled = grid(&mut vcx, &b);
        let near = |x: u16, y: u16| x.abs_diff(y) <= 1;
        assert!(
            near(at_spawn.0, settled.0) && near(at_spawn.1, settled.1),
            "{direction:?}: the new pane started at {at_spawn:?}, settled at {settled:?}"
        );
        handle
            .update(&mut vcx, |_, window, _| window.remove_window())
            .unwrap();
        vcx.run_until_parked();
    }
}

/// Two instances: a split in window A changes nothing in window B.
#[gpui::test]
async fn split_in_one_window_leaves_the_other_alone(cx: &mut TestAppContext) {
    install(cx);
    let (handle_a, mut vcx_a) = open(cx).await;
    let (handle_b, mut vcx_b) = open(cx).await;
    settle_grid(&mut vcx_b);
    let b_first = handle_b
        .update(&mut vcx_b, |root, _, _| root.tabs().panes(0).active())
        .unwrap();
    let b_view = view(&mut vcx_b, handle_b, b_first);
    let (b_pid, b_grid) = (pid(&mut vcx_b, &b_view), grid(&mut vcx_b, &b_view));

    vcx_a.update(|window, _| window.activate_window());
    vcx_a.simulate_keystrokes("cmd-d");
    vcx_a.run_until_parked();
    assert_eq!(ids(&mut vcx_a, handle_a).len(), 2, "A split");

    settle_grid(&mut vcx_b);
    let b_ids = handle_b
        .update(&mut vcx_b, |root, _, _| root.tabs().panes(0).ids())
        .unwrap();
    assert_eq!(b_ids, vec![b_first], "B keeps its one pane");
    let b_view = view(&mut vcx_b, handle_b, b_first);
    assert_eq!(pid(&mut vcx_b, &b_view), b_pid, "B's shell is the same");
    assert_eq!(grid(&mut vcx_b, &b_view), b_grid, "B's grid is the same");
}

/// Review Focus 1: a shell that cannot start leaves everything as it was.
#[gpui::test]
async fn failed_split_changes_nothing(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let first = active(&mut vcx, handle);
    let a = view(&mut vcx, handle, first);
    wait_shown(&mut vcx, &a, "ready", |r| has(r, "ready"));
    vcx.update(|_, cx| {
        let mut launch = TerminalLaunch::isolated_sh(home(cx));
        launch.pane.shell = Some("kimbo-no-such-shell".into());
        cx.set_global(launch);
    });
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    assert_eq!(ids(&mut vcx, handle), vec![first], "still one pane");
    assert_eq!(active(&mut vcx, handle), first, "focus unchanged");
    write(&mut vcx, &a, "still-here\\n");
    wait_shown(&mut vcx, &a, "still-here", |r| has(r, "still-here"));
}

/// Review Focus 2: eight splits in the smallest window keep every grid at
/// least 1 x 1 and every shell answering.
#[gpui::test]
async fn many_splits_at_min_size_keep_every_grid_valid(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_resize(size(px(600.0), px(400.0)));
    settle_grid(&mut vcx);
    for _ in 0..8 {
        vcx.simulate_keystrokes("cmd-d");
        vcx.run_until_parked();
    }
    settle_grid(&mut vcx);
    let all = ids(&mut vcx, handle);
    assert_eq!(all.len(), 9, "nine panes: {all:?}");
    for id in &all {
        let v = view(&mut vcx, handle, *id);
        let (cols, rows) = grid(&mut vcx, &v);
        assert!(cols >= 1 && rows >= 1, "pane {id:?}: grid {cols}x{rows}");
        let mark = format!("echo-{}", id.0);
        write(&mut vcx, &v, &format!("{mark}\\n"));
        wait_engine(&mut vcx, &v, &mark, |r| has_wrapped(r, &mark));
    }
}

#[gpui::test]
async fn title_bar_split_button_splits_right(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let first = active(&mut vcx, handle);
    draw(&mut vcx);
    let button = vcx
        .debug_bounds("split-pane")
        .expect("the Split pane button is drawn");
    vcx.simulate_click(button.center(), Modifiers::none());
    vcx.run_until_parked();
    let all = ids(&mut vcx, handle);
    assert_eq!(all.len(), 2, "the button split the pane: {all:?}");
    assert_eq!(all[0], first);
    let (a, b) = (pane_bounds(&mut vcx, all[0]), pane_bounds(&mut vcx, all[1]));
    assert!(a.right() <= b.left(), "new pane {b:?} right of {a:?}");
}
