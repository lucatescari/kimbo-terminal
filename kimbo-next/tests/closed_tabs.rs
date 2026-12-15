//! Reopen Closed Tab (⌘⇧T) on the gpui test platform: a closed tab comes
//! back where it was, with its splits, its scrollback (then the reopened
//! separator), its names and, when Claude ran in a pane, the resume hint.
//!
//! Every pane runs a real interactive `/bin/sh` with an empty `ENV` and a
//! temporary `HOME` ([`TerminalLaunch::isolated_sh`]). Keys go in through
//! `simulate_keystrokes` (no System Events). What the tests check is what
//! the user would see: the rows each reopened pane's engine holds, the tab
//! row's order and the folder each reopened shell runs in.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, WindowHandle,
};
use kimbo_next::engine::conformance::row_text;
use kimbo_next::panes::{Node, SplitDirection};
use kimbo_next::{
    open_main_window, KimboWindow, ReopenClosedTab, TabId, TerminalLaunch, TerminalView,
};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);
const SEPARATOR_ROW: &str = "─── reopened from closed tab ───";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Interactive `/bin/sh` panes, 250 columns wide (a separator never wraps).
/// Returns the temporary `HOME`.
fn install(cx: &mut TestAppContext) -> PathBuf {
    // The panes' reader threads wake the views from outside the test
    // scheduler.
    cx.executor().allow_parking();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-closed-tabs-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("temp HOME");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 250;
    launch.pane.rows = 24;
    launch.fit_to_window = false;
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home.clone()));
    });
    home
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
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

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn tab_ids(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<TabId> {
    handle
        .update(vcx, |root, _, _| {
            (0..root.tabs().len())
                .map(|ix| root.tabs().id(ix))
                .collect()
        })
        .expect("window open")
}

fn active(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().active())
        .expect("window open")
}

/// Tab `tab`'s pane views in leaf order.
fn views(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    tab: usize,
) -> Vec<Entity<TerminalView>> {
    handle
        .update(vcx, |root, _, _| {
            let panes = root.tabs().panes(tab);
            panes
                .ids()
                .into_iter()
                .map(|id| panes.view(id).expect("pane").clone())
                .collect()
        })
        .expect("window open")
}

fn type_line(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, line: &str) {
    let ok = vcx.update(|_, cx| view.read(cx).pane().write(format!("{line}\n").as_bytes()));
    assert!(ok, "the pane took the input");
}

/// Every row the engine holds, history first.
fn engine_rows(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| {
        let engine = view.read(cx).pane().engine();
        let (_, rows) = engine.size();
        let top = -(engine.history_len() as isize);
        (top..rows as isize)
            .map(|y| row_text(&**engine, y).unwrap_or_default())
            .collect()
    })
}

fn row_index(rows: &[String], text: &str) -> Option<usize> {
    rows.iter().position(|r| r.trim_end() == text)
}

/// Waits until a row of `view` reads exactly `text`.
fn wait_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, text: &str) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        vcx.run_until_parked();
        let rows = engine_rows(vcx, view);
        if row_index(&rows, text).is_some() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the engine never held a row {text:?}: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Prints `marker` on its own row in `view` and waits for it.
fn print_marker(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, marker: &str) {
    type_line(vcx, view, &format!("printf '%s\\n' {marker}"));
    wait_row(vcx, view, marker);
}

/// Waits until the window's closed-tab captures have all ended and its
/// stack holds `n` entries.
fn wait_closed(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, n: usize) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        vcx.run_until_parked();
        let (len, pending) = handle
            .update(vcx, |root, _, _| {
                (root.closed_tab_count(), root.closed_captures_pending())
            })
            .expect("window open");
        if len == n && !pending {
            draw(vcx);
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the closed stack never held {n} entries (has {len}, pending {pending})"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn close_tab(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) {
    handle
        .update(vcx, |root, window, cx| root.close_tab(ix, window, cx))
        .expect("window open");
    vcx.run_until_parked();
}

fn reopen(vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes("cmd-shift-t");
    vcx.run_until_parked();
    draw(vcx);
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Waits until `view`'s shell runs in `dir` (asked of the OS).
fn wait_cwd(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, dir: &Path) {
    let want = canonical(dir);
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        vcx.run_until_parked();
        let cwd = vcx.update(|_, cx| view.read(cx).pane().cwd());
        if cwd.as_deref().map(canonical) == Some(want.clone()) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the shell never ran in {want:?}: {cwd:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The tab's root split: its direction and ratio.
fn root_split(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    tab: usize,
) -> Option<(SplitDirection, f32, gpui::Bounds<gpui::Pixels>)> {
    let found = handle
        .update(vcx, |root, _, _| {
            match root.tabs().panes(tab).tree().root() {
                Node::Split(s) => Some((s.direction, s.ratio, s.id)),
                Node::Leaf(_) => None,
            }
        })
        .expect("window open")?;
    draw(vcx);
    let name: &'static str = Box::leak(format!("pane-divider-{}", found.2 .0).into_boxed_str());
    let bounds = vcx.debug_bounds(name).unwrap_or_default();
    Some((found.0, found.1, bounds))
}

/// Drags the tab in front's root divider down by `dy`.
fn drag_root_divider(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, dy: f32) {
    let tab = active(vcx, handle);
    let (_, _, bounds) = root_split(vcx, handle, tab).expect("a split");
    let from = bounds.center();
    let none = Modifiers::none();
    vcx.simulate_mouse_down(from, MouseButton::Left, none);
    vcx.simulate_mouse_move(
        point(from.x, from.y + px(5.0)),
        Some(MouseButton::Left),
        none,
    );
    let to = point(from.x, from.y + px(dy));
    vcx.simulate_mouse_move(to, Some(MouseButton::Left), none);
    vcx.simulate_mouse_up(to, MouseButton::Left, none);
    draw(vcx);
}

/// Tabs [a, b, c]; b is split Down (its divider dragged off the middle)
/// in a folder of its own, and its top pane printed `top-marker`. Closing
/// b leaves [a, c]; ⌘⇧T gives [a, b', c] with b' in front, split Down at
/// the same ratio, the top pane's rows holding `top-marker` then the
/// reopened separator, and each pane's shell in b's folder.
#[gpui::test]
async fn reopen_rebuilds_splits_scrollback_and_position(cx: &mut TestAppContext) {
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let before = tab_ids(&mut vcx, handle);
    assert_eq!(before.len(), 3);
    vcx.simulate_keystrokes("cmd-2");
    vcx.run_until_parked();
    let bdir = home.join("b-folder");
    std::fs::create_dir_all(&bdir).unwrap();
    let top = views(&mut vcx, handle, 1).remove(0);
    type_line(&mut vcx, &top, "cd \"$HOME/b-folder\"");
    wait_cwd(&mut vcx, &top, &bdir);
    vcx.simulate_keystrokes("cmd-shift-d");
    vcx.run_until_parked();
    drag_root_divider(&mut vcx, handle, 60.0);
    let (direction, ratio, _) = root_split(&mut vcx, handle, 1).expect("b is split");
    assert_eq!(direction, SplitDirection::Down);
    assert!((ratio - 0.5).abs() > 0.02, "the drag moved the divider");
    let panes = views(&mut vcx, handle, 1);
    assert_eq!(panes.len(), 2);
    wait_cwd(&mut vcx, &panes[1], &bdir);
    print_marker(&mut vcx, &panes[0], "top-marker");

    close_tab(&mut vcx, handle, 1);
    assert_eq!(tab_ids(&mut vcx, handle), vec![before[0], before[2]]);
    wait_closed(&mut vcx, handle, 1);

    reopen(&mut vcx);
    let after = tab_ids(&mut vcx, handle);
    assert_eq!(after.len(), 3, "the tab came back: {after:?}");
    assert_eq!((after[0], after[2]), (before[0], before[2]), "a and c kept");
    assert_eq!(active(&mut vcx, handle), 1, "b' is in front");
    let (direction, reopened_ratio, _) = root_split(&mut vcx, handle, 1).expect("b' is split");
    assert_eq!(direction, SplitDirection::Down);
    assert!(
        (reopened_ratio - ratio).abs() < 1e-4,
        "same ratio: {reopened_ratio} vs {ratio}"
    );
    let panes = views(&mut vcx, handle, 1);
    assert_eq!(panes.len(), 2);
    wait_row(&mut vcx, &panes[0], SEPARATOR_ROW);
    let rows = engine_rows(&mut vcx, &panes[0]);
    let marker = row_index(&rows, "top-marker").expect("top-marker replayed");
    let sep = row_index(&rows, SEPARATOR_ROW).expect("separator");
    assert!(marker < sep, "marker then separator: {rows:#?}");
    for pane in &panes {
        wait_cwd(&mut vcx, pane, &bdir);
    }
}

/// A closed tab keeps the user's name and its title override.
#[gpui::test]
async fn reopen_keeps_title_override_and_name(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    handle
        .update(&mut vcx, |root, _, cx| {
            root.set_tab_names(1, Some("my name".into()), Some("fixed title".into()), cx)
        })
        .unwrap();
    close_tab(&mut vcx, handle, 1);
    wait_closed(&mut vcx, handle, 1);
    reopen(&mut vcx);
    let (len, user, title, label) = handle
        .update(&mut vcx, |root, _, _| {
            let t = root.tabs();
            (
                t.len(),
                t.user_name(1).map(str::to_string),
                t.title_override(1).map(str::to_string),
                t.label(1),
            )
        })
        .unwrap();
    assert_eq!(len, 2);
    assert_eq!(user.as_deref(), Some("my name"));
    assert_eq!(title.as_deref(), Some("fixed title"));
    assert_eq!(label, "my name", "the tab row shows the user's name");
}

/// Twelve tabs closed (markers 1 to 12): ten reopens give markers 12 down
/// to 3, newest first; the eleventh does nothing.
#[gpui::test]
async fn stack_is_lifo_and_holds_ten(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    for k in 1..=12 {
        vcx.simulate_keystrokes("cmd-t");
        vcx.run_until_parked();
        let ix = active(&mut vcx, handle);
        let pane = views(&mut vcx, handle, ix).remove(0);
        print_marker(&mut vcx, &pane, &format!("mark-{k}"));
    }
    assert_eq!(tab_ids(&mut vcx, handle).len(), 13);
    for k in 1..=12 {
        // Marker k's tab is always at index 1 once 1..k-1 are closed.
        close_tab(&mut vcx, handle, 1);
        wait_closed(&mut vcx, handle, k.min(10));
    }
    assert_eq!(tab_ids(&mut vcx, handle).len(), 1);
    for k in (3..=12).rev() {
        reopen(&mut vcx);
        let ix = active(&mut vcx, handle);
        let pane = views(&mut vcx, handle, ix).remove(0);
        wait_row(&mut vcx, &pane, SEPARATOR_ROW);
        let rows = engine_rows(&mut vcx, &pane);
        assert!(
            row_index(&rows, &format!("mark-{k}")).is_some(),
            "reopen gave mark-{k}: {rows:#?}"
        );
    }
    let count = tab_ids(&mut vcx, handle).len();
    assert_eq!(count, 11);
    reopen(&mut vcx);
    assert_eq!(
        tab_ids(&mut vcx, handle).len(),
        count,
        "nothing left to reopen"
    );
}

#[gpui::test]
async fn reopen_with_nothing_closed_does_nothing(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let before = tab_ids(&mut vcx, handle);
    reopen(&mut vcx);
    vcx.update(|window, cx| window.dispatch_action(Box::new(ReopenClosedTab), cx));
    vcx.run_until_parked();
    assert_eq!(tab_ids(&mut vcx, handle), before);
}

/// Two entries and ⌘⇧T twice in the same tick: exactly two tabs come
/// back, each with its own marker.
#[gpui::test]
async fn double_press_reopens_once_per_entry(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    for k in 1..=2 {
        vcx.simulate_keystrokes("cmd-t");
        vcx.run_until_parked();
        let ix = active(&mut vcx, handle);
        let pane = views(&mut vcx, handle, ix).remove(0);
        print_marker(&mut vcx, &pane, &format!("dbl-{k}"));
    }
    close_tab(&mut vcx, handle, 2);
    close_tab(&mut vcx, handle, 1);
    wait_closed(&mut vcx, handle, 2);
    assert_eq!(tab_ids(&mut vcx, handle).len(), 1);
    vcx.update(|window, cx| {
        window.dispatch_action(Box::new(ReopenClosedTab), cx);
        window.dispatch_action(Box::new(ReopenClosedTab), cx);
        window.dispatch_action(Box::new(ReopenClosedTab), cx);
    });
    vcx.run_until_parked();
    draw(&mut vcx);
    assert_eq!(tab_ids(&mut vcx, handle).len(), 3, "one tab per entry");
    let mut found = Vec::new();
    for ix in 1..3 {
        let pane = views(&mut vcx, handle, ix).remove(0);
        wait_row(&mut vcx, &pane, SEPARATOR_ROW);
        let rows = engine_rows(&mut vcx, &pane);
        for k in 1..=2 {
            if row_index(&rows, &format!("dbl-{k}")).is_some() {
                found.push(k);
            }
        }
    }
    found.sort();
    assert_eq!(found, vec![1, 2], "each marker once");
}

const CLAUDE_ID: &str = "0b7f0d1e-1111-2222-3333-444455556666";

/// Whether a process with `needle` in its arguments runs.
fn process_running(needle: &str) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-axo", "args="])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l.contains(needle))
}

/// A pane running a process named `claude` with `--resume <id>`: the
/// reopened pane shows today's resume hint.
#[gpui::test]
async fn claude_resume_hint_is_shown(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let pane = views(&mut vcx, handle, 1).remove(0);
    print_marker(&mut vcx, &pane, "claude-tab");
    type_line(
        &mut vcx,
        &pane,
        &format!("(exec -a claude /bin/bash -c 'sleep 1000; :' _ --resume {CLAUDE_ID}) &"),
    );
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !process_running(&format!("--resume {CLAUDE_ID}")) {
        assert!(Instant::now() < deadline, "the fake claude never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    close_tab(&mut vcx, handle, 1);
    wait_closed(&mut vcx, handle, 1);
    reopen(&mut vcx);
    let pane = views(&mut vcx, handle, 1).remove(0);
    let hint = format!("   ↳ claude was running here · resume: claude --resume {CLAUDE_ID}");
    wait_row(&mut vcx, &pane, &hint);
    let rows = engine_rows(&mut vcx, &pane);
    let sep = row_index(&rows, SEPARATOR_ROW).expect("separator");
    let at = row_index(&rows, &hint).expect("hint");
    assert!(sep < at, "separator then hint: {rows:#?}");
}

/// A tab closed in window A is not reopened by ⌘⇧T in window B; in A it
/// is.
#[gpui::test]
async fn closed_tabs_belong_to_their_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.simulate_keystrokes("cmd-t");
    vcx_a.run_until_parked();
    close_tab(&mut vcx_a, a, 1);
    wait_closed(&mut vcx_a, a, 1);
    let b_before = tab_ids(&mut vcx_b, b);

    vcx_b.update(|window, _| window.activate_window());
    draw(&mut vcx_b);
    reopen(&mut vcx_b);
    assert_eq!(tab_ids(&mut vcx_b, b), b_before, "B unchanged");
    let b_closed = b
        .update(&mut vcx_b, |root, _, _| root.closed_tab_count())
        .unwrap();
    assert_eq!(b_closed, 0);
    assert_eq!(
        a.update(&mut vcx_a, |root, _, _| root.closed_tab_count())
            .unwrap(),
        1,
        "A's entry is still there"
    );

    vcx_a.update(|window, _| window.activate_window());
    draw(&mut vcx_a);
    reopen(&mut vcx_a);
    assert_eq!(tab_ids(&mut vcx_a, a).len(), 2, "A reopened its tab");
    assert_eq!(tab_ids(&mut vcx_b, b), b_before, "B still unchanged");
}

/// File > Reopen Closed Tab is enabled only while the window's stack has
/// an entry (gpui validates menu items with `is_action_available`).
#[gpui::test]
async fn menu_item_follows_the_stack(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    // Asked of the window itself, as the menu's validation does for the
    // window in front (inside `vcx.update` the window is checked out, so
    // `App::is_action_available` would not see it).
    let available = |vcx: &mut VisualTestContext| {
        draw(vcx);
        vcx.update(|window, cx| window.is_action_available(&ReopenClosedTab, cx))
    };
    assert!(!available(&mut vcx), "disabled at start");
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    close_tab(&mut vcx, handle, 1);
    wait_closed(&mut vcx, handle, 1);
    assert!(available(&mut vcx), "enabled after a close");
    reopen(&mut vcx);
    assert_eq!(tab_ids(&mut vcx, handle).len(), 2);
    assert!(!available(&mut vcx), "disabled after the reopen");
}

/// Closes tab `ix` and, before its capture can end (no executor run in
/// between), draws the next frame and presses ⌘⇧T, as a user does who
/// presses it at once. Then lets everything finish.
fn close_and_reopen_at_once(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    ix: usize,
) {
    handle
        .update(vcx, |root, window, cx| root.close_tab(ix, window, cx))
        .expect("window open");
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            window.is_action_available(&ReopenClosedTab, cx),
            "⌘⇧T is live while the close is captured"
        );
        window.dispatch_action(Box::new(ReopenClosedTab), cx);
    });
    vcx.run_until_parked();
    draw(vcx);
}

/// The active tab's first pane holds `marker`.
fn active_has(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, marker: &str) {
    let ix = active(vcx, handle);
    let pane = views(vcx, handle, ix).remove(0);
    wait_row(vcx, &pane, SEPARATOR_ROW);
    let rows = engine_rows(vcx, &pane);
    assert!(
        row_index(&rows, marker).is_some(),
        "the reopened tab is {marker}: {rows:#?}"
    );
}

/// ⌘⇧T pressed while the tab just closed is still being captured brings
/// that tab back, not the one closed before it.
#[gpui::test]
async fn reopen_during_capture_brings_back_the_tab_just_closed(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    for name in ["older-b", "newest-c"] {
        vcx.simulate_keystrokes("cmd-t");
        vcx.run_until_parked();
        let ix = active(&mut vcx, handle);
        let pane = views(&mut vcx, handle, ix).remove(0);
        print_marker(&mut vcx, &pane, name);
    }
    close_tab(&mut vcx, handle, 1);
    wait_closed(&mut vcx, handle, 1);
    close_and_reopen_at_once(&mut vcx, handle, 1);
    wait_closed(&mut vcx, handle, 1);
    assert_eq!(tab_ids(&mut vcx, handle).len(), 2);
    active_has(&mut vcx, handle, "newest-c");
}

/// With nothing closed before, the press during the capture is not lost.
#[gpui::test]
async fn reopen_during_first_capture_is_not_lost(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let pane = views(&mut vcx, handle, 1).remove(0);
    print_marker(&mut vcx, &pane, "only-c");
    close_and_reopen_at_once(&mut vcx, handle, 1);
    wait_closed(&mut vcx, handle, 0);
    assert_eq!(tab_ids(&mut vcx, handle).len(), 2, "the tab came back");
    active_has(&mut vcx, handle, "only-c");
}
