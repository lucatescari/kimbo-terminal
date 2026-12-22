//! Tabs in a window and hibernation of hidden tabs, on the gpui test
//! platform.
//!
//! Every tab runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, on kimbo-vt. Most panes run a script that prints every line the test writes
//! to it as a `printf` format, with echo off, so the test decides what the
//! program prints and when. Keys go in through `simulate_keystrokes` (the
//! keymap and gpui's dispatch, no System Events). The assertions read what
//! the user sees: the rows a view drew (`TerminalView::visible_text`), the
//! tab labels, the open windows. The pixels of a tab that comes back from
//! hibernation are compared in `tests/term_pixels.rs`.
//!
//! The hibernation timers (5 s hidden, 2 s without output) run on gpui's
//! test clock, which the tests move with `advance_clock`; no test sleeps
//! real time for them.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use kimbo::engine::conformance::row_text;
use kimbo::tabs::{HIBERNATE_HIDDEN_FOR, HIBERNATE_IDLE_FOR};
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// No echo, the first format (`$0`), then each line written to the pane
/// as a format of its own.
const PRINTF_SCRIPT: &str =
    "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

/// Kimbo's default scrollback, filled.
const FILL_SCRIPT: &str = "stty -echo; seq 1 10000; exec cat >/dev/null";

/// Deletes a test's temporary `HOME`s when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn install(cx: &mut TestAppContext) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-tabs-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TempHome(home));
    });
}

/// The next tab (or window) runs `/bin/sh -c script arg` at 80 x 24.
fn set_launch(cx: &mut gpui::App, script: &str, arg: &str) {
    let home = cx.global::<TempHome>().0.clone();
    let mut launch = TerminalLaunch::isolated_sh(home);
    launch.pane.cols = 80;
    launch.pane.rows = 24;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        script.into(),
        arg.into(),
    ]);
    launch.fit_to_window = false;
    cx.set_global(launch);
}

async fn open(
    cx: &mut TestAppContext,
    script: &str,
    arg: &str,
) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    cx.update(|cx| set_launch(cx, script, arg));
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    (handle, vcx)
}

/// Opens a tab with ⌘T whose pane runs `script` with `arg`.
fn new_tab(vcx: &mut VisualTestContext, script: &str, arg: &str) {
    vcx.update(|_, cx| set_launch(cx, script, arg));
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
}

fn tab_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().len())
        .expect("window open")
}

fn active(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().active())
        .expect("window open")
}

fn tab_view(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    ix: usize,
) -> Entity<TerminalView> {
    handle
        .update(vcx, |root, _, _| root.tabs().view(ix).clone())
        .expect("window open")
}

fn label(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) -> String {
    handle
        .update(vcx, |root, _, _| root.tabs().label(ix))
        .expect("window open")
}

fn activity(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) -> bool {
    handle
        .update(vcx, |root, _, _| {
            root.tabs().badge(ix) == Some(kimbo::tabs::Badge::Bell)
        })
        .expect("window open")
}

fn hibernated(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, ix: usize) -> bool {
    handle
        .update(vcx, |root, _, _| root.tabs().is_hibernated(ix))
        .expect("window open")
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| view.read(cx).visible_text())
}

/// The pane's screen as the engine holds it (also for a hidden tab).
fn engine_screen(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| {
        let engine = view.read(cx).pane().engine();
        let (_, rows) = engine.size();
        (0..rows as isize)
            .map(|y| row_text(&**engine, y).unwrap_or_default())
            .collect()
    })
}

fn cache_len(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> usize {
    vcx.update(|_, cx| view.read(cx).row_cache().len())
}

fn memory(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> usize {
    vcx.update(|_, cx| view.read(cx).pane().engine().memory_bytes())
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

/// Runs the app until the engine of `view` holds a screen satisfying
/// `pred`, drawing nothing on purpose (the view may be hidden), then lets
/// the pane's last wake reach the app.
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
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the engine never held {what}; screen: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    settle(vcx);
}

/// Lets a pane's wake (at most every 8 ms, once more after a burst) reach
/// the app.
fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

fn write(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, line: &str) {
    let ok = vcx.update(|_, cx| view.read(cx).pane().write(format!("{line}\n").as_bytes()));
    assert!(ok, "the pane took the input");
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
}

/// Two tabs: once the first is hidden its row cache is empty, and the tab
/// in front (the other instance of the shared state) keeps drawing with a
/// full cache. Switching back draws the first tab from scratch.
#[gpui::test]
async fn hidden_tab_holds_no_row_cache(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "one\\n").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "one", |rows| rows[0] == "one");
    assert!(cache_len(&mut vcx, &first) > 0, "a drawn tab caches rows");

    new_tab(&mut vcx, PRINTF_SCRIPT, "two\\n");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert_eq!(active(&mut vcx, handle), 1, "the new tab is in front");
    let second = tab_view(&mut vcx, handle, 1);
    wait_shown(&mut vcx, &second, "two", |rows| rows[0] == "two");

    assert_eq!(
        cache_len(&mut vcx, &first),
        0,
        "the hidden tab holds no shaped rows"
    );
    assert!(
        !vcx.update(|_, cx| first.read(cx).is_visible()),
        "the first tab is hidden"
    );
    assert!(
        cache_len(&mut vcx, &second) > 0,
        "the tab in front keeps its cache"
    );
    // Frames go to the tab in front only.
    let frames = vcx.update(|_, cx| first.read(cx).frames_drawn());
    draw(&mut vcx);
    draw(&mut vcx);
    assert_eq!(
        vcx.update(|_, cx| first.read(cx).frames_drawn()),
        frames,
        "a hidden tab draws no frames"
    );
    assert_eq!(shown(&mut vcx, &second)[0], "two");

    vcx.simulate_keystrokes("cmd-1");
    assert_eq!(active(&mut vcx, handle), 0);
    let rows = wait_shown(&mut vcx, &first, "one again", |rows| rows[0] == "one");
    assert_eq!(rows.len(), 24, "the whole screen is drawn again");
    assert!(cache_len(&mut vcx, &first) > 0);
    assert_eq!(cache_len(&mut vcx, &second), 0, "now the second is hidden");
}

/// A tab with 10,000 lines of history is hibernated once it has been
/// hidden for 5 s and quiet for 2 s, not before, and its engine then holds
/// at least 65 % less memory.
#[gpui::test]
async fn idle_hidden_tab_hibernates(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, FILL_SCRIPT, "").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "10000", |rows| {
        rows.iter().any(|r| r == "10000")
    });
    settle(&mut vcx);
    let before = memory(&mut vcx, &first);

    new_tab(&mut vcx, PRINTF_SCRIPT, "two\\n");
    assert_eq!(cache_len(&mut vcx, &first), 0, "hidden: no row cache");
    assert!(!hibernated(&mut vcx, handle, 0));

    advance(&mut vcx, HIBERNATE_HIDDEN_FOR - Duration::from_millis(500));
    assert!(
        !hibernated(&mut vcx, handle, 0),
        "hibernated before 5 s hidden"
    );
    advance(
        &mut vcx,
        Duration::from_secs(7) - HIBERNATE_HIDDEN_FOR + Duration::from_millis(500),
    );
    assert!(hibernated(&mut vcx, handle, 0), "hibernated after 7 s");
    assert!(
        !hibernated(&mut vcx, handle, 1),
        "the tab in front is not hibernated"
    );
    assert_eq!(cache_len(&mut vcx, &first), 0);

    let after = memory(&mut vcx, &first);
    println!("kimbo-vt engine memory: {before} -> {after} bytes");
    assert!(
        after * 100 <= before * 35,
        "memory dropped from {before} to {after} bytes, less than 65 %"
    );

    // Back in front: the history is all there.
    vcx.simulate_keystrokes("cmd-1");
    let rows = wait_shown(&mut vcx, &first, "10000", |rows| {
        rows.iter().any(|r| r == "10000")
    });
    assert!(rows.iter().any(|r| r == "9990"), "{rows:#?}");
    let oldest = vcx.update(|_, cx| {
        let engine = first.read(cx).pane().engine();
        let history = engine.history_len() as isize;
        row_text(&**engine, -history)
    });
    assert!(oldest.is_some(), "the oldest history row reads back");
}

/// The tab in front, of both windows, keeps its 10,000 lines of history
/// compressed once it has been quiet for 2 s, not before: at least 65 %
/// less memory. What it shows stays, and scrolling back draws the history.
#[gpui::test]
async fn quiet_front_tab_compresses_its_history(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx, FILL_SCRIPT, "").await;
    let (b, mut vcx_b) = open(cx, FILL_SCRIPT, "").await;
    let first = tab_view(&mut vcx_a, a, 0);
    let second = tab_view(&mut vcx_b, b, 0);
    let filled = |rows: &[String]| rows.iter().any(|r| r == "10000");
    let rows = wait_shown(&mut vcx_a, &first, "10000", filled);
    wait_shown(&mut vcx_b, &second, "10000", filled);
    settle(&mut vcx_a);
    let before = [&first, &second].map(|view| memory(&mut vcx_a, view));

    advance(&mut vcx_a, HIBERNATE_IDLE_FOR - Duration::from_millis(200));
    let early = [&first, &second].map(|view| memory(&mut vcx_a, view));
    assert_eq!(early, before, "before 2 s quiet");
    advance(&mut vcx_a, Duration::from_millis(300));
    for (view, before) in [&first, &second].into_iter().zip(before) {
        let after = memory(&mut vcx_a, view);
        assert!(
            after * 100 <= before * 35,
            "memory went from {before} to {after} bytes, less than 65 % down"
        );
    }
    assert!(!hibernated(&mut vcx_a, a, 0), "it stays awake");
    draw(&mut vcx_a);
    assert_eq!(shown(&mut vcx_a, &first), rows, "the screen is the same");
    vcx_a.update(|_, cx| first.update(cx, |view, _| view.scroll_lines(9_000)));
    draw(&mut vcx_a);
    let old: Vec<String> = (978..1002).map(|n| n.to_string()).collect();
    assert_eq!(shown(&mut vcx_a, &first), old, "scrolled 9,000 rows back");
}

/// A program that prints once a second, in front or behind, never leaves
/// 2 s of quiet: its history is compressed 30 s after its first output.
#[gpui::test]
async fn busy_tabs_compress_their_history(cx: &mut TestAppContext) {
    const FILL_AND_ECHO: &str =
        "stty -echo; seq 1 10000; while IFS= read -r l; do printf \"$l\"; done";
    install(cx);
    let (handle, mut vcx) = open(cx, FILL_AND_ECHO, "").await;
    let behind = tab_view(&mut vcx, handle, 0);
    let filled = |rows: &[String]| rows.iter().any(|r| r == "10000");
    wait_shown(&mut vcx, &behind, "10000", filled);
    settle(&mut vcx);
    new_tab(&mut vcx, FILL_AND_ECHO, "");
    let front = tab_view(&mut vcx, handle, 1);
    wait_shown(&mut vcx, &front, "10000", filled);
    settle(&mut vcx);
    let both = [&behind, &front];
    let before = both.map(|view| memory(&mut vcx, view));

    let tick = |vcx: &mut VisualTestContext, n: usize| {
        advance(vcx, Duration::from_secs(1));
        for view in both {
            write(vcx, view, &format!("tick{n}\\r"));
            let mark = format!("tick{n}");
            wait_engine(vcx, view, &mark, |rows| {
                rows.iter().any(|r| r.starts_with(&mark))
            });
        }
    };
    for n in 1..=28 {
        tick(&mut vcx, n);
    }
    for (view, before) in both.iter().zip(before) {
        assert!(memory(&mut vcx, view) >= before, "not before 30 s");
    }
    for n in 29..=32 {
        tick(&mut vcx, n);
    }
    for (view, before) in both.iter().zip(before) {
        let after = memory(&mut vcx, view);
        assert!(
            after * 100 <= before * 35,
            "memory went from {before} to {after} bytes, less than 65 % down"
        );
    }
    assert!(!hibernated(&mut vcx, handle, 1));
}

/// Output to a hidden tab re-arms the 2 s idle timer: the tab hibernates
/// only 2 s after its last output, even when it has been hidden for more
/// than 5 s.
#[gpui::test]
async fn hidden_output_rearms_idle_timer(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "one\\n").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "one", |rows| rows[0] == "one");
    new_tab(&mut vcx, PRINTF_SCRIPT, "two\\n");

    advance(&mut vcx, HIBERNATE_HIDDEN_FOR - Duration::from_millis(500));
    write(&mut vcx, &first, "more\\n");
    wait_engine(&mut vcx, &first, "more", |rows| rows[1] == "more");
    advance(&mut vcx, Duration::from_secs(1));
    assert!(
        !hibernated(&mut vcx, handle, 0),
        "hibernated 1 s after output, 5.5 s hidden"
    );
    advance(&mut vcx, HIBERNATE_IDLE_FOR);
    assert!(
        hibernated(&mut vcx, handle, 0),
        "not hibernated 3 s after output"
    );

    // More output after hibernation: hibernated again 2 s later.
    write(&mut vcx, &first, "again\\n");
    wait_engine(&mut vcx, &first, "again", |rows| rows[2] == "again");
    assert!(!hibernated(&mut vcx, handle, 0), "output wakes the tab");
    advance(&mut vcx, HIBERNATE_IDLE_FOR + Duration::from_millis(100));
    assert!(hibernated(&mut vcx, handle, 0), "hibernated again");
}

/// A hidden tab's shell keeps running: what it prints while hidden is on
/// screen when the tab comes back.
#[gpui::test]
async fn hidden_tab_keeps_receiving_output(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(
        cx,
        "stty -echo; printf 'ready\\n'; read l; sleep 1; echo later; exec cat >/dev/null",
        "",
    )
    .await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "ready", |rows| rows[0] == "ready");
    write(&mut vcx, &first, "go");
    new_tab(&mut vcx, PRINTF_SCRIPT, "two\\n");
    assert!(
        engine_screen(&mut vcx, &first)[1].is_empty(),
        "`later` came before the tab was hidden"
    );
    let frames = vcx.update(|_, cx| first.read(cx).frames_drawn());
    wait_engine(&mut vcx, &first, "later", |rows| rows[1] == "later");
    assert_eq!(
        vcx.update(|_, cx| first.read(cx).frames_drawn()),
        frames,
        "the hidden tab drew a frame"
    );
    assert_eq!(cache_len(&mut vcx, &first), 0);

    vcx.simulate_keystrokes("cmd-[");
    assert_eq!(active(&mut vcx, handle), 0);
    let rows = wait_shown(&mut vcx, &first, "later", |rows| rows[1] == "later");
    assert_eq!(rows[0], "ready");
}

/// Two tabs: ⌘W closes the tab in front (its shell ends) and leaves the
/// other tab and the window; ⌘W on the last tab closes the window.
#[gpui::test]
async fn cmd_w_closes_tab_then_window(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "one\\n").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "one", |rows| rows[0] == "one");
    new_tab(&mut vcx, PRINTF_SCRIPT, "two\\n");
    let second = tab_view(&mut vcx, handle, 1);
    wait_shown(&mut vcx, &second, "two", |rows| rows[0] == "two");
    let probe = vcx.update(|_, cx| second.read(cx).pane().reader_probe());
    drop(second);

    vcx.simulate_keystrokes("cmd-w");
    assert_eq!(tab_count(&mut vcx, handle), 1, "one tab left");
    assert_eq!(cx.update(|cx| cx.windows().len()), 1, "the window stays");
    assert_eq!(active(&mut vcx, handle), 0);
    assert_eq!(
        tab_view(&mut vcx, handle, 0).entity_id(),
        first.entity_id(),
        "the first tab is the one left"
    );
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !probe.finished() {
        assert!(
            Instant::now() < deadline,
            "the closed tab's pane still runs"
        );
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
    // Keys reach the tab left in front.
    wait_shown(&mut vcx, &first, "one", |rows| rows[0] == "one");
    assert!(vcx.update(|window, cx| first.read(cx).focus_handle().is_focused(window)));

    vcx.simulate_keystrokes("cmd-w");
    assert!(
        cx.update(|cx| cx.windows().is_empty()),
        "⌘W on the last tab closes the window"
    );
}

/// ⌘] and ⌘[ cycle through the tabs (wrapping), ⌘1 to ⌘9 pick one,
/// and keys go to the tab in front.
#[gpui::test]
async fn tab_shortcuts_switch_tabs(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "t0\\n").await;
    new_tab(&mut vcx, PRINTF_SCRIPT, "t1\\n");
    new_tab(&mut vcx, PRINTF_SCRIPT, "t2\\n");
    assert_eq!(tab_count(&mut vcx, handle), 3);
    assert_eq!(active(&mut vcx, handle), 2);
    vcx.simulate_keystrokes("cmd-]");
    assert_eq!(active(&mut vcx, handle), 0, "⌘] wraps to the first");
    vcx.simulate_keystrokes("cmd-[");
    assert_eq!(active(&mut vcx, handle), 2, "⌘[ wraps to the last");
    vcx.simulate_keystrokes("cmd-2");
    assert_eq!(active(&mut vcx, handle), 1);
    vcx.simulate_keystrokes("cmd-9");
    assert_eq!(
        active(&mut vcx, handle),
        1,
        "⌘9 with three tabs does nothing"
    );

    let view = tab_view(&mut vcx, handle, 1);
    assert_eq!(
        handle
            .update(&mut vcx, |root, _, _| root.terminal().cloned())
            .expect("window open")
            .map(|v| v.entity_id()),
        Some(view.entity_id()),
        "terminal() is the tab in front"
    );
    wait_shown(&mut vcx, &view, "t1", |rows| rows[0] == "t1");
    vcx.simulate_keystrokes("x");
    vcx.simulate_keystrokes("enter");
    // The script prints the line it read: `x`.
    wait_shown(&mut vcx, &view, "x", |rows| rows[1] == "x");
}

/// A tab is labelled with the title its program sets (OSC 0/2), and with
/// the shell's name until then. A bell in a hidden tab gives it activity
/// (drawn as a dot after the label, never in the label's text) until the
/// tab is shown.
#[gpui::test]
async fn titles_and_bells_label_tabs(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "one\\n").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "one", |rows| rows[0] == "one");
    // No title yet: the label is the launch folder's name, read when the
    // tab opened (the shell inherits this test process's folder).
    let launch_folder = std::env::current_dir().expect("a current folder");
    let folder_name = launch_folder
        .file_name()
        .expect("not the root")
        .to_string_lossy()
        .into_owned();
    assert_eq!(label(&mut vcx, handle, 0), folder_name, "the launch folder");
    assert!(!activity(&mut vcx, handle, 0));

    write(&mut vcx, &first, "\\033]0;build\\007");
    wait_engine(&mut vcx, &first, "the title", |_| true);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while label(&mut vcx, handle, 0) != "build" {
        assert!(
            Instant::now() < deadline,
            "label: {}",
            label(&mut vcx, handle, 0)
        );
        settle(&mut vcx);
    }

    new_tab(&mut vcx, PRINTF_SCRIPT, "two\\n");
    write(&mut vcx, &first, "\\007rang\\n");
    wait_engine(&mut vcx, &first, "rang", |rows| rows[1] == "rang");
    assert_eq!(
        label(&mut vcx, handle, 0),
        "build",
        "the label stays the name; the bell is not in its text"
    );
    assert!(
        activity(&mut vcx, handle, 0),
        "a hidden bell gives activity"
    );
    assert_eq!(label(&mut vcx, handle, 1), folder_name);
    assert!(!activity(&mut vcx, handle, 1));

    vcx.simulate_keystrokes("cmd-1");
    assert_eq!(label(&mut vcx, handle, 0), "build");
    assert!(
        !activity(&mut vcx, handle, 0),
        "showing the tab clears its activity"
    );
}

/// A title cannot show in another order than it is written, and one that
/// holds only invisible characters is no title.
#[gpui::test]
async fn a_programs_title_is_cleaned(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "one\\n").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "one", |rows| rows[0] == "one");
    let untitled = label(&mut vcx, handle, 0);
    // U+202E, U+2066, U+200B and U+2028 between the letters.
    write(
        &mut vcx,
        &first,
        "\\033]2; a\\342\\200\\256b\\342\\201\\246c\\342\\200\\213d\\342\\200\\250e \\007two\\n",
    );
    wait_engine(&mut vcx, &first, "two", |rows| rows[1] == "two");
    assert_eq!(label(&mut vcx, handle, 0), "abcde");
    write(&mut vcx, &first, "\\033]2; \\342\\200\\256 \\007three\\n");
    wait_engine(&mut vcx, &first, "three", |rows| rows[2] == "three");
    assert_eq!(label(&mut vcx, handle, 0), untitled);
}

/// OSC 52 writes reach the system clipboard, also from a hidden tab.
#[gpui::test]
async fn osc52_writes_the_clipboard(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "one\\n").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "one", |rows| rows[0] == "one");
    // "kimbo" in base64.
    write(&mut vcx, &first, "\\033]52;c;a2ltYm8=\\007done\\n");
    wait_engine(&mut vcx, &first, "done", |rows| rows[1] == "done");
    let text = vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(text.as_deref(), Some("kimbo"));

    new_tab(&mut vcx, PRINTF_SCRIPT, "two\\n");
    // "hidden" in base64.
    write(&mut vcx, &first, "\\033]52;c;aGlkZGVu\\007ok\\n");
    wait_engine(&mut vcx, &first, "ok", |rows| rows[2] == "ok");
    let text = vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(text.as_deref(), Some("hidden"));
}

/// An empty write would only take what the user copied.
#[gpui::test]
async fn an_empty_osc52_write_leaves_the_clipboard(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "one\\n").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "one", |rows| rows[0] == "one");
    let clipboard = |vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
    };
    vcx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("mine".into())));
    write(&mut vcx, &first, "\\033]52;c;\\007two\\n");
    wait_engine(&mut vcx, &first, "two", |rows| rows[1] == "two");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("mine"));
    // Right after a real one, it does not take that away either.
    write(
        &mut vcx,
        &first,
        "\\033]52;c;a2ltYm8=\\007\\033]52;c;\\007three\\n",
    );
    wait_engine(&mut vcx, &first, "three", |rows| rows[2] == "three");
    assert_eq!(clipboard(&mut vcx).as_deref(), Some("kimbo"));
}

/// A tab whose shell exits stays open with
/// "[Process exited]" written under the shell's last output, hidden or in
/// front, until the user closes it (⌘W, which closes the window with the
/// last tab).
#[gpui::test]
async fn exited_shell_keeps_its_tab_until_closed(cx: &mut TestAppContext) {
    install(cx);
    // The pane runs `sh -c "SCRIPT; exec sh -l"`: the script ends that
    // outer shell itself, so the PTY closes once the script exits.
    let exit_script = "stty -echo; printf \"$0\"; read l; kill -KILL $PPID; exit 0";
    let (handle, mut vcx) = open(cx, exit_script, "first\\n").await;
    let first = tab_view(&mut vcx, handle, 0);
    wait_shown(&mut vcx, &first, "first", |rows| rows[0] == "first");
    new_tab(&mut vcx, exit_script, "second\\n");
    let second = tab_view(&mut vcx, handle, 1);
    wait_shown(&mut vcx, &second, "second", |rows| rows[0] == "second");

    // The hidden tab's shell exits: the tab stays, its screen says so.
    write(&mut vcx, &first, "bye");
    wait_engine(&mut vcx, &first, "[Process exited]", |rows| {
        rows.iter().any(|r| r == "[Process exited]")
    });
    assert!(vcx.update(|_, cx| first.read(cx).pane().reader_finished()));
    assert_eq!(tab_count(&mut vcx, handle), 2, "the exited tab stays open");
    assert_eq!(active(&mut vcx, handle), 1, "the tab in front is unchanged");

    // The front tab's shell exits: it stays and shows it.
    write(&mut vcx, &second, "bye");
    let rows = wait_shown(&mut vcx, &second, "[Process exited]", |rows| {
        rows.iter().any(|r| r == "[Process exited]")
    });
    assert_eq!(rows[0], "second", "the shell's output is kept: {rows:#?}");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert_eq!(cx.update(|cx| cx.windows().len()), 1, "the window stays");

    // The user closes them.
    drop((first, second));
    vcx.simulate_keystrokes("cmd-w");
    assert_eq!(tab_count(&mut vcx, handle), 1, "⌘W closed the exited tab");
    vcx.simulate_keystrokes("cmd-w");
    assert!(
        cx.update(|cx| cx.windows().is_empty()),
        "⌘W on the last tab closes the window"
    );
}

/// Window > Close and the red light (CloseWindow) close the whole window,
/// with all its tabs, not just the tab in front.
#[gpui::test]
async fn close_window_closes_every_tab(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, PRINTF_SCRIPT, "one\\n").await;
    new_tab(&mut vcx, PRINTF_SCRIPT, "two\\n");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    let probes: Vec<_> = (0..2)
        .map(|ix| {
            let view = tab_view(&mut vcx, handle, ix);
            vcx.update(|_, cx| view.read(cx).pane().reader_probe())
        })
        .collect();
    vcx.dispatch_action(kimbo::CloseWindow);
    assert!(
        cx.update(|cx| cx.windows().is_empty()),
        "CloseWindow closes the window with two tabs"
    );
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !probes.iter().all(|p| p.finished()) {
        assert!(Instant::now() < deadline, "a tab's pane still runs");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

/// A shell that cannot start leaves the tabs and panes as they were and says
/// so once, only in the window that asked.
#[gpui::test]
async fn a_shell_that_does_not_start_says_so_once(cx: &mut TestAppContext) {
    install(cx);
    let (other, _) = open(cx, "exec cat", "").await;
    let (handle, mut vcx) = open(cx, "exec cat", "").await;
    vcx.update(|_, cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.shell = Some("kimbo-no-such-shell".into());
        cx.set_global(launch);
    });
    vcx.simulate_keystrokes("cmd-t cmd-t cmd-d");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 1);
    let toasts = |handle: WindowHandle<KimboWindow>, vcx: &mut VisualTestContext| {
        handle.update(vcx, |root, _, _| root.toasts()).unwrap()
    };
    let shown = toasts(handle, &mut vcx);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].message, "Kimbo could not start a shell");
    assert_eq!(
        shown[0].detail.as_deref(),
        Some("Kimbo found no \"kimbo-no-such-shell\". Check the shell in Settings.")
    );
    assert!(toasts(other, &mut vcx).is_empty());
}
