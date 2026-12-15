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
    Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, WindowHandle,
};
use kimbo_next::chrome::tab_row::tab_close_selector;
use kimbo_next::engine::conformance::row_text;
use kimbo_next::panes::PaneId;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView, ACTIVATION_GUARD};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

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

/// Clicks the middle of a cell of `view`'s grid.
fn click_cell(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    let at = vcx
        .update(|_, cx| view.read(cx).cell_bounds(10, 10))
        .expect("a frame")
        .center();
    vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
}

/// The window is in the background with pane 1 focused. The click that
/// brings it to the front lands on pane 2: the window is active, pane 2
/// has the focus, and its program gets no mouse report for that click.
/// Once the guard is over, a click is the program's again.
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
    vcx.executor().advance_clock(ACTIVATION_GUARD * 2);
    vcx.deactivate_window();
    assert!(!vcx.update(|window, _| window.is_window_active()));

    // The click that activates the window: AppKit makes it key, then
    // delivers the press.
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    vcx.executor().advance_clock(Duration::from_millis(20));
    click_cell(&mut vcx, &second);
    assert!(vcx.update(|window, _| window.is_window_active()));
    assert_eq!(active_pane(&mut vcx, handle), two, "pane 2 has the focus");
    let focused = vcx.update(|window, cx| second.read(cx).focus_handle().is_focused(window));
    assert!(focused, "pane 2's terminal takes the keys");
    assert!(
        !reported(&mut vcx, &second),
        "the activating click is not reported: {:#?}",
        screen(&mut vcx, &second)
    );

    // After the guard a click is reported, so the check above can see one.
    vcx.executor()
        .advance_clock(ACTIVATION_GUARD + Duration::from_millis(50));
    click_cell(&mut vcx, &second);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !reported(&mut vcx, &second) {
        assert!(Instant::now() < deadline, "a later click was not reported");
    }
    assert!(!reported(&mut vcx, &first), "pane 1 never got a report");
}

/// A click on tab 2's close button 100 ms after the window came to the
/// front closes nothing; the same click 300 ms after does.
#[gpui::test]
async fn activating_click_on_close_x_is_ignored(cx: &mut TestAppContext) {
    install(cx, Some(MOUSE_SCRIPT));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    assert_eq!(tab_count(&mut vcx, handle), 2);
    vcx.executor().advance_clock(ACTIVATION_GUARD * 2);
    vcx.deactivate_window();

    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    let x = bounds(&mut vcx, tab_close_selector(1)).center();
    vcx.executor().advance_clock(Duration::from_millis(100));
    vcx.simulate_mouse_down(x, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(x, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        tab_count(&mut vcx, handle),
        2,
        "the activating click closes nothing"
    );

    vcx.executor().advance_clock(Duration::from_millis(200));
    let x = bounds(&mut vcx, tab_close_selector(1)).center();
    vcx.simulate_mouse_down(x, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(x, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        tab_count(&mut vcx, handle),
        1,
        "a click 300 ms after closes it"
    );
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
            "cd {}; printf '\\033]7;file://host{}\\007'; echo in-second",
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
