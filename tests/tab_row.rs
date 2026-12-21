//! The tab row's layout under the gpui test platform: which controls are
//! laid out and where, read through `VisualTestContext::debug_bounds` (the
//! bounds of the last drawn frame, by the fixed `debug_selector` names of
//! `chrome::tab_row`). What the row looks like is checked in pixels in
//! `tests/look_pixels.rs`.
//!
//! Every tab runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{px, size, Bounds, Pixels, TestAppContext, VisualTestContext, WindowHandle};
use kimbo::look::metrics::{TAB_LABEL_MAX_WIDTH, TAB_MIN_WIDTH};
use kimbo::{open_main_window, KimboWindow, TerminalLaunch};

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// The panes' launch folder, a name shorter than any title the tests set.
const WORK: &str = "work";

/// Windows and tabs opened from now on run `/bin/sh -c script arg`.
fn install(cx: &mut TestAppContext, script: &str, arg: &str) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-tab-row-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    // A short launch folder of its own, so the tab's name never depends on
    // where the tests run from (a long checkout name would outgrow the
    // longer title below).
    let work = home.join(WORK);
    std::fs::create_dir_all(&work).expect("launch folder");
    launch.pane.cwd = Some(work);
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        script.into(),
        arg.into(),
    ]);
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home));
    });
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    (handle, vcx)
}

/// A frame with the tab row's motion played out: a frame (which starts
/// it), the clock past a tab's slide, a frame.
fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    vcx.executor()
        .advance_clock(kimbo::chrome::tab_motion::TAB_SLIDE + Duration::from_millis(20));
    vcx.run_until_parked();
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Option<Bounds<Pixels>> {
    draw(vcx);
    vcx.debug_bounds(selector)
}

const TAB: [&str; 8] = [
    "tab-0", "tab-1", "tab-2", "tab-3", "tab-4", "tab-5", "tab-6", "tab-7",
];
const TAB_LABEL: [&str; 8] = [
    "tab-label-0",
    "tab-label-1",
    "tab-label-2",
    "tab-label-3",
    "tab-label-4",
    "tab-label-5",
    "tab-label-6",
    "tab-label-7",
];
const TAB_CLOSE: [&str; 2] = ["tab-close-0", "tab-close-1"];

const IDLE: &str = "stty -echo; exec cat >/dev/null";

/// One tab has no close button. With two, the tab in front has
/// one and the other (not hovered) has none.
#[gpui::test]
async fn single_tab_has_no_close_button(cx: &mut TestAppContext) {
    install(cx, IDLE, "");
    let (handle, mut vcx) = open(cx).await;
    assert!(bounds(&mut vcx, TAB[0]).is_some(), "the tab is drawn");
    assert_eq!(
        bounds(&mut vcx, TAB_CLOSE[0]),
        None,
        "a single tab has a close button"
    );

    vcx.simulate_keystrokes("cmd-t");
    let active = handle
        .update(&mut vcx, |root, _, _| root.tabs().active())
        .unwrap();
    assert_eq!(active, 1);
    let close = bounds(&mut vcx, TAB_CLOSE[1]).expect("the tab in front has a close button");
    let tab = bounds(&mut vcx, TAB[1]).expect("tab 1 drawn");
    assert!(
        tab.contains(&close.origin) && tab.contains(&close.bottom_right()),
        "the close button {close:?} lies inside its tab {tab:?}"
    );
    assert_eq!(close.size, size(px(18.0), px(18.0)));
    assert_eq!(
        bounds(&mut vcx, TAB_CLOSE[0]),
        None,
        "the tab behind has a close button while not hovered"
    );
}

/// At the minimum window size (600 x 400) with eight tabs
/// whose titles are 80 characters, the title ends before the Split pane
/// button, every name is cut at 200 px, and the tab list ends before the
/// new tab button, which ends at the row's padding: a tab that does not
/// fit starts inside the list and is cut by it.
#[gpui::test]
async fn narrow_window_clips_tabs_and_title(cx: &mut TestAppContext) {
    let title = format!("{:x<80}", "long-title-");
    assert_eq!(title.len(), 80);
    install(
        cx,
        "stty -echo; printf '\\033]0;%s\\007' \"$0\"; exec cat >/dev/null",
        &title,
    );
    let (handle, mut vcx) = open(cx).await;
    for _ in 1..8 {
        vcx.simulate_keystrokes("cmd-t");
    }
    vcx.simulate_resize(size(px(600.0), px(400.0)));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        draw(&mut vcx);
        let labels: Vec<String> = handle
            .update(&mut vcx, |root, _, _| {
                (0..root.tabs().len())
                    .map(|ix| root.tabs().label(ix))
                    .collect()
            })
            .unwrap();
        if labels.len() == 8 && labels.iter().all(|l| *l == title) {
            break;
        }
        assert!(Instant::now() < deadline, "labels: {labels:?}");
        std::thread::sleep(Duration::from_millis(20));
    }

    let split = bounds(&mut vcx, "split-pane").expect("Split pane button drawn");
    let title_box = bounds(&mut vcx, "title").expect("title drawn");
    assert!(
        title_box.right() <= split.left(),
        "the title {title_box:?} runs into the Split pane button {split:?}"
    );

    let new_tab = bounds(&mut vcx, "new-tab").expect("new tab button drawn");
    let list = bounds(&mut vcx, "tab-list").expect("tab list drawn");
    assert_eq!(
        new_tab.right(),
        px(600.0 - 8.0),
        "the new tab button ends at the row's padding"
    );
    assert_eq!(new_tab.size, size(px(30.0), px(30.0)));
    assert!(
        list.right() <= new_tab.left(),
        "list {list:?} and new tab {new_tab:?} overlap"
    );
    assert!(list.left() >= px(8.0));

    // Tabs keep their order and share the room down to their least
    // width, every one as wide as the others; those past the list's right
    // edge are cut by it. The first tab in front scrolls the list back to
    // its start (the last tab opened, in front until now, was scrolled
    // into view).
    vcx.simulate_keystrokes("cmd-1");
    let mut fully_shown = 0;
    let mut previous_right = list.left();
    for ix in 0..8 {
        let tab = bounds(&mut vcx, TAB[ix]).expect("tab drawn");
        let label = bounds(&mut vcx, TAB_LABEL[ix]).expect("label drawn");
        assert!(
            label.size.width <= px(TAB_LABEL_MAX_WIDTH),
            "tab {ix}'s name is {label:?} wide"
        );
        assert_eq!(
            tab.size.width,
            px(TAB_MIN_WIDTH),
            "tab {ix} is not at the least width"
        );
        assert!(
            tab.left() >= previous_right,
            "tab {ix} {tab:?} overlaps the tab before it (ends at {previous_right:?})"
        );
        previous_right = tab.right();
        if tab.right() <= list.right() {
            fully_shown += 1;
        }
    }
    // The tabs overflow, so the strip shows its scroll arrows
    // (30 px each): the first tab starts at the list's left edge and the
    // ones that do not fit are cut at its right.
    assert!(
        vcx.debug_bounds("tab-scroll-left").is_some(),
        "no left arrow"
    );
    assert!(
        vcx.debug_bounds("tab-scroll-right").is_some(),
        "no right arrow"
    );
    let first = bounds(&mut vcx, TAB[0]).expect("tab drawn");
    assert_eq!(first.left(), list.left(), "the first tab starts the list");
    assert!(
        fully_shown < 8,
        "eight 80-character tabs all fit in {list:?}"
    );
}

/// The title bar shows the active tab's name after `kimbo /`, and follows
/// it when the tab in front changes or its program sets a title: the
/// title's laid-out width grows with the longer name in the same frame.
#[gpui::test]
async fn title_follows_the_active_tab(cx: &mut TestAppContext) {
    install(
        cx,
        "stty -echo; while IFS= read -r l; do printf \"$l\"; done",
        "",
    );
    let (handle, mut vcx) = open(cx).await;
    let shown = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, cx| {
                root.title_bar().read(cx).title().to_string()
            })
            .unwrap()
    };
    draw(&mut vcx);
    // No title set: the tab is named after its launch folder.
    assert_eq!(shown(&mut vcx), WORK);
    let short = bounds(&mut vcx, "title").expect("title drawn");

    vcx.simulate_keystrokes("cmd-t");
    let second = handle
        .update(&mut vcx, |root, _, _| root.tabs().view(1).clone())
        .unwrap();
    let wrote = vcx.update(|_, cx| {
        second
            .read(cx)
            .pane()
            .write(b"\\033]0;a-much-longer-tab-name\\007\n")
    });
    assert!(wrote);
    let deadline = Instant::now() + Duration::from_secs(10);
    while shown(&mut vcx) != "a-much-longer-tab-name" {
        assert!(Instant::now() < deadline, "title: {}", shown(&mut vcx));
        std::thread::sleep(Duration::from_millis(20));
        draw(&mut vcx);
    }
    let long = bounds(&mut vcx, "title").expect("title drawn");
    assert!(
        long.size.width > short.size.width + px(50.0),
        "the title did not grow with the name: {short:?} then {long:?}"
    );
    // The boards centre the title in the bar's padded box (16 px left,
    // 12 px right): 16 + (900 - 28) / 2 = 452. Its parts keep their shaped
    // (fractional) widths, and gpui snaps each edge to the device pixel
    // grid (0.5 px at scale 2), so the centre may sit 0.25 px off.
    let centre = f32::from(long.center().x);
    assert!(
        (centre - 452.0).abs() <= 0.25,
        "the title is centred at x {centre}, not 452 (between the bar's paddings)"
    );

    vcx.simulate_keystrokes("cmd-1");
    draw(&mut vcx);
    assert_eq!(shown(&mut vcx), WORK, "the title follows the tab in front");
    assert_eq!(bounds(&mut vcx, "title").expect("title drawn"), short);
}

fn tab_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle.update(vcx, |root, _, _| root.tabs().len()).unwrap()
}

fn active_tab(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().active())
        .unwrap()
}

fn centre_of(vcx: &mut VisualTestContext, selector: &'static str) -> gpui::Point<Pixels> {
    bounds(vcx, selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center()
}

/// Clicking the close button of the tab in front (of two) closes that tab.
#[gpui::test]
async fn clicking_tab_close_closes_the_tab(cx: &mut TestAppContext) {
    install(cx, IDLE, "");
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert_eq!(active_tab(&mut vcx, handle), 1);
    let at = centre_of(&mut vcx, TAB_CLOSE[1]);
    vcx.simulate_click(at, gpui::Modifiers::none());
    assert_eq!(
        tab_count(&mut vcx, handle),
        1,
        "the close button closed no tab"
    );
    assert_eq!(cx.update(|cx| cx.windows().len()), 1, "the window stays");
}

/// Clicking the new tab button opens a tab in front.
#[gpui::test]
async fn clicking_new_tab_opens_a_tab(cx: &mut TestAppContext) {
    install(cx, IDLE, "");
    let (handle, mut vcx) = open(cx).await;
    assert_eq!(tab_count(&mut vcx, handle), 1);
    let at = centre_of(&mut vcx, "new-tab");
    vcx.simulate_click(at, gpui::Modifiers::none());
    assert_eq!(
        tab_count(&mut vcx, handle),
        2,
        "the new tab button opened nothing"
    );
    assert_eq!(active_tab(&mut vcx, handle), 1, "the new tab is in front");
}

/// Clicking the pill of a tab behind brings it to the front.
#[gpui::test]
async fn clicking_an_inactive_tab_activates_it(cx: &mut TestAppContext) {
    install(cx, IDLE, "");
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(active_tab(&mut vcx, handle), 1);
    let at = centre_of(&mut vcx, TAB[0]);
    vcx.simulate_click(at, gpui::Modifiers::none());
    assert_eq!(
        active_tab(&mut vcx, handle),
        0,
        "the click did not select tab 1"
    );
    assert_eq!(tab_count(&mut vcx, handle), 2);
}

/// The pointer over a tab behind gives it its close button; the pointer
/// leaving takes it away again.
#[gpui::test]
async fn hovering_an_inactive_tab_shows_its_close_button(cx: &mut TestAppContext) {
    install(cx, IDLE, "");
    let (_handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(bounds(&mut vcx, TAB_CLOSE[0]), None);
    let at = centre_of(&mut vcx, TAB[0]);
    vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    assert!(
        bounds(&mut vcx, TAB_CLOSE[0]).is_some(),
        "the hovered tab behind has no close button"
    );
    vcx.simulate_mouse_move(
        gpui::point(px(300.0), px(200.0)),
        None,
        gpui::Modifiers::none(),
    );
    assert_eq!(
        bounds(&mut vcx, TAB_CLOSE[0]),
        None,
        "the close button stayed"
    );
}

/// Losing focus drops the tab hover, as the title bar drops its light
/// hover: minimizing hides the window with the pointer still on a tab and
/// no mouse-leave event, so the tab would come back hovered.
///
/// The deactivation goes through `KimboWindow::set_window_focused(false)`,
/// the call the window's activation observer makes, with no frame in
/// between. A full `deactivate_window` cannot show the bug on the test
/// platform: its pointer is always at (0, 0), so gpui re-hit-tests it off
/// the tab on every activation change and clears the hover by itself.
#[gpui::test]
async fn losing_focus_clears_tab_hover(cx: &mut TestAppContext) {
    install(cx, IDLE, "");
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    let at = centre_of(&mut vcx, TAB[0]);
    vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    let hovered = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, _| root.tabs().is_hovered(0))
            .unwrap()
    };
    assert!(hovered(&mut vcx));

    let still = handle
        .update(&mut vcx, |root, window, cx| {
            root.set_window_focused(false, window, cx);
            root.tabs().is_hovered(0)
        })
        .unwrap();
    assert!(!still, "the tab hover survived losing focus");
    // Through the platform as well: deactivated, then shown again.
    vcx.deactivate_window();
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    assert!(!hovered(&mut vcx));
    assert_eq!(bounds(&mut vcx, TAB_CLOSE[0]), None);
}

/// One frame drawn with the clock where it is: a width that eased instead
/// of following the window would show here as a tab between widths.
fn frame_now(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

/// The strip's scroll offset and its most, as last drawn.
fn scroll_state(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> (f32, f32, bool, bool) {
    handle
        .update(vcx, |root, _, _| {
            let s = root.tab_strip();
            (
                s.scrolled(),
                s.max_scroll(),
                s.arrow_shown(false),
                s.arrow_shown(true),
            )
        })
        .unwrap()
}

/// Eleven tabs, the sixth in front.
async fn open_eleven(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    install(cx, IDLE, "");
    let (handle, mut vcx) = open(cx).await;
    for _ in 1..11 {
        vcx.simulate_keystrokes("cmd-t");
    }
    vcx.simulate_keystrokes("cmd-6");
    draw(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 11);
    assert_eq!(active_tab(&mut vcx, handle), 5);
    (handle, vcx)
}

/// Eleven tabs while the window
/// is resized, narrower then wider, a few pixels a frame. In every frame
/// the tab in front (the sixth) is shown whole inside the tab list, every
/// tab is the width the layout gives that window at once (no ease runs),
/// and the arrows' room comes or goes at most once each way. While the
/// tabs overflow, < is hidden at the start of the scroll and > at its end.
#[gpui::test]
async fn resizing_with_eleven_tabs_is_calm(cx: &mut TestAppContext) {
    use kimbo::chrome::tab_motion::{strip_layout, strip_room};
    let (handle, mut vcx) = open_eleven(cx).await;
    let narrowing: Vec<f32> = (0..=110).map(|k| 1600.0 - k as f32 * 9.0).collect();
    let widening: Vec<f32> = narrowing.iter().rev().copied().collect();
    let mut overflow_prev = None::<bool>;
    for (sweep, widths) in [("narrowing", narrowing), ("widening", widening)] {
        let mut arrows: Option<bool> = None;
        let mut toggles = 0;
        for width in widths {
            vcx.simulate_resize(size(px(width), px(500.0)));
            frame_now(&mut vcx);
            let shown = vcx.debug_bounds("tab-scroll-right").is_some();
            assert_eq!(
                shown,
                vcx.debug_bounds("tab-scroll-left").is_some(),
                "{sweep} at {width}: only one arrow"
            );
            if arrows.is_some_and(|a| a != shown) {
                toggles += 1;
            }
            arrows = Some(shown);
            let layout = strip_layout(strip_room(width), 11, overflow_prev.unwrap_or(false));
            overflow_prev = Some(layout.overflow);
            assert_eq!(shown, layout.overflow, "{sweep} at {width}: arrows");
            let list = vcx.debug_bounds("tab-list").expect("tab list drawn");
            let active = vcx.debug_bounds("tab-5").expect("tab 6 drawn");
            assert!(
                active.left() >= list.left() - px(0.01)
                    && active.right() <= list.right() + px(0.01),
                "{sweep} at {width}: the tab in front {active:?} is cut by the list {list:?}"
            );
            if layout.overflow {
                let (x, max, left, right) = scroll_state(&mut vcx, handle);
                if x <= 0.5 {
                    assert!(!left, "{sweep} at {width}: < shows at offset 0");
                }
                if x >= max - 0.5 {
                    assert!(
                        !right,
                        "{sweep} at {width}: > shows at the end ({x} of {max})"
                    );
                }
            }
            for (ix, name) in [(0, "tab-0"), (5, "tab-5"), (10, "tab-10")] {
                if let Some(tab) = vcx.debug_bounds(name) {
                    assert_eq!(
                        tab.size.width,
                        px(layout.tab_width),
                        "{sweep} at {width}: tab {ix} eases its width"
                    );
                }
            }
        }
        assert!(toggles <= 1, "{sweep}: the arrows changed {toggles} times");
    }
}

/// At one overflowing width: from the start (< hidden) to the end (>
/// hidden) and back with the wheel. The list keeps its box and every
/// tab its place in the strip (drawn left plus the scroll) while the
/// arrows show and hide.
#[gpui::test]
async fn arrows_showing_and_hiding_move_no_tab(cx: &mut TestAppContext) {
    let (handle, mut vcx) = open_eleven(cx).await;
    vcx.simulate_resize(size(px(900.0), px(500.0)));
    draw(&mut vcx);
    vcx.simulate_keystrokes("cmd-1");
    draw(&mut vcx);
    let (x, max, left, right) = scroll_state(&mut vcx, handle);
    assert_eq!(x, 0.0, "cmd-1 scrolls to the start");
    assert!(max > 0.0, "the tabs overflow at 900 px");
    assert!(!left && right, "at the start: < hidden, > shown");
    let list0 = vcx.debug_bounds("tab-list").expect("tab list drawn");
    let placed = |vcx: &mut VisualTestContext, x: f32| -> Vec<f32> {
        TAB.iter()
            .map(|name| f32::from(vcx.debug_bounds(name).expect("tab drawn").left()) + x)
            .collect()
    };
    let at_start = placed(&mut vcx, x);
    let wheel = |vcx: &mut VisualTestContext, dx: f32| {
        vcx.simulate_event(gpui::ScrollEvent {
            position: list0.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(dx), px(0.0))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        draw(vcx);
    };
    wheel(&mut vcx, -40.0);
    let (x, _, left, right) = scroll_state(&mut vcx, handle);
    assert!(x > 0.0 && left && right, "mid-way both show ({x})");
    assert_eq!(
        vcx.debug_bounds("tab-list"),
        Some(list0),
        "< showing moved the list"
    );
    let mid = placed(&mut vcx, x);
    for (a, b) in at_start.iter().zip(&mid) {
        assert!(
            (a - b).abs() < 0.01,
            "< showing moved a tab: {at_start:?} then {mid:?}"
        );
    }
    wheel(&mut vcx, -100_000.0);
    let (x, max, left, right) = scroll_state(&mut vcx, handle);
    assert!((x - max).abs() < 0.5, "at the end ({x} of {max})");
    assert!(left && !right, "at the end: < shown, > hidden");
    assert_eq!(
        vcx.debug_bounds("tab-list"),
        Some(list0),
        "> hiding moved the list"
    );
    let end = placed(&mut vcx, x);
    for (a, b) in at_start.iter().zip(&end) {
        assert!(
            (a - b).abs() < 0.01,
            "> hiding moved a tab: {at_start:?} then {end:?}"
        );
    }
}

/// Tab 2 of 5 closed from its close button,
/// sampled every 16 ms on the test clock (tabs at their widest, so only
/// the closing tab changes width). The closing tab's box shrinks steadily
/// to nothing (no pill of padding left at the end), the tabs after it
/// slide left steadily (no frame jumps more than 3x the average step),
/// and the last frame is the settled layout.
#[gpui::test]
async fn closing_a_tab_runs_smoothly_to_the_end(cx: &mut TestAppContext) {
    install(cx, IDLE, "");
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_resize(size(px(1400.0), px(500.0)));
    for _ in 1..5 {
        vcx.simulate_keystrokes("cmd-t");
    }
    vcx.simulate_keystrokes("cmd-2");
    draw(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 5);
    let close = centre_of(&mut vcx, TAB_CLOSE[1]);
    vcx.simulate_click(close, gpui::Modifiers::none());
    assert_eq!(tab_count(&mut vcx, handle), 4, "the tab closed");

    let mut closing = Vec::new();
    let mut lefts: Vec<[f32; 3]> = Vec::new();
    for _ in 0..=12 {
        frame_now(&mut vcx);
        closing.push(
            vcx.debug_bounds(kimbo::chrome::tab_row::TAB_CLOSING)
                .map_or(0.0, |b| f32::from(b.size.width)),
        );
        let mut row = [0.0; 3];
        for (k, name) in ["tab-1", "tab-2", "tab-3"].into_iter().enumerate() {
            row[k] = f32::from(vcx.debug_bounds(name).expect("tab drawn").left());
        }
        lefts.push(row);
        vcx.executor().advance_clock(Duration::from_millis(16));
    }
    assert!(
        closing.windows(2).all(|w| w[1] <= w[0] + 0.01),
        "the closing tab grew: {closing:?}"
    );
    assert!(
        closing[0] > 20.0,
        "the closing tab was not drawn: {closing:?}"
    );
    assert_eq!(*closing.last().unwrap(), 0.0, "a leftover: {closing:?}");
    for k in 0..3 {
        let xs: Vec<f32> = lefts.iter().map(|r| r[k]).collect();
        assert!(
            xs.windows(2).all(|w| w[1] <= w[0] + 0.01),
            "tab {} moved back: {xs:?}",
            k + 2
        );
        let steps: Vec<f32> = xs
            .windows(2)
            .map(|w| w[0] - w[1])
            .filter(|s| *s > 0.01)
            .collect();
        assert!(!steps.is_empty(), "tab {} did not slide: {xs:?}", k + 2);
        let average = steps.iter().sum::<f32>() / steps.len() as f32;
        let largest = steps.iter().copied().fold(0.0, f32::max);
        assert!(
            largest <= 3.0 * average,
            "tab {} jumps: {steps:?} ({xs:?})",
            k + 2
        );
    }
    // The last frame is the settled layout.
    draw(&mut vcx);
    for (k, name) in ["tab-1", "tab-2", "tab-3"].into_iter().enumerate() {
        let settled = f32::from(vcx.debug_bounds(name).expect("tab drawn").left());
        assert!(
            (settled - lefts.last().unwrap()[k]).abs() < 0.01,
            "{name} jumped at the end: {} then {settled}",
            lefts.last().unwrap()[k]
        );
    }
}
