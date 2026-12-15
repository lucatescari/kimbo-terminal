//! Find in the terminal on the gpui test platform: a search starts at the
//! oldest match and steps wrap, the current match is scrolled to the
//! middle, new output re-runs the search and keeps the current match,
//! clearing the buffer re-runs the query, highlights stay in the pane that
//! was searched, and clearing the find removes them.
//!
//! Every window runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, on the engine `KIMBO_NEXT_ENGINE` picks (kimbo-vt by
//! default). The pane's command prints a fixed text, then prints every
//! line the test writes to it as a `printf` format, with echo off. The
//! assertions read the find status, the text of a match (through the
//! engine's buffer), the rows the overlay draws and what the viewport
//! shows; the pixels are covered by `tests/text_pixels.rs`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use kimbo_next::term_view::{FindStatus, FindStep};
use kimbo_next::text::search::FindQuery;
use kimbo_next::{open_main_window, KimboWindow, TerminalEvent, TerminalLaunch, TerminalView};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// Rows of the pane, as `tests/selection.rs`.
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
        "kimbo-next-test-find-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Windows run `script` (with `arg` as `$0`) in an 80 x `rows` pane that
/// fits the window when `fit`.
fn install_with(cx: &mut TestAppContext, script: &str, arg: &str, rows: u16, fit: bool) {
    // Why: the pane's reader thread wakes the view from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    let home = temp_home();
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 80;
    launch.pane.rows = rows;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        script.into(),
        arg.into(),
    ]);
    launch.fit_to_window = fit;
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home));
    });
}

fn install(cx: &mut TestAppContext, format: &str) {
    install_with(cx, SCRIPT, format, ROWS, false);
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

fn plain(text: &str) -> FindQuery {
    FindQuery {
        text: text.into(),
        ..FindQuery::default()
    }
}

fn find(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    query: &FindQuery,
    step: FindStep,
) -> FindStatus {
    let status = vcx.update(|_, cx| view.update(cx, |view, cx| view.find(query, step, cx)));
    draw(vcx);
    status
}

fn status(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> FindStatus {
    vcx.update(|_, cx| view.read(cx).find_status())
}

fn match_text(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, ix: usize) -> String {
    vcx.update(|_, cx| view.read(cx).find_match_text(ix))
        .expect("the match exists")
}

fn match_rows(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<u16> {
    vcx.update(|_, cx| view.read(cx).overlay_match_rows())
}

fn offset(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> usize {
    vcx.update(|_, cx| view.read(cx).viewport_offset())
}

fn engine_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, y: isize) -> String {
    vcx.update(|_, cx| {
        kimbo_next::engine::conformance::row_text(&**view.read(cx).pane().engine(), y)
            .unwrap_or_default()
    })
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

/// Counts the view's `FindUpdated` events while the returned subscription
/// lives.
fn count_find_updates(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
) -> (Rc<Cell<usize>>, gpui::Subscription) {
    let seen = Rc::new(Cell::new(0));
    let counter = seen.clone();
    let subscription = vcx.update(|_, cx| {
        cx.subscribe(view, move |_, event: &TerminalEvent, _| {
            if *event == TerminalEvent::FindUpdated {
                counter.set(counter.get() + 1);
            }
        })
    });
    (seen, subscription)
}

const NEEDLES: &str = "a\\nneedle 1\\nb\\nneedle 2\\nc\\nneedle 3\\nd";

fn needles_shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    wait_shown(vcx, view, "the needles", |rows| {
        rows.get(6).map(String::as_str) == Some("d")
    });
}

// ---------------------------------------------------------------------------

/// Ruling P4-7: a search starts at the oldest match; Next and Prev wrap; a
/// new query starts at the previous current match or after it.
#[gpui::test]
async fn restart_picks_oldest_then_steps_wrap(cx: &mut TestAppContext) {
    install(cx, NEEDLES);
    let (_handle, mut vcx, view) = open(cx).await;
    needles_shown(&mut vcx, &view);
    let q = plain("needle");

    let s = find(&mut vcx, &view, &q, FindStep::Restart);
    assert_eq!((s.current, s.total, s.capped), (Some(0), 3, false));
    assert_eq!(s.text(), "1/3");
    assert_eq!(find(&mut vcx, &view, &q, FindStep::Next).text(), "2/3");
    find(&mut vcx, &view, &q, FindStep::Next);
    assert_eq!(find(&mut vcx, &view, &q, FindStep::Next).text(), "1/3");
    assert_eq!(find(&mut vcx, &view, &q, FindStep::Prev).text(), "3/3");

    let s = find(&mut vcx, &view, &plain("needle 3"), FindStep::Restart);
    assert_eq!((s.current, s.total), (Some(0), 1));
    assert_eq!(s.text(), "1/1");

    // Ruling P4-9: the current match is selected, so Copy copies it.
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).selection_text())
            .as_deref(),
        Some("needle 3")
    );

    let s = find(&mut vcx, &view, &plain("haystack"), FindStep::Restart);
    assert_eq!(
        (s.current, s.total, s.text().as_str()),
        (None, 0, "No matches")
    );
    let bad = FindQuery {
        text: "(".into(),
        regex: true,
        ..FindQuery::default()
    };
    let s = find(&mut vcx, &view, &bad, FindStep::Restart);
    assert!(s.bad_pattern);
    assert_eq!(s.text(), "No matches");
    let s = find(&mut vcx, &view, &plain(""), FindStep::Restart);
    assert!(s.empty);
    assert_eq!(s.text(), "0/0");
}

/// A current match off screen is scrolled to the middle row. (The brief
/// puts the match on line 10; only 9 rows exist above it, so no viewport
/// can show it in the middle row of 24. Line 100 has room.)
#[gpui::test]
async fn current_match_is_scrolled_to_the_middle(cx: &mut TestAppContext) {
    install_with(
        cx,
        "stty -echo; seq 1 99; echo target; seq 101 300; while IFS= read -r l; do printf \"$l\"; done",
        "",
        24,
        false,
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "seq's last line", |rows| {
        rows.get(22).map(String::as_str) == Some("300")
    });
    assert_eq!(offset(&mut vcx, &view), 0);
    let s = find(&mut vcx, &view, &plain("target"), FindStep::Restart);
    assert_eq!(s.total, 1);
    draw(&mut vcx);
    let rows = shown(&mut vcx, &view);
    assert!(
        rows[12].contains("target"),
        "the match is on the middle row: {rows:#?}"
    );
}

/// Output re-runs the search after `FIND_REFRESH`, keeps the current
/// match and leaves the viewport alone.
#[gpui::test]
async fn new_output_keeps_the_current_match(cx: &mut TestAppContext) {
    install(cx, NEEDLES);
    let (_handle, mut vcx, view) = open(cx).await;
    needles_shown(&mut vcx, &view);
    let q = FindQuery {
        text: "needle \\d".into(),
        regex: true,
        ..FindQuery::default()
    };
    find(&mut vcx, &view, &q, FindStep::Restart);
    let s = find(&mut vcx, &view, &q, FindStep::Next);
    assert_eq!(s.text(), "2/3");
    assert_eq!(match_text(&mut vcx, &view, 1), "needle 2");
    let before = offset(&mut vcx, &view);
    let (seen, _subscription) = count_find_updates(&mut vcx, &view);

    vcx.update(|_, cx| view.read(cx).pane().write(b"\\ne\\nneedle 9\\nf\\ng\\nh\n"));
    let deadline = Instant::now() + OUTPUT_WAIT;
    while engine_row(&mut vcx, &view, 11) != "h" {
        assert!(Instant::now() < deadline, "the new lines never arrived");
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
    // Let the pane's last wake reach the view.
    std::thread::sleep(Duration::from_millis(50));
    vcx.run_until_parked();
    assert_eq!(status(&mut vcx, &view).total, 3, "not before FIND_REFRESH");
    assert_eq!(seen.get(), 0);

    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    draw(&mut vcx);
    let s = status(&mut vcx, &view);
    assert_eq!(s.total, 4);
    assert_eq!(s.current, Some(1));
    assert_eq!(match_text(&mut vcx, &view, 1), "needle 2");
    assert_eq!(match_text(&mut vcx, &view, 3), "needle 9");
    assert_eq!(offset(&mut vcx, &view), before, "the viewport stays");
    assert_eq!(seen.get(), 1, "FindUpdated once");
}

/// Clearing the buffer re-runs the query: nothing is left to find.
///
/// MERGE: plan 2's `TerminalView::clear_buffer` (⌘L) is not on this lane.
/// Until it is, the test clears the engine (cursor home, erase screen and
/// scrollback) and calls the hook the clear path will call. Once plan 2
/// is in, replace both with `vcx.simulate_keystrokes("cmd-l")`.
#[gpui::test]
async fn clear_buffer_reruns_the_query(cx: &mut TestAppContext) {
    install(cx, NEEDLES);
    let (_handle, mut vcx, view) = open(cx).await;
    needles_shown(&mut vcx, &view);
    let s = find(&mut vcx, &view, &plain("needle"), FindStep::Restart);
    assert_eq!(s.total, 3);
    let (seen, _subscription) = count_find_updates(&mut vcx, &view);

    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.pane().engine().feed(b"\x1b[H\x1b[2J\x1b[3J");
            view.find_after_clear(cx);
        })
    });
    draw(&mut vcx);
    let s = status(&mut vcx, &view);
    assert_eq!(s.total, 0);
    assert_eq!(s.text(), "No matches");
    assert_eq!(seen.get(), 1, "FindUpdated after the clear");
    assert!(match_rows(&mut vcx, &view).is_empty());
}

/// Rule 3: a find in one pane of a split highlights only that pane, not
/// the other pane nor a second window.
#[gpui::test]
async fn highlights_stay_in_the_target_pane(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, "needle", ROWS, true);
    let (handle, mut vcx, _) = open(cx).await;
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let views = pane_views(&mut vcx, handle);
    assert_eq!(views.len(), 2, "the split made two panes");
    let (p, q) = (views[0].clone(), views[1].clone());
    let ready = |rows: &[String]| rows.first().map(String::as_str) == Some("needle");
    wait_shown(&mut vcx, &p, "needle", ready);
    wait_shown(&mut vcx, &q, "needle", ready);
    let (_handle_b, mut vcx_b, b) = open(cx).await;
    wait_shown(&mut vcx_b, &b, "needle", ready);

    let s = find(&mut vcx, &p, &plain("needle"), FindStep::Restart);
    assert_eq!(s.total, 1);
    draw(&mut vcx);
    draw(&mut vcx_b);
    assert_eq!(match_rows(&mut vcx, &p), vec![0], "P is highlighted");
    assert!(match_rows(&mut vcx, &q).is_empty(), "Q is not");
    assert!(match_rows(&mut vcx_b, &b).is_empty(), "B is not");
    assert_eq!(status(&mut vcx, &q).total, 0);
    assert_eq!(status(&mut vcx_b, &b).total, 0);
}

/// `clear_find` removes the highlights and the results.
#[gpui::test]
async fn clear_find_removes_highlights(cx: &mut TestAppContext) {
    install(cx, NEEDLES);
    let (_handle, mut vcx, view) = open(cx).await;
    needles_shown(&mut vcx, &view);
    find(&mut vcx, &view, &plain("needle"), FindStep::Restart);
    assert_eq!(match_rows(&mut vcx, &view), vec![1, 3, 5]);

    vcx.update(|_, cx| view.update(cx, |view, cx| view.clear_find(cx)));
    draw(&mut vcx);
    assert!(match_rows(&mut vcx, &view).is_empty());
    assert_eq!(status(&mut vcx, &view).total, 0);
}
