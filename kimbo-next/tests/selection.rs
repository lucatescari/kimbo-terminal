//! Mouse selection in the terminal on the gpui test platform: drags by
//! cell halves, double and triple clicks, Shift extend, Option rectangles,
//! right click, autoscroll past an edge, what clears a selection, a
//! selection on rows that output scrolls and evicts, and selections in
//! split panes and a second window.
//!
//! Every window runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, on the engine `KIMBO_NEXT_ENGINE` picks (kimbo-vt by
//! default). The pane's command prints a fixed text, then prints every
//! line the test writes to it as a `printf` format, with echo off. The
//! assertions read what the user would copy (`selection_text`, through the
//! engine's buffer) and the rows the overlay draws (`overlay_rows`); the
//! pixels are covered by `tests/text_pixels.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point,
    ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, WindowHandle,
};
use kimbo_next::chrome::terminal_menu::MenuRow;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// Rows of the pane: 22 fit above the status bar in the test window, so
/// every row can be clicked.
const ROWS: u16 = 22;

/// Prints `$0` as a format, then each line written to the pane.
const SCRIPT: &str = "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_home() -> std::path::PathBuf {
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "kimbo-next-test-selection-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Windows run `script` (with `arg` as `$0`) in a `cols` x 22 pane that
/// keeps `scrollback` lines (the default when `None`) and fits the window
/// when `fit`.
fn install_with(
    cx: &mut TestAppContext,
    script: &str,
    arg: &str,
    cols: u16,
    scrollback: Option<usize>,
    fit: bool,
) -> std::path::PathBuf {
    // Why: the pane's reader thread wakes the view from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    let home = temp_home();
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = cols;
    launch.pane.rows = ROWS;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        script.into(),
        arg.into(),
    ]);
    if let Some(lines) = scrollback {
        launch.pane.scrollback_lines = lines;
    }
    launch.fit_to_window = fit;
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home.clone()));
    });
    home
}

/// An 80 column pane that prints `format` and keeps its size.
fn install(cx: &mut TestAppContext, format: &str) {
    install_with(cx, SCRIPT, format, 80, None, false);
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

fn shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| view.read(cx).visible_text())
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

fn text(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Option<String> {
    vcx.update(|_, cx| view.read(cx).selection_text())
}

fn has_selection(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> bool {
    vcx.update(|_, cx| view.read(cx).has_selection())
}

fn overlay_rows(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<u16> {
    vcx.update(|_, cx| view.read(cx).overlay_rows())
}

/// A point in cell (`col`, `row`), `frac` of the way across it, at its
/// vertical centre.
fn at(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    col: u16,
    row: u16,
    frac: f32,
) -> Point<Pixels> {
    let b = vcx
        .update(|_, cx| view.read(cx).cell_bounds(col, row))
        .expect("a frame was drawn");
    point(b.origin.x + b.size.width * frac, b.center().y)
}

const LEFT: f32 = 0.25;
const CENTRE: f32 = 0.5;
const RIGHT: f32 = 0.75;

fn drag(
    vcx: &mut VisualTestContext,
    from: Point<Pixels>,
    to: Point<Pixels>,
    button: MouseButton,
    modifiers: Modifiers,
) {
    vcx.simulate_mouse_down(from, button, modifiers);
    vcx.simulate_mouse_move(to, button, modifiers);
    vcx.simulate_mouse_up(to, button, modifiers);
    draw(vcx);
}

/// A click with `count` (2 for a double click): every press of the series,
/// each with its release, as macOS sends them.
fn clicks(vcx: &mut VisualTestContext, position: Point<Pixels>, count: usize) {
    for click_count in 1..=count {
        vcx.simulate_event(MouseDownEvent {
            position,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        vcx.simulate_event(MouseUpEvent {
            position,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
        });
    }
    draw(vcx);
}

fn wheel(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, lines: f32) {
    let position = at(vcx, view, 10, 10, CENTRE);
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0.0, lines)),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
    draw(vcx);
}

fn hello(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    wait_shown(vcx, view, "hello world", |rows| rows[0] == "hello world");
}

// ---------------------------------------------------------------------------

/// A drag from the left quarter of `h` to the right quarter of `o` selects
/// "hello"; a press and release at one point selects nothing.
#[gpui::test]
async fn drag_selects_by_cell_halves(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (_handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    let (a, b) = (
        at(&mut vcx, &view, 0, 0, LEFT),
        at(&mut vcx, &view, 4, 0, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"));
    assert_eq!(overlay_rows(&mut vcx, &view), vec![0]);

    let c = at(&mut vcx, &view, 2, 0, CENTRE);
    drag(&mut vcx, c, c, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&mut vcx, &view), None);
    assert!(!has_selection(&mut vcx, &view));
    assert!(overlay_rows(&mut vcx, &view).is_empty());
}

/// A double click selects the word under it by xterm's separators; a
/// triple click selects every row of a soft-wrapped line.
#[gpui::test]
async fn double_click_word_triple_click_line(cx: &mut TestAppContext) {
    let long: String = (0..70).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
    install_with(
        cx,
        SCRIPT,
        &format!("{long}\\r\\nls src/main.rs:12 more"),
        30,
        None,
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "both lines", |rows| {
        rows[3] == "ls src/main.rs:12 more"
    });
    // The 'm' of "main".
    let m = at(&mut vcx, &view, 7, 3, CENTRE);
    clicks(&mut vcx, m, 2);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("src/main.rs:12"));

    let middle = at(&mut vcx, &view, 12, 1, CENTRE);
    clicks(&mut vcx, middle, 3);
    assert_eq!(text(&mut vcx, &view), Some(long));
    assert_eq!(overlay_rows(&mut vcx, &view), vec![0, 1, 2]);
}

/// Shift+click extends the selection to the click.
#[gpui::test]
async fn shift_click_extends(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (_handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    let (a, b) = (
        at(&mut vcx, &view, 0, 0, LEFT),
        at(&mut vcx, &view, 4, 0, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"));
    let end = at(&mut vcx, &view, 10, 0, RIGHT);
    vcx.simulate_click(end, Modifiers::shift());
    draw(&mut vcx);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello world"));
}

/// Option+drag selects a rectangle.
#[gpui::test]
async fn option_drag_selects_a_rectangle(cx: &mut TestAppContext) {
    install(cx, "abcd\\r\\nefgh\\r\\nijkl");
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "three rows", |rows| rows[2] == "ijkl");
    let (a, b) = (
        at(&mut vcx, &view, 1, 0, LEFT),
        at(&mut vcx, &view, 2, 2, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::alt());
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("bc\nfg\njk"));
    assert_eq!(overlay_rows(&mut vcx, &view), vec![0, 1, 2]);
}

/// A right click selects the word under it, unless it lands inside the
/// selection, which then stays.
#[gpui::test]
async fn right_click_selects_word_unless_inside(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (_handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    let r = at(&mut vcx, &view, 8, 0, CENTRE);
    vcx.simulate_mouse_down(r, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(r, MouseButton::Right, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("world"));

    let (a, b) = (
        at(&mut vcx, &view, 0, 0, LEFT),
        at(&mut vcx, &view, 10, 0, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello world"));
    let w = at(&mut vcx, &view, 6, 0, CENTRE);
    vcx.simulate_mouse_down(w, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(w, MouseButton::Right, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello world"));
}

/// 300 lines: a drag from row 5 to 30 px above the grid scrolls history
/// every 50 ms and the selection follows into it; the release stops it.
#[gpui::test]
async fn drag_past_top_edge_scrolls_history(cx: &mut TestAppContext) {
    install_with(
        cx,
        "stty -echo; seq 1 300; while IFS= read -r l; do printf \"$l\"; done",
        "",
        80,
        None,
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "seq's last line", |rows| {
        rows.get(usize::from(ROWS) - 2).map(String::as_str) == Some("300")
    });
    let from = at(&mut vcx, &view, 1, 5, CENTRE);
    let top = vcx
        .update(|_, cx| view.read(cx).cell_bounds(0, 0))
        .expect("a frame was drawn")
        .origin
        .y;
    let above = point(from.x, top - px(30.0));
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(above, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).viewport_offset()),
        0,
        "no scroll before the first tick"
    );
    vcx.executor().advance_clock(Duration::from_millis(200));
    draw(&mut vcx);
    let offset = vcx.update(|_, cx| view.read(cx).viewport_offset());
    assert!(offset > 0, "the drag scrolled history");
    let start = vcx.update(|_, cx| {
        let view = view.read(cx);
        let engine = view.pane().engine();
        view.selection()
            .and_then(|s| s.span(&**engine))
            .map(|s| s.start.y)
    });
    assert!(
        start.is_some_and(|y| y < 0),
        "the selection starts in history: {start:?}"
    );

    vcx.simulate_mouse_up(above, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    let released = vcx.update(|_, cx| view.read(cx).viewport_offset());
    vcx.executor().advance_clock(Duration::from_millis(200));
    draw(&mut vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).viewport_offset()),
        released,
        "the release stopped the scrolling"
    );
    assert!(has_selection(&mut vcx, &view), "the selection stays");
}

/// A drag past the bottom edge scrolls toward the bottom, and an Option
/// (block) drag keeps its column while it does.
#[gpui::test]
async fn drag_past_bottom_edge_scrolls_down_block_keeps_column(cx: &mut TestAppContext) {
    install_with(
        cx,
        "stty -echo; seq 1 300; while IFS= read -r l; do printf \"$l\"; done",
        "",
        80,
        None,
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "seq's last line", |rows| {
        rows.get(usize::from(ROWS) - 2).map(String::as_str) == Some("300")
    });
    wheel(&mut vcx, &view, 30.0);
    let start = vcx.update(|_, cx| view.read(cx).viewport_offset());
    assert!(start > 0, "the wheel went back into history");

    let from = at(&mut vcx, &view, 1, 5, CENTRE);
    let last = vcx
        .update(|_, cx| view.read(cx).cell_bounds(0, ROWS - 1))
        .expect("a frame was drawn");
    let below = point(from.x, last.origin.y + last.size.height + px(30.0));
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::alt());
    vcx.simulate_mouse_move(below, MouseButton::Left, Modifiers::alt());
    draw(&mut vcx);
    vcx.executor().advance_clock(Duration::from_millis(200));
    draw(&mut vcx);
    let offset = vcx.update(|_, cx| view.read(cx).viewport_offset());
    assert!(
        offset < start,
        "the drag scrolled down: {start} to {offset}"
    );
    let (anchor_col, head_col) = vcx.update(|_, cx| {
        let s = view.read(cx).selection().cloned().expect("a selection");
        (s.anchor.at.col, s.head.at.col)
    });
    assert_eq!(head_col, anchor_col, "the block keeps its column");
    vcx.simulate_mouse_up(below, MouseButton::Left, Modifiers::alt());
}

/// Scrolling keeps the selection; typing clears it.
#[gpui::test]
async fn typing_clears_scrolling_keeps(cx: &mut TestAppContext) {
    install_with(
        cx,
        "stty -echo; seq 1 100; printf 'hello world'; while IFS= read -r l; do printf \"$l\"; done",
        "",
        80,
        None,
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "hello world", |rows| {
        rows[usize::from(ROWS) - 1] == "hello world"
    });
    // Rows 0 to 20 hold 80 to 100: "90" is on row 10.
    let ninety = at(&mut vcx, &view, 0, 10, CENTRE);
    clicks(&mut vcx, ninety, 2);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("90"));
    assert_eq!(overlay_rows(&mut vcx, &view), vec![10]);
    wheel(&mut vcx, &view, 3.0);
    assert_eq!(vcx.update(|_, cx| view.read(cx).viewport_offset()), 3);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("90"), "kept");
    assert_eq!(overlay_rows(&mut vcx, &view), vec![13], "drawn 3 rows down");

    vcx.simulate_input("x");
    draw(&mut vcx);
    assert_eq!(text(&mut vcx, &view), None, "typing cleared it");
    assert!(overlay_rows(&mut vcx, &view).is_empty());
}

/// In a program that tracks the mouse, a plain drag goes to the program
/// and selects nothing; a Shift drag selects and sends nothing.
#[gpui::test]
async fn shift_drag_selects_in_mouse_programs(cx: &mut TestAppContext) {
    let home = temp_home();
    std::fs::create_dir_all(&home).expect("temp dir");
    let sink = home.join("in");
    let script = format!(
        "printf '\\033[?1000hready'; stty raw -echo; cat > '{}'",
        sink.display()
    );
    install_with(cx, &script, "", 80, None, false);
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "ready", |rows| rows[0] == "ready");
    let size = || std::fs::metadata(&sink).map(|m| m.len()).unwrap_or(0);

    let (a, b) = (
        at(&mut vcx, &view, 0, 0, LEFT),
        at(&mut vcx, &view, 4, 0, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    let deadline = Instant::now() + OUTPUT_WAIT;
    while size() == 0 {
        assert!(Instant::now() < deadline, "the program never got a report");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !has_selection(&mut vcx, &view),
        "a plain drag selects nothing"
    );
    // Press and release, each `ESC [ M b x y`.
    let deadline = Instant::now() + OUTPUT_WAIT;
    while size() < 12 {
        assert!(Instant::now() < deadline, "the release never arrived");
        std::thread::sleep(Duration::from_millis(20));
    }
    let before = size();

    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::shift());
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("ready"));
    std::thread::sleep(Duration::from_millis(300));
    draw(&mut vcx);
    assert_eq!(size(), before, "the Shift drag sent nothing");
    let _ = std::fs::remove_dir_all(&home);
}

fn engine_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, y: isize) -> String {
    vcx.update(|_, cx| {
        kimbo_next::engine::conformance::row_text(&**view.read(cx).pane().engine(), y)
            .unwrap_or_default()
    })
}

/// Writes `lines` lines (`<tag> 0`, ...) and waits until the last is on
/// the engine's screen.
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

/// Review Focus 1. With a scrollback of 50, a selection on "marker" stays
/// on it while output scrolls it up (text and highlight); once the row is
/// evicted the selection is gone, never pointing at other text.
#[gpui::test]
async fn selection_follows_rows_while_output_evicts_them(cx: &mut TestAppContext) {
    install_with(
        cx,
        "stty -echo; seq 1 60; printf 'marker\\n'; while IFS= read -r l; do printf \"$l\"; done",
        "",
        80,
        Some(50),
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "marker", |rows| rows[20] == "marker");
    let row_ids = vcx.update(|_, cx| view.read(cx).pane().engine().capabilities().row_ids);
    let m = at(&mut vcx, &view, 2, 20, CENTRE);
    clicks(&mut vcx, m, 3);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("marker"));
    assert_eq!(overlay_rows(&mut vcx, &view), vec![20]);

    print_lines(&mut vcx, &view, "more", 10);
    draw(&mut vcx);
    if row_ids {
        assert_eq!(text(&mut vcx, &view).as_deref(), Some("marker"));
        assert_eq!(overlay_rows(&mut vcx, &view), vec![10], "moved up 10");
    } else {
        // Decision 24: without row identity the selection ends at the
        // first output that scrolls.
        assert_eq!(text(&mut vcx, &view), None);
    }

    print_lines(&mut vcx, &view, "evict", 100);
    draw(&mut vcx);
    assert!(
        vcx.update(|_, cx| view.read(cx).selection().is_none()),
        "the evicted selection is gone"
    );
    assert_eq!(text(&mut vcx, &view), None);
    assert!(overlay_rows(&mut vcx, &view).is_empty());
}

/// A pane height change (more rows) clears the selection; a width change
/// alone keeps it.
#[gpui::test]
async fn row_count_change_clears_width_change_keeps(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, "hello world", 80, None, true);
    let (_handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    let select = |vcx: &mut VisualTestContext| {
        let (a, b) = (at(vcx, &view, 0, 0, LEFT), at(vcx, &view, 4, 0, RIGHT));
        drag(vcx, a, b, MouseButton::Left, Modifiers::none());
        assert_eq!(text(vcx, &view).as_deref(), Some("hello"));
    };
    let settle = |vcx: &mut VisualTestContext| {
        draw(vcx);
        vcx.executor()
            .advance_clock(kimbo_next::term_view::RESIZE_DEBOUNCE + Duration::from_millis(10));
        draw(vcx);
    };
    let size =
        |vcx: &mut VisualTestContext| vcx.update(|_, cx| view.read(cx).pane().engine().size());
    select(&mut vcx);
    let viewport = vcx.update(|window, _| window.viewport_size());
    let (cols, rows) = size(&mut vcx);

    vcx.simulate_resize(gpui::size(viewport.width, viewport.height + px(120.0)));
    settle(&mut vcx);
    assert!(size(&mut vcx).1 > rows, "the grid gained rows");
    assert_eq!(text(&mut vcx, &view), None, "a row count change clears it");

    select(&mut vcx);
    let (_, rows) = size(&mut vcx);
    let viewport = vcx.update(|window, _| window.viewport_size());
    vcx.simulate_resize(gpui::size(viewport.width + px(120.0), viewport.height));
    settle(&mut vcx);
    assert_eq!(size(&mut vcx).1, rows, "the same rows");
    assert!(size(&mut vcx).0 > cols, "more columns");
    if vcx.update(|_, cx| view.read(cx).pane().engine().capabilities().row_ids) {
        assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"), "kept");
    } else {
        // Decision 24: alacritty's row ids end at any change that can move
        // rows, a resize included, so the selection ends there.
        assert_eq!(text(&mut vcx, &view), None);
    }
}

fn pane_views(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<Entity<TerminalView>> {
    handle
        .update(vcx, |root, _, _| {
            let panes = root.tabs().panes(0);
            panes
                .ids()
                .into_iter()
                .map(|id| panes.view(id).expect("pane exists").clone())
                .collect()
        })
        .expect("window open")
}

/// Rule 3: a selection in one pane of a split leaves the other pane and a
/// second window without one.
#[gpui::test]
async fn selection_in_one_pane_leaves_the_other(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, "hello world", 80, None, true);
    let (handle, mut vcx, _) = open(cx).await;
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let views = pane_views(&mut vcx, handle);
    assert_eq!(views.len(), 2, "the split made two panes");
    let (p, q) = (views[0].clone(), views[1].clone());
    hello(&mut vcx, &p);
    hello(&mut vcx, &q);
    let (_handle_b, mut vcx_b, b) = open(cx).await;
    hello(&mut vcx_b, &b);

    let (from, to) = (at(&mut vcx, &p, 0, 0, LEFT), at(&mut vcx, &p, 4, 0, RIGHT));
    drag(&mut vcx, from, to, MouseButton::Left, Modifiers::none());
    draw(&mut vcx_b);
    assert_eq!(text(&mut vcx, &p).as_deref(), Some("hello"));
    assert_eq!(overlay_rows(&mut vcx, &p), vec![0]);
    assert!(vcx.update(|_, cx| q.read(cx).selection().is_none()));
    assert!(overlay_rows(&mut vcx, &q).is_empty());
    assert!(vcx_b.update(|_, cx| b.read(cx).selection().is_none()));
    assert!(overlay_rows(&mut vcx_b, &b).is_empty());
}

/// The program turning on mouse tracking clears the selection.
#[gpui::test]
async fn mouse_tracking_on_clears(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (_handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    let (a, b) = (
        at(&mut vcx, &view, 0, 0, LEFT),
        at(&mut vcx, &view, 4, 0, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"));
    vcx.update(|_, cx| view.read(cx).pane().write(b"\\033[?1000h!\n"));
    wait_shown(&mut vcx, &view, "the marker", |rows| {
        rows[0] == "hello world!"
    });
    assert_eq!(text(&mut vcx, &view), None);
    assert!(overlay_rows(&mut vcx, &view).is_empty());
}

/// ⌘L (Clear Buffer, through the keymap) clears the selection with the
/// text under it.
#[gpui::test]
async fn cmd_l_clears_the_selection(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (_handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    let (a, b) = (
        at(&mut vcx, &view, 0, 0, LEFT),
        at(&mut vcx, &view, 4, 0, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"));
    vcx.simulate_keystrokes("cmd-l");
    draw(&mut vcx);
    assert!(
        !has_selection(&mut vcx, &view),
        "the clear ends the selection"
    );
    assert!(
        overlay_rows(&mut vcx, &view).is_empty(),
        "nothing highlighted"
    );
}

// ---------------------------------------------------------------------------
// Copy and select all

fn clipboard(vcx: &mut VisualTestContext) -> Option<String> {
    vcx.read_from_clipboard().and_then(|item| item.text())
}

fn copy_available(vcx: &mut VisualTestContext) -> bool {
    vcx.update(|window, cx| window.is_action_available(&kimbo_next::Copy, cx))
}

/// Two panes, each with a selection; the focused one is copied, both keep
/// theirs.
#[gpui::test]
async fn cmd_c_copies_the_focused_panes_selection(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, "from-x", 80, None, true);
    let (handle, mut vcx, _) = open(cx).await;
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let views = pane_views(&mut vcx, handle);
    assert_eq!(views.len(), 2, "the split made two panes");
    let (p, q) = (views[0].clone(), views[1].clone());
    wait_shown(&mut vcx, &p, "from-x", |rows| rows[0] == "from-x");
    wait_shown(&mut vcx, &q, "from-x", |rows| rows[0] == "from-x");
    // Make the two texts differ: select "from-" in P and "x" in Q.
    let (a, b) = (at(&mut vcx, &p, 0, 0, LEFT), at(&mut vcx, &p, 4, 0, RIGHT));
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    let (c, d) = (at(&mut vcx, &q, 5, 0, LEFT), at(&mut vcx, &q, 5, 0, RIGHT));
    drag(&mut vcx, c, d, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&mut vcx, &p).as_deref(), Some("from-"));
    assert_eq!(text(&mut vcx, &q).as_deref(), Some("x"));
    // The press in Q focuses it.
    vcx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("x"));
    assert_eq!(text(&mut vcx, &p).as_deref(), Some("from-"));
    assert_eq!(text(&mut vcx, &q).as_deref(), Some("x"));
}

/// Copy is unavailable and does nothing without a selection.
#[gpui::test]
async fn copy_is_unavailable_without_a_selection(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (_handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    assert!(!copy_available(&mut vcx));
    vcx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("before"));

    let (a, b) = (
        at(&mut vcx, &view, 0, 0, LEFT),
        at(&mut vcx, &view, 4, 0, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    assert!(copy_available(&mut vcx));
    vcx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("hello"));
    // The selection stays after a copy.
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"));
}

/// The palette's "Copy selection" row runs the same Copy as ⌘C on the
/// pane the palette was opened from.
#[gpui::test]
async fn palette_copy_row_copies(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    let (a, b) = (
        at(&mut vcx, &view, 0, 0, LEFT),
        at(&mut vcx, &view, 4, 0, RIGHT),
    );
    drag(&mut vcx, a, b, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"));
    vcx.simulate_keystrokes("cmd-k");
    vcx.simulate_input("copy");
    draw(&mut vcx);
    let palette = handle
        .update(&mut vcx, |root, _, _| root.palette().cloned())
        .expect("window open")
        .expect("the palette is open");
    let first = palette.read_with(&vcx, |p, _| {
        let labels = p.labels();
        labels.get(p.selected()).map(|l| l.to_string())
    });
    assert_eq!(first.as_deref(), Some("Copy selection"));
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("hello"));
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"), "kept");
}

/// A double click on blanks selects only spaces: copying leaves the
/// clipboard alone.
#[gpui::test]
async fn copying_only_blanks_leaves_the_clipboard(cx: &mut TestAppContext) {
    install(cx, "a     b");
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "a     b", |rows| rows[0] == "a     b");
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    let blank = at(&mut vcx, &view, 3, 0, CENTRE);
    clicks(&mut vcx, blank, 2);
    assert!(has_selection(&mut vcx, &view));
    vcx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("before"));
}

/// Select all covers history, the screen and the prompt line; typing
/// clears it.
#[gpui::test]
async fn cmd_a_then_cmd_c_copies_everything(cx: &mut TestAppContext) {
    install_with(
        cx,
        "stty -echo; i=0; while [ $i -lt 200 ]; do echo \"n $i\"; i=$((i+1)); done; \
         printf 'prompt>'; cat",
        "",
        80,
        None,
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "the prompt", |rows| {
        rows.iter().any(|r| r == "prompt>")
    });
    vcx.simulate_keystrokes("cmd-a");
    draw(&mut vcx);
    vcx.simulate_keystrokes("cmd-c");
    let mut want: Vec<String> = (0..200).map(|i| format!("n {i}")).collect();
    want.push("prompt>".into());
    let got = clipboard(&mut vcx).expect("copied");
    let got: Vec<&str> = got.lines().skip_while(|l| l.is_empty()).collect();
    assert_eq!(
        got.len(),
        want.len(),
        "first lines: {:?}",
        &got[..got.len().min(5)]
    );
    assert_eq!(got, want);
    vcx.simulate_input("x");
    assert!(!has_selection(&mut vcx, &view));
}

/// A wrapped line with wide characters copies as one line.
#[gpui::test]
async fn copy_keeps_wide_and_wrapped_text(cx: &mut TestAppContext) {
    let line = "日本語テキストabc def";
    install_with(cx, SCRIPT, line, 10, None, false);
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "the wrapped line", |rows| rows[2] == "f");
    let p = at(&mut vcx, &view, 2, 0, CENTRE);
    clicks(&mut vcx, p, 3);
    vcx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some(line));
}

/// Option+click moves the shell's cursor with arrow keys: Left arrows by
/// character, `ESC O D` in application cursor mode; nothing after a press
/// held 600 ms, in a scrolled back viewport, or (a mouse report instead)
/// with mouse tracking on.
#[gpui::test]
async fn option_click_moves_the_shell_cursor(cx: &mut TestAppContext) {
    let home = temp_home();
    std::fs::create_dir_all(&home).expect("temp dir");
    let sink = home.join("in");
    // History first, then "$ hello" on row 0 with the cursor after it.
    // Each later stage waits for a flag file and shows a marker on a row
    // the cursor does not use.
    let script = format!(
        "seq 1 40; printf '\\033[H\\033[2K$ hello'; stty raw -echo; cat > '{sink}' <&0 & \
         while [ ! -e '{h}/go1' ]; do sleep 0.05; done; printf '\\0337\\033[10;1HA1\\0338\\033[?1h'; \
         while [ ! -e '{h}/go2' ]; do sleep 0.05; done; printf '\\0337\\033[11;1HA2\\0338\\033[?1l\\033[?1000h'; wait",
        sink = sink.display(),
        h = home.display()
    );
    install_with(cx, &script, "", 80, None, false);
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "the prompt", |rows| rows[0] == "$ hello");
    let read = || std::fs::read(&sink).unwrap_or_default();
    let wait_for = |vcx: &mut VisualTestContext, want: &[u8]| {
        let deadline = Instant::now() + OUTPUT_WAIT;
        while read().len() < want.len() {
            draw(vcx);
            assert!(Instant::now() < deadline, "got {:?}, want {want:?}", read());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(read(), want);
    };
    let settle = |vcx: &mut VisualTestContext| {
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            draw(vcx);
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let alt_click = |vcx: &mut VisualTestContext, p: Point<Pixels>| {
        vcx.simulate_mouse_down(p, MouseButton::Left, Modifiers::alt());
        vcx.simulate_mouse_up(p, MouseButton::Left, Modifiers::alt());
        draw(vcx);
    };

    let target = at(&mut vcx, &view, 2, 0, CENTRE);
    alt_click(&mut vcx, target);
    let mut want = b"\x1b[D".repeat(5);
    wait_for(&mut vcx, &want);
    assert!(!has_selection(&mut vcx, &view), "a click selects nothing");

    std::fs::write(home.join("go1"), b"").unwrap();
    wait_shown(&mut vcx, &view, "application cursor mode", |rows| {
        rows[9] == "A1"
    });
    alt_click(&mut vcx, target);
    want.extend(b"\x1bOD".repeat(5));
    wait_for(&mut vcx, &want);

    // Held too long.
    vcx.simulate_mouse_down(target, MouseButton::Left, Modifiers::alt());
    vcx.executor().advance_clock(Duration::from_millis(600));
    vcx.simulate_mouse_up(target, MouseButton::Left, Modifiers::alt());
    draw(&mut vcx);
    settle(&mut vcx);
    assert_eq!(read(), want, "a slow press moved nothing");

    // Scrolled back: the prompt is on row 3.
    wheel(&mut vcx, &view, 3.0);
    assert_eq!(vcx.update(|_, cx| view.read(cx).viewport_offset()), 3);
    let shown_target = at(&mut vcx, &view, 2, 3, CENTRE);
    alt_click(&mut vcx, shown_target);
    settle(&mut vcx);
    assert_eq!(read(), want, "scrolled back moved nothing");
    wheel(&mut vcx, &view, -3.0);
    assert_eq!(vcx.update(|_, cx| view.read(cx).viewport_offset()), 0);

    // Mouse tracking: a report, no arrows.
    std::fs::write(home.join("go2"), b"").unwrap();
    wait_shown(&mut vcx, &view, "mouse tracking", |rows| rows[10] == "A2");
    let before = want.len();
    alt_click(&mut vcx, target);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while read().len() < before + 12 {
        draw(&mut vcx);
        assert!(Instant::now() < deadline, "no mouse report: {:?}", read());
        std::thread::sleep(Duration::from_millis(20));
    }
    settle(&mut vcx);
    let got = read();
    assert_eq!(&got[..before], &want[..]);
    assert_eq!(&got[before..before + 3], b"\x1b[M", "a mouse report");
    assert_eq!(got.len(), before + 12, "one press and one release: {got:?}");
    let _ = std::fs::remove_dir_all(&home);
}

/// Kimbo Next UI bugs, 5 (owner ruling): at a prompt the shell marks
/// (OSC 133), the first ⌘A selects only the command line being typed and
/// a second ⌘A the whole buffer. An engine that does not track the marks
/// (the alacritty adapter) selects the whole buffer at once.
#[gpui::test]
async fn cmd_a_selects_the_command_line_then_everything(cx: &mut TestAppContext) {
    install(
        cx,
        "earlier output\\n\\033]133;A\\007~ $ \\033]133;B\\007echo hi there",
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "the prompt", |rows| {
        rows.get(1).is_some_and(|r| r == "~ $ echo hi there")
    });
    let marks = vcx.update(|_, cx| view.read(cx).pane().engine().capabilities().prompt_marks);
    vcx.simulate_keystrokes("cmd-a");
    draw(&mut vcx);
    let first = text(&mut vcx, &view).expect("a selection");
    if marks {
        assert_eq!(first, "echo hi there", "the first ⌘A");
        assert_eq!(overlay_rows(&mut vcx, &view), vec![1]);
        vcx.simulate_keystrokes("cmd-a");
        draw(&mut vcx);
    }
    let all = text(&mut vcx, &view).expect("a selection");
    assert!(
        all.starts_with("earlier output\n~ $ echo hi there"),
        "⌘A did not select everything: {all:?}"
    );
}

/// Without OSC 133 marks the first ⌘A selects the whole buffer.
#[gpui::test]
async fn cmd_a_without_marks_selects_everything(cx: &mut TestAppContext) {
    install(cx, "earlier output\\n~ $ echo hi there");
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "the prompt", |rows| {
        rows.get(1).is_some_and(|r| r == "~ $ echo hi there")
    });
    vcx.simulate_keystrokes("cmd-a");
    draw(&mut vcx);
    let all = text(&mut vcx, &view).expect("a selection");
    assert!(
        all.starts_with("earlier output\n~ $ echo hi there"),
        "⌘A did not select everything: {all:?}"
    );
}

// ---------------------------------------------------------------------------
// The right click menu

/// The open terminal menu's rows: `label shortcut`, `!` before a disabled
/// item, `---` for a separator; `None` with no menu.
fn menu(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<Vec<String>> {
    draw(vcx);
    handle
        .update(vcx, |root, window, cx| root.terminal_menu(window, cx))
        .expect("window open")
        .map(|rows| {
            rows.into_iter()
                .map(|row| match row {
                    MenuRow::Separator => "---".to_string(),
                    MenuRow::Item {
                        label,
                        shortcut,
                        enabled,
                    } => format!(
                        "{}{label} {}",
                        if enabled { "" } else { "!" },
                        shortcut.unwrap_or_default()
                    ),
                })
                .collect()
        })
}

fn right_click(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    draw(vcx);
}

fn pick(vcx: &mut VisualTestContext, label: &str) {
    draw(vcx);
    let at = vcx
        .debug_bounds(Box::leak(
            format!("terminal-menu-item:{label}").into_boxed_str(),
        ))
        .unwrap_or_else(|| panic!("menu item {label} was not laid out"))
        .center();
    vcx.simulate_click(at, Modifiers::none());
    draw(vcx);
}

/// A right click on a word selects it and opens the menu with its live
/// shortcuts, Copy enabled; on an empty row there is nothing to copy and
/// Copy is dimmed.
#[gpui::test]
async fn right_click_menu_items_follow_the_selection(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    assert_eq!(menu(&mut vcx, handle), None);
    let word = at(&mut vcx, &view, 8, 0, CENTRE);
    right_click(&mut vcx, word);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("world"));
    assert_eq!(
        menu(&mut vcx, handle).expect("the menu opened"),
        [
            "Copy ⌘C",
            "Paste ⌘V",
            "Select All ⌘A",
            "---",
            "Clear ⌘L",
            "---",
            "Split Right ⌘D",
            "Split Down ⌘⇧D",
            "Find… ⌘F",
        ]
    );
    vcx.simulate_keystrokes("escape");
    assert_eq!(menu(&mut vcx, handle), None, "Escape closes it");

    let empty = at(&mut vcx, &view, 40, 12, CENTRE);
    right_click(&mut vcx, empty);
    assert!(
        !has_selection(&mut vcx, &view),
        "nothing selected on blanks"
    );
    let rows = menu(&mut vcx, handle).expect("the menu opened");
    assert_eq!(rows[0], "!Copy ⌘C", "Copy is dimmed without a selection");
    assert_eq!(rows[1], "Paste ⌘V");
}

/// Copy from the menu copies the word the right click selected and
/// keeps the selection; a click outside closes the menu.
#[gpui::test]
async fn right_click_copy_copies_the_word_and_keeps_it(cx: &mut TestAppContext) {
    install(cx, "hello world");
    let (handle, mut vcx, view) = open(cx).await;
    hello(&mut vcx, &view);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    let p = at(&mut vcx, &view, 1, 0, CENTRE);
    right_click(&mut vcx, p);
    pick(&mut vcx, "Copy");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("hello"));
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"), "kept");
    assert_eq!(menu(&mut vcx, handle), None, "picking closes it");

    // A right click inside the selection keeps it; Select All from the
    // menu then selects everything.
    let p = at(&mut vcx, &view, 2, 0, CENTRE);
    right_click(&mut vcx, p);
    assert_eq!(text(&mut vcx, &view).as_deref(), Some("hello"));
    pick(&mut vcx, "Select All");
    assert!(text(&mut vcx, &view).is_some_and(|t| t.contains("hello world")));

    let p = at(&mut vcx, &view, 1, 0, CENTRE);
    right_click(&mut vcx, p);
    assert!(menu(&mut vcx, handle).is_some());
    let outside = at(&mut vcx, &view, 60, 15, CENTRE);
    vcx.simulate_click(outside, Modifiers::none());
    assert_eq!(menu(&mut vcx, handle), None, "a click outside closes it");
}
