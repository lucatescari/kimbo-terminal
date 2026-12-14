//! Terminal view behaviour on the gpui test platform: scrolling the
//! viewport into history.
//!
//! Every window runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, on the engine `KIMBO_NEXT_ENGINE` picks (kimbo-vt by
//! default). The pane's command prints `seq 1 200` and then prints every
//! line the test writes to it as a `printf` format, with echo off, so the
//! grid is deterministic. The assertions read the rows the view last drew
//! (`TerminalView::visible_text`), which is the grid the user sees; the
//! pixels of the same frames are covered by `tests/term_pixels.rs`.
//!
//! The pane keeps its launch size here (80 x 26): the window's resize
//! debounce runs on the test clock, which these tests never advance.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase,
    VisualTestContext, WindowHandle,
};
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// 200 lines of history and screen, then each line written to the pane is
/// printed as a `printf` format.
const SEQ_SCRIPT: &str = "stty -echo; seq 1 200; while IFS= read -r l; do printf \"$l\"; done";

/// Rows of the pane. `seq 1 200` leaves `176` to `200` and the cursor's
/// empty row on a 26 row screen, so 50 rows back the top row is `126`.
const ROWS: u16 = 26;

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn install(cx: &mut TestAppContext) {
    // Why: the pane's reader thread wakes the view from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-term-view-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 80;
    launch.pane.rows = ROWS;
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), SEQ_SCRIPT.into()]);
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home));
    });
}

async fn open(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    Entity<TerminalView>,
) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    let view = handle
        .update(&mut vcx, |root, _, _| root.terminal().cloned())
        .expect("window open")
        .expect("the window has a terminal");
    (handle, vcx, view)
}

/// Draws a frame.
fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

/// The rows the view drew in its last frame.
fn shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| view.read(cx).visible_text())
}

fn offset(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> usize {
    vcx.update(|_, cx| view.read(cx).viewport_offset())
}

/// Draws frames until the drawn rows satisfy `pred`.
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

/// One wheel event of `lines` over the grid (positive scrolls back).
fn wheel(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, lines: f32) {
    let position = vcx
        .update(|_, cx| view.read(cx).cell_bounds(10, 10))
        .expect("a frame was drawn")
        .center();
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0.0, lines)),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
    draw(vcx);
}

fn seq_screen(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    let rows = wait_shown(vcx, view, "seq's last line", |rows| {
        rows.get(usize::from(ROWS) - 2).map(String::as_str) == Some("200")
    });
    assert_eq!(rows[0], "176", "the screen starts at 176: {rows:#?}");
    rows
}

/// The wheel scrolls 50 rows into history (row 0 shows `126`) and back to
/// the bottom (row 0 `176`, the last line `200`); it stops at both ends.
/// Typing while scrolled back jumps to the bottom.
#[gpui::test]
async fn wheel_scrolls_into_history_and_back(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx, view) = open(cx).await;
    let bottom = seq_screen(&mut vcx, &view);

    wheel(&mut vcx, &view, 50.0);
    assert_eq!(offset(&mut vcx, &view), 50);
    let back = shown(&mut vcx, &view);
    assert_eq!(back[0], "126", "50 rows back: {back:#?}");
    assert_eq!(back[25], "151", "the last row 50 rows back");

    // One more row back shapes only the row that scrolled in, on an engine
    // whose row ids stay with their rows (alacritty numbers every read
    // afresh, so it reshapes what moved: a known cost).
    let misses =
        |vcx: &mut VisualTestContext| vcx.update(|_, cx| view.read(cx).row_cache().misses());
    let stable_ids = vcx.update(|_, cx| view.read(cx).pane().engine().capabilities().row_ids);
    let settled = misses(&mut vcx);
    wheel(&mut vcx, &view, 1.0);
    assert_eq!(shown(&mut vcx, &view)[0], "125");
    if stable_ids {
        assert_eq!(misses(&mut vcx) - settled, 1, "only the new row is shaped");
    }
    wheel(&mut vcx, &view, -1.0);
    assert_eq!(shown(&mut vcx, &view), back);

    wheel(&mut vcx, &view, -1000.0);
    assert_eq!(offset(&mut vcx, &view), 0, "stops at the bottom");
    assert_eq!(shown(&mut vcx, &view), bottom, "back at the bottom");

    // History holds 1..175: the wheel stops at its top.
    wheel(&mut vcx, &view, 10_000.0);
    let top = shown(&mut vcx, &view);
    assert_eq!(top[0], "1", "the top of history: {top:#?}");
    assert_eq!(offset(&mut vcx, &view), 175);

    // Typing scrolls to the bottom.
    vcx.update(|_, cx| view.update(cx, |view, cx| view.send_input(b"typed\n", cx)));
    assert_eq!(offset(&mut vcx, &view), 0, "input jumps to the bottom");
    let rows = wait_shown(&mut vcx, &view, "the typed line", |rows| {
        rows[usize::from(ROWS) - 1] == "typed"
    });
    assert_eq!(rows[0], "176");
}

/// While scrolled back, new output keeps the viewport on the same rows (the
/// offset grows with history); at the bottom the view follows the output.
#[gpui::test]
async fn new_output_does_not_yank_a_scrolled_back_viewport(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx, view) = open(cx).await;
    seq_screen(&mut vcx, &view);
    wheel(&mut vcx, &view, 50.0);
    let back = shown(&mut vcx, &view);
    assert_eq!(back[0], "126");

    let history = |vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| view.read(cx).pane().engine().history_len())
    };
    let before = history(&mut vcx);
    for i in 0..5 {
        vcx.update(|_, cx| {
            view.read(cx)
                .pane()
                .write(format!("more {i}\\n\n").as_bytes())
        });
    }
    let deadline = Instant::now() + OUTPUT_WAIT;
    while history(&mut vcx) < before + 5 {
        assert!(Instant::now() < deadline, "the output never arrived");
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
    draw(&mut vcx);
    assert_eq!(
        shown(&mut vcx, &view),
        back,
        "the scrolled back viewport shows the same rows"
    );
    assert_eq!(offset(&mut vcx, &view), 55, "the offset grew with history");

    // At the bottom, output moves the view along.
    vcx.update(|_, cx| view.update(cx, |view, _| view.scroll_to_bottom()));
    draw(&mut vcx);
    assert_eq!(offset(&mut vcx, &view), 0);
    vcx.update(|_, cx| view.read(cx).pane().write(b"tail\n"));
    let rows = wait_shown(&mut vcx, &view, "the tail line", |rows| {
        rows[usize::from(ROWS) - 1] == "tail"
    });
    assert_eq!(rows[usize::from(ROWS) - 2], "more 4");
    assert_eq!(offset(&mut vcx, &view), 0, "still at the bottom");
}
