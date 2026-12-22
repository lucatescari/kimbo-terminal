//! Terminal view behaviour on the gpui test platform: scrolling the
//! viewport into history, also with full scrollback, across a resize
//! and into the alternate screen.
//!
//! Every window runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, on kimbo-vt. The pane's command prints `seq 1 200` and then prints every
//! line the test writes to it as a `printf` format, with echo off, so the
//! grid is deterministic. The assertions read the rows the view last drew
//! (`TerminalView::visible_text`), which is the grid the user sees; the
//! pixels of the same frames are covered by `tests/term_pixels.rs`.
//!
//! Most tests keep the pane at its launch size (80 x 26,
//! `fit_to_window` off); the resize test lets the grid follow the window
//! and moves the test clock past the resize debounce.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase,
    VisualTestContext, WindowHandle,
};
use kimbo::engine::CursorShape;
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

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
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn install(cx: &mut TestAppContext) {
    install_with(cx, SEQ_SCRIPT, None, false);
}

/// Windows run `script`, keep `scrollback` lines (the default when
/// `None`) and fit the window when `fit`.
fn install_with(cx: &mut TestAppContext, script: &str, scrollback: Option<usize>, fit: bool) {
    // Why: the pane's reader thread wakes the view from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-term-view-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 80;
    launch.pane.rows = ROWS;
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    if let Some(lines) = scrollback {
        launch.pane.scrollback_lines = lines;
    }
    launch.fit_to_window = fit;
    cx.update(|cx| {
        kimbo::init(cx);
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
    // whose row ids stay with their rows.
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

/// The engine's rows as text, screen and history (`y` as `read_row`).
fn engine_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, y: isize) -> String {
    vcx.update(|_, cx| {
        kimbo::engine::conformance::row_text(&**view.read(cx).pane().engine(), y)
            .unwrap_or_default()
    })
}

fn row_ids(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> bool {
    vcx.update(|_, cx| view.read(cx).pane().engine().capabilities().row_ids)
}

fn history(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> usize {
    vcx.update(|_, cx| view.read(cx).pane().engine().history_len())
}

/// Writes `lines` lines (`<tag> 0`, `<tag> 1`, ...) through the pane and
/// waits until the last is on the engine's screen.
fn print_lines(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, tag: &str, lines: usize) {
    let mut text = String::new();
    for i in 0..lines {
        text.push_str(&format!("{tag} {i}\\n\n"));
    }
    vcx.update(|_, cx| view.read(cx).pane().write(text.as_bytes()));
    let last = format!("{tag} {}", lines - 1);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while engine_row(vcx, view, ROWS as isize - 2) != last {
        assert!(Instant::now() < deadline, "{last} never arrived");
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

/// With the scrollback full (100 lines, history no longer
/// grows), a scrolled back viewport stays on the same rows as output
/// arrives, on an engine with stable row ids; once its top row is evicted
/// it shows the oldest row. Without row ids the offset stays (the rows
/// move up with the output, the documented limit).
#[gpui::test]
async fn full_scrollback_keeps_a_scrolled_back_viewport_still(cx: &mut TestAppContext) {
    install_with(
        cx,
        "stty -echo; seq 1 300; while IFS= read -r l; do printf \"$l\"; done",
        Some(100),
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "seq's last line", |rows| {
        rows.get(usize::from(ROWS) - 2).map(String::as_str) == Some("300")
    });
    assert_eq!(history(&mut vcx, &view), 100, "the scrollback is full");
    wheel(&mut vcx, &view, 20.0);
    let back = shown(&mut vcx, &view);
    assert_eq!(back[0], "256", "20 rows back from 276");

    print_lines(&mut vcx, &view, "more", 10);
    assert_eq!(history(&mut vcx, &view), 100, "history did not grow");
    draw(&mut vcx);
    if row_ids(&mut vcx, &view) {
        assert_eq!(shown(&mut vcx, &view), back, "the viewport stayed still");
        assert_eq!(offset(&mut vcx, &view), 30);

        // 80 more lines evict the rows the viewport showed: it shows the
        // oldest row kept.
        print_lines(&mut vcx, &view, "evict", 80);
        draw(&mut vcx);
        assert_eq!(offset(&mut vcx, &view), 100, "at the oldest row");
        let oldest = engine_row(&mut vcx, &view, -100);
        assert_eq!(shown(&mut vcx, &view)[0], oldest);
    } else {
        assert_eq!(
            offset(&mut vcx, &view),
            20,
            "without row ids the offset stays"
        );
        assert_eq!(shown(&mut vcx, &view)[0], "266", "and the rows moved up");
    }
}

/// A resize while scrolled back keeps the viewport on its
/// rows (row ids), or its offset (no row ids).
#[gpui::test]
async fn resize_while_scrolled_back_keeps_the_rows(cx: &mut TestAppContext) {
    install_with(cx, SEQ_SCRIPT, None, true);
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "seq's last line", |rows| {
        rows.iter()
            .rev()
            .find(|r| !r.is_empty())
            .map(String::as_str)
            == Some("200")
    });
    wheel(&mut vcx, &view, 50.0);
    let top = shown(&mut vcx, &view)[0].clone();
    let rows_before = shown(&mut vcx, &view).len();

    vcx.simulate_resize(gpui::size(gpui::px(700.0), gpui::px(420.0)));
    draw(&mut vcx);
    vcx.executor()
        .advance_clock(kimbo::term_view::RESIZE_DEBOUNCE + Duration::from_millis(10));
    draw(&mut vcx);
    let after = shown(&mut vcx, &view);
    assert!(after.len() < rows_before, "the grid lost rows");
    if row_ids(&mut vcx, &view) {
        assert_eq!(after[0], top, "the top row stayed: {after:#?}");
    } else {
        assert_eq!(offset(&mut vcx, &view), 50, "the offset stayed");
    }
}

/// A program entering the alternate screen while the view
/// is scrolled back: the alternate screen has no history, so the view is
/// at the bottom and shows the program's screen.
#[gpui::test]
async fn alt_screen_while_scrolled_back_shows_the_program(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx, view) = open(cx).await;
    seq_screen(&mut vcx, &view);
    wheel(&mut vcx, &view, 50.0);
    vcx.update(|_, cx| {
        view.read(cx)
            .pane()
            .write(b"\\033[?1049h\\033[Halt screen\n")
    });
    let rows = wait_shown(&mut vcx, &view, "the alternate screen", |rows| {
        rows[0] == "alt screen"
    });
    assert!(rows[1..].iter().all(String::is_empty), "{rows:#?}");
    assert_eq!(offset(&mut vcx, &view), 0);
}

/// A program that resizes the grid itself (DECCOLM to 132
/// columns, allowed by mode 40) is fitted back to the window after the
/// debounce.
///
/// As in the app, the pane's wake for the program's output draws one
/// frame and then nothing draws: the fit-back must not wait for a later
/// frame (more output, a cursor blink) to start its debounce.
#[gpui::test]
async fn grid_the_program_resized_is_fitted_back(cx: &mut TestAppContext) {
    install_with(cx, SEQ_SCRIPT, None, true);
    let (_handle, mut vcx, view) = open(cx).await;
    let size =
        |vcx: &mut VisualTestContext| vcx.update(|_, cx| view.read(cx).pane().engine().size());
    wait_shown(&mut vcx, &view, "seq's last line", |rows| {
        rows.iter()
            .rev()
            .find(|r| !r.is_empty())
            .map(String::as_str)
            == Some("200")
    });
    let fitted = size(&mut vcx);
    assert_ne!(fitted.0, 132, "the window does not hold 132 columns");
    // DECCOLM clears and homes the screen; the explicit clear and home do
    // the same on an engine that ignores it, so on both the cursor ends
    // after the marker, at (4, 0), once the engine has read the whole
    // write (and only then: seq left it on the last row).
    vcx.update(|_, cx| {
        view.read(cx)
            .pane()
            .write(b"\\033[?40h\\033[?3h\\033[2J\\033[Hdone\n")
    });
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        let cursor = vcx.update(|_, cx| view.read(cx).pane().engine().cursor());
        if (cursor.x, cursor.y) == (4, 0) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the engine never read the marker"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // The pane's wake for that output (owed for at most a frame interval)
    // draws the one frame; nothing else draws until the clock moves.
    std::thread::sleep(kimbo::pane::FRAME_INTERVAL * 4);
    vcx.run_until_parked();
    assert_eq!(
        shown(&mut vcx, &view)[0],
        "done",
        "the wake drew the marker"
    );
    if size(&mut vcx).0 != 132 {
        println!("skipped: this engine ignores DECCOLM");
        return;
    }
    vcx.executor()
        .advance_clock(kimbo::term_view::RESIZE_DEBOUNCE + Duration::from_millis(10));
    draw(&mut vcx);
    assert_eq!(size(&mut vcx), fitted, "fitted back to the window");
}

/// A view hidden while scrolled back (its tab went
/// behind another) finds its rows again when it is shown, with the
/// scrollback full and output arriving meanwhile: a hidden view keeps no
/// rows, only the id of its top row. Without row ids the offset stays.
#[gpui::test]
async fn hidden_view_keeps_a_scrolled_back_viewport_on_its_rows(cx: &mut TestAppContext) {
    install_with(
        cx,
        "stty -echo; seq 1 300; while IFS= read -r l; do printf \"$l\"; done",
        Some(100),
        false,
    );
    let (handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "seq's last line", |rows| {
        rows.get(usize::from(ROWS) - 2).map(String::as_str) == Some("300")
    });
    assert_eq!(history(&mut vcx, &view), 100, "the scrollback is full");
    wheel(&mut vcx, &view, 20.0);
    let back = shown(&mut vcx, &view);
    assert_eq!(back[0], "256", "20 rows back from 276");

    // A second tab hides the first.
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    assert!(!vcx.update(|_, cx| view.read(cx).is_visible()), "hidden");
    print_lines(&mut vcx, &view, "more", 10);
    assert_eq!(history(&mut vcx, &view), 100, "history did not grow");

    vcx.simulate_keystrokes("cmd-1");
    assert!(vcx.update(|_, cx| view.read(cx).is_visible()), "shown");
    assert_eq!(
        handle
            .update(&mut vcx, |root, _, _| root.terminal().cloned())
            .expect("window open")
            .map(|v| v.entity_id()),
        Some(view.entity_id()),
        "the first tab is in front"
    );
    draw(&mut vcx);
    if row_ids(&mut vcx, &view) {
        assert_eq!(shown(&mut vcx, &view), back, "the viewport kept its rows");
        assert_eq!(offset(&mut vcx, &view), 30);
    } else {
        assert_eq!(offset(&mut vcx, &view), 20, "without row ids it stays");
    }
}

/// A shell that ended before its view set the
/// pane's waker (it exits at once) still reports its exit, so its tab
/// closes.
#[gpui::test]
async fn shell_that_exited_before_the_view_reports_its_exit(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    use kimbo::pane::{Pane, PaneState};
    use kimbo::TerminalEvent;

    cx.executor().allow_parking();
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-term-view-early-exit-{}",
        std::process::id()
    ));
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.command = Some(vec!["exit".into(), "7".into()]);
    cx.update(|cx| cx.set_global(TempHome(home)));
    let pane = Pane::spawn(launch.pane.create_engine(), launch.pane.clone()).expect("spawn pane");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while pane.state() == PaneState::Running {
        assert!(Instant::now() < deadline, "the shell never exited");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Its reader is done: the exit's one wake found no waker.
    while !pane.reader_finished() {
        assert!(Instant::now() < deadline, "the reader never ended");
        std::thread::sleep(Duration::from_millis(10));
    }

    let look = kimbo::look::Look::builtin_default();
    let font = launch.font.clone().unwrap_or_else(|| look.font.clone());
    // Subscribed as the view is made, as a tab subscribes, so no event
    // the view raises on its first wake is missed.
    let exits = Rc::new(RefCell::new(Vec::new()));
    let seen = exits.clone();
    let (_host, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| TerminalView::new(pane, &look, &font, window, cx));
        let subscription = cx.subscribe(&view, move |_, _, event: &TerminalEvent, _| {
            if let TerminalEvent::Exited(code) = event {
                seen.borrow_mut().push(*code);
            }
        });
        Host {
            view,
            _subscription: subscription,
        }
    });
    vcx.run_until_parked();
    assert_eq!(*exits.borrow(), vec![Some(7)], "one exit, with its code");
}

/// Every terminal view of `handle`, all tabs and panes.
fn all_views(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<Entity<TerminalView>> {
    handle
        .update(vcx, |root, _, _| {
            let tabs = root.tabs();
            (0..tabs.len())
                .flat_map(|ix| {
                    let panes = tabs.panes(ix);
                    panes
                        .ids()
                        .into_iter()
                        .filter_map(|id| panes.view(id).cloned())
                        .collect::<Vec<_>>()
                })
                .collect()
        })
        .expect("window open")
}

/// Draws frames until the engine holds more than `rows` rows of history.
fn wait_history(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, rows: usize) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    while history(vcx, view) <= rows {
        assert!(
            Instant::now() < deadline,
            "history never passed {rows}: {}",
            history(vcx, view)
        );
        std::thread::sleep(Duration::from_millis(20));
        draw(vcx);
    }
}

/// 3000 lines, then the pane idles.
const LONG_SCRIPT: &str = "stty -echo; seq 1 3000; exec cat >/dev/null";

/// The cursor style and history size from the settings reach every pane
/// of every window (the `TerminalOptions` global, two windows): the
/// engine's cursor is an underline and history is cut to the new limit at
/// once, with the newest rows kept.
#[gpui::test]
async fn options_change_cursor_and_history_in_every_pane(cx: &mut TestAppContext) {
    install_with(cx, LONG_SCRIPT, None, false);
    let (a, mut avcx, p) = open(cx).await;
    avcx.simulate_keystrokes("cmd-d");
    avcx.run_until_parked();
    let (b, mut bvcx, _) = open(cx).await;
    let a_views = all_views(&mut avcx, a);
    let b_views = all_views(&mut bvcx, b);
    assert_eq!(a_views.len(), 2, "window A is split");
    assert_eq!(b_views.len(), 1);
    for view in &a_views {
        wait_history(&mut avcx, view, 2000);
    }
    for view in &b_views {
        wait_history(&mut bvcx, view, 2000);
    }
    let newest = engine_row(&mut avcx, &p, -1);

    cx.update(|cx| {
        kimbo::settings::update(cx, |s| {
            s.config.cursor.style = "underline".into();
            s.config.scrollback.lines = 1000;
        })
    });
    draw(&mut avcx);
    draw(&mut bvcx);
    for (vcx, views, name) in [(&mut avcx, &a_views, "A"), (&mut bvcx, &b_views, "B")] {
        for view in views {
            let (shape, history) = vcx.update(|_, cx| {
                let engine = view.read(cx).pane().engine();
                (engine.cursor().shape, engine.history_len())
            });
            assert_eq!(shape, CursorShape::Underline, "window {name}");
            assert!(history <= 1000, "window {name}: history {history}");
        }
    }
    assert_eq!(
        engine_row(&mut avcx, &p, -1),
        newest,
        "the newest row stays"
    );
}

/// Whether the view's last frame drew the cursor, and as the hollow
/// outline.
fn cursor_drawn(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> (bool, bool) {
    draw(vcx);
    vcx.update(|_, cx| {
        let view = view.read(cx);
        (view.cursor_visible(), view.cursor_hollow())
    })
}

fn advance(vcx: &mut VisualTestContext, ms: u64) {
    vcx.executor().advance_clock(Duration::from_millis(ms));
}

/// A blinking cursor in the focused pane of the active window is drawn
/// for 600 ms and hidden for 600 ms; typing shows it again at once and
/// starts the phase over. With blink off it is drawn on every probe, and
/// an unfocused pane draws the steady hollow cursor.
#[gpui::test]
async fn blinking_cursor_alternates_and_rests_while_typing(cx: &mut TestAppContext) {
    install(cx);
    let (h, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "200", |rows| {
        rows.iter().any(|r| r == "200")
    });
    // The pane wakes the view up to 8 ms (real time) after it fed the
    // last output, and a wake restarts the blink: let the last one land
    // before t0, or it would move the phase under the test.
    std::thread::sleep(Duration::from_millis(200));
    vcx.run_until_parked();
    let blinking = vcx.update(|_, cx| view.read(cx).pane().engine().cursor().blinking);
    assert!(blinking, "blink is on by default");
    // t0: the last output came in at this (test clock) time.
    assert_eq!(cursor_drawn(&mut vcx, &view), (true, false), "t0");
    advance(&mut vcx, 650);
    assert!(!cursor_drawn(&mut vcx, &view).0, "t0 + 650 ms");
    advance(&mut vcx, 600);
    assert!(cursor_drawn(&mut vcx, &view).0, "t0 + 1250 ms");
    advance(&mut vcx, 600);
    assert!(!cursor_drawn(&mut vcx, &view).0, "t0 + 1850 ms");
    vcx.update(|_, cx| view.update(cx, |view, cx| view.send_input(b"x", cx)));
    assert!(cursor_drawn(&mut vcx, &view).0, "typing shows it at once");
    advance(&mut vcx, 650);
    assert!(
        !cursor_drawn(&mut vcx, &view).0,
        "the phase starts over from the key"
    );

    cx.update(|cx| kimbo::settings::update(cx, |s| s.config.cursor.blink = false));
    for i in 0..20 {
        assert_eq!(
            cursor_drawn(&mut vcx, &view),
            (true, false),
            "blink off, probe {i}"
        );
        advance(&mut vcx, 100);
    }

    cx.update(|cx| kimbo::settings::update(cx, |s| s.config.cursor.blink = true));
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    assert_eq!(all_views(&mut vcx, h).len(), 2, "split");
    for i in 0..20 {
        assert_eq!(
            cursor_drawn(&mut vcx, &view),
            (true, true),
            "unfocused pane: steady hollow cursor, probe {i}"
        );
        advance(&mut vcx, 100);
    }
}

fn scrollbar(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
) -> Option<kimbo::term_view::scrollbar::ScrollbarPaint> {
    vcx.update(|_, cx| view.read(cx).drawn_scrollbar())
}

/// Splits the window's focused pane to the right and returns the new
/// (focused) pane's view once it shows `seq`'s last line.
fn split_right(
    handle: WindowHandle<KimboWindow>,
    vcx: &mut VisualTestContext,
    first: &Entity<TerminalView>,
) -> Entity<TerminalView> {
    vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo::SplitRight), cx));
    vcx.run_until_parked();
    let second = handle
        .update(vcx, |root, _, _| root.terminal().cloned())
        .expect("window open")
        .expect("the window has a terminal");
    assert_ne!(second.entity_id(), first.entity_id(), "a new pane");
    seq_screen(vcx, &second);
    second
}

/// A scroll shows the thumb in that pane only, inside the right
/// padding (right of the grid, 2 px from the pane's edge, 6 px wide);
/// 950 ms later (800 ms idle, 150 ms fade) it is no longer drawn. Output
/// at the bottom never shows it; output while scrolled back does.
#[gpui::test]
async fn scrollbar_fades_after_idle(cx: &mut TestAppContext) {
    use kimbo::term_view::scrollbar::{SCROLLBAR_INSET, SCROLLBAR_WIDTH, THUMB_ALPHA};
    install(cx);
    let (handle, mut vcx, left) = open(cx).await;
    seq_screen(&mut vcx, &left);
    let view = split_right(handle, &mut vcx, &left);
    draw(&mut vcx);
    assert!(scrollbar(&mut vcx, &view).is_none(), "hidden at rest");
    assert!(scrollbar(&mut vcx, &left).is_none(), "hidden at rest");

    wheel(&mut vcx, &view, 10.0);
    assert_eq!(offset(&mut vcx, &view), 10);
    let bar = scrollbar(&mut vcx, &view).expect("a scroll shows the thumb");
    assert!(
        scrollbar(&mut vcx, &left).is_none(),
        "the other pane shows none"
    );
    let (grid_right, pane_right) = vcx.update(|_, cx| {
        let v = view.read(cx);
        let origin = v.cell_bounds(0, 0).expect("a frame").origin;
        let area = v.grid_area().expect("a frame");
        (
            origin.x + area.width,
            origin.x + area.width + gpui::px(kimbo::look::metrics::TERMINAL_PAD_X),
        )
    });
    assert_eq!(bar.thumb.size.width, gpui::px(SCROLLBAR_WIDTH));
    assert_eq!(
        bar.thumb.right(),
        pane_right - gpui::px(SCROLLBAR_INSET),
        "inset 2 from the pane's right edge"
    );
    assert!(bar.thumb.left() >= grid_right, "right of the grid");
    assert!(bar.hit.left() >= grid_right, "its input strip too");

    // Faded in after 150 ms: fg at 24 %.
    vcx.executor().advance_clock(Duration::from_millis(200));
    draw(&mut vcx);
    let bar = scrollbar(&mut vcx, &view).expect("still shown at 200 ms");
    assert!((bar.color.a - THUMB_ALPHA).abs() < 1e-3, "{:?}", bar.color);

    vcx.executor().advance_clock(Duration::from_millis(750));
    draw(&mut vcx);
    assert!(scrollbar(&mut vcx, &view).is_none(), "gone 950 ms after");

    // Output at the bottom never shows it.
    vcx.update(|_, cx| view.update(cx, |v, _| v.scroll_to_bottom()));
    draw(&mut vcx);
    print_lines(&mut vcx, &view, "bottom", 5);
    draw(&mut vcx);
    assert!(
        scrollbar(&mut vcx, &view).is_none(),
        "output at the bottom does not show it"
    );

    // Output while scrolled back moves the viewport: it shows.
    wheel(&mut vcx, &view, 10.0);
    vcx.executor().advance_clock(Duration::from_millis(950));
    draw(&mut vcx);
    assert!(scrollbar(&mut vcx, &view).is_none(), "faded out again");
    print_lines(&mut vcx, &view, "back", 5);
    draw(&mut vcx);
    assert!(
        scrollbar(&mut vcx, &view).is_some(),
        "output under a scrolled back viewport shows it"
    );
    assert!(
        scrollbar(&mut vcx, &left).is_none(),
        "never in the other pane"
    );
}

/// The screen rows of the engine (not the viewport), as text.
fn screen_text(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    (0..ROWS as isize)
        .map(|y| engine_row(vcx, view, y))
        .collect()
}

/// With a program tracking the mouse (mode 1002, button
/// motion), dragging the thumb to the top scrolls to the oldest row and a
/// click on the empty track below the thumb pages down; none of it
/// reaches the program, whose terminal echoes every byte it gets (ESC as
/// `^[`, echoctl, unbuffered). A
/// click on the grid does reach it, so the check can see a report.
#[gpui::test]
async fn thumb_drag_scrolls(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    install_with(
        cx,
        "stty -icanon echo echoctl; seq 1 200; printf '\\033[?1002h'; exec cat >/dev/null",
        None,
        false,
    );
    let (handle, mut vcx, left) = open(cx).await;
    seq_screen(&mut vcx, &left);
    let view = split_right(handle, &mut vcx, &left);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while vcx.update(|_, cx| {
        view.read(cx).pane().engine().mouse_mode().0 == kimbo::engine::MouseTracking::None
    }) {
        assert!(Instant::now() < deadline, "mouse tracking never came on");
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }

    // The wheel is the program's now; `scroll_lines` shows the thumb.
    vcx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.scroll_lines(10);
            cx.notify();
        })
    });
    draw(&mut vcx);
    let bar = scrollbar(&mut vcx, &view).expect("scroll_lines shows the thumb");
    let x = bar.thumb.center().x;
    // Hovered: fg at 36 %, and it stays while the pointer is on it.
    vcx.simulate_mouse_move(bar.thumb.center(), None, Modifiers::none());
    vcx.executor().advance_clock(Duration::from_millis(1500));
    draw(&mut vcx);
    let hovered = scrollbar(&mut vcx, &view).expect("stays while hovered");
    assert!(
        (hovered.color.a - kimbo::term_view::scrollbar::THUMB_HOVER_ALPHA).abs() < 1e-3,
        "{:?}",
        hovered.color
    );
    vcx.simulate_mouse_down(bar.thumb.center(), MouseButton::Left, Modifiers::none());
    let above = point(x, bar.track.top() - gpui::px(40.0));
    vcx.simulate_mouse_move(
        point(x, bar.thumb.center().y - gpui::px(100.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_move(above, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(above, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    let history = history(&mut vcx, &view);
    assert_eq!(offset(&mut vcx, &view), history, "dragged to the top");
    assert_eq!(shown(&mut vcx, &view)[0], "1");

    // A click on the track below the thumb pages towards the bottom.
    let bar = scrollbar(&mut vcx, &view).expect("shown after the drag");
    let below = point(x, bar.track.bottom() - gpui::px(4.0));
    assert!(below.y > bar.thumb.bottom(), "below the thumb");
    vcx.simulate_mouse_down(below, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(below, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        offset(&mut vcx, &view),
        history - usize::from(ROWS),
        "one page down"
    );

    // Nothing reached the program.
    std::thread::sleep(Duration::from_millis(200));
    vcx.run_until_parked();
    let screen = screen_text(&mut vcx, &view);
    assert!(
        !screen.iter().any(|r| r.contains("^[[M")),
        "a mouse report leaked to the program: {screen:#?}"
    );

    // A click on the grid is reported, so the check above can see one
    // (at the bottom: a press on a history row is never reported).
    vcx.update(|_, cx| view.update(cx, |v, _| v.scroll_to_bottom()));
    draw(&mut vcx);
    let cell = vcx
        .update(|_, cx| view.read(cx).cell_bounds(5, 5))
        .expect("a frame")
        .center();
    vcx.simulate_mouse_down(cell, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(cell, MouseButton::Left, Modifiers::none());
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !screen_text(&mut vcx, &view)
        .iter()
        .any(|r| r.contains("^[[M"))
    {
        assert!(Instant::now() < deadline, "the grid click was not reported");
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
    assert!(
        scrollbar(&mut vcx, &left).is_none(),
        "never in the other pane"
    );
}

/// A window root holding one terminal view.
struct Host {
    view: Entity<TerminalView>,
    _subscription: gpui::Subscription,
}

impl gpui::Render for Host {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        self.view.clone()
    }
}

/// Waits until `view`'s program turned on mouse tracking.
fn wait_tracking(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    while vcx.update(|_, cx| {
        view.read(cx).pane().engine().mouse_mode().0 == kimbo::engine::MouseTracking::None
    }) {
        assert!(Instant::now() < deadline, "mouse tracking never came on");
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

/// Whether a mouse report reached `view`'s program (its tty echoes it as
/// `^[[M`), after letting the echo arrive.
fn reported(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> bool {
    std::thread::sleep(Duration::from_millis(200));
    vcx.run_until_parked();
    screen_text(vcx, view).iter().any(|r| r.contains("^[[M"))
}

/// Both programs track every motion (mode 1003) and echo what
/// they get. A thumb drag that leaves the strip into the grid, its own or
/// the other pane's, at a live row, and is released there sends no report
/// to either program, and selects or hovers nothing. Plain motion over a
/// grid afterwards is reported, so the check can see one.
#[gpui::test]
async fn thumb_drag_into_the_grid_reports_nothing(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    install_with(
        cx,
        "stty -icanon echo echoctl; seq 1 200; printf '\\033[?1003h'; exec cat >/dev/null",
        None,
        false,
    );
    let (handle, mut vcx, left) = open(cx).await;
    seq_screen(&mut vcx, &left);
    let right = split_right(handle, &mut vcx, &left);
    wait_tracking(&mut vcx, &left);
    wait_tracking(&mut vcx, &right);

    // Shows the left thumb at the bottom (offset 0: every row is live).
    let show = |vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| {
            left.update(cx, |v, cx| {
                v.scroll_lines(1);
                v.scroll_lines(-1);
                cx.notify();
            })
        });
        draw(vcx);
        assert_eq!(offset(vcx, &left), 0);
        scrollbar(vcx, &left).expect("scroll_lines shows the thumb")
    };
    let cell_x = |vcx: &mut VisualTestContext, view: &Entity<TerminalView>| {
        vcx.update(|_, cx| view.read(cx).cell_bounds(20, 0))
            .expect("a frame")
            .center()
            .x
    };
    let quiet = |vcx: &mut VisualTestContext, what: &str| {
        for (name, view) in [("left", &left), ("right", &right)] {
            assert!(
                !reported(vcx, view),
                "{what}: a report reached the {name} program: {:#?}",
                screen_text(vcx, view)
            );
            let (selection, link) = vcx.update(|_, cx| {
                let v = view.read(cx);
                (v.has_selection(), v.hovered_link().is_some())
            });
            assert!(!selection, "{what}: the {name} pane selected text");
            assert!(!link, "{what}: the {name} pane hovers a link");
        }
    };

    // Into its own grid.
    let bar = show(&mut vcx);
    let y = bar.thumb.center().y;
    let own = point(cell_x(&mut vcx, &left), y);
    vcx.simulate_mouse_down(bar.thumb.center(), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(own, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(own, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    quiet(&mut vcx, "drag into its own grid");

    // Across the other pane's grid.
    let bar = show(&mut vcx);
    let y = bar.thumb.center().y;
    let other = point(cell_x(&mut vcx, &right), y);
    vcx.simulate_mouse_down(bar.thumb.center(), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(other, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(other, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    quiet(&mut vcx, "drag across the other pane");

    // Plain motion over each grid is reported.
    for view in [&left, &right] {
        let at = vcx
            .update(|_, cx| view.read(cx).cell_bounds(30, 5))
            .expect("a frame")
            .center();
        vcx.simulate_mouse_move(at, None, Modifiers::none());
        let deadline = Instant::now() + OUTPUT_WAIT;
        while !reported(&mut vcx, view) {
            assert!(Instant::now() < deadline, "plain motion was not reported");
        }
    }
}

/// A thumb drag whose release was lost (the button
/// came up outside the window) ends at the next motion with no button
/// held: that motion is the program's again, and the view does not scroll.
#[gpui::test]
async fn thumb_drag_ends_when_no_button_is_held(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    install_with(
        cx,
        "stty -icanon echo echoctl; seq 1 200; printf '\\033[?1003h'; exec cat >/dev/null",
        None,
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    seq_screen(&mut vcx, &view);
    wait_tracking(&mut vcx, &view);
    vcx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.scroll_lines(1);
            v.scroll_lines(-1);
            cx.notify();
        })
    });
    draw(&mut vcx);
    let bar = scrollbar(&mut vcx, &view).expect("scroll_lines shows the thumb");
    vcx.simulate_mouse_down(bar.thumb.center(), MouseButton::Left, Modifiers::none());
    // No release: it happened outside the window. Motion with no button.
    let at = vcx
        .update(|_, cx| view.read(cx).cell_bounds(30, 2))
        .expect("a frame")
        .center();
    vcx.simulate_mouse_move(at, None, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        offset(&mut vcx, &view),
        0,
        "the lost drag scrolled the view"
    );
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !reported(&mut vcx, &view) {
        assert!(
            Instant::now() < deadline,
            "motion after the lost release was not reported: {:#?}",
            screen_text(&mut vcx, &view)
        );
    }
}

/// The alternate screen has no scrollbar, even right
/// after a scroll request.
#[gpui::test]
async fn no_scrollbar_on_the_alternate_screen(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx, view) = open(cx).await;
    seq_screen(&mut vcx, &view);
    wheel(&mut vcx, &view, 10.0);
    assert!(scrollbar(&mut vcx, &view).is_some(), "shown on the primary");
    vcx.update(|_, cx| {
        view.read(cx)
            .pane()
            .write(b"\\033[?1049h\\033[Halt screen\n")
    });
    wait_shown(&mut vcx, &view, "the alternate screen", |rows| {
        rows[0] == "alt screen"
    });
    vcx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.scroll_lines(5);
            cx.notify();
        })
    });
    draw(&mut vcx);
    assert!(
        scrollbar(&mut vcx, &view).is_none(),
        "the alternate screen has no scrollbar"
    );
}

/// Draws frames until the view shows `needle` on a row of its own output
/// (the echoed input has `$((6*7))` where the output has `42`).
fn wait_for_text(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, needle: &str) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        let text = vcx.update(|_, cx| view.read(cx).visible_text().join("\n"));
        if text.contains(needle) {
            return;
        }
        assert!(Instant::now() < deadline, "no {needle} in: {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs `argv`, an interactive shell with the prompt `kimbo$ `, sources
/// Kimbo's `script` in it and runs two commands. Returns the text of the
/// rows the engine names as prompt starts.
async fn prompts_with_init(cx: &mut TestAppContext, argv: &[&str], script: &str) -> Vec<String> {
    cx.executor().allow_parking();
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-term-view-{script}-{}",
        std::process::id()
    ));
    std::fs::remove_dir_all(&home).ok();
    let data = kimbo::data::DataPaths::for_home(&home);
    let dir = kimbo::settings::shell::write_scripts(&data).expect("scripts written");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 80;
    launch.pane.rows = ROWS;
    launch
        .pane
        .env
        .push(("ZDOTDIR".into(), home.display().to_string()));
    launch.pane.command = Some(argv.iter().map(|a| (*a).to_string()).collect());
    launch.fit_to_window = false;
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home));
    });
    let (_handle, mut vcx, view) = open(cx).await;
    let load = format!(
        "PS1='kimbo$ '; source '{}'; echo LOADED_$((6*7))\r",
        dir.join(script).display()
    );
    for (input, output) in [
        (load.as_str(), "LOADED_42"),
        ("echo one_$((1+1))\r", "one_2"),
        ("printf two_$((2+2))\r", "two_4"),
        ("echo three_$((3+3))\r", "three_6"),
    ] {
        vcx.update(|_, cx| view.update(cx, |v, cx| v.send_input(input.as_bytes(), cx)));
        wait_for_text(&mut vcx, &view, output);
    }
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(&mut vcx);
        let prompts: Vec<String> = vcx.update(|_, cx| {
            let engine = view.read(cx).pane().engine();
            engine
                .prompt_starts()
                .into_iter()
                .map(|y| kimbo::engine::conformance::row_text(&**engine, y).unwrap_or_default())
                .map(|row| row.trim_end().to_string())
                .collect()
        });
        // The fourth prompt waits for a command.
        if prompts.len() >= 4 || Instant::now() > deadline {
            return prompts;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

const PROMPT_ROWS: [&str; 4] = [
    "kimbo$ echo one_$((1+1))",
    "kimbo$ printf two_$((2+2))",
    "kimbo$ echo three_$((3+3))",
    "kimbo$",
];

/// The rows prompt jumps go to are there with Kimbo's own zsh script.
#[gpui::test]
async fn zsh_with_kimbo_init_marks_its_prompts(cx: &mut TestAppContext) {
    let prompts = prompts_with_init(cx, &["/bin/zsh", "-f", "-i"], "kimbo-init.zsh").await;
    assert_eq!(prompts, PROMPT_ROWS);
}

#[gpui::test]
async fn bash_with_kimbo_init_marks_its_prompts(cx: &mut TestAppContext) {
    let argv = ["/bin/bash", "--norc", "--noprofile", "-i"];
    let prompts = prompts_with_init(cx, &argv, "kimbo-init.bash").await;
    assert_eq!(prompts, PROMPT_ROWS);
}

/// Runs interactive zsh with `kimbo-init.zsh` (written by the settings'
/// own script writer into a temp data folder) and runs `false` in it after loading;
/// returns the command events the view raised for its tab.
async fn command_events_of_zsh(
    cx: &mut TestAppContext,
    tag: &str,
    shell_integration: bool,
) -> Vec<kimbo::engine::EngineEvent> {
    use kimbo::engine::EngineEvent;
    cx.executor().allow_parking();
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-term-view-cmd-{tag}-{}",
        std::process::id()
    ));
    std::fs::remove_dir_all(&home).ok();
    let data = kimbo::data::DataPaths::for_home(&home);
    let dir = kimbo::settings::shell::write_scripts(&data).expect("scripts written");
    let init = dir.join("kimbo-init.zsh");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 80;
    launch.pane.rows = ROWS;
    launch
        .pane
        .env
        .push(("ZDOTDIR".into(), home.display().to_string()));
    launch.pane.command = Some(vec!["/bin/zsh".into(), "-f".into(), "-i".into()]);
    launch.fit_to_window = false;
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home));
    });
    let (_handle, mut vcx, view) = open(cx).await;
    vcx.update(|_, cx| view.update(cx, |v, _| v.set_shell_integration(shell_integration)));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &kimbo::TerminalEvent, _| {
            if let kimbo::TerminalEvent::Engine(e @ EngineEvent::Command(_)) = event {
                sink.borrow_mut().push(e.clone());
            }
        })
    });
    // Load the hooks, wait for their own command to end, then run `false`.
    let load = format!("source '{}'; echo LOADED_$((6*7))\r", init.display());
    vcx.update(|_, cx| view.update(cx, |v, cx| v.send_input(load.as_bytes(), cx)));
    wait_for_text(&mut vcx, &view, "LOADED_42");
    seen.borrow_mut().clear();
    vcx.update(|_, cx| view.update(cx, |v, cx| v.send_input(b"false\r", cx)));
    if shell_integration {
        let deadline = Instant::now() + OUTPUT_WAIT;
        while !seen.borrow().iter().any(|e| {
            matches!(
                e,
                EngineEvent::Command(kimbo::engine::CommandEvent::Ended { .. })
            )
        }) {
            assert!(
                Instant::now() < deadline,
                "no command end: {:?}",
                seen.borrow()
            );
            draw(&mut vcx);
            std::thread::sleep(Duration::from_millis(20));
        }
    } else {
        // Nothing to wait for: a later command's output means the shell
        // went through the prompt that ends `false`.
        vcx.update(|_, cx| view.update(cx, |v, cx| v.send_input(b"echo DONE_$((6*7))\r", cx)));
        wait_for_text(&mut vcx, &view, "DONE_42");
    }
    // The prompt (and its precmd) follows the output.
    for _ in 0..20 {
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let events = seen.borrow().clone();
    events
}

#[gpui::test]
async fn real_shell_with_kimbo_init_reports_exit(cx: &mut TestAppContext) {
    use kimbo::engine::{CommandEvent, EngineEvent};
    let events = command_events_of_zsh(cx, "on", true).await;
    // The hooks' own marks may arrive around the clear, so `false`'s
    // start need not be first: it must come before its end.
    let started = events
        .iter()
        .position(|e| *e == EngineEvent::Command(CommandEvent::Started));
    let ended = events
        .iter()
        .position(|e| *e == EngineEvent::Command(CommandEvent::Ended { exit: Some(1) }));
    assert!(started.is_some(), "a command started: {events:?}");
    assert!(ended.is_some(), "`false` ended with exit 1: {events:?}");
    assert!(
        started < ended,
        "the start comes before the end: {events:?}"
    );
}

#[gpui::test]
async fn command_events_need_shell_integration(cx: &mut TestAppContext) {
    let events = command_events_of_zsh(cx, "off", false).await;
    assert!(events.is_empty(), "shell integration off: {events:?}");
}
