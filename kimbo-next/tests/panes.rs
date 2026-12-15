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
    point, px, size, Bounds, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, WindowHandle,
};
use kimbo_next::engine::conformance::row_text;
use kimbo_next::look::metrics::MIN_PANE;
use kimbo_next::panes::{Node, PaneId, SplitDirection, SplitId};
use kimbo_next::term_view::{grid_for, RESIZE_DEBOUNCE};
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
    let tabs = handle
        .update(&mut vcx, |root, _, _| root.tabs().len())
        .expect("window open");
    assert_eq!(tabs, 1, "the first pane failed to spawn (see log)");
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
        &format!("printf '\\033]7;file://localhost{}\\007'", dir.display()),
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

// ---------------------------------------------------------------------------
// Close pane, close tab, shell exit, hibernation of every pane
// ---------------------------------------------------------------------------

/// Like [`SCRIPT`], but the shell ends on a line "bye". The pane runs
/// `sh -c "SCRIPT; exec sh -l"`: the script ends that outer shell itself,
/// so the PTY closes once the script exits.
const EXIT_SCRIPT: &str = "stty -echo; printf \"$0\"; while IFS= read -r l; do \
                           [ \"$l\" = bye ] && { kill -KILL $PPID; exit 0; }; printf \"$l\"; done";

/// What today's app writes into a pane whose shell exited.
const EXITED: &str = "[Process exited]";

fn exit_launch(cx: &mut gpui::App) {
    let mut launch = TerminalLaunch::isolated_sh(home(cx));
    launch.pane.cols = 80;
    launch.pane.rows = 24;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        EXIT_SCRIPT.into(),
        "ready\\n".into(),
    ]);
    cx.set_global(launch);
}

fn tab_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().len())
        .expect("window open")
}

fn front(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().active())
        .expect("window open")
}

fn ids_in(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    tab: usize,
) -> Vec<PaneId> {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(tab).ids())
        .expect("window open")
}

fn active_in(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, tab: usize) -> PaneId {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(tab).active())
        .expect("window open")
}

fn view_in(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    tab: usize,
    id: PaneId,
) -> Entity<TerminalView> {
    handle
        .update(vcx, |root, _, _| {
            root.tabs()
                .panes(tab)
                .view(id)
                .expect("pane exists")
                .clone()
        })
        .expect("window open")
}

/// Waits up to 2 s for the process `pid` to be gone.
fn wait_dead(vcx: &mut VisualTestContext, pid: u32, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while alive(pid) {
        assert!(Instant::now() < deadline, "{what}'s shell {pid} still runs");
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

/// Builds `[A | [B / C]]` in tab 0 (⌘D, ⌘⇧D), C focused, every pane showing
/// "ready".
fn three_panes(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> (PaneId, PaneId, PaneId) {
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("cmd-shift-d");
    vcx.run_until_parked();
    let all = ids(vcx, handle);
    assert_eq!(all.len(), 3, "three panes: {all:?}");
    for id in &all {
        let v = view(vcx, handle, *id);
        wait_shown(vcx, &v, "ready", |r| has(r, "ready"));
    }
    assert_eq!(active(vcx, handle), all[2]);
    (all[0], all[1], all[2])
}

#[gpui::test]
async fn cmd_w_closes_focused_pane_and_kills_its_shell(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (a, b, c) = three_panes(&mut vcx, handle);
    let right_before = {
        let (b, c) = (pane_bounds(&mut vcx, b), pane_bounds(&mut vcx, c));
        (b.top(), c.bottom(), b.left())
    };
    let pids: Vec<u32> = [a, b, c]
        .iter()
        .map(|id| {
            let v = view(&mut vcx, handle, *id);
            pid(&mut vcx, &v)
        })
        .collect();

    vcx.simulate_keystrokes("cmd-w");
    vcx.run_until_parked();
    assert_eq!(ids(&mut vcx, handle), vec![a, b], "C closed");
    assert_eq!(active(&mut vcx, handle), b, "the promoted sibling B");
    assert_eq!(tab_count(&mut vcx, handle), 1);
    let bb = pane_bounds(&mut vcx, b);
    assert_eq!(bb.left(), right_before.2, "B keeps the right half");
    assert!(
        close(bb.top(), right_before.0) && close(bb.bottom(), right_before.1),
        "B spans the right half's full height: {bb:?}, was {right_before:?}"
    );
    wait_dead(&mut vcx, pids[2], "C");
    assert!(alive(pids[0]) && alive(pids[1]), "A's and B's shells run");
    // Keys reach B.
    let bv = view(&mut vcx, handle, b);
    assert!(vcx.update(|window, cx| bv.read(cx).focus_handle().is_focused(window)));
    write(&mut vcx, &bv, "b-alive\\n");
    wait_shown(&mut vcx, &bv, "b-alive", |r| has_wrapped(r, "b-alive"));
}

#[gpui::test]
async fn closed_pane_sibling_fills_its_slot(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let a = active(&mut vcx, handle);
    let area = pane_bounds(&mut vcx, a);
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let b = active(&mut vcx, handle);
    assert_ne!(a, b);
    assert!(pane_bounds(&mut vcx, a).size.width < area.size.width);
    vcx.simulate_keystrokes("cmd-w");
    vcx.run_until_parked();
    assert_eq!(active(&mut vcx, handle), a);
    assert_eq!(ids(&mut vcx, handle), vec![a]);
    let after = pane_bounds(&mut vcx, a);
    assert!(
        close(after.size.width, area.size.width),
        "A fills the pane area again: {after:?} vs {area:?}"
    );
}

#[gpui::test]
async fn closing_an_unfocused_pane_keeps_focus(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (a, b, c) = three_panes(&mut vcx, handle);
    handle
        .update(&mut vcx, |root, window, cx| {
            root.close_pane(0, a, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    assert_eq!(ids(&mut vcx, handle), vec![b, c]);
    assert_eq!(active(&mut vcx, handle), c, "focus stays on C");
    let cv = view(&mut vcx, handle, c);
    assert!(vcx.update(|window, cx| cv.read(cx).focus_handle().is_focused(window)));
}

#[gpui::test]
async fn one_cmd_w_closes_exactly_one_pane(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    three_panes(&mut vcx, handle);
    vcx.simulate_keystrokes("cmd-w");
    vcx.run_until_parked();
    assert_eq!(ids(&mut vcx, handle).len(), 2, "one press, one pane");
    assert_eq!(tab_count(&mut vcx, handle), 1);
}

#[gpui::test]
async fn cmd_w_on_single_pane_closes_tab_then_window(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    assert_eq!(tab_count(&mut vcx, handle), 2);
    vcx.simulate_keystrokes("cmd-w");
    vcx.run_until_parked();
    assert_eq!(tab_count(&mut vcx, handle), 1, "⌘W closed the tab");
    assert_eq!(
        vcx.update(|_, cx| cx.windows().len()),
        1,
        "the window stays"
    );
    vcx.simulate_keystrokes("cmd-w");
    assert!(
        cx.update(|cx| cx.windows().is_empty()),
        "⌘W on the last pane of the last tab closes the window"
    );
}

#[gpui::test]
async fn cmd_shift_w_closes_tab_with_all_its_panes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (a, b, c) = three_panes(&mut vcx, handle);
    let pids: Vec<u32> = [a, b, c]
        .iter()
        .map(|id| {
            let v = view(&mut vcx, handle, *id);
            pid(&mut vcx, &v)
        })
        .collect();
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let other = active_in(&mut vcx, handle, 1);
    let ov = view_in(&mut vcx, handle, 1, other);
    let other_pid = pid(&mut vcx, &ov);
    drop(ov);
    vcx.simulate_keystrokes("cmd-1");
    vcx.run_until_parked();
    assert_eq!(front(&mut vcx, handle), 0);

    vcx.simulate_keystrokes("cmd-shift-w");
    vcx.run_until_parked();
    assert_eq!(tab_count(&mut vcx, handle), 1, "one tab left");
    assert_eq!(
        ids_in(&mut vcx, handle, 0),
        vec![other],
        "the second tab is left"
    );
    for (pid, name) in pids.iter().zip(["A", "B", "C"]) {
        wait_dead(&mut vcx, *pid, name);
    }
    assert!(alive(other_pid), "the other tab's shell runs");
}

/// Ruling P1-6: a shell that exits leaves its pane open with
/// "[Process exited]" (today's app); focus stays where it was, and the pane
/// closes only when the user closes it. A tab whose every shell exited
/// stays too, until closed.
#[gpui::test]
async fn exit_in_unfocused_pane_keeps_focus(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open_with(cx, exit_launch).await;
    let a = active(&mut vcx, handle);
    let av = view(&mut vcx, handle, a);
    wait_shown(&mut vcx, &av, "ready", |r| has(r, "ready"));
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let b = active(&mut vcx, handle);
    let bv = view(&mut vcx, handle, b);
    wait_shown(&mut vcx, &bv, "ready", |r| has(r, "ready"));

    write(&mut vcx, &av, "bye");
    wait_shown(&mut vcx, &av, EXITED, |r| has_wrapped(r, EXITED));
    settle(&mut vcx);
    assert_eq!(ids(&mut vcx, handle), vec![a, b], "the exited pane stays");
    assert_eq!(active(&mut vcx, handle), b, "focus stays on B");
    assert!(vcx.update(|window, cx| bv.read(cx).focus_handle().is_focused(window)));
    assert!(!has_wrapped(&shown(&mut vcx, &bv), EXITED), "only A exited");
    write(&mut vcx, &bv, "b-alive\\n");
    wait_shown(&mut vcx, &bv, "b-alive", |r| has_wrapped(r, "b-alive"));

    // A second tab [C | D], then hidden behind the first.
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let c = active_in(&mut vcx, handle, 1);
    let cv = view_in(&mut vcx, handle, 1, c);
    wait_shown(&mut vcx, &cv, "ready", |r| has(r, "ready"));
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let d = active_in(&mut vcx, handle, 1);
    let dv = view_in(&mut vcx, handle, 1, d);
    wait_shown(&mut vcx, &dv, "ready", |r| has(r, "ready"));
    vcx.simulate_keystrokes("cmd-1");
    vcx.run_until_parked();
    assert_eq!(front(&mut vcx, handle), 0);

    write(&mut vcx, &cv, "bye");
    wait_engine(&mut vcx, &cv, EXITED, |r| has_wrapped(r, EXITED));
    settle(&mut vcx);
    assert_eq!(ids_in(&mut vcx, handle, 1), vec![c, d], "hidden: C stays");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert_eq!(front(&mut vcx, handle), 0, "the tab in front is unchanged");
    assert_eq!(ids(&mut vcx, handle), vec![a, b]);
    assert_eq!(active(&mut vcx, handle), b);

    // Every shell of the hidden tab has exited: it stays until closed.
    write(&mut vcx, &dv, "bye");
    wait_engine(&mut vcx, &dv, EXITED, |r| has_wrapped(r, EXITED));
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 2, "the exited tab stays");
    assert_eq!(ids_in(&mut vcx, handle, 1), vec![c, d]);
    assert_eq!(front(&mut vcx, handle), 0);

    // Shown again, both panes show the exit; the user closes them.
    vcx.simulate_keystrokes("cmd-2");
    vcx.run_until_parked();
    wait_shown(&mut vcx, &cv, EXITED, |r| has_wrapped(r, EXITED));
    wait_shown(&mut vcx, &dv, EXITED, |r| has_wrapped(r, EXITED));
    drop((cv, dv));
    vcx.simulate_keystrokes("cmd-w");
    vcx.run_until_parked();
    assert_eq!(ids_in(&mut vcx, handle, 1), vec![c], "⌘W closed exited D");
    vcx.simulate_keystrokes("cmd-w");
    vcx.run_until_parked();
    assert_eq!(tab_count(&mut vcx, handle), 1, "⌘W closed the exited tab");
}

#[gpui::test]
async fn hidden_tab_panes_all_drop_rows_and_hibernate(cx: &mut TestAppContext) {
    use kimbo_next::tabs::{HIBERNATE_HIDDEN_FOR, HIBERNATE_IDLE_FOR};
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let a = active(&mut vcx, handle);
    let av = view(&mut vcx, handle, a);
    wait_shown(&mut vcx, &av, "ready", |r| has(r, "ready"));
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let b = active(&mut vcx, handle);
    let bv = view(&mut vcx, handle, b);
    wait_shown(&mut vcx, &bv, "ready", |r| has(r, "ready"));
    let cache = |vcx: &mut VisualTestContext, v: &Entity<TerminalView>| {
        vcx.update(|_, cx| v.read(cx).row_cache().len())
    };
    assert!(cache(&mut vcx, &av) > 0 && cache(&mut vcx, &bv) > 0);
    let hibernated = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, _| root.tabs().is_hibernated(0))
            .unwrap()
    };

    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    assert_eq!(cache(&mut vcx, &av), 0, "hidden: A has no rows");
    assert_eq!(cache(&mut vcx, &bv), 0, "hidden: B has no rows");
    vcx.executor().advance_clock(HIBERNATE_HIDDEN_FOR);
    vcx.run_until_parked();
    assert!(hibernated(&mut vcx), "hibernated after 5 s hidden");

    // Output into B alone re-arms the tab's idle timer.
    write(&mut vcx, &bv, "b-more\\n");
    wait_engine(&mut vcx, &bv, "b-more", |r| has_wrapped(r, "b-more"));
    settle(&mut vcx);
    assert!(!hibernated(&mut vcx), "B's output wakes the tab");
    vcx.executor()
        .advance_clock(HIBERNATE_IDLE_FOR - Duration::from_millis(500));
    vcx.run_until_parked();
    assert!(!hibernated(&mut vcx), "not before 2 s quiet");
    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.run_until_parked();
    assert!(hibernated(&mut vcx), "hibernated 2 s after B's output");

    vcx.simulate_keystrokes("cmd-1");
    vcx.run_until_parked();
    wait_shown(&mut vcx, &av, "ready in A", |r| has(r, "ready"));
    wait_shown(&mut vcx, &bv, "b-more in B", |r| has_wrapped(r, "b-more"));
}

/// Review of Task 2: a split runs the shell the launch names at that time,
/// and its head says so (not the first tab's shell name).
#[gpui::test]
async fn split_pane_head_names_its_own_shell(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open_with(cx, shell_launch).await;
    let a = active(&mut vcx, handle);
    vcx.update(|_, cx| {
        let mut launch = TerminalLaunch::isolated_sh(home(cx));
        launch.pane.shell = Some("/bin/bash".into());
        cx.set_global(launch);
    });
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let b = active(&mut vcx, handle);
    assert_ne!(a, b, "split happened");
    let shells = handle
        .update(&mut vcx, |root, _, _| {
            let tabs = root.tabs();
            (
                tabs.pane_info_for(0, a).unwrap().shell,
                tabs.pane_info_for(0, b).unwrap().shell,
            )
        })
        .unwrap();
    assert_eq!(shells, ("sh".to_string(), "bash".to_string()));
}

/// Review of Task 2: each pane head has its own lookup key
/// (`pane-head-<id>`), on top of its own pane.
#[gpui::test]
async fn each_pane_head_has_its_own_selector(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let a = active(&mut vcx, handle);
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let b = active(&mut vcx, handle);
    for id in [a, b] {
        let pane = pane_bounds(&mut vcx, id);
        let head = vcx
            .debug_bounds(selector(format!("pane-head-{}", id.0)))
            .unwrap_or_else(|| panic!("pane-head-{} was not drawn", id.0));
        assert_eq!(head.top(), pane.top(), "head {id:?} at its pane's top");
        assert_eq!(head.left(), pane.left(), "head {id:?} at its pane's left");
        assert!(
            close(head.size.width, pane.size.width),
            "head {id:?} spans its pane"
        );
    }
}

// ---------------------------------------------------------------------------
// Task 4: focus
// ---------------------------------------------------------------------------

/// `id` is the tab's focused pane and its view holds the window's focus.
fn assert_focused(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    id: PaneId,
    step: &str,
) {
    assert_eq!(active(vcx, handle), id, "{step}: focused pane");
    let v = view(vcx, handle, id);
    let holds = vcx.update(|window, cx| v.read(cx).focus_handle().is_focused(window));
    assert!(holds, "{step}: pane {id:?}'s view holds the window focus");
}

fn press(vcx: &mut VisualTestContext, keys: &str) {
    vcx.simulate_keystrokes(keys);
    vcx.run_until_parked();
}

fn click_pane(vcx: &mut VisualTestContext, id: PaneId) {
    let bounds = pane_bounds(vcx, id);
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

/// Owner ruling: ⌘↑ and ⌘← go to the previous pane, ⌘↓ and ⌘→ to the
/// next, in tree order, wrapping, whatever the split axis (today's
/// `focusDirection`, `src-ui/panes.ts`, mapped in `src-ui/keys.ts`).
#[gpui::test]
async fn focus_keys_cycle_in_tree_order_exactly_as_today(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (a, b, c) = three_panes(&mut vcx, handle);
    assert_focused(&mut vcx, handle, c, "start");
    for (key, want) in [
        ("cmd-up", b),
        ("cmd-up", a),
        ("cmd-up", c),
        ("cmd-left", b),
        ("cmd-down", c),
        ("cmd-right", a),
        ("cmd-left", c),
    ] {
        press(&mut vcx, key);
        assert_focused(&mut vcx, handle, want, key);
    }
    press(&mut vcx, "k enter");
    let cv = view(&mut vcx, handle, c);
    wait_shown(&mut vcx, &cv, "k in C", |r| {
        r.iter().any(|row| row.trim() == "k")
    });
    settle(&mut vcx);
    for id in [a, b] {
        let v = view(&mut vcx, handle, id);
        let rows = shown(&mut vcx, &v);
        assert!(!has(&rows, "k"), "pane {id:?} got no keys: {rows:#?}");
    }
}

#[gpui::test]
async fn closing_pane_with_split_sibling_focuses_its_first_leaf(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (a, b, c) = three_panes(&mut vcx, handle);
    click_pane(&mut vcx, a);
    assert_focused(&mut vcx, handle, a, "click A");
    press(&mut vcx, "cmd-w");
    assert_eq!(ids(&mut vcx, handle), vec![b, c]);
    assert_focused(&mut vcx, handle, b, "after closing A");
}

/// Panes run `cat` into a file of their own with the tty raw: every byte
/// the program gets lands in the file at once.
fn recording_launch(cx: &mut gpui::App, file: &std::path::Path) {
    let mut launch = TerminalLaunch::isolated_sh(home(cx));
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "stty raw -echo; cat > \"$0\"".into(),
        file.display().to_string(),
    ]);
    cx.set_global(launch);
}

fn wait_file(path: &std::path::Path) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "{} was never created",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // `stty raw` ran before the redirect created the file; give `cat` a
    // moment to start reading.
    std::thread::sleep(Duration::from_millis(100));
}

fn recorded(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

/// Sleeps 300 ms in steps, letting the app run.
fn settle_300(vcx: &mut VisualTestContext) {
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

/// Typing `x` reaches the file: the recording works, so an empty file
/// means the program got nothing.
fn assert_recording_works(vcx: &mut VisualTestContext, path: &std::path::Path) {
    press(vcx, "x");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while recorded(path) != b"x" {
        assert!(
            Instant::now() < deadline,
            "typed x never reached {}: {:?}",
            path.display(),
            recorded(path)
        );
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

#[gpui::test]
async fn focus_keys_send_nothing_to_the_program(cx: &mut TestAppContext) {
    install(cx);
    let dir = cx.update(|cx| home(cx));
    let (fa, fb) = (dir.join("rec-a"), dir.join("rec-b"));
    let fa2 = fa.clone();
    cx.update(move |cx| recording_launch(cx, &fa2));
    let (handle, mut vcx) = open_with(cx, |_| {}).await;
    wait_file(&fa);
    vcx.update(|_, cx| recording_launch(cx, &fb));
    press(&mut vcx, "cmd-d");
    assert_eq!(ids(&mut vcx, handle).len(), 2, "split happened");
    wait_file(&fb);
    for key in ["cmd-left", "cmd-right", "cmd-up", "cmd-down"] {
        press(&mut vcx, key);
    }
    settle_300(&mut vcx);
    assert_eq!(recorded(&fa), b"", "pane A got nothing");
    assert_eq!(recorded(&fb), b"", "pane B got nothing");
    // Four moves from B (second of two) end on B again.
    assert_recording_works(&mut vcx, &fb);
    assert_eq!(recorded(&fa), b"", "pane A still got nothing");
}

#[gpui::test]
async fn focus_keys_with_one_pane_do_nothing(cx: &mut TestAppContext) {
    install(cx);
    let dir = cx.update(|cx| home(cx));
    let file = dir.join("rec-one");
    let f2 = file.clone();
    cx.update(move |cx| recording_launch(cx, &f2));
    let (handle, mut vcx) = open_with(cx, |_| {}).await;
    wait_file(&file);
    let only = active(&mut vcx, handle);
    for key in ["cmd-left", "cmd-right", "cmd-up", "cmd-down"] {
        press(&mut vcx, key);
        assert_focused(&mut vcx, handle, only, key);
    }
    settle_300(&mut vcx);
    assert_eq!(recorded(&file), b"", "the program got nothing");
    assert_recording_works(&mut vcx, &file);
}

#[gpui::test]
async fn click_focuses_the_clicked_pane(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (a, b) = split_and_check_shells(&mut vcx, handle, "cmd-d");
    assert_focused(&mut vcx, handle, b, "after split");
    click_pane(&mut vcx, a);
    assert_focused(&mut vcx, handle, a, "click A");
    press(&mut vcx, "z enter");
    let av = view(&mut vcx, handle, a);
    wait_shown(&mut vcx, &av, "z in A", |r| {
        r.iter().any(|row| row.trim() == "z")
    });
    settle(&mut vcx);
    let bv = view(&mut vcx, handle, b);
    let rows = shown(&mut vcx, &bv);
    assert!(
        !rows.iter().any(|row| row.trim() == "z"),
        "B got no keys: {rows:#?}"
    );
}

/// Review Focus 4: after a nested close the cycle visits the survivors
/// only.
#[gpui::test]
async fn cycle_after_nested_close_visits_survivors(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    for key in ["cmd-d", "cmd-shift-d", "cmd-d"] {
        press(&mut vcx, key);
    }
    let all = ids(&mut vcx, handle);
    assert_eq!(all.len(), 4, "four panes: {all:?}");
    let (a, b, c, d) = (all[0], all[1], all[2], all[3]);
    assert_focused(&mut vcx, handle, d, "start");
    press(&mut vcx, "cmd-up");
    assert_focused(&mut vcx, handle, c, "cmd-up");
    press(&mut vcx, "cmd-w");
    assert_eq!(ids(&mut vcx, handle), vec![a, b, d]);
    assert_focused(&mut vcx, handle, d, "after closing C");
    for want in [a, b, d] {
        press(&mut vcx, "cmd-down");
        assert_focused(&mut vcx, handle, want, "cmd-down");
    }
}

/// Ruling P1-5: each tab remembers its focused pane (today's app sends
/// keys to the first pane after a tab switch).
#[gpui::test]
async fn tab_switch_keeps_each_tabs_focused_pane(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (a, b) = split_and_check_shells(&mut vcx, handle, "cmd-d");
    let _ = b;
    // Focus A with the click, then come back to B and to A with the keys,
    // so the remembered pane is the one the user chose last.
    click_pane(&mut vcx, a);
    assert_focused(&mut vcx, handle, a, "click A");
    press(&mut vcx, "cmd-t");
    assert_eq!(front(&mut vcx, handle), 1, "the new tab is in front");
    press(&mut vcx, "cmd-1");
    assert_eq!(front(&mut vcx, handle), 0, "tab 1 is in front");
    assert_focused(&mut vcx, handle, a, "back on tab 1");
    press(&mut vcx, "y enter");
    let av = view(&mut vcx, handle, a);
    wait_shown(&mut vcx, &av, "y in A", |r| {
        r.iter().any(|row| row.trim() == "y")
    });
}

#[gpui::test]
async fn title_bar_and_status_follow_the_focused_pane(cx: &mut TestAppContext) {
    use kimbo_next::tabs::CWD_POLL;
    install(cx);
    let (handle, mut vcx) = open_with(cx, shell_launch).await;
    let tmp = vcx.update(|_, cx| home(cx));
    for name in ["left", "right"] {
        std::fs::create_dir_all(tmp.join(name)).unwrap();
    }
    let a = active(&mut vcx, handle);
    press(&mut vcx, "cmd-d");
    let b = active(&mut vcx, handle);
    assert_ne!(a, b, "split happened");
    let (av, bv) = (view(&mut vcx, handle, a), view(&mut vcx, handle, b));
    write(&mut vcx, &av, &format!("cd {}", tmp.join("left").display()));
    write(
        &mut vcx,
        &bv,
        &format!("cd {}", tmp.join("right").display()),
    );
    let title = |vcx: &mut VisualTestContext| {
        draw(vcx);
        handle
            .update(vcx, |root, _, cx| {
                root.title_bar().read(cx).title().to_string()
            })
            .unwrap()
    };
    let wait_title = |vcx: &mut VisualTestContext, want: &str| {
        let deadline = Instant::now() + OUTPUT_WAIT;
        loop {
            vcx.executor().advance_clock(CWD_POLL);
            vcx.run_until_parked();
            let now = title(vcx);
            if now == want {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the title stayed {now:?}, want {want:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait_title(&mut vcx, "right");
    // Both shells have moved by now (A's cd went first).
    let a_moved = |vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| av.read(cx).pane().cwd())
            .is_some_and(|p| p.ends_with("left"))
    };
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !a_moved(&mut vcx) {
        assert!(Instant::now() < deadline, "A's shell never moved");
        std::thread::sleep(Duration::from_millis(20));
    }
    press(&mut vcx, "cmd-left");
    vcx.executor().advance_clock(CWD_POLL);
    vcx.run_until_parked();
    assert_eq!(
        title(&mut vcx),
        "left",
        "the title follows the focused pane"
    );
    let a_pid = pid(&mut vcx, &av);
    let info = handle
        .update(&mut vcx, |root, _, _| root.tabs().pane_info(0))
        .unwrap();
    assert_eq!(info.pid, a_pid, "status info is A's");
    let status = handle
        .update(&mut vcx, |root, _, _| root.status_text().cloned())
        .unwrap()
        .expect("status bar text");
    assert!(
        status.1.contains(&format!("pid {a_pid}")) && status.1.ends_with("left"),
        "the status bar shows A: {status:?}"
    );
}

/// Today's `setTabTitle` labels the tab with the latest title from any of
/// its panes.
#[gpui::test]
async fn title_from_any_pane_labels_the_tab(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (a, b) = split_and_check_shells(&mut vcx, handle, "cmd-d");
    assert_focused(&mut vcx, handle, b, "after split");
    let av = view(&mut vcx, handle, a);
    write(&mut vcx, &av, "\\033]2;from-a\\007");
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        settle(&mut vcx);
        let label = handle
            .update(&mut vcx, |root, _, _| root.tabs().label(0))
            .unwrap();
        if label == "from-a" {
            break;
        }
        assert!(Instant::now() < deadline, "the label stayed {label:?}");
    }
}

// ---------------------------------------------------------------------------
// Task 4 follow-up: a press on the focused pane
// ---------------------------------------------------------------------------

/// The pane turns on mouse reporting (X10 + SGR), then records its input.
fn mouse_recording_launch(cx: &mut gpui::App, file: &std::path::Path) {
    let mut launch = TerminalLaunch::isolated_sh(home(cx));
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "printf '\\033[?1000h\\033[?1006h'; stty raw -echo; cat > \"$0\"".into(),
        file.display().to_string(),
    ]);
    cx.set_global(launch);
}

/// Counts the window's notifications while it lives.
fn count_notifies(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> (std::rc::Rc<std::cell::Cell<usize>>, gpui::Subscription) {
    let root = handle.update(vcx, |_, _, cx| cx.entity()).unwrap();
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    let c = count.clone();
    let sub = vcx.update(|_, cx| cx.observe(&root, move |_, _| c.set(c.get() + 1)));
    (count, sub)
}

/// A press on the pane that already has focus does not notify the window
/// (no re-render, no autosave), and the terminal still gets it.
#[gpui::test]
async fn press_on_focused_pane_reaches_terminal_without_notifying(cx: &mut TestAppContext) {
    install(cx);
    let dir = cx.update(|cx| home(cx));
    let file = dir.join("rec");
    let f2 = file.clone();
    cx.update(move |cx| mouse_recording_launch(cx, &f2));
    let (handle, mut vcx) = open_with(cx, |_| {}).await;
    wait_file(&file);
    let a = active(&mut vcx, handle);
    assert_focused(&mut vcx, handle, a, "start");
    let at = pane_bounds(&mut vcx, a).center();
    let (count, _sub) = count_notifies(&mut vcx, handle);
    vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(count.get(), 0, "the press notified the window");
    vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !recorded(&file).starts_with(b"\x1b[<0;") {
        assert!(
            Instant::now() < deadline,
            "the terminal never reported the press: {:?}",
            String::from_utf8_lossy(&recorded(&file))
        );
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
    assert_focused(&mut vcx, handle, a, "after the press");
}

// ---------------------------------------------------------------------------
// Task 5: divider drags
// ---------------------------------------------------------------------------

/// The tab's splits in tree order (pre-order).
fn splits(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<SplitId> {
    fn walk(node: &Node, out: &mut Vec<SplitId>) {
        if let Node::Split(s) = node {
            out.push(s.id);
            walk(&s.first, out);
            walk(&s.second, out);
        }
    }
    handle
        .update(vcx, |root, _, _| {
            let mut out = Vec::new();
            walk(root.tabs().panes(0).tree().root(), &mut out);
            out
        })
        .unwrap()
}

fn divider_bounds(vcx: &mut VisualTestContext, split: SplitId) -> Bounds<Pixels> {
    draw(vcx);
    vcx.debug_bounds(selector(format!("pane-divider-{}", split.0)))
        .unwrap_or_else(|| panic!("pane-divider-{} was not laid out", split.0))
}

/// A drag with `button` from `from` to `to`: press, a first small move
/// (gpui starts a drag past 2 px), the move to `to`, release there.
fn drag_with(
    vcx: &mut VisualTestContext,
    button: MouseButton,
    from: Point<Pixels>,
    to: Point<Pixels>,
) {
    let none = Modifiers::none();
    vcx.simulate_mouse_down(from, button, none);
    let dx = if to.x > from.x {
        5.0
    } else if to.x < from.x {
        -5.0
    } else {
        0.0
    };
    let dy = if to.y > from.y {
        5.0
    } else if to.y < from.y {
        -5.0
    } else {
        0.0
    };
    vcx.simulate_mouse_move(point(from.x + px(dx), from.y + px(dy)), Some(button), none);
    vcx.simulate_mouse_move(to, Some(button), none);
    vcx.simulate_mouse_up(to, button, none);
    draw(vcx);
}

/// Drags `split`'s divider by (`dx`, `dy`) with the primary button.
fn drag_divider(vcx: &mut VisualTestContext, split: SplitId, dx: f32, dy: f32) {
    let from = divider_bounds(vcx, split).center();
    drag_with(
        vcx,
        MouseButton::Left,
        from,
        point(from.x + px(dx), from.y + px(dy)),
    );
}

/// The engine of pane `id` has the grid its last frame's area holds.
fn assert_grid_fits(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    id: PaneId,
) -> (u16, u16) {
    let v = view(vcx, handle, id);
    let (engine, want) = vcx.update(|_, cx| {
        let view = v.read(cx);
        let area = view.grid_area().expect("drawn");
        (
            view.pane().engine().size(),
            grid_for(area, view.cell_size()),
        )
    });
    assert_eq!(engine, want, "pane {id:?}: engine grid vs its area");
    engine
}

async fn open_split_1280(
    cx: &mut TestAppContext,
    launch: fn(&mut gpui::App),
    keys: &str,
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    PaneId,
    PaneId,
    SplitId,
) {
    let (handle, mut vcx) = open_with(cx, launch).await;
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle_grid(&mut vcx);
    press(&mut vcx, keys);
    settle_grid(&mut vcx);
    let all = ids(&mut vcx, handle);
    assert_eq!(all.len(), 2, "two panes: {all:?}");
    let s = splits(&mut vcx, handle);
    assert_eq!(s.len(), 1);
    (handle, vcx, all[0], all[1], s[0])
}

fn width(b: Bounds<Pixels>) -> f32 {
    f32::from(b.size.width)
}

fn height(b: Bounds<Pixels>) -> f32 {
    f32::from(b.size.height)
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0
}

/// `stty size` in a plain `sh` pane shows the engine's rows and columns:
/// the PTY has the pane's own size.
fn assert_pty_size(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, id: PaneId) {
    let v = view(vcx, handle, id);
    let (cols, rows) = grid(vcx, &v);
    write(vcx, &v, "stty size");
    let want = format!("{rows} {cols}");
    wait_shown(vcx, &v, &format!("stty size = {want}"), |r| {
        r.iter().any(|row| row.trim() == want)
    });
}

#[gpui::test]
async fn dragging_divider_moves_it_and_resizes_both_grids(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, a, b, s) = open_split_1280(cx, shell_launch, "cmd-d").await;
    let (a0, b0) = (pane_bounds(&mut vcx, a), pane_bounds(&mut vcx, b));
    let grids0 = (
        assert_grid_fits(&mut vcx, handle, a),
        assert_grid_fits(&mut vcx, handle, b),
    );
    drag_divider(&mut vcx, s, 200.0, 0.0);
    let (a1, b1) = (pane_bounds(&mut vcx, a), pane_bounds(&mut vcx, b));
    assert!(
        near(width(a1), width(a0) + 200.0),
        "A grew by 200: {a0:?} -> {a1:?}"
    );
    assert!(
        near(f32::from(a1.left()), f32::from(a0.left())),
        "A's left stays"
    );
    assert!(
        near(f32::from(b1.left()), f32::from(b0.left()) + 200.0),
        "B's left moved by 200: {b0:?} -> {b1:?}"
    );
    assert!(
        near(f32::from(b1.right()), f32::from(b0.right())),
        "B's right stays"
    );
    settle_grid(&mut vcx);
    let ga = assert_grid_fits(&mut vcx, handle, a);
    let gb = assert_grid_fits(&mut vcx, handle, b);
    assert!(
        ga.0 > grids0.0 .0,
        "A has more columns: {grids0:?} -> {ga:?}"
    );
    assert!(
        gb.0 < grids0.1 .0,
        "B has fewer columns: {grids0:?} -> {gb:?}"
    );
    assert_pty_size(&mut vcx, handle, a);
    assert_pty_size(&mut vcx, handle, b);
}

#[gpui::test]
async fn divider_drag_stops_at_80px(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx, a, b, s) = open_split_1280(cx, script_launch, "cmd-d").await;
    drag_divider(&mut vcx, s, -2000.0, 0.0);
    let a1 = pane_bounds(&mut vcx, a);
    assert!(near(width(a1), MIN_PANE), "A stops at 80 px: {a1:?}");
    drag_divider(&mut vcx, s, 4000.0, 0.0);
    let b1 = pane_bounds(&mut vcx, b);
    assert!(near(width(b1), MIN_PANE), "B stops at 80 px: {b1:?}");
}

/// Review Focus 5: dragged past the window's edge and released outside
/// it, the divider clamps and the drag ends.
#[gpui::test]
async fn drag_past_edge_clamps_and_ends(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx, a, _b, s) = open_split_1280(cx, script_launch, "cmd-d").await;
    let from = divider_bounds(&mut vcx, s).center();
    drag_with(&mut vcx, MouseButton::Left, from, point(px(-500.0), from.y));
    let a1 = pane_bounds(&mut vcx, a);
    assert!(near(width(a1), MIN_PANE), "A clamps at 80 px: {a1:?}");
    vcx.simulate_mouse_move(point(px(640.0), px(400.0)), None, Modifiers::none());
    draw(&mut vcx);
    let a2 = pane_bounds(&mut vcx, a);
    assert_eq!(a2, a1, "the drag ended at the release");
}

/// Only the primary button drags (today: `e.button !== 0` returns). A
/// press on the divider focuses no pane.
#[gpui::test]
async fn secondary_button_does_not_drag(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, a, b, s) = open_split_1280(cx, script_launch, "cmd-d").await;
    let (a0, b0) = (pane_bounds(&mut vcx, a), pane_bounds(&mut vcx, b));
    click_pane(&mut vcx, a);
    assert_focused(&mut vcx, handle, a, "click A");
    let from = divider_bounds(&mut vcx, s).center();
    drag_with(
        &mut vcx,
        MouseButton::Right,
        from,
        point(from.x + px(200.0), from.y),
    );
    assert_eq!(pane_bounds(&mut vcx, a), a0, "A unchanged");
    assert_eq!(pane_bounds(&mut vcx, b), b0, "B unchanged");
    assert_focused(&mut vcx, handle, a, "after a right press on the divider");
}

/// A press in the divider's grab area, also where it overlaps a pane,
/// starts a drag: it does not focus that pane and does not reach its
/// terminal.
#[gpui::test]
async fn divider_press_does_not_focus_or_click_a_pane(cx: &mut TestAppContext) {
    install(cx);
    let dir = cx.update(|cx| home(cx));
    let (fa, fb) = (dir.join("rec-a"), dir.join("rec-b"));
    let fa2 = fa.clone();
    cx.update(move |cx| mouse_recording_launch(cx, &fa2));
    let (handle, mut vcx) = open_with(cx, |_| {}).await;
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle_grid(&mut vcx);
    wait_file(&fa);
    vcx.update(|_, cx| mouse_recording_launch(cx, &fb));
    press(&mut vcx, "cmd-shift-d");
    wait_file(&fb);
    settle_grid(&mut vcx);
    let (a, b) = {
        let all = ids(&mut vcx, handle);
        (all[0], all[1])
    };
    let s = splits(&mut vcx, handle)[0];
    assert_focused(&mut vcx, handle, b, "after split");
    let a0 = pane_bounds(&mut vcx, a);
    let line = divider_bounds(&mut vcx, s);
    // 3 px above the line: inside A, inside the grab area.
    let from = point(line.center().x, line.top() - px(3.0));
    assert!(
        a0.contains(&from),
        "the press point {from:?} is in A {a0:?}"
    );
    drag_with(
        &mut vcx,
        MouseButton::Left,
        from,
        point(from.x, from.y + px(100.0)),
    );
    assert_focused(&mut vcx, handle, b, "after the divider drag");
    let a1 = pane_bounds(&mut vcx, a);
    assert!(
        near(height(a1), height(a0) + 100.0),
        "A grew: {a0:?} -> {a1:?}"
    );
    settle_300(&mut vcx);
    assert_eq!(recorded(&fa), b"", "A's terminal got nothing");
    assert_eq!(recorded(&fb), b"", "B's terminal got nothing");
}

/// Shared state, two splits: a drag moves only its own split.
#[gpui::test]
async fn nested_drag_moves_only_its_split(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle_grid(&mut vcx);
    let (a, b, c) = three_panes(&mut vcx, handle);
    let s = splits(&mut vcx, handle);
    assert_eq!(s.len(), 2, "outer and inner split");
    let (outer, inner) = (s[0], s[1]);
    let (a0, b0, c0) = (
        pane_bounds(&mut vcx, a),
        pane_bounds(&mut vcx, b),
        pane_bounds(&mut vcx, c),
    );
    let outer0 = divider_bounds(&mut vcx, outer);
    drag_divider(&mut vcx, inner, 0.0, 100.0);
    let (a1, b1, c1) = (
        pane_bounds(&mut vcx, a),
        pane_bounds(&mut vcx, b),
        pane_bounds(&mut vcx, c),
    );
    assert!(
        near(height(b1), height(b0) + 100.0),
        "B taller: {b0:?} -> {b1:?}"
    );
    assert!(
        near(height(c1), height(c0) - 100.0),
        "C shorter: {c0:?} -> {c1:?}"
    );
    assert_eq!(a1, a0, "A unchanged");
    assert_eq!(
        divider_bounds(&mut vcx, outer),
        outer0,
        "outer divider unchanged"
    );
}

#[gpui::test]
async fn window_resize_refits_every_pane(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle_grid(&mut vcx);
    let (a, b, c) = three_panes(&mut vcx, handle);
    let outer = splits(&mut vcx, handle)[0];
    // Off the middle, so a kept ratio is not the default one.
    drag_divider(&mut vcx, outer, 150.0, 0.0);
    let share = |vcx: &mut VisualTestContext| {
        let (a, b) = (pane_bounds(vcx, a), pane_bounds(vcx, b));
        (width(a), f32::from(b.right() - a.left()))
    };
    let (aw, area) = share(&mut vcx);
    assert!(
        near(aw, (area - 1.0) / 2.0 + 150.0),
        "the drag moved A's edge: {aw} of {area}"
    );
    let ratio = aw / area;
    vcx.simulate_resize(size(px(900.0), px(600.0)));
    settle_grid(&mut vcx);
    let (aw2, area2) = share(&mut vcx);
    assert!(area2 < area, "the area shrank: {area} -> {area2}");
    assert!(
        near(aw2, ratio * area2),
        "A keeps its share: {aw}/{area} -> {aw2}/{area2}"
    );
    for id in [a, b, c] {
        assert_grid_fits(&mut vcx, handle, id);
    }
}

#[gpui::test]
async fn pane_at_bottom_stays_at_bottom_after_drag(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx, a, b, s) = open_split_1280(cx, script_launch, "cmd-shift-d").await;
    let (av, bv) = (view(&mut vcx, handle, a), view(&mut vcx, handle, b));
    let fill = |vcx: &mut VisualTestContext, v: &Entity<TerminalView>, tag: &str| {
        let text: String = (0..200).map(|i| format!("{tag} {i}\\n\n")).collect();
        vcx.update(|_, cx| v.read(cx).pane().write(text.as_bytes()));
        let last = format!("{tag} 199");
        wait_shown(vcx, v, &last, |r| has(r, &last));
    };
    fill(&mut vcx, &av, "a");
    fill(&mut vcx, &bv, "b");
    let offset = |vcx: &mut VisualTestContext, v: &Entity<TerminalView>| {
        vcx.update(|_, cx| v.read(cx).viewport_offset())
    };
    let last_text_row = |rows: &[String]| {
        rows.iter()
            .rposition(|r| !r.trim().is_empty())
            .map(|i| (i, rows[i].trim().to_string()))
    };
    assert_eq!(offset(&mut vcx, &av), 0);

    // A shrinks: its rows go into history, and it still shows the bottom.
    let rows_before = grid(&mut vcx, &av).1;
    drag_divider(&mut vcx, s, 0.0, -120.0);
    settle_grid(&mut vcx);
    assert!(grid(&mut vcx, &av).1 < rows_before, "A lost rows");
    let rows = shown(&mut vcx, &av);
    assert_eq!(offset(&mut vcx, &av), 0, "A stays at the bottom");
    assert_eq!(
        last_text_row(&rows),
        Some((rows.len() - 2, "a 199".to_string())),
        "A shows its last line just above the cursor row: {rows:#?}"
    );

    let row_ids = vcx.update(|_, cx| bv.read(cx).pane().engine().capabilities().row_ids);
    assert!(row_ids, "the default engine (kimbo-vt) has row ids");
    vcx.update(|_, cx| {
        bv.update(cx, |v, cx| {
            v.scroll_lines(10);
            cx.notify();
        })
    });
    draw(&mut vcx);
    let top = shown(&mut vcx, &bv)[0].clone();
    assert!(
        top.starts_with("b "),
        "B's top row is a filled line: {top:?}"
    );
    // B shrinks (rows it showed go into history): the scrolled back
    // viewport still starts at the same row.
    let rows_before = grid(&mut vcx, &bv).1;
    drag_divider(&mut vcx, s, 0.0, 240.0);
    settle_grid(&mut vcx);
    assert!(grid(&mut vcx, &bv).1 < rows_before, "B lost rows");
    assert_eq!(
        shown(&mut vcx, &bv)[0],
        top,
        "B's top row stays the same text"
    );
    assert!(offset(&mut vcx, &bv) > 0, "B stays scrolled back");
}

/// The divider's grab area shows the resize cursor along its split
/// (today: `col-resize` / `row-resize`), and keeps it during the drag.
/// (gpui exposes the cursor of a live drag; the hover cursor is the same
/// element's style.)
#[gpui::test]
async fn divider_drag_shows_resize_cursor(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle_grid(&mut vcx);
    let (_a, _b, _c) = three_panes(&mut vcx, handle);
    let s = splits(&mut vcx, handle);
    let none = Modifiers::none();
    for (split, want) in [
        (s[0], gpui::CursorStyle::ResizeLeftRight),
        (s[1], gpui::CursorStyle::ResizeUpDown),
    ] {
        let from = divider_bounds(&mut vcx, split).center();
        vcx.simulate_mouse_down(from, MouseButton::Left, none);
        vcx.simulate_mouse_move(
            point(from.x + px(5.0), from.y + px(5.0)),
            Some(MouseButton::Left),
            none,
        );
        let cursor = vcx.update(|_, cx| cx.active_drag_cursor_style());
        vcx.simulate_mouse_up(
            point(from.x + px(5.0), from.y + px(5.0)),
            MouseButton::Left,
            none,
        );
        assert_eq!(cursor, Some(want), "split {split:?}");
        assert!(
            !vcx.update(|_, cx| cx.has_active_drag()),
            "the release ends the drag"
        );
    }
}
