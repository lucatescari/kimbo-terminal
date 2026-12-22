//! Find in the terminal on the gpui test platform: a search starts at the
//! lowest match on screen and steps wrap, the current match is scrolled to the
//! middle, new output re-runs the search and keeps the current match,
//! clearing the buffer re-runs the query, highlights stay in the pane that
//! was searched, and clearing the find removes them.
//!
//! Every window runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, on kimbo-vt. The pane's command prints a fixed text, then prints every
//! line the test writes to it as a `printf` format, with echo off. The
//! assertions read the find status, the text of a match (through the
//! engine's buffer), the rows the overlay draws and what the viewport
//! shows; the pixels are covered by `tests/text_pixels.rs`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use kimbo::term_view::{FindStatus, FindStep};
use kimbo::{open_main_window, KimboWindow, TerminalEvent, TerminalLaunch, TerminalView};
use kimbo_core::text::search::FindQuery;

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
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn temp_home() -> std::path::PathBuf {
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "kimbo-test-find-{}-{}",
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
        kimbo::init(cx);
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
        kimbo::engine::conformance::row_text(&**view.read(cx).pane().engine(), y)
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

/// A search starts at the lowest match on screen; Next and Prev wrap; a
/// refined query stays at the current match.
#[gpui::test]
async fn restart_picks_the_lowest_then_steps_wrap(cx: &mut TestAppContext) {
    install(cx, NEEDLES);
    let (_handle, mut vcx, view) = open(cx).await;
    needles_shown(&mut vcx, &view);
    let q = plain("needle");

    let s = find(&mut vcx, &view, &q, FindStep::Restart);
    assert_eq!((s.current, s.total, s.capped), (Some(2), 3, false));
    assert_eq!(s.text(), "3/3");
    assert_eq!(find(&mut vcx, &view, &q, FindStep::Prev).text(), "2/3");
    let s = find(&mut vcx, &view, &plain("needle "), FindStep::Restart);
    assert_eq!(s.text(), "2/3", "a refined query stays");
    assert_eq!(find(&mut vcx, &view, &q, FindStep::Prev).text(), "2/3");
    find(&mut vcx, &view, &q, FindStep::Prev);
    assert_eq!(find(&mut vcx, &view, &q, FindStep::Prev).text(), "3/3");
    assert_eq!(find(&mut vcx, &view, &q, FindStep::Next).text(), "1/3");

    let s = find(&mut vcx, &view, &plain("needle 3"), FindStep::Restart);
    assert_eq!((s.current, s.total), (Some(0), 1));
    assert_eq!(s.text(), "1/1");

    // The current match is selected, so Copy copies it.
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
    assert_eq!(s.text(), "Invalid pattern");
    let s = find(&mut vcx, &view, &plain(""), FindStep::Restart);
    assert!(s.empty);
    assert_eq!(s.text(), "0/0");
}

/// `count` lines `<word> 1`, `<word> 2` and so on, as a `printf` format.
fn numbered(word: &str, count: usize) -> String {
    (1..=count).map(|i| format!("{word} {i}\\n")).collect()
}

/// 1,200 matches: the last line on screen is found and is the first match
/// shown, without scrolling away from it.
#[gpui::test]
async fn a_capped_find_reaches_the_newest_line(cx: &mut TestAppContext) {
    install(cx, &numbered("error", 1200));
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "error 1200");
    let s = find(&mut vcx, &view, &plain("error"), FindStep::Restart);
    assert_eq!(s.text(), "1000/1000+");
    let s = find(&mut vcx, &view, &plain("error 1200"), FindStep::Restart);
    assert_eq!(s.text(), "1/1");
    find(&mut vcx, &view, &plain("error"), FindStep::Restart);
    let row = shown(&mut vcx, &view)
        .iter()
        .position(|r| r == "error 1200")
        .expect("the last line is on screen");
    assert!(match_rows(&mut vcx, &view).contains(&u16::try_from(row).unwrap()));
    assert_eq!(offset(&mut vcx, &view), 0, "the view stays at the bottom");
}

/// Scrolled up, a find starts at the lowest match on screen and leaves the
/// view where it is.
#[gpui::test]
async fn a_find_in_a_scrolled_view_starts_on_screen(cx: &mut TestAppContext) {
    install(cx, &numbered("n", 100));
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "n 100");
    vcx.update(|_, cx| view.update(cx, |view, _| view.scroll_lines(50)));
    draw(&mut vcx);
    assert_eq!(
        shown(&mut vcx, &view).last().map(String::as_str),
        Some("n 51")
    );
    let s = find(&mut vcx, &view, &plain("n"), FindStep::Restart);
    assert_eq!(s.text(), "51/100");
    assert_eq!(offset(&mut vcx, &view), 50, "the view stays");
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
    let s = find(&mut vcx, &view, &q, FindStep::Prev);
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

/// A line every 50 ms, for longer than [`kimbo::term_view::FIND_REFRESH`]:
/// the count follows while the output is still coming.
#[gpui::test]
async fn steady_output_does_not_hold_the_refresh_back(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    let s = find(&mut vcx, &view, &plain("needle"), FindStep::Restart);
    assert_eq!(s.total, 3);
    for i in 4..14 {
        let line = format!("needle {i}\\n\n");
        vcx.update(|_, cx| view.read(cx).pane().write(line.as_bytes()));
        wait_row(&mut vcx, &view, &format!("needle {i}"));
        vcx.executor().advance_clock(Duration::from_millis(50));
        vcx.run_until_parked();
    }
    let total = status(&mut vcx, &view).total;
    assert!(
        total >= 9,
        "after 500 ms of output the find still counts {total} of 13"
    );
}

/// Clearing the buffer (⌘L, through the real keymap) re-runs the query:
/// only the cursor's row ("d") is left, so nothing is found.
#[gpui::test]
async fn clear_buffer_reruns_the_query(cx: &mut TestAppContext) {
    install(cx, NEEDLES);
    let (_handle, mut vcx, view) = open(cx).await;
    needles_shown(&mut vcx, &view);
    let s = find(&mut vcx, &view, &plain("needle"), FindStep::Restart);
    assert_eq!(s.total, 3);
    let (seen, _subscription) = count_find_updates(&mut vcx, &view);

    vcx.simulate_keystrokes("cmd-l");
    draw(&mut vcx);
    let s = status(&mut vcx, &view);
    assert_eq!(s.total, 0);
    assert_eq!(s.text(), "No matches");
    assert_eq!(seen.get(), 1, "FindUpdated after the clear");
    assert!(match_rows(&mut vcx, &view).is_empty());
}

/// A find in one pane of a split highlights only that pane, not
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

// The find bar: ⌘F, the field, the count, the toggles, Escape and
// the bar following the focused pane. Assertions read the bar's count and
// field, the target pane's find status and overlay rows, what the shell
// received and the bar's laid out bounds.

use gpui::{px, Bounds, Modifiers, Pixels};
use kimbo::term_view::find_bar::FindBar;

fn find_bar(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Option<Entity<FindBar>> {
    handle
        .update(vcx, |root, _, _| {
            root.find_open().then(|| root.find_bar().cloned()).flatten()
        })
        .expect("window open")
}

fn open_bar(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Entity<FindBar> {
    find_bar(vcx, handle).expect("the find bar is open")
}

fn count(vcx: &mut VisualTestContext, bar: &Entity<FindBar>) -> String {
    draw(vcx);
    vcx.update(|_, cx| bar.read(cx).count_text())
}

fn field_text(vcx: &mut VisualTestContext, bar: &Entity<FindBar>) -> String {
    vcx.update(|_, cx| bar.read(cx).field().read(cx).text().to_string())
}

fn field_focused(vcx: &mut VisualTestContext, bar: &Entity<FindBar>) -> bool {
    vcx.update(|window, cx| {
        let field = bar.read(cx).field().clone();
        gpui::Focusable::focus_handle(field.read(cx), cx).is_focused(window)
    })
}

fn view_focused(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> bool {
    vcx.update(|window, cx| view.read(cx).focus_handle().is_focused(window))
}

fn target_is(
    vcx: &mut VisualTestContext,
    bar: &Entity<FindBar>,
    view: &Entity<TerminalView>,
) -> bool {
    vcx.update(|_, cx| {
        bar.read(cx)
            .target()
            .and_then(|t| t.upgrade())
            .is_some_and(|t| t == *view)
    })
}

fn bounds_of(vcx: &mut VisualTestContext, name: String) -> Bounds<Pixels> {
    draw(vcx);
    let name: &'static str = Box::leak(name.into_boxed_str());
    vcx.debug_bounds(name)
        .unwrap_or_else(|| panic!("{name} was not drawn"))
}

fn click(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    vcx.simulate_click(at, Modifiers::none());
    draw(vcx);
}

/// Waits until the pane's buffer shows a row equal to `row`.
fn wait_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, row: &str) {
    wait_shown(vcx, view, row, |rows| rows.iter().any(|r| r == row));
}

const NEEDLE_LINES: &str = "a\\nneedle 1\\nb\\nneedle 2\\nc\\nneedle 3\\nd\\n";

#[gpui::test]
async fn cmd_f_opens_types_and_counts(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    assert!(find_bar(&mut vcx, handle).is_none(), "closed at first");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    let bar = open_bar(&mut vcx, handle);
    assert!(field_focused(&mut vcx, &bar), "the field has the keys");
    assert_eq!(count(&mut vcx, &bar), "0/0");
    vcx.simulate_input("needle");
    assert_eq!(count(&mut vcx, &bar), "3/3");
    vcx.simulate_keystrokes("enter");
    assert_eq!(count(&mut vcx, &bar), "1/3");
    vcx.simulate_keystrokes("enter");
    assert_eq!(count(&mut vcx, &bar), "2/3");
    vcx.simulate_keystrokes("shift-enter");
    assert_eq!(count(&mut vcx, &bar), "1/3");
    vcx.simulate_keystrokes("shift-enter");
    assert_eq!(count(&mut vcx, &bar), "3/3");
    assert_eq!(field_text(&mut vcx, &bar), "needle", "Enter typed nothing");
    assert_eq!(status(&mut vcx, &view).current, Some(2), "the pane stepped");

    // A NEEDLE line arrives; Aa on leaves it out.
    vcx.update(|_, cx| view.read(cx).pane().write(b"NEEDLE\\n\n"));
    wait_row(&mut vcx, &view, "NEEDLE");
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    assert_eq!(count(&mut vcx, &bar), "3/4", "the refresh counted NEEDLE");
    let case = bounds_of(&mut vcx, "find-case".into());
    click(&mut vcx, case.center());
    assert!(
        vcx.update(|_, cx| bar.read(cx).query(cx).case_sensitive),
        "Aa is on"
    );
    assert!(
        vcx.update(|_, cx| bar.read(cx).match_case()),
        "Aa reports toggled"
    );
    assert_eq!(status(&mut vcx, &view).total, 3, "Aa re-ran the search");
    assert!(count(&mut vcx, &bar).ends_with("/3"));
    assert!(
        field_focused(&mut vcx, &bar),
        "a toggle keeps the keys in the field"
    );

    vcx.simulate_keystrokes("cmd-a");
    vcx.simulate_input("ne+dle");
    assert_eq!(count(&mut vcx, &bar), "No matches", "plain text first");
    let regex = bounds_of(&mut vcx, "find-regex".into());
    click(&mut vcx, regex.center());
    assert!(vcx.update(|_, cx| bar.read(cx).query(cx).regex));
    assert_eq!(status(&mut vcx, &view).total, 3);
    assert!(count(&mut vcx, &bar).ends_with("/3"));
}

#[gpui::test]
async fn escape_closes_and_returns_focus(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    vcx.simulate_input("needle");
    let bar = open_bar(&mut vcx, handle);
    assert_eq!(count(&mut vcx, &bar), "3/3");
    assert_eq!(match_rows(&mut vcx, &view), vec![1, 3, 5]);
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(find_bar(&mut vcx, handle).is_none(), "closed");
    assert!(match_rows(&mut vcx, &view).is_empty(), "no highlights");
    assert!(view_focused(&mut vcx, &view), "the pane has the keys");
    vcx.simulate_input("typed");
    vcx.simulate_keystrokes("enter");
    wait_row(&mut vcx, &view, "typed");
    assert_eq!(
        field_text(&mut vcx, &bar),
        "needle",
        "the field got nothing"
    );
}

/// A pane that writes every byte it reads to `<home>/in`.
fn install_recorder(cx: &mut TestAppContext) -> std::path::PathBuf {
    install_with(
        cx,
        "stty raw -echo; printf 'needle\\r\\n'; : > \"$HOME/in\"; exec cat > \"$HOME/in\"",
        "",
        ROWS,
        false,
    );
    cx.update(|cx| cx.global::<TempHome>().0.join("in"))
}

fn recorded(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

#[gpui::test]
async fn escape_in_terminal_closes_the_open_bar(cx: &mut TestAppContext) {
    let input = install_recorder(cx);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "needle");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !input.exists() {
        assert!(Instant::now() < deadline, "the recorder never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    vcx.simulate_input("needle");
    let bar = open_bar(&mut vcx, handle);
    assert_eq!(count(&mut vcx, &bar), "1/1");
    let grid = vcx
        .update(|_, cx| view.read(cx).cell_bounds(20, 5))
        .expect("drawn");
    click(&mut vcx, grid.center());
    assert!(
        view_focused(&mut vcx, &view),
        "the click focused the terminal"
    );
    assert!(find_bar(&mut vcx, handle).is_some(), "still open");
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(
        find_bar(&mut vcx, handle).is_none(),
        "Escape closed the bar"
    );
    std::thread::sleep(Duration::from_millis(300));
    vcx.run_until_parked();
    assert_eq!(recorded(&input), b"", "the program got no Escape");

    vcx.simulate_keystrokes("escape");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while recorded(&input).is_empty() {
        assert!(
            Instant::now() < deadline,
            "the program never got the Escape"
        );
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
    assert_eq!(
        recorded(&input),
        b"\x1b",
        "with the bar closed Escape is the program's"
    );
}

#[gpui::test]
async fn cmd_f_toggles_and_reopen_reruns(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    vcx.simulate_input("needle");
    vcx.simulate_keystrokes("enter");
    let bar = open_bar(&mut vcx, handle);
    assert_eq!(count(&mut vcx, &bar), "1/3");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    assert!(find_bar(&mut vcx, handle).is_none(), "cmd-f closed it");
    assert!(match_rows(&mut vcx, &view).is_empty(), "highlights gone");
    assert_eq!(status(&mut vcx, &view).total, 0);
    assert!(view_focused(&mut vcx, &view));

    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    let again = open_bar(&mut vcx, handle);
    assert_eq!(again, bar, "the same bar, kept while closed");
    assert_eq!(field_text(&mut vcx, &bar), "needle");
    let selection = vcx.update(|_, cx| bar.read(cx).field().read(cx).selection());
    assert_eq!(selection, 0..6, "the kept query is selected");
    assert_eq!(count(&mut vcx, &bar), "3/3", "re-run at once");
    assert_eq!(match_rows(&mut vcx, &view), vec![1, 3, 5]);
    vcx.simulate_input("n");
    assert_eq!(
        field_text(&mut vcx, &bar),
        "n",
        "typing replaces the selection"
    );
}

/// Gives `view`'s terminal the keys with a click on an empty cell.
fn click_terminal(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    let cell = vcx
        .update(|_, cx| view.read(cx).cell_bounds(30, 10))
        .expect("drawn");
    click(vcx, cell.center());
    assert!(view_focused(vcx, view), "the click focused the terminal");
}

/// ⌘G and ⌘⇧G step from the field and from the terminal while the bar is
/// open, and do nothing once it is closed.
#[gpui::test]
async fn cmd_g_steps_while_the_bar_is_open(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    vcx.simulate_input("needle");
    let bar = open_bar(&mut vcx, handle);
    assert_eq!(count(&mut vcx, &bar), "3/3");
    vcx.simulate_keystrokes("cmd-g");
    assert_eq!(count(&mut vcx, &bar), "1/3", "from the field");
    vcx.simulate_keystrokes("cmd-shift-g");
    assert_eq!(count(&mut vcx, &bar), "3/3");

    click_terminal(&mut vcx, &view);
    vcx.simulate_keystrokes("cmd-g cmd-g");
    assert_eq!(count(&mut vcx, &bar), "2/3", "from the terminal");
    assert_eq!(status(&mut vcx, &view).current, Some(1), "the pane stepped");
    vcx.simulate_keystrokes("cmd-shift-g");
    assert_eq!(count(&mut vcx, &bar), "1/3");
    assert!(view_focused(&mut vcx, &view), "the terminal keeps the keys");

    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    vcx.simulate_keystrokes("cmd-g");
    draw(&mut vcx);
    assert!(find_bar(&mut vcx, handle).is_none(), "still closed");
    assert_eq!(status(&mut vcx, &view).total, 0, "nothing searched");
}

/// With the bar open and the keys in the terminal, ⌘F goes back to the
/// field and selects the query; with the keys in the field it closes the
/// bar.
#[gpui::test]
async fn cmd_f_returns_to_the_field_before_it_closes(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    vcx.simulate_input("needle");
    vcx.simulate_keystrokes("enter");
    let bar = open_bar(&mut vcx, handle);
    assert_eq!(count(&mut vcx, &bar), "1/3");

    click_terminal(&mut vcx, &view);
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    assert!(find_bar(&mut vcx, handle).is_some(), "still open");
    assert!(field_focused(&mut vcx, &bar), "the field has the keys");
    let selection = vcx.update(|_, cx| bar.read(cx).field().read(cx).selection());
    assert_eq!(selection, 0..6, "the query is selected");
    assert_eq!(count(&mut vcx, &bar), "1/3", "the match is kept");

    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    assert!(find_bar(&mut vcx, handle).is_none(), "closed");
    assert!(view_focused(&mut vcx, &view));
}

/// Every button of the bar says what it does, with its key.
#[gpui::test]
async fn the_bar_buttons_have_tooltips(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    vcx.simulate_keystrokes("cmd-f");
    for (button, tip) in [
        ("find-case", "tooltip:Match case"),
        ("find-regex", "tooltip:Regular expression"),
        ("find-prev", "tooltip:Previous match (⌘⇧G)"),
        ("find-next", "tooltip:Next match (⌘G)"),
        ("find-close", "tooltip:Close find (Esc)"),
    ] {
        let at = bounds_of(&mut vcx, button.into()).center();
        vcx.simulate_mouse_move(at, None, Modifiers::none());
        draw(&mut vcx);
        vcx.executor().advance_clock(Duration::from_millis(600));
        draw(&mut vcx);
        assert!(vcx.debug_bounds(tip).is_some(), "{button} shows {tip}");
        vcx.simulate_mouse_move(gpui::point(px(300.), px(200.)), None, Modifiers::none());
        draw(&mut vcx);
    }
}

/// While open, the bar follows the focused pane.
#[gpui::test]
async fn find_bar_follows_the_focused_pane(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, "ready\\n", ROWS, true);
    let (handle, mut vcx, p) = open(cx).await;
    wait_row(&mut vcx, &p, "ready");
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let views = pane_views(&mut vcx, handle);
    assert_eq!(views.len(), 2);
    let q = views[1].clone();
    wait_row(&mut vcx, &q, "ready");
    vcx.update(|_, cx| p.read(cx).pane().write(b"x\\nx\\n\n"));
    vcx.update(|_, cx| q.read(cx).pane().write(b"x\\nx\\nx\\n\n"));
    wait_shown(&mut vcx, &p, "two x", |r| {
        r.iter().filter(|r| *r == "x").count() == 2
    });
    wait_shown(&mut vcx, &q, "three x", |r| {
        r.iter().filter(|r| *r == "x").count() == 3
    });

    // Focus P (the split focused Q), then open the bar there.
    let p_cell = vcx
        .update(|_, cx| p.read(cx).cell_bounds(30, 10))
        .expect("drawn");
    click(&mut vcx, p_cell.center());
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    vcx.simulate_input("x");
    let bar = open_bar(&mut vcx, handle);
    assert!(target_is(&mut vcx, &bar, &p));
    assert_eq!(count(&mut vcx, &bar), "2/2");

    // ⌘→ (FocusPaneRight; in the field cmd-right is End, so dispatched).
    vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo::FocusPaneRight), cx));
    draw(&mut vcx);
    assert!(target_is(&mut vcx, &bar, &q), "the bar follows to Q");
    assert_eq!(count(&mut vcx, &bar), "3/3");
    assert!(
        match_rows(&mut vcx, &p).is_empty(),
        "P's highlights are cleared"
    );
    assert_eq!(status(&mut vcx, &p).total, 0);

    let p_cell = vcx
        .update(|_, cx| p.read(cx).cell_bounds(30, 10))
        .expect("drawn");
    click(&mut vcx, p_cell.center());
    assert!(target_is(&mut vcx, &bar, &p), "a click on P brings it back");
    assert_eq!(count(&mut vcx, &bar), "2/2");
    assert!(match_rows(&mut vcx, &q).is_empty());

    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let new = handle
        .update(&mut vcx, |root, _, _| root.terminal().cloned())
        .expect("window open")
        .expect("a terminal");
    wait_row(&mut vcx, &new, "ready");
    assert!(
        target_is(&mut vcx, &bar, &new),
        "a new tab's pane is the target"
    );
    assert_eq!(count(&mut vcx, &bar), "No matches");

    vcx.simulate_keystrokes("cmd-1");
    draw(&mut vcx);
    assert!(target_is(&mut vcx, &bar, &p), "cmd-1 brings P back");
    assert_eq!(count(&mut vcx, &bar), "2/2");

    vcx.simulate_keystrokes("cmd-w");
    draw(&mut vcx);
    assert!(target_is(&mut vcx, &bar, &q), "closing P targets Q");
    assert_eq!(count(&mut vcx, &bar), "3/3");
}

/// A press on the find bar is a press in its pane (the bar is a child of
/// the leaf, whose capture runs `focus_pane`): the bar's pane stays the
/// focused one, the bar keeps its target and the field keeps (or takes)
/// the keys, never the terminal. The other pane is untouched.
#[gpui::test]
async fn click_on_the_find_bar_keeps_its_pane_and_the_keys(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, "ready\\n", ROWS, true);
    let (handle, mut vcx, p) = open(cx).await;
    wait_row(&mut vcx, &p, "ready");
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let views = pane_views(&mut vcx, handle);
    assert_eq!(views.len(), 2);
    let q = views[1].clone();
    wait_row(&mut vcx, &q, "ready");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    let bar = open_bar(&mut vcx, handle);
    assert!(target_is(&mut vcx, &bar, &q), "setup: the split focused Q");
    let active = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, _| root.tabs().active_view().cloned())
            .expect("window open")
            .expect("a pane")
    };

    let next = bounds_of(&mut vcx, "find-next".into());
    click(&mut vcx, next.center());
    assert!(active(&mut vcx) == q, "Q stays the focused pane");
    assert!(target_is(&mut vcx, &bar, &q));
    assert!(field_focused(&mut vcx, &bar), "the field keeps the keys");
    assert!(!view_focused(&mut vcx, &p), "P has no keys");

    // From the terminal: a press on the field gives it the keys back,
    // still on Q.
    vcx.update(|window, cx| {
        let focus = q.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
    });
    draw(&mut vcx);
    assert!(
        !field_focused(&mut vcx, &bar),
        "setup: Q's terminal has the keys"
    );
    let field = bounds_of(&mut vcx, "find-field".into());
    click(&mut vcx, field.center());
    assert!(active(&mut vcx) == q, "Q is still the focused pane");
    assert!(target_is(&mut vcx, &bar, &q));
    assert!(field_focused(&mut vcx, &bar), "the field took the keys");
    vcx.simulate_input("ready");
    assert_eq!(field_text(&mut vcx, &bar), "ready");
    assert!(!view_focused(&mut vcx, &p), "P still has no keys");
}

/// A regular expression that does not compile shows the bar's invalid
/// state (`Invalid pattern`, with the status flagged), highlights
/// nothing, and steps and edits go on without a crash; a pattern that
/// compiles again counts again.
#[gpui::test]
async fn invalid_regex_says_so_and_recovers(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    let bar = open_bar(&mut vcx, handle);
    let regex = bounds_of(&mut vcx, "find-regex".into());
    click(&mut vcx, regex.center());
    assert!(vcx.update(|_, cx| bar.read(cx).query(cx).regex), "regex on");
    vcx.simulate_input("needle (");
    assert_eq!(count(&mut vcx, &bar), "Invalid pattern");
    assert!(
        vcx.update(|_, cx| bar.read(cx).status().bad_pattern),
        "the bar knows the pattern is invalid"
    );
    assert!(status(&mut vcx, &view).bad_pattern, "and so does the pane");
    assert!(match_rows(&mut vcx, &view).is_empty(), "no highlights");
    vcx.simulate_keystrokes("enter");
    vcx.simulate_keystrokes("shift-enter");
    assert_eq!(count(&mut vcx, &bar), "Invalid pattern", "steps do nothing");
    assert_eq!(offset(&mut vcx, &view), 0);
    vcx.simulate_keystrokes("backspace backspace");
    assert_eq!(field_text(&mut vcx, &bar), "needle");
    assert_eq!(count(&mut vcx, &bar), "3/3", "a valid pattern counts again");
    assert!(!status(&mut vcx, &view).bad_pattern);
    assert_eq!(match_rows(&mut vcx, &view), vec![1, 3, 5]);
}

#[gpui::test]
async fn palette_find_row_opens_the_bar(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    assert!(
        vcx.update(|window, cx| window.is_action_available(&kimbo::Find, cx)),
        "Find is available"
    );
    vcx.simulate_keystrokes("cmd-k");
    draw(&mut vcx);
    vcx.simulate_input("find");
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    let bar = open_bar(&mut vcx, handle);
    assert!(field_focused(&mut vcx, &bar));
    vcx.simulate_input("needle");
    assert_eq!(count(&mut vcx, &bar), "3/3");
}

#[gpui::test]
async fn find_bar_in_narrow_pane_stays_inside_it(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, "ready\\n", ROWS, true);
    let (handle, mut vcx, view) = open(cx).await;
    vcx.simulate_resize(gpui::size(px(600.), px(500.)));
    wait_row(&mut vcx, &view, "ready");
    for _ in 0..3 {
        vcx.simulate_keystrokes("cmd-d");
        vcx.run_until_parked();
    }
    let focused = handle
        .update(&mut vcx, |root, _, _| root.tabs().panes(0).active())
        .expect("window open");
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    let leaf = bounds_of(&mut vcx, format!("pane-{}", focused.0));
    let bar = bounds_of(&mut vcx, "find-bar".into());
    assert!(leaf.size.width < px(396.), "a narrow leaf: {leaf:?}");
    assert!(
        bar.left() >= leaf.left() && bar.right() <= leaf.right(),
        "the bar {bar:?} is inside the leaf {leaf:?}"
    );
    assert!(
        (leaf.right() - bar.right() - px(12.)).abs() <= px(1.),
        "12 px from the right"
    );
    assert!(
        (bar.size.width - (leaf.size.width - px(24.))).abs() <= px(1.),
        "leaf width - 24"
    );
    assert!(
        (leaf.bottom() - bar.bottom() - px(16.)).abs() <= px(1.),
        "16 px from the bottom"
    );
}

#[gpui::test]
async fn two_windows_have_their_own_bars(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (a, mut vcx_a, view_a) = open(cx).await;
    let (b, mut vcx_b, view_b) = open(cx).await;
    wait_row(&mut vcx_a, &view_a, "d");
    wait_row(&mut vcx_b, &view_b, "d");
    vcx_a.simulate_keystrokes("cmd-f");
    draw(&mut vcx_a);
    assert!(find_bar(&mut vcx_a, a).is_some());
    assert!(find_bar(&mut vcx_b, b).is_none(), "B has no bar");
    vcx_b.simulate_keystrokes("cmd-f");
    draw(&mut vcx_b);
    let bar_b = open_bar(&mut vcx_b, b);
    vcx_a.simulate_input("needle");
    let bar_a = open_bar(&mut vcx_a, a);
    assert_ne!(bar_a, bar_b);
    assert_eq!(count(&mut vcx_a, &bar_a), "3/3");
    assert_eq!(field_text(&mut vcx_b, &bar_b), "", "B's field is untouched");
    assert_eq!(count(&mut vcx_b, &bar_b), "0/0");
    assert!(match_rows(&mut vcx_b, &view_b).is_empty());
}

/// The badge sits where the bar's next and close buttons are,
/// so it hides while the bar is open in that window and comes back.
#[gpui::test]
async fn mascot_hides_while_the_find_bar_is_open(cx: &mut TestAppContext) {
    install(cx, NEEDLE_LINES);
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, "d");
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("mascot-badge").is_some(),
        "the badge shows before the bar opens"
    );
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    assert!(find_bar(&mut vcx, handle).is_some());
    assert!(
        vcx.debug_bounds("mascot-badge").is_none(),
        "the badge is gone while the bar is open"
    );
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(find_bar(&mut vcx, handle).is_none());
    assert!(
        vcx.debug_bounds("mascot-badge").is_some(),
        "the badge is back once the bar closes"
    );
}

// Prompt jumps (⌘⇧↑ and ⌘⇧↓).

/// Five prompt marks (OSC 133;A) each followed by 40 lines, then `end`.
fn prompt_blocks() -> String {
    (0..5)
        .map(|i| format!("\\033]133;A\\007$ cmd{i}\\r\\n{}", "x\\r\\n".repeat(40)))
        .chain(["end\\r\\n".to_string()])
        .collect()
}

/// Waits until all the blocks were printed. The rows of an earlier block
/// look like the last one's, so only `end` tells.
fn wait_filled(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    wait_shown(vcx, view, "the end of the blocks", |r| {
        r.iter().any(|r| r == "end")
    });
}

fn top_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> String {
    draw(vcx);
    shown(vcx, view).remove(0)
}

fn set_integration(vcx: &mut VisualTestContext, views: &[Entity<TerminalView>], on: bool) {
    for v in views {
        vcx.update(|_, cx| v.update(cx, |v, _| v.set_shell_integration(on)));
    }
}

#[gpui::test]
async fn prompt_jump_walks_prompts(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, &prompt_blocks(), ROWS, true);
    let (handle, mut vcx, p) = open(cx).await;
    wait_filled(&mut vcx, &p);
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let views = pane_views(&mut vcx, handle);
    assert_eq!(views.len(), 2);
    let q = views[1].clone();
    wait_filled(&mut vcx, &q);
    set_integration(&mut vcx, &views, true);
    // The split focused Q: it walks, P keeps its place.
    let p_before = offset(&mut vcx, &p);

    vcx.simulate_keystrokes("cmd-shift-up");
    assert_eq!(top_row(&mut vcx, &q), "$ cmd4");
    vcx.simulate_keystrokes("cmd-shift-up");
    assert_eq!(top_row(&mut vcx, &q), "$ cmd3");
    for want in ["$ cmd2", "$ cmd1", "$ cmd0", "$ cmd0"] {
        vcx.simulate_keystrokes("cmd-shift-up");
        assert_eq!(top_row(&mut vcx, &q), want);
    }
    vcx.simulate_keystrokes("cmd-shift-down");
    assert_eq!(top_row(&mut vcx, &q), "$ cmd1");
    assert_eq!(
        offset(&mut vcx, &p),
        p_before,
        "the other pane did not move"
    );
    assert_ne!(offset(&mut vcx, &q), p_before);
}

#[gpui::test]
async fn prompt_jump_without_integration_hints_once(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, &prompt_blocks(), ROWS, true);
    let (handle, mut vcx, p) = open(cx).await;
    wait_filled(&mut vcx, &p);
    let before = shown(&mut vcx, &p);
    let hints = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, _| root.toasts())
            .expect("window open")
            .into_iter()
            .map(|t| (t.message, t.detail))
            .collect::<Vec<_>>()
    };
    let hint = (
        "Jump-to-prompt needs shell integration".to_string(),
        Some("Enable Kimbo shell integration in Settings to use prompt jumps.".to_string()),
    );
    assert_eq!(hints(&mut vcx), vec![]);
    vcx.simulate_keystrokes("cmd-shift-up");
    draw(&mut vcx);
    assert_eq!(
        hints(&mut vcx),
        vec![hint.clone()],
        "the first press shows the hint"
    );
    vcx.simulate_keystrokes("cmd-shift-up");
    draw(&mut vcx);
    assert_eq!(hints(&mut vcx), vec![hint], "the second press does not");
    assert_eq!(offset(&mut vcx, &p), 0, "the viewport did not move");
    assert_eq!(shown(&mut vcx, &p), before);
    // Its click opening Settings at the Kimbo page is tested in
    // tests/settings.rs (prompt_jump_without_integration_shows_the_hint).
}
