//! The click that activates a background window, and the folder a new tab
//! starts in, on the gpui test platform.
//!
//! Every pane runs a real `/bin/sh` with an empty `ENV` and a temporary
//! `HOME`. The click tests' programs turn on mouse reporting (mode 1000)
//! with echo and echoctl, so a report shows on their screen as `^[[M`.
//! Clicks go in through `simulate_mouse_down` / `simulate_mouse_up` and
//! keys through `simulate_keystrokes` (no System Events). The window's
//! activation is gpui's test platform's (`activate_window`,
//! `deactivate_window`); the guard runs on the test clock.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, Bounds, Entity, Modifiers, MouseButton, MouseDownEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, WindowHandle,
};
use kimbo_next::chrome::tab_row::{tab_close_selector, tab_selector};
use kimbo_next::engine::conformance::row_text;
use kimbo_next::panes::PaneId;
use kimbo_next::{open_main_window, KimboWindow, TabId, TerminalLaunch, TerminalView};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

const IDLE: &str = "stty -echo; exec cat >/dev/null";

/// Mouse reporting on, every byte the program gets echoed (ESC as `^[`).
const MOUSE_SCRIPT: &str =
    "stty -icanon echo echoctl; printf '\\033[?1000hready\\n'; exec cat >/dev/null";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Panes run `script` (`None`: an interactive `/bin/sh`). Returns the
/// temporary `HOME`.
fn install(cx: &mut TestAppContext, script: Option<&str>) -> PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-tabs-more-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    // Wide enough for a temp folder path on one row.
    launch.pane.cols = 250;
    launch.pane.rows = 24;
    if let Some(script) = script {
        launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    }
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

/// The tab row's motion played out: a frame (which starts it), the clock
/// past a tab's slide, a frame.
fn settle(vcx: &mut VisualTestContext) {
    draw(vcx);
    vcx.executor()
        .advance_clock(kimbo_next::chrome::tab_motion::TAB_SLIDE + Duration::from_millis(20));
    vcx.run_until_parked();
    draw(vcx);
}

fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

fn bounds(vcx: &mut VisualTestContext, name: String) -> Bounds<Pixels> {
    draw(vcx);
    vcx.debug_bounds(selector(name.clone()))
        .unwrap_or_else(|| panic!("{name} was not laid out"))
}

fn ids(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, tab: usize) -> Vec<PaneId> {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(tab).ids())
        .expect("window open")
}

fn active_pane(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> PaneId {
    handle
        .update(vcx, |root, _, _| {
            root.tabs().panes(root.tabs().active()).active()
        })
        .expect("window open")
}

fn view(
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

fn tab_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().len())
        .expect("window open")
}

/// The engine's screen rows.
fn screen(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| {
        let engine = view.read(cx).pane().engine();
        let rows = engine.size().1;
        (0..rows as isize)
            .map(|y| row_text(&**engine, y).unwrap_or_default())
            .collect()
    })
}

fn wait_screen(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        let rows = screen(vcx, view);
        if pred(&rows) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the pane never showed {what}; it shows: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn reported(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> bool {
    std::thread::sleep(Duration::from_millis(200));
    vcx.run_until_parked();
    screen(vcx, view).iter().any(|r| r.contains("^[[M"))
}

/// The middle of a cell of `view`'s grid.
fn cell_centre(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Point<Pixels> {
    vcx.update(|_, cx| view.read(cx).cell_bounds(10, 10))
        .expect("a frame")
        .center()
}

/// Clicks at `at` with `button`. `first_mouse`: the press is the one that
/// brought the window to the front, flagged as AppKit's
/// `acceptsFirstMouse:` makes gpui flag it (the test platform's own
/// `simulate_mouse_down` never sets it).
fn click_at(
    vcx: &mut VisualTestContext,
    at: Point<Pixels>,
    button: MouseButton,
    first_mouse: bool,
) {
    vcx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button,
        click_count: 1,
        first_mouse,
    });
    vcx.simulate_mouse_up(at, button, Modifiers::none());
    vcx.run_until_parked();
}

/// Sends the window to the background and brings it back, as a click on
/// it does before AppKit delivers that click.
fn background_then_front(vcx: &mut VisualTestContext) {
    vcx.deactivate_window();
    assert!(!vcx.update(|window, _| window.is_window_active()));
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
}

/// The window is in the background with pane 1 focused. The click that
/// brings it to the front lands on pane 2: the window is active, pane 2
/// has the focus, and its program gets no mouse report for that click.
/// The next click is the program's again.
#[gpui::test]
async fn activating_click_focuses_the_clicked_pane(cx: &mut TestAppContext) {
    install(cx, Some(MOUSE_SCRIPT));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let panes = ids(&mut vcx, handle, 0);
    assert_eq!(panes.len(), 2, "split: {panes:?}");
    let (one, two) = (panes[0], panes[1]);
    let first = view(&mut vcx, handle, 0, one);
    let second = view(&mut vcx, handle, 0, two);
    for v in [&first, &second] {
        wait_screen(&mut vcx, v, "ready", |rows| {
            rows.iter().any(|r| r == "ready")
        });
    }
    handle
        .update(&mut vcx, |root, window, cx| {
            root.focus_pane(one, window, cx)
        })
        .expect("window open");
    background_then_front(&mut vcx);
    let at = cell_centre(&mut vcx, &second);
    click_at(&mut vcx, at, MouseButton::Left, true);
    assert!(vcx.update(|window, _| window.is_window_active()));
    assert_eq!(active_pane(&mut vcx, handle), two, "pane 2 has the focus");
    let focused = vcx.update(|window, cx| second.read(cx).focus_handle().is_focused(window));
    assert!(focused, "pane 2's terminal takes the keys");
    assert!(
        !reported(&mut vcx, &second),
        "the activating click is not reported: {:#?}",
        screen(&mut vcx, &second)
    );

    // The next click is reported, so the check above can see one.
    click_at(&mut vcx, at, MouseButton::Left, false);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !reported(&mut vcx, &second) {
        assert!(Instant::now() < deadline, "a later click was not reported");
    }
    assert!(!reported(&mut vcx, &first), "pane 1 never got a report");
}

/// T20 review: after an activating click, a right click (here 300 ms
/// later) is the program's: the activating flag does not outlive the
/// press it was for.
#[gpui::test]
async fn right_click_after_an_activating_click_is_reported(cx: &mut TestAppContext) {
    install(cx, Some(MOUSE_SCRIPT));
    let (handle, mut vcx) = open(cx).await;
    let pane = ids(&mut vcx, handle, 0)[0];
    let v = view(&mut vcx, handle, 0, pane);
    wait_screen(&mut vcx, &v, "ready", |rows| {
        rows.iter().any(|r| r == "ready")
    });
    vcx.executor().advance_clock(Duration::from_secs(1));
    background_then_front(&mut vcx);
    let at = cell_centre(&mut vcx, &v);
    click_at(&mut vcx, at, MouseButton::Left, true);
    assert!(
        !reported(&mut vcx, &v),
        "the activating click is not reported"
    );
    vcx.executor().advance_clock(Duration::from_millis(300));
    click_at(&mut vcx, at, MouseButton::Right, false);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !reported(&mut vcx, &v) {
        assert!(
            Instant::now() < deadline,
            "the right click was not reported: {:#?}",
            screen(&mut vcx, &v)
        );
    }
}

/// Final review: gpui clears its `first_mouse` flag only on a left
/// press, so after a right click brought the window to the front the next
/// left press still carries it. That press is not the activating one
/// (the window did not come to the front again) and is reported.
#[gpui::test]
async fn left_click_after_a_right_click_activation_is_reported(cx: &mut TestAppContext) {
    install(cx, Some(MOUSE_SCRIPT));
    let (handle, mut vcx) = open(cx).await;
    let pane = ids(&mut vcx, handle, 0)[0];
    let v = view(&mut vcx, handle, 0, pane);
    wait_screen(&mut vcx, &v, "ready", |rows| {
        rows.iter().any(|r| r == "ready")
    });
    // A left click first, so the window's first activation is used up.
    let at = cell_centre(&mut vcx, &v);
    click_at(&mut vcx, at, MouseButton::Left, true);
    background_then_front(&mut vcx);
    vcx.executor().advance_clock(Duration::from_millis(300));
    click_at(&mut vcx, at, MouseButton::Right, true);
    let shown = screen(&mut vcx, &v);
    let before = shown.iter().filter(|r| r.contains("^[[M")).count();
    // The flag gpui left set.
    click_at(&mut vcx, at, MouseButton::Left, true);
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        std::thread::sleep(Duration::from_millis(50));
        vcx.run_until_parked();
        let rows = screen(&mut vcx, &v);
        let reports: usize = rows.iter().map(|r| r.matches("^[[M").count()).sum();
        let earlier: usize = shown.iter().map(|r| r.matches("^[[M").count()).sum();
        if reports > earlier {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the left click after the right click activation was not reported \
             (rows with a report before: {before}): {rows:#?}"
        );
    }
}

/// T20 review: a window opened in the background whose first activation
/// is a click gets the guard too (AppKit flags that press as well).
#[gpui::test]
async fn activating_click_on_a_new_window_is_not_reported(cx: &mut TestAppContext) {
    install(cx, Some(MOUSE_SCRIPT));
    let (handle, mut vcx) = open(cx).await;
    let pane = ids(&mut vcx, handle, 0)[0];
    let v = view(&mut vcx, handle, 0, pane);
    wait_screen(&mut vcx, &v, "ready", |rows| {
        rows.iter().any(|r| r == "ready")
    });
    let at = cell_centre(&mut vcx, &v);
    click_at(&mut vcx, at, MouseButton::Left, true);
    assert!(
        !reported(&mut vcx, &v),
        "the first click of a new window is reported: {:#?}",
        screen(&mut vcx, &v)
    );
}

/// A click on tab 2's close button that brought the window to the front
/// closes nothing; the next click does.
#[gpui::test]
async fn activating_click_on_close_x_is_ignored(cx: &mut TestAppContext) {
    install(cx, Some(MOUSE_SCRIPT));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    assert_eq!(tab_count(&mut vcx, handle), 2);
    settle(&mut vcx);
    background_then_front(&mut vcx);
    let x = bounds(&mut vcx, tab_close_selector(1)).center();
    click_at(&mut vcx, x, MouseButton::Left, true);
    assert_eq!(
        tab_count(&mut vcx, handle),
        2,
        "the activating click closes nothing"
    );

    let x = bounds(&mut vcx, tab_close_selector(1)).center();
    click_at(&mut vcx, x, MouseButton::Left, false);
    assert_eq!(tab_count(&mut vcx, handle), 1, "the next click closes it");
}

/// The new tab starts in the focused pane's folder, OSC 7 first: pane 1
/// `cd`s to `first` (its process folder), pane 2 reports `second` by OSC 7
/// while its process stays in `HOME`. ⌘T from pane 2 opens in `second`;
/// ⌘T from pane 1 (back in tab 1) opens in `first`.
#[gpui::test]
async fn new_tab_uses_the_focused_pane_folder(cx: &mut TestAppContext) {
    let home = install(cx, None);
    let first_dir = home.join("first");
    let second_dir = home.join("second");
    for d in [&first_dir, &second_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (handle, mut vcx) = open(cx).await;
    let one = ids(&mut vcx, handle, 0)[0];
    let first = view(&mut vcx, handle, 0, one);
    let write = |vcx: &mut VisualTestContext, v: &Entity<TerminalView>, line: String| {
        let ok = vcx.update(|_, cx| v.read(cx).pane().write(format!("{line}\n").as_bytes()));
        assert!(ok, "the pane took the input");
    };
    write(
        &mut vcx,
        &first,
        format!("cd {}; echo in-first", first_dir.display()),
    );
    wait_screen(&mut vcx, &first, "in-first", |rows| {
        rows.iter().any(|r| r == "in-first")
    });
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let two = active_pane(&mut vcx, handle);
    assert_ne!(two, one, "split");
    let second = view(&mut vcx, handle, 0, two);
    write(
        &mut vcx,
        &second,
        format!(
            "cd {}; printf '\\033]7;file://localhost{}\\007'; echo in-second",
            home.display(),
            second_dir.display()
        ),
    );
    wait_screen(&mut vcx, &second, "in-second", |rows| {
        rows.iter().any(|r| r == "in-second")
    });
    draw(&mut vcx);

    let pwd_of_new_tab = |vcx: &mut VisualTestContext, tag: &str| -> String {
        vcx.simulate_keystrokes("cmd-t");
        vcx.run_until_parked();
        let ix = handle
            .update(vcx, |root, _, _| root.tabs().active())
            .expect("window open");
        let id = ids(vcx, handle, ix)[0];
        let v = view(vcx, handle, ix, id);
        let ok = vcx.update(|_, cx| {
            v.read(cx)
                .pane()
                .write(format!("echo \"{tag}=$(pwd -P)\"\n").as_bytes())
        });
        assert!(ok);
        let want = format!("{tag}=");
        let deadline = Instant::now() + OUTPUT_WAIT;
        loop {
            draw(vcx);
            if let Some(row) = screen(vcx, &v).into_iter().find(|r| r.starts_with(&want)) {
                return row[want.len()..].to_string();
            }
            assert!(
                Instant::now() < deadline,
                "the new tab never printed its folder"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let canonical = |p: &PathBuf| std::fs::canonicalize(p).unwrap().display().to_string();

    assert_eq!(
        pwd_of_new_tab(&mut vcx, "from-two"),
        canonical(&second_dir),
        "OSC 7 of the focused pane 2"
    );
    // Back to tab 1, pane 1.
    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(0, window, cx);
            root.focus_pane(one, window, cx);
        })
        .expect("window open");
    vcx.run_until_parked();
    assert_eq!(
        pwd_of_new_tab(&mut vcx, "from-one"),
        canonical(&first_dir),
        "the process folder of the focused pane 1"
    );
}

/// Opens a tab with ⌘T and returns the folder its shell prints.
fn pwd_of_new_tab(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    tag: &str,
) -> String {
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let ix = handle
        .update(vcx, |root, _, _| root.tabs().active())
        .expect("window open");
    let id = ids(vcx, handle, ix)[0];
    let v = view(vcx, handle, ix, id);
    let ok = vcx.update(|_, cx| {
        v.read(cx)
            .pane()
            .write(format!("echo \"{tag}=$(pwd -P)\"\n").as_bytes())
    });
    assert!(ok);
    let want = format!("{tag}=");
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        if let Some(row) = screen(vcx, &v).into_iter().find(|r| r.starts_with(&want)) {
            return row[want.len()..].to_string();
        }
        assert!(
            Instant::now() < deadline,
            "the new tab never printed its folder: {:#?}",
            screen(vcx, &v)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// T20 review: an OSC 7 folder deleted since it was reported, or one on
/// another host (a shell over ssh), is not where a new tab starts: it
/// falls through to the shell's live folder.
#[gpui::test]
async fn new_tab_skips_a_gone_or_remote_osc7_folder(cx: &mut TestAppContext) {
    let home = install(cx, None);
    let live = home.join("live");
    let gone = home.join("gone");
    let elsewhere = home.join("elsewhere");
    for d in [&live, &gone, &elsewhere] {
        std::fs::create_dir_all(d).unwrap();
    }
    let canonical = |p: &PathBuf| std::fs::canonicalize(p).unwrap().display().to_string();
    let live_name = canonical(&live);
    let (handle, mut vcx) = open(cx).await;
    let one = ids(&mut vcx, handle, 0)[0];
    let first = view(&mut vcx, handle, 0, one);
    let write = |vcx: &mut VisualTestContext, line: String| {
        let ok = vcx.update(|_, cx| first.read(cx).pane().write(format!("{line}\n").as_bytes()));
        assert!(ok, "the pane took the input");
    };
    write(
        &mut vcx,
        format!(
            "cd {}; printf '\\033]7;file://{}\\007'; echo gone-set",
            live.display(),
            gone.display()
        ),
    );
    wait_screen(&mut vcx, &first, "gone-set", |rows| {
        rows.iter().any(|r| r == "gone-set")
    });
    draw(&mut vcx);
    std::fs::remove_dir(&gone).unwrap();
    assert_eq!(
        pwd_of_new_tab(&mut vcx, handle, "after-delete"),
        live_name,
        "a deleted OSC 7 folder falls through to the live folder"
    );

    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .expect("window open");
    write(
        &mut vcx,
        format!(
            "printf '\\033]7;file://remotehost.example{}\\007'; echo remote-set",
            elsewhere.display()
        ),
    );
    wait_screen(&mut vcx, &first, "remote-set", |rows| {
        rows.iter().any(|r| r == "remote-set")
    });
    draw(&mut vcx);
    assert_eq!(
        pwd_of_new_tab(&mut vcx, handle, "after-remote"),
        live_name,
        "a remote host's OSC 7 folder is ignored"
    );
}

/// Every motion reported (mode 1003), every byte echoed.
const MOTION_SCRIPT: &str =
    "stty -icanon echo echoctl; printf '\\033[?1003hready\\n'; exec cat >/dev/null";

fn tab_ids(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<TabId> {
    handle
        .update(vcx, |root, _, _| {
            (0..root.tabs().len())
                .map(|ix| root.tabs().id(ix))
                .collect()
        })
        .expect("window open")
}

fn active_id(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> TabId {
    handle
        .update(vcx, |root, _, _| root.tabs().id(root.tabs().active()))
        .expect("window open")
}

/// Three tabs `a b c` with `a` in front, each pane tracking every motion.
/// Returns the window, its context and `a`'s terminal.
async fn three_tabs(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    Entity<TerminalView>,
) {
    install(cx, Some(MOTION_SCRIPT));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.simulate_keystrokes("cmd-t");
    vcx.simulate_keystrokes("cmd-1");
    vcx.run_until_parked();
    assert_eq!(tab_count(&mut vcx, handle), 3);
    let pane = ids(&mut vcx, handle, 0)[0];
    let a = view(&mut vcx, handle, 0, pane);
    wait_screen(&mut vcx, &a, "ready", |rows| {
        rows.iter().any(|r| r == "ready")
    });
    settle(&mut vcx);
    (handle, vcx, a)
}

fn drag_to(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    vcx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    draw(vcx);
}

/// Tab `a` (first, in front) dragged right past tab `c`, by way of the
/// terminal under the row: the order is `b c a` and `a` is still in
/// front. While it is held the tabs it passed slide left, a frame drawn
/// mid-drag keeps it, and the terminal it crossed gets no report. A
/// 3 px drag on `b` moves nothing and is a click: `b` comes to the front.
#[gpui::test]
async fn drag_moves_the_tab(cx: &mut TestAppContext) {
    let (handle, mut vcx, a_view) = three_tabs(cx).await;
    let before = tab_ids(&mut vcx, handle);
    let (a, b, c) = (before[0], before[1], before[2]);

    // A 3 px drag is a click.
    let b_at = bounds(&mut vcx, tab_selector(1)).center();
    vcx.simulate_mouse_down(b_at, MouseButton::Left, Modifiers::none());
    drag_to(
        &mut vcx,
        b_at + Point::new(Pixels::from(3.0), Pixels::from(0.0)),
    );
    vcx.simulate_mouse_up(
        b_at + Point::new(Pixels::from(3.0), Pixels::from(0.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    assert_eq!(tab_ids(&mut vcx, handle), before, "a 3 px drag moved a tab");
    assert_eq!(active_id(&mut vcx, handle), b, "the click activates b");
    vcx.simulate_keystrokes("cmd-1");
    draw(&mut vcx);
    assert_eq!(active_id(&mut vcx, handle), a);

    let tab0 = bounds(&mut vcx, tab_selector(0));
    let tab1 = bounds(&mut vcx, tab_selector(1));
    let tab2 = bounds(&mut vcx, tab_selector(2));
    let grid = vcx
        .update(|_, cx| a_view.read(cx).cell_bounds(20, 5))
        .expect("a frame")
        .center();
    let row_y = tab0.center().y;
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    // Down over the terminal, then along the row past c's centre.
    drag_to(
        &mut vcx,
        Point::new(tab0.center().x + Pixels::from(20.0), grid.y),
    );
    let past_c = Point::new(tab2.right() + Pixels::from(10.0), row_y);
    drag_to(&mut vcx, past_c);
    // The tabs it passed slide aside over a tab's slide.
    settle(&mut vcx);
    let slid = bounds(&mut vcx, tab_selector(1));
    assert!(
        slid.left() < tab1.left() - Pixels::from(20.0),
        "b did not slide while a is held: {tab1:?} then {slid:?}"
    );
    let held = bounds(&mut vcx, tab_selector(0));
    assert!(
        held.left() > tab0.left() + Pixels::from(50.0),
        "a does not follow the pointer: {tab0:?} then {held:?}"
    );
    vcx.simulate_mouse_up(past_c, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(tab_ids(&mut vcx, handle), vec![b, c, a], "the new order");
    assert_eq!(active_id(&mut vcx, handle), a, "a is still in front");
    assert!(
        !reported(&mut vcx, &a_view),
        "the drag reached the terminal: {:#?}",
        screen(&mut vcx, &a_view)
    );
    // Plain motion over the grid is reported, so the check can see one.
    vcx.simulate_mouse_move(grid, None, Modifiers::none());
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !reported(&mut vcx, &a_view) {
        assert!(Instant::now() < deadline, "plain motion was not reported");
    }
}

/// Escape during a drag puts the tabs back; the release, over the
/// terminal, then does nothing and is not reported.
#[gpui::test]
async fn escape_cancels_the_drag(cx: &mut TestAppContext) {
    let (handle, mut vcx, a_view) = three_tabs(cx).await;
    let before = tab_ids(&mut vcx, handle);
    let tab0 = bounds(&mut vcx, tab_selector(0));
    let tab1 = bounds(&mut vcx, tab_selector(1));
    let tab2 = bounds(&mut vcx, tab_selector(2));
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    drag_to(
        &mut vcx,
        Point::new(tab2.right() + Pixels::from(10.0), tab0.center().y),
    );
    settle(&mut vcx);
    assert!(
        bounds(&mut vcx, tab_selector(1)).left() < tab1.left(),
        "the drag did not start"
    );
    vcx.simulate_keystrokes("escape");
    // The tabs slide back over a tab's slide.
    settle(&mut vcx);
    assert_eq!(bounds(&mut vcx, tab_selector(1)), tab1, "b is back");
    assert_eq!(bounds(&mut vcx, tab_selector(0)), tab0, "a is back");
    let grid = vcx
        .update(|_, cx| a_view.read(cx).cell_bounds(20, 5))
        .expect("a frame")
        .center();
    drag_to(&mut vcx, grid);
    vcx.simulate_mouse_up(grid, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        tab_ids(&mut vcx, handle),
        before,
        "the cancelled drag moved a tab"
    );
    assert_eq!(active_id(&mut vcx, handle), before[0]);
    assert!(
        !reported(&mut vcx, &a_view),
        "the cancelled drag reached the terminal: {:#?}",
        screen(&mut vcx, &a_view)
    );
}

fn strip_scrolled(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> f32 {
    handle
        .update(vcx, |root, _, _| root.tab_strip().scrolled())
        .expect("window open")
}

/// 20 tabs at 900 px do not fit: the arrows show. The right arrow scrolls
/// by one tab, the one cut at the right (smoothly, done after 150 ms; at
/// once with reduce motion), and ⌘9 to a tab cut at the
/// right scrolls it fully into the strip.
#[gpui::test]
async fn overflow_arrows_scroll_and_reveal(cx: &mut TestAppContext) {
    install(cx, Some(IDLE));
    let (handle, mut vcx) = open(cx).await;
    for _ in 1..20 {
        vcx.simulate_keystrokes("cmd-t");
    }
    vcx.simulate_keystrokes("cmd-1");
    settle(&mut vcx);
    draw(&mut vcx);
    assert_eq!(
        vcx.update(|w, _| w.viewport_size().width),
        Pixels::from(900.0)
    );
    let right = bounds(&mut vcx, "tab-scroll-right".into());
    assert!(
        vcx.debug_bounds("tab-scroll-left").is_some(),
        "no left arrow"
    );
    assert_eq!(right.size.width, Pixels::from(30.0));
    assert_eq!(strip_scrolled(&mut vcx, handle), 0.0);
    // One tab: the first one cut at the strip's right edge.
    let list = bounds(&mut vcx, "tab-list".into());
    let cut = (0..20)
        .map(|ix| bounds(&mut vcx, tab_selector(ix)))
        .find(|b| b.right() > list.right())
        .expect("a tab is cut at the right");
    let step = f32::from(cut.size.width) + 4.0;

    vcx.simulate_click(right.center(), Modifiers::none());
    vcx.executor().advance_clock(Duration::from_millis(50));
    draw(&mut vcx);
    let midway = strip_scrolled(&mut vcx, handle);
    assert!(
        midway > 0.0 && midway < step - 0.5,
        "50 ms in, the scroll is at {midway} of {step}: not animated"
    );
    vcx.executor().advance_clock(Duration::from_millis(150));
    draw(&mut vcx);
    let scrolled = strip_scrolled(&mut vcx, handle);
    assert!(
        (scrolled - step).abs() < 0.5,
        "the right arrow scrolled {scrolled}, not one tab ({step})"
    );
    // With reduce motion the left arrow scrolls back at once.
    vcx.update(|_, cx| cx.set_global(kimbo_next::tab_drag::ReduceMotion(true)));
    let left = bounds(&mut vcx, "tab-scroll-left".into());
    vcx.simulate_click(left.center(), Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        strip_scrolled(&mut vcx, handle),
        0.0,
        "reduce motion: not at once"
    );
    vcx.update(|_, cx| cx.set_global(kimbo_next::tab_drag::ReduceMotion(false)));
    vcx.simulate_click(right.center(), Modifiers::none());
    vcx.executor().advance_clock(Duration::from_millis(200));
    draw(&mut vcx);

    let list = bounds(&mut vcx, "tab-list".into());
    let ninth = bounds(&mut vcx, tab_selector(8));
    assert!(
        ninth.right() > list.right(),
        "tab 9 {ninth:?} is not cut by {list:?}"
    );
    vcx.simulate_keystrokes("cmd-9");
    draw(&mut vcx);
    let list = bounds(&mut vcx, "tab-list".into());
    let ninth = bounds(&mut vcx, tab_selector(8));
    assert!(
        ninth.left() >= list.left() && ninth.right() <= list.right(),
        "tab 9 {ninth:?} is not fully inside the strip {list:?}"
    );
}

/// Two tabs fit: no arrows.
#[gpui::test]
async fn no_arrows_when_tabs_fit(cx: &mut TestAppContext) {
    install(cx, Some(IDLE));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    draw(&mut vcx);
    draw(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert!(vcx.debug_bounds("tab-scroll-left").is_none());
    assert!(vcx.debug_bounds("tab-scroll-right").is_none());
    assert!(vcx.debug_bounds("tab-1").is_some());
}

/// Task 19 review: a frame drawn mid-drag with a different set of tabs
/// keeps the drag. `a` is held past `b`, ⌘T opens `d` (which comes to the
/// front, so `a` loses its close button, and the four tabs share the room
/// the three had), the pointer moves on past `c`'s centre, and the release
/// puts `a` between `c` and `d`.
#[gpui::test]
async fn drag_survives_a_new_tab(cx: &mut TestAppContext) {
    let (handle, mut vcx, _) = three_tabs(cx).await;
    let before = tab_ids(&mut vcx, handle);
    let (a, b, c) = (before[0], before[1], before[2]);
    let tab0 = bounds(&mut vcx, tab_selector(0));
    let tab1 = bounds(&mut vcx, tab_selector(1));
    let tab2 = bounds(&mut vcx, tab_selector(2));
    let row_y = tab0.center().y;
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    drag_to(&mut vcx, Point::new(tab1.center().x, row_y));
    vcx.simulate_keystrokes("cmd-t");
    settle(&mut vcx);
    draw(&mut vcx);
    let mid = tab_ids(&mut vcx, handle);
    assert_eq!(mid.len(), 4, "⌘T opened a tab mid-drag: {mid:?}");
    let d = mid[3];
    let past_c = Point::new(tab2.center().x + Pixels::from(10.0), row_y);
    drag_to(&mut vcx, past_c);
    vcx.simulate_mouse_up(past_c, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        tab_ids(&mut vcx, handle),
        vec![b, c, a, d],
        "the dragged tab moved by id"
    );
    assert_eq!(active_id(&mut vcx, handle), d, "the new tab stays in front");
}

/// Every motion reported; a line typed in makes it set a title (OSC 0).
const TITLE_SCRIPT: &str = "stty -icanon echo echoctl; printf '\\033[?1003hready\\n'; \
     read x; printf '\\033]0;a longer title\\007'; exec cat >/dev/null";

/// Task 19 review: `a` is held, its program sets a longer title (OSC 0)
/// mid-drag (the tab keeps its width: a title never resizes a tab), the
/// pointer moves on past the last tab, and the release puts `a` last.
#[gpui::test]
async fn drag_survives_a_title_change(cx: &mut TestAppContext) {
    install(cx, Some(TITLE_SCRIPT));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.simulate_keystrokes("cmd-t");
    vcx.simulate_keystrokes("cmd-1");
    vcx.run_until_parked();
    let pane = ids(&mut vcx, handle, 0)[0];
    let a_view = view(&mut vcx, handle, 0, pane);
    wait_screen(&mut vcx, &a_view, "ready", |rows| {
        rows.iter().any(|r| r == "ready")
    });
    settle(&mut vcx);
    let before = tab_ids(&mut vcx, handle);
    let (a, b, c) = (before[0], before[1], before[2]);
    let tab0 = bounds(&mut vcx, tab_selector(0));
    let tab1 = bounds(&mut vcx, tab_selector(1));
    let tab2 = bounds(&mut vcx, tab_selector(2));
    let row_y = tab0.center().y;
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    drag_to(&mut vcx, Point::new(tab1.center().x, row_y));
    vcx.simulate_keystrokes("enter");
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(&mut vcx);
        let label = handle
            .update(&mut vcx, |root, _, _| root.tabs().label(0))
            .expect("window open");
        if label == "a longer title" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the title never changed: {label}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let titled = bounds(&mut vcx, tab_selector(0));
    assert_eq!(
        titled.size, tab0.size,
        "the title resized the tab: {tab0:?} then {titled:?}"
    );
    let past_end = Point::new(tab2.right() + Pixels::from(120.0), row_y);
    drag_to(&mut vcx, past_end);
    vcx.simulate_mouse_up(past_end, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(tab_ids(&mut vcx, handle), vec![b, c, a], "a went last");
    assert_eq!(active_id(&mut vcx, handle), a);
}

/// 20 tabs at 900 px with the first in front.
async fn twenty_tabs(
    cx: &mut TestAppContext,
    script: &str,
) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    install(cx, Some(script));
    let (handle, mut vcx) = open(cx).await;
    for _ in 1..20 {
        vcx.simulate_keystrokes("cmd-t");
    }
    vcx.simulate_keystrokes("cmd-1");
    settle(&mut vcx);
    draw(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 20);
    (handle, vcx)
}

/// Runs the test clock forward in 16 ms steps (each step fires the timers
/// due by then, so a 16 ms loop runs once per step).
fn run_clock(vcx: &mut VisualTestContext, total: Duration) {
    let step = Duration::from_millis(16);
    let mut gone = Duration::ZERO;
    while gone < total {
        vcx.executor().advance_clock(step);
        vcx.run_until_parked();
        gone += step;
    }
    draw(vcx);
}

/// Task 19 review: a drag held in the right 40 px of an overflowing strip
/// scrolls it, and the drop index counts that scroll: the first tab lands
/// past every tab whose centre is left of the pointer plus the scroll.
#[gpui::test]
async fn auto_scroll_during_a_drag_moves_the_drop(cx: &mut TestAppContext) {
    let (handle, mut vcx) = twenty_tabs(cx, IDLE).await;
    let before = tab_ids(&mut vcx, handle);
    let list = bounds(&mut vcx, "tab-list".into());
    let centres: Vec<f32> = (0..20)
        .map(|ix| f32::from(bounds(&mut vcx, tab_selector(ix)).center().x))
        .collect();
    let tab0 = bounds(&mut vcx, tab_selector(0));
    let at = Point::new(list.right() - Pixels::from(5.0), tab0.center().y);
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    drag_to(&mut vcx, at);
    assert_eq!(strip_scrolled(&mut vcx, handle), 0.0);
    run_clock(&mut vcx, Duration::from_millis(200));
    let scrolled = strip_scrolled(&mut vcx, handle);
    assert!(scrolled > 20.0, "the held drag did not scroll: {scrolled}");
    let px = f32::from(at.x);
    let landing = |shift: f32| {
        centres[1..]
            .iter()
            .filter(|&&c| c < centres[0] + (px - centres[0]) + shift)
            .count()
    };
    let expected = landing(scrolled);
    assert_ne!(
        expected,
        landing(0.0),
        "the scroll is too small to tell the two drop indexes apart"
    );
    vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    let after = tab_ids(&mut vcx, handle);
    assert_eq!(
        after.iter().position(|&id| id == before[0]),
        Some(expected),
        "the drop did not count the scroll ({scrolled} px)"
    );
}

/// Task 19 review: a sideways wheel over the tab list scrolls it.
#[gpui::test]
async fn horizontal_wheel_scrolls_the_tab_list(cx: &mut TestAppContext) {
    let (handle, mut vcx) = twenty_tabs(cx, IDLE).await;
    let list = bounds(&mut vcx, "tab-list".into());
    assert_eq!(strip_scrolled(&mut vcx, handle), 0.0);
    sideways_wheel(&mut vcx, list.center(), -60.0);
    let scrolled = strip_scrolled(&mut vcx, handle);
    assert!(
        (scrolled - 60.0).abs() < 0.5,
        "the wheel scrolled the list {scrolled} px, not 60"
    );
}

fn sideways_wheel(vcx: &mut VisualTestContext, at: Point<Pixels>, dx: f32) {
    vcx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(Pixels::from(dx), Pixels::from(0.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
    draw(vcx);
}

/// Final review: a tab press whose release was lost (here `b` pressed and
/// never released) is forgotten by the next press, so that press's own
/// release (a click on the new tab button) is not taken for the old
/// tab's: `b` does not come to the front and the button opens a tab.
#[gpui::test]
async fn a_new_press_forgets_a_stale_tab_press(cx: &mut TestAppContext) {
    let (handle, mut vcx, _) = three_tabs(cx).await;
    let before = tab_ids(&mut vcx, handle);
    let tab1 = bounds(&mut vcx, tab_selector(1));
    vcx.simulate_mouse_down(tab1.center(), MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let plus = bounds(&mut vcx, "new-tab".into()).center();
    vcx.simulate_mouse_down(plus, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(plus, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    let after = tab_ids(&mut vcx, handle);
    assert_eq!(
        after.len(),
        4,
        "the click on the new tab button did not reach it"
    );
    assert_eq!(after[..3], before[..], "the tabs moved");
    assert_eq!(
        active_id(&mut vcx, handle),
        after[3],
        "the new tab is not in front (the old tab press activated b?)"
    );
}

/// Merge of plans 3 and 6: no tab drag under the Settings scrim. A tab
/// press still held when Settings opens is forgotten, and a press on the
/// row under the scrim starts none: dragging past `c` and releasing
/// leaves the order and the tab in front as they were, with Settings
/// still open.
#[gpui::test]
async fn no_tab_drag_under_settings(cx: &mut TestAppContext) {
    let (handle, mut vcx, _) = three_tabs(cx).await;
    let before = tab_ids(&mut vcx, handle);
    let tab0 = bounds(&mut vcx, tab_selector(0));
    let tab2 = bounds(&mut vcx, tab_selector(2));
    let past_c = Point::new(tab2.right() + Pixels::from(10.0), tab0.center().y);
    let settings_open = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, _| root.settings_view().is_some())
            .expect("window open")
    };

    // Held when Settings opens.
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    assert!(settings_open(&mut vcx), "cmd-, opened Settings");
    drag_to(&mut vcx, past_c);
    vcx.simulate_mouse_up(past_c, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(tab_ids(&mut vcx, handle), before, "a stale press moved a");
    assert_eq!(active_id(&mut vcx, handle), before[0]);

    // Pressed under the scrim.
    assert!(settings_open(&mut vcx), "Settings stayed open");
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    drag_to(&mut vcx, past_c);
    vcx.simulate_mouse_up(past_c, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        tab_ids(&mut vcx, handle),
        before,
        "a press under the scrim moved a"
    );
    assert_eq!(active_id(&mut vcx, handle), before[0]);
}

/// Final review: while a tab is dragged over a terminal that reports the
/// mouse, a wheel turn and a right click there reach no program. Once
/// the drag ends, a wheel turn is reported again.
#[gpui::test]
async fn wheel_and_other_buttons_during_a_drag_reach_no_terminal(cx: &mut TestAppContext) {
    let (_handle, mut vcx, a_view) = three_tabs(cx).await;
    let tab0 = bounds(&mut vcx, tab_selector(0));
    let grid = vcx
        .update(|_, cx| a_view.read(cx).cell_bounds(40, 5))
        .expect("a frame")
        .center();
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    drag_to(&mut vcx, grid);
    vcx.simulate_event(ScrollEvent {
        position: grid,
        delta: ScrollDelta::Lines(point(0.0, -3.0)),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
    vcx.simulate_mouse_down(grid, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(grid, MouseButton::Right, Modifiers::none());
    draw(&mut vcx);
    assert!(
        !reported(&mut vcx, &a_view),
        "the wheel or the right click reached the terminal: {:#?}",
        screen(&mut vcx, &a_view)
    );
    vcx.simulate_mouse_up(grid, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert!(
        !reported(&mut vcx, &a_view),
        "the drag's release was reported"
    );
    // After the drag, a wheel turn is the program's.
    let pane = a_view.clone();
    let at = vcx
        .update(|_, cx| pane.read(cx).cell_bounds(40, 5))
        .expect("a frame")
        .center();
    vcx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0.0, -3.0)),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !reported(&mut vcx, &a_view) {
        assert!(
            Instant::now() < deadline,
            "a later wheel turn was not reported"
        );
    }
}

/// Final review: a press on a tab released far below the row, over the
/// terminal, is not a click on the tab, even with no sideways motion.
#[gpui::test]
async fn release_below_the_row_is_not_a_click(cx: &mut TestAppContext) {
    let (handle, mut vcx, a_view) = three_tabs(cx).await;
    let before = tab_ids(&mut vcx, handle);
    let tab1 = bounds(&mut vcx, tab_selector(1));
    let grid_y = vcx
        .update(|_, cx| a_view.read(cx).cell_bounds(20, 5))
        .expect("a frame")
        .center()
        .y;
    let below = Point::new(tab1.center().x, grid_y);
    vcx.simulate_mouse_down(tab1.center(), MouseButton::Left, Modifiers::none());
    drag_to(&mut vcx, below);
    vcx.simulate_mouse_up(below, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        active_id(&mut vcx, handle),
        before[0],
        "a release over the terminal clicked tab b"
    );
    assert_eq!(tab_ids(&mut vcx, handle), before);
}

/// Final review: a drag held at the right end of a strip that does not
/// overflow has nothing to scroll, so the auto-scroll loop stops instead
/// of waking every frame.
#[gpui::test]
async fn auto_scroll_stops_when_nothing_scrolls(cx: &mut TestAppContext) {
    let (handle, mut vcx, _) = three_tabs(cx).await;
    let list = bounds(&mut vcx, "tab-list".into());
    let tab0 = bounds(&mut vcx, tab_selector(0));
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    drag_to(
        &mut vcx,
        Point::new(list.right() - Pixels::from(5.0), tab0.center().y),
    );
    let running = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, _| root.tab_strip().auto_scrolling())
            .expect("window open")
    };
    assert!(
        running(&mut vcx),
        "the drag in the end zone started no loop"
    );
    run_clock(&mut vcx, Duration::from_millis(64));
    assert_eq!(strip_scrolled(&mut vcx, handle), 0.0);
    assert!(!running(&mut vcx), "the loop runs with nothing to scroll");
}

/// Final review: a wheel turn during an arrow's eased scroll wins: the
/// animation stops and the strip stays where the wheel put it.
#[gpui::test]
async fn wheel_cancels_the_arrow_animation(cx: &mut TestAppContext) {
    let (handle, mut vcx) = twenty_tabs(cx, IDLE).await;
    let right = bounds(&mut vcx, "tab-scroll-right".into());
    vcx.simulate_click(right.center(), Modifiers::none());
    vcx.executor().advance_clock(Duration::from_millis(50));
    draw(&mut vcx);
    let midway = strip_scrolled(&mut vcx, handle);
    assert!(midway > 0.0, "the arrow did not start scrolling");
    let list = bounds(&mut vcx, "tab-list".into());
    sideways_wheel(&mut vcx, list.center(), -200.0);
    let wheeled = strip_scrolled(&mut vcx, handle);
    assert!(
        (wheeled - (midway + 200.0)).abs() < 0.5,
        "the wheel scrolled to {wheeled}, from {midway}"
    );
    run_clock(&mut vcx, Duration::from_millis(300));
    let at = strip_scrolled(&mut vcx, handle);
    assert!(
        (at - wheeled).abs() < 0.5,
        "the arrow animation overrode the wheel: {wheeled} then {at}"
    );
}

// ---- Task 18: rename a tab ----

/// Like [`install`], with a `Startup` whose own data folder is `own`, so the
/// window saves `session.json` there.
fn install_saving(cx: &mut TestAppContext, script: Option<&str>) -> PathBuf {
    let home = install(cx, script);
    let own = home.join("own");
    cx.update(|cx| {
        // Quit records instead of ending the test app.
        cx.set_global(kimbo_next::WindowControls::recording());
        cx.set_global(kimbo_next::QuitRequests::default());
        cx.set_global(kimbo_next::startup::Startup::load(
            kimbo_next::data::DataPaths::new(home.join("legacy"), own.clone()),
            &kimbo_next::settings::model::Settings::defaults(),
        ));
    });
    own
}

fn click_count(vcx: &mut VisualTestContext, at: Point<Pixels>, button: MouseButton, n: usize) {
    vcx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button,
        click_count: n,
        first_mouse: false,
    });
    vcx.simulate_mouse_up(at, button, Modifiers::none());
    vcx.run_until_parked();
}

fn double_click_tab(vcx: &mut VisualTestContext, ix: usize) {
    settle(vcx);
    let at = bounds(vcx, kimbo_next::chrome::tab_row::tab_label_selector(ix)).center();
    click_count(vcx, at, MouseButton::Left, 1);
    click_count(vcx, at, MouseButton::Left, 2);
}

fn label(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) -> String {
    handle
        .update(vcx, |root, _, _| root.tabs().label(ix))
        .expect("window open")
}

fn renaming(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<usize> {
    handle
        .update(vcx, |root, _, _| root.renaming_tab())
        .expect("window open")
}

fn title_bar(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> String {
    handle
        .update(vcx, |root, _, cx| {
            root.title_bar().read(cx).title().to_string()
        })
        .expect("window open")
}

/// The main window's tabs in `session.json` once it is there.
fn saved_tabs(own: &std::path::Path) -> Vec<kimbo_next::session::TabEntry> {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        if let Ok(bytes) = std::fs::read(own.join("session.json")) {
            let session = kimbo_next::session::parse(&bytes).expect("valid session");
            return session.windows[0].tabs.clone();
        }
        assert!(Instant::now() < deadline, "session.json never appeared");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn saved_user_names(own: &std::path::Path) -> Vec<Option<String>> {
    saved_tabs(own).into_iter().map(|t| t.user_name).collect()
}

/// Renames tab `ix` through its field: a double click, `text`, Enter
/// (empty `text` clears the name).
fn rename_tab(vcx: &mut VisualTestContext, ix: usize, text: &str) {
    draw(vcx);
    double_click_tab(vcx, ix);
    vcx.simulate_keystrokes("cmd-a backspace");
    if !text.is_empty() {
        vcx.simulate_input(text);
    }
    vcx.simulate_keystrokes("enter");
    draw(vcx);
}

/// Quits (the session is written), closes the window, then starts again
/// from what is on disk as the next launch does. Returns the restored
/// main window.
async fn quit_and_restore(
    cx: &mut TestAppContext,
    handle: WindowHandle<KimboWindow>,
    own: &std::path::Path,
) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo_next::Quit), cx));
    vcx.run_until_parked();
    assert!(own.join("session.json").exists(), "Quit wrote the session");
    let _ = handle.update(cx, |_, window, _| window.remove_window());
    cx.run_until_parked();
    let home = own.parent().unwrap().to_path_buf();
    cx.update(|cx| {
        cx.set_global(kimbo_next::startup::Startup::load(
            kimbo_next::data::DataPaths::new(home.join("legacy"), own.to_path_buf()),
            &kimbo_next::settings::model::Settings::defaults(),
        ));
    });
    let handles = cx
        .update(kimbo_next::open_launch_windows)
        .await
        .expect("the launch windows open");
    let restored = handles[0];
    let mut vcx = VisualTestContext::from_window(restored.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    draw(&mut vcx);
    (restored, vcx)
}

/// A tab renamed in the field keeps its name after Quit and the next
/// launch, and through a close and reopen of the tab.
#[gpui::test]
async fn renamed_tab_survives_restore_and_reopen(cx: &mut TestAppContext) {
    let own = install_saving(cx, Some(IDLE));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    rename_tab(&mut vcx, 0, "api");
    rename_tab(&mut vcx, 1, "logs");
    assert_eq!(label(&mut vcx, handle, 0), "api");
    assert_eq!(label(&mut vcx, handle, 1), "logs");

    let (restored, mut vcx) = quit_and_restore(cx, handle, &own).await;
    let saved = saved_tabs(&own);
    assert_eq!(saved[0].user_name.as_deref(), Some("api"));
    assert_ne!(
        saved[0].name.as_deref(),
        Some("api"),
        "name is not the user name"
    );
    assert_eq!(
        label(&mut vcx, restored, 0),
        "api",
        "restored with its name"
    );
    assert_eq!(label(&mut vcx, restored, 1), "logs");

    // Close and reopen: the name comes back with the tab.
    restored
        .update(&mut vcx, |root, window, cx| root.close_tab(1, window, cx))
        .expect("window open");
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        vcx.run_until_parked();
        let (n, pending) = restored
            .update(&mut vcx, |root, _, _| {
                (root.closed_tab_count(), root.closed_captures_pending())
            })
            .expect("window open");
        if n == 1 && !pending {
            break;
        }
        assert!(Instant::now() < deadline, "the tab was never closed");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(tab_count(&mut vcx, restored), 1);
    vcx.simulate_keystrokes("cmd-shift-t");
    vcx.run_until_parked();
    draw(&mut vcx);
    assert_eq!(tab_count(&mut vcx, restored), 2);
    assert_eq!(
        label(&mut vcx, restored, 1),
        "logs",
        "reopened with its name"
    );
}

/// A cleared name leaves no trace: renamed, restored, then cleared, the
/// tab shows its own label again, now and after the next restore, never
/// the old name (the saved `name` never holds the user name).
#[gpui::test]
async fn cleared_name_is_gone_after_restore(cx: &mut TestAppContext) {
    let own = install_saving(cx, Some(IDLE));
    let (handle, mut vcx) = open(cx).await;
    let before = label(&mut vcx, handle, 0);
    rename_tab(&mut vcx, 0, "api");
    assert_eq!(label(&mut vcx, handle, 0), "api");

    let (restored, mut vcx) = quit_and_restore(cx, handle, &own).await;
    assert_eq!(label(&mut vcx, restored, 0), "api");
    rename_tab(&mut vcx, 0, "");
    assert_eq!(label(&mut vcx, restored, 0), before, "cleared at once");

    let (again, mut vcx) = quit_and_restore(cx, restored, &own).await;
    let saved = saved_tabs(&own);
    assert_eq!(saved[0].user_name, None);
    assert_ne!(saved[0].name.as_deref(), Some("api"));
    assert_eq!(label(&mut vcx, again, 0), before, "the old name is gone");
}

#[gpui::test]
async fn double_click_renames(cx: &mut TestAppContext) {
    let own = install_saving(cx, Some(IDLE));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    draw(&mut vcx);
    double_click_tab(&mut vcx, 0);
    assert_eq!(renaming(&mut vcx, handle), Some(0), "the field opened");
    vcx.simulate_input("api");
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    assert_eq!(renaming(&mut vcx, handle), None);
    assert_eq!(label(&mut vcx, handle, 0), "api");
    // The title bar follows the tab in front: show tab 1.
    handle
        .update(&mut vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .expect("window open");
    draw(&mut vcx);
    assert_eq!(title_bar(&mut vcx, handle), "api");
    assert_eq!(saved_user_names(&own)[0].as_deref(), Some("api"));
}

#[gpui::test]
async fn escape_cancels_blur_commits(cx: &mut TestAppContext) {
    install(cx, Some(IDLE));
    let (handle, mut vcx) = open(cx).await;
    let before = label(&mut vcx, handle, 0);
    double_click_tab(&mut vcx, 0);
    assert_eq!(renaming(&mut vcx, handle), Some(0));
    vcx.simulate_input("zzz");
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert_eq!(renaming(&mut vcx, handle), None, "escape closed the field");
    assert_eq!(label(&mut vcx, handle, 0), before, "nothing was renamed");

    double_click_tab(&mut vcx, 0);
    vcx.simulate_input("logs");
    let pane = ids(&mut vcx, handle, 0)[0];
    let v = view(&mut vcx, handle, 0, pane);
    let at = cell_centre(&mut vcx, &v);
    click_at(&mut vcx, at, MouseButton::Left, false);
    draw(&mut vcx);
    assert_eq!(
        renaming(&mut vcx, handle),
        None,
        "a click outside closed it"
    );
    assert_eq!(label(&mut vcx, handle, 0), "logs", "and committed");
}

#[gpui::test]
async fn empty_name_restores_program_title(cx: &mut TestAppContext) {
    install(
        cx,
        Some("printf '\\033]2;vim\\007'; stty -echo; exec cat >/dev/null"),
    );
    let (handle, mut vcx) = open(cx).await;
    let deadline = Instant::now() + OUTPUT_WAIT;
    while label(&mut vcx, handle, 0) != "vim" {
        assert!(Instant::now() < deadline, "the title never arrived");
        std::thread::sleep(Duration::from_millis(20));
        draw(&mut vcx);
    }
    double_click_tab(&mut vcx, 0);
    vcx.simulate_input("api");
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    assert_eq!(label(&mut vcx, handle, 0), "api");
    double_click_tab(&mut vcx, 0);
    vcx.simulate_keystrokes("backspace enter");
    draw(&mut vcx);
    assert_eq!(
        label(&mut vcx, handle, 0),
        "vim",
        "the program title is back"
    );
}

#[gpui::test]
async fn context_menu_rename(cx: &mut TestAppContext) {
    install(cx, Some(IDLE));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    settle(&mut vcx);
    let at = bounds(&mut vcx, kimbo_next::chrome::tab_row::tab_selector(1)).center();
    click_count(&mut vcx, at, MouseButton::Right, 1);
    draw(&mut vcx);
    let items = handle
        .update(&mut vcx, |root, _, _| root.tab_menu())
        .expect("window open");
    assert_eq!(items, Some((1, vec!["Rename".to_string()])));
    let item = bounds(&mut vcx, "tab-menu-item:Rename".into()).center();
    click_count(&mut vcx, item, MouseButton::Left, 1);
    draw(&mut vcx);
    assert_eq!(renaming(&mut vcx, handle), Some(1), "the field is on tab 2");
    let menu = handle
        .update(&mut vcx, |root, _, _| root.tab_menu())
        .expect("window open");
    assert_eq!(menu, None, "the menu closed");
}

/// The keys typed in the field go to the field: a shell that echoes
/// everything it gets never shows them.
#[gpui::test]
async fn rename_keys_never_reach_the_terminal(cx: &mut TestAppContext) {
    install(cx, Some("stty echo; printf 'ready\\n'; exec cat"));
    let (handle, mut vcx) = open(cx).await;
    let pane = ids(&mut vcx, handle, 0)[0];
    let v = view(&mut vcx, handle, 0, pane);
    wait_screen(&mut vcx, &v, "ready", |rows| {
        rows.iter().any(|r| r == "ready")
    });
    double_click_tab(&mut vcx, 0);
    vcx.simulate_input("qzqz");
    vcx.simulate_keystrokes("enter");
    std::thread::sleep(Duration::from_millis(300));
    draw(&mut vcx);
    assert!(
        screen(&mut vcx, &v).iter().all(|r| !r.contains("qzqz")),
        "the terminal got the keys: {:#?}",
        screen(&mut vcx, &v)
    );
    assert_eq!(label(&mut vcx, handle, 0), "qzqz");
}

// ---------------------------------------------------------------------------
// The bell: flash, sound and badge (plan 6 Task 7).

/// Every line the program reads is printed with printf, so `\\007` rings.
const READ_LOOP: &str = "stty -echo; while IFS= read -r l; do printf \"$l\"; done";

/// Panes run [`READ_LOOP`]; the settings store sits on the temp `HOME`.
fn bell_app(cx: &mut TestAppContext) {
    let home = install(cx, Some(READ_LOOP));
    cx.update(|cx| {
        kimbo_next::settings::store::install(
            cx,
            Some(kimbo_next::data::DataPaths::from_home(&home)),
        );
    });
}

fn set_bell(vcx: &mut VisualTestContext, visual: bool, sound: bool) {
    vcx.update(|_, cx| {
        kimbo_next::settings::update(cx, |s| {
            s.prefs.bell_visual = visual;
            s.prefs.bell_sound = sound;
        })
    });
    vcx.run_until_parked();
}

fn ring(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, tab: usize, pane: PaneId) {
    let view = view(vcx, handle, tab, pane);
    let wrote = vcx.update(|_, cx| view.read(cx).pane().write(b"\\007\n"));
    assert!(wrote, "the pane took the input");
}

fn flash_until(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    tab: usize,
    pane: PaneId,
) -> Option<std::time::Instant> {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(tab).flash_until(pane))
        .expect("window open")
}

fn sounds(vcx: &mut VisualTestContext) -> u64 {
    vcx.update(|_, cx| kimbo_next::bell::sounds_played(cx))
}

/// Lets the pane's reader thread deliver until `f` holds.
fn wait_until(
    vcx: &mut VisualTestContext,
    what: &str,
    mut f: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        vcx.run_until_parked();
        if f(vcx) {
            return;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
async fn bell_flashes_only_its_pane(cx: &mut TestAppContext) {
    bell_app(cx);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| {
            root.split(kimbo_next::panes::SplitDirection::Right, window, cx)
        })
        .expect("window open");
    vcx.run_until_parked();
    let both = ids(&mut vcx, handle, 0);
    let (one, two) = (both[0], both[1]);
    ring(&mut vcx, handle, 0, two);
    wait_until(&mut vcx, "pane 2 flashes", |vcx| {
        flash_until(vcx, handle, 0, two).is_some()
    });
    assert_eq!(
        flash_until(&mut vcx, handle, 0, one),
        None,
        "pane 1 flashed"
    );
    vcx.executor().advance_clock(Duration::from_millis(150));
    vcx.run_until_parked();
    assert_eq!(
        flash_until(&mut vcx, handle, 0, two),
        None,
        "the flash outlived 140 ms"
    );
    assert_eq!(flash_until(&mut vcx, handle, 0, one), None);
}

#[gpui::test]
async fn bell_sound_follows_the_pref(cx: &mut TestAppContext) {
    bell_app(cx);
    let (handle, mut vcx) = open(cx).await;
    let pane = active_pane(&mut vcx, handle);
    // Off by default: the flash shows the bell arrived, no sound.
    ring(&mut vcx, handle, 0, pane);
    wait_until(&mut vcx, "the flash", |vcx| {
        flash_until(vcx, handle, 0, pane).is_some()
    });
    assert_eq!(sounds(&mut vcx), 0, "a sound with the setting off");

    set_bell(&mut vcx, true, true);
    vcx.executor().advance_clock(Duration::from_millis(200));
    ring(&mut vcx, handle, 0, pane);
    wait_until(&mut vcx, "one sound", |vcx| sounds(vcx) == 1);
    let first = flash_until(&mut vcx, handle, 0, pane).expect("the flash");
    // A second bell 50 ms later restarts the flash but beeps no more.
    vcx.executor().advance_clock(Duration::from_millis(50));
    ring(&mut vcx, handle, 0, pane);
    wait_until(&mut vcx, "the second bell", |vcx| {
        flash_until(vcx, handle, 0, pane).is_some_and(|t| t > first)
    });
    assert_eq!(sounds(&mut vcx), 1, "two bells 50 ms apart beeped twice");
}

#[gpui::test]
async fn hidden_tab_bell_badges(cx: &mut TestAppContext) {
    bell_app(cx);
    let (handle, mut vcx) = open(cx).await;
    let hidden = active_pane(&mut vcx, handle);
    handle
        .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .expect("window open");
    vcx.run_until_parked();
    let front = active_pane(&mut vcx, handle);
    let badge = |vcx: &mut VisualTestContext, ix: usize| {
        handle
            .update(vcx, |root, _, _| root.tabs().badge(ix))
            .expect("window open")
    };

    ring(&mut vcx, handle, 0, hidden);
    wait_until(&mut vcx, "the hidden tab's badge", |vcx| {
        badge(vcx, 0) == Some(kimbo_next::tabs::Badge::Bell)
    });
    assert_eq!(badge(&mut vcx, 1), None);

    ring(&mut vcx, handle, 1, front);
    wait_until(&mut vcx, "the front pane flashes", |vcx| {
        flash_until(vcx, handle, 1, front).is_some()
    });
    assert_eq!(
        badge(&mut vcx, 1),
        None,
        "the focused front pane badged its tab"
    );
    let pane_badge = handle
        .update(&mut vcx, |root, _, _| {
            root.tabs().panes(1).pane_badge(front)
        })
        .expect("window open");
    assert_eq!(pane_badge, None, "a bell gives no pane badge");
    assert_eq!(
        badge(&mut vcx, 0),
        Some(kimbo_next::tabs::Badge::Bell),
        "the hidden tab kept its badge"
    );
}

/// Ruling P6C-11: the front tab's bell badge clears when the pane that
/// rang takes focus, and when the window becomes key with that pane
/// focused; another pane taking focus does not clear it.
#[gpui::test]
async fn front_tab_bell_badge_clears_when_its_pane_is_watched(cx: &mut TestAppContext) {
    bell_app(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    handle
        .update(&mut vcx, |root, window, cx| {
            root.split(kimbo_next::panes::SplitDirection::Right, window, cx)
        })
        .expect("window open");
    vcx.run_until_parked();
    let both = ids(&mut vcx, handle, 0);
    let (one, two) = (both[0], both[1]);
    assert_eq!(active_pane(&mut vcx, handle), two, "the new pane has focus");
    let badge = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, _| root.tabs().badge(0))
            .expect("window open")
    };

    // The pane beside the focused one rings: the front tab gets the dot.
    ring(&mut vcx, handle, 0, one);
    wait_until(&mut vcx, "the front tab's badge", |vcx| {
        badge(vcx) == Some(kimbo_next::tabs::Badge::Bell)
    });
    // Focusing it clears the dot.
    handle
        .update(&mut vcx, |root, window, cx| {
            root.focus_pane(one, window, cx)
        })
        .expect("window open");
    vcx.run_until_parked();
    assert_eq!(badge(&mut vcx), None, "the bell pane took focus");

    // Not the key window: the focused pane's bell badges the tab, and the
    // window becoming key clears it.
    vcx.deactivate_window();
    ring(&mut vcx, handle, 0, one);
    wait_until(&mut vcx, "the badge of a window in the back", |vcx| {
        badge(vcx) == Some(kimbo_next::tabs::Badge::Bell)
    });
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    assert_eq!(
        badge(&mut vcx),
        None,
        "the window became key on the bell pane"
    );

    // Focusing another pane than the one that rang keeps the dot.
    vcx.deactivate_window();
    ring(&mut vcx, handle, 0, two);
    wait_until(&mut vcx, "the badge again", |vcx| {
        badge(vcx) == Some(kimbo_next::tabs::Badge::Bell)
    });
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    assert_eq!(
        badge(&mut vcx),
        Some(kimbo_next::tabs::Badge::Bell),
        "pane 1 has focus, pane 2 rang"
    );
    handle
        .update(&mut vcx, |root, window, cx| {
            root.focus_pane(two, window, cx)
        })
        .expect("window open");
    vcx.run_until_parked();
    assert_eq!(badge(&mut vcx), None);
}

/// A burst of bells re-arms the flash at most once per 16 ms (one
/// frame): a bell 5 ms after the last keeps its end, one 20 ms after
/// moves it.
#[gpui::test]
async fn bell_flash_rearms_at_most_once_a_frame(cx: &mut TestAppContext) {
    bell_app(cx);
    let (handle, mut vcx) = open(cx).await;
    let pane = active_pane(&mut vcx, handle);
    let view = view(&mut vcx, handle, 0, pane);
    // Rings, then prints `mark`: once `mark` shows, the bell before it
    // was handled.
    let ring_then = |vcx: &mut VisualTestContext, mark: &str| {
        let line = format!("\\007{mark}\n");
        let wrote = vcx.update(|_, cx| view.read(cx).pane().write(line.as_bytes()));
        assert!(wrote);
        let mark = mark.to_string();
        wait_until(vcx, &mark.clone(), |vcx| {
            vcx.update(|_, cx| {
                view.read(cx)
                    .visible_text()
                    .iter()
                    .any(|l| l.contains(&mark))
            })
        });
    };
    ring_then(&mut vcx, "first");
    let first = flash_until(&mut vcx, handle, 0, pane).expect("the flash");
    vcx.executor().advance_clock(Duration::from_millis(5));
    ring_then(&mut vcx, "second");
    assert_eq!(
        flash_until(&mut vcx, handle, 0, pane),
        Some(first),
        "a bell 5 ms later re-armed the flash"
    );
    vcx.executor().advance_clock(Duration::from_millis(15));
    ring_then(&mut vcx, "third");
    assert!(
        flash_until(&mut vcx, handle, 0, pane).is_some_and(|t| t > first),
        "a bell 20 ms later kept the old end"
    );
}

#[gpui::test]
async fn visual_off_no_flash(cx: &mut TestAppContext) {
    bell_app(cx);
    let (handle, mut vcx) = open(cx).await;
    let pane = active_pane(&mut vcx, handle);
    // The sound shows the bell arrived.
    set_bell(&mut vcx, false, true);
    ring(&mut vcx, handle, 0, pane);
    wait_until(&mut vcx, "the bell", |vcx| sounds(vcx) == 1);
    assert_eq!(
        flash_until(&mut vcx, handle, 0, pane),
        None,
        "a flash with it off"
    );
}
