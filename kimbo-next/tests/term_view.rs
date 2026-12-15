//! Terminal view behaviour on the gpui test platform: scrolling the
//! viewport into history, also with full scrollback, across a resize
//! and into the alternate screen.
//!
//! Every window runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, on the engine `KIMBO_NEXT_ENGINE` picks (kimbo-vt by
//! default). The pane's command prints `seq 1 200` and then prints every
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
use kimbo_next::engine::CursorShape;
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
        "kimbo-next-test-term-view-{}-{}",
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

/// The engine's rows as text, screen and history (`y` as `read_row`).
fn engine_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, y: isize) -> String {
    vcx.update(|_, cx| {
        kimbo_next::engine::conformance::row_text(&**view.read(cx).pane().engine(), y)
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

/// Ruling P10. With the scrollback full (100 lines, history no longer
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

/// Review minor 5. A resize while scrolled back keeps the viewport on its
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
        .advance_clock(kimbo_next::term_view::RESIZE_DEBOUNCE + Duration::from_millis(10));
    draw(&mut vcx);
    let after = shown(&mut vcx, &view);
    assert!(after.len() < rows_before, "the grid lost rows");
    if row_ids(&mut vcx, &view) {
        assert_eq!(after[0], top, "the top row stayed: {after:#?}");
    } else {
        assert_eq!(offset(&mut vcx, &view), 50, "the offset stayed");
    }
}

/// Review minor 5. A program entering the alternate screen while the view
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

/// Review minor 2. A program that resizes the grid itself (DECCOLM to 132
/// columns, allowed by mode 40) is fitted back to the window after the
/// debounce. alacritty ignores DECCOLM, so there the grid never changes.
#[gpui::test]
async fn grid_the_program_resized_is_fitted_back(cx: &mut TestAppContext) {
    install_with(cx, SEQ_SCRIPT, None, true);
    let (_handle, mut vcx, view) = open(cx).await;
    let size =
        |vcx: &mut VisualTestContext| vcx.update(|_, cx| view.read(cx).pane().engine().size());
    draw(&mut vcx);
    let fitted = size(&mut vcx);
    assert_ne!(fitted.0, 132, "the window does not hold 132 columns");
    vcx.update(|_, cx| view.read(cx).pane().write(b"\\033[?40h\\033[?3hdone\n"));
    wait_shown(&mut vcx, &view, "the marker", |rows| rows[0] == "done");
    if size(&mut vcx).0 != 132 {
        println!("skipped: this engine ignores DECCOLM");
        return;
    }
    vcx.executor()
        .advance_clock(kimbo_next::term_view::RESIZE_DEBOUNCE + Duration::from_millis(10));
    draw(&mut vcx);
    assert_eq!(size(&mut vcx), fitted, "fitted back to the window");
}

/// Final review minor 2. A view hidden while scrolled back (its tab went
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

/// Final review minor 1. A shell that ended before its view set the
/// pane's waker (it exits at once) still reports its exit, so its tab
/// closes.
#[gpui::test]
async fn shell_that_exited_before_the_view_reports_its_exit(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    use kimbo_next::engine::EngineKind;
    use kimbo_next::pane::{Pane, PaneState};
    use kimbo_next::TerminalEvent;

    cx.executor().allow_parking();
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-term-view-early-exit-{}",
        std::process::id()
    ));
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.command = Some(vec!["exit".into(), "7".into()]);
    cx.update(|cx| cx.set_global(TempHome(home)));
    let pane = Pane::spawn(
        launch.pane.create_engine(EngineKind::from_env()),
        launch.pane.clone(),
    )
    .expect("spawn pane");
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

    let look = kimbo_next::look::Look::builtin_default();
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
        kimbo_next::settings::update(cx, |s| {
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

    cx.update(|cx| kimbo_next::settings::update(cx, |s| s.config.cursor.blink = false));
    for i in 0..20 {
        assert_eq!(
            cursor_drawn(&mut vcx, &view),
            (true, false),
            "blink off, probe {i}"
        );
        advance(&mut vcx, 100);
    }

    cx.update(|cx| kimbo_next::settings::update(cx, |s| s.config.cursor.blink = true));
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
