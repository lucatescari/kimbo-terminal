//! The tab row on the real Metal renderer: tabs that stay where they are
//! and tabs that move.
//!
//! - Nothing moves a tab but opening, closing or dragging one: a program's
//!   title, the pointer over a tab, the tab in front and a dot leave every
//!   other tab's box and pixels as they were.
//! - Opening and closing move: frames between the start and the end, on
//!   the test clock, show a tab part grown in (its fill drawn part wide)
//!   or part shrunk out, and its neighbours part of the way over.
//! - With reduced motion, and in a window that is not in front, the same
//!   changes are whole in the first frame.
//!
//! Positions come from the app's layout probe; every "unchanged" is also a
//! pixel comparison of the tab's box, and every width in motion is also a
//! pixel run of the pill's fill. Each pane runs a real `/bin/sh` reading
//! lines and printing them (an OSC title, a bell).
//!
//! With `KIMBO_SHOTS` set, `four_tabs_share_the_row` saves the tab row to
//! `<KIMBO_SHOTS>/tab-row-<KIMBO_SHOT_TAG>.png` for a review, and
//! `glass_tab_bar_lets_the_material_through` saves the top of the window
//! with the glass tab bar off and on, in Kimbo Dark and Light
//! (`glass-*.png`, see [`save_glass`]).
//!
//! `harness = false`, same runner as `tests/look_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, Bounds, HeadlessAppContext, Pixels, Size, WindowHandle};
use image::RgbaImage;
use kimbo_config::look::{Color, Tokens};
use kimbo_next::chrome::tab_row::{tab_dot_selector, tab_label_selector, tab_selector};
use kimbo_next::look::metrics::{
    BOARD_HEIGHT, BOARD_WIDTH, TAB_HEIGHT, TAB_ROW_HEIGHT, TAB_ROW_LINE_Y, TAB_ROW_PAD_X,
    TAB_ROW_TOP, TITLE_BAR_LINE_Y,
};
use kimbo_next::look::widgets::probe;
use kimbo_next::{KimboWindow, TerminalLaunch};

use support::{activate, capture, composite, headless, open, scale_factor};

const CLEAR: [u8; 4] = [0, 0, 0, 255];
const BOARD: Size<Pixels> = Size {
    width: px(BOARD_WIDTH),
    height: px(BOARD_HEIGHT),
};
/// Each pane prints every line it reads (an OSC title, a bell).
const SCRIPT: &str = "stty -echo; while IFS= read -r l; do printf \"$l\"; done";
/// A tab's slide (`chrome::tab_motion::TAB_SLIDE`, today's 150 ms).
const SLIDE: Duration = Duration::from_millis(150);
/// Each tab's width at 1280 px with up to four tabs (`TAB_MAX_WIDTH`).
const WIDTH: f32 = 200.0;
const WAIT: Duration = Duration::from_secs(10);
/// The closed tab of `close_one_of_three`, while it shrinks out
/// (`chrome::tab_row::TAB_CLOSING`).
const CLOSING: &str = "tab-closing";

/// A headless app whose panes run [`SCRIPT`], the layout probe on;
/// `reduce`: reduced motion (the system's and Kimbo's own).
fn app(tag: &str, reduce: bool) -> HeadlessAppContext {
    let mut cx = headless();
    probe::enable();
    probe::clear();
    let home = support::test_home(tag);
    std::fs::create_dir_all(&home).expect("temp HOME");
    let mut launch = TerminalLaunch::isolated_sh(home);
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), SCRIPT.into()]);
    cx.update(|cx| {
        cx.set_global(launch);
        cx.set_reduce_motion(reduce);
        cx.set_global(kimbo_next::tab_drag::ReduceMotion(reduce));
    });
    cx
}

/// A 1280 x 800 window, in front.
fn board(cx: &mut HeadlessAppContext) -> WindowHandle<KimboWindow> {
    let window = open(cx);
    activate(cx, window);
    support::resize(cx, window, BOARD);
    window
}

fn dispatch(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    action: impl gpui::Action,
) {
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_action(Box::new(action), cx)
    })
    .expect("window open");
    cx.run_until_parked();
}

/// A window with `n` tabs, the last one in front, its motion done.
fn with_tabs(cx: &mut HeadlessAppContext, n: usize) -> WindowHandle<KimboWindow> {
    let window = board(cx);
    for _ in 1..n {
        dispatch(cx, window, kimbo_next::NewTab);
    }
    let _ = settle(cx, window);
    window
}

/// One fresh frame, the clock where it is, every probed box anew.
fn frame(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> RgbaImage {
    probe::clear();
    capture(cx, window)
}

/// The clock moved on by `by`, then a frame.
fn after(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    by: Duration,
) -> RgbaImage {
    cx.advance_clock(by);
    cx.run_until_parked();
    frame(cx, window)
}

/// Any motion played out: a frame (which starts it), the clock past a
/// slide, a frame.
fn settle(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> RgbaImage {
    let _ = frame(cx, window);
    after(cx, window, SLIDE + Duration::from_millis(20))
}

fn try_bounds(window: WindowHandle<KimboWindow>, name: &str) -> Option<Bounds<Pixels>> {
    probe::bounds(window.window_id(), name)
}

fn bounds(window: WindowHandle<KimboWindow>, name: &str) -> Bounds<Pixels> {
    try_bounds(window, name).unwrap_or_else(|| panic!("{name} was not drawn"))
}

fn tab(window: WindowHandle<KimboWindow>, ix: usize) -> Bounds<Pixels> {
    bounds(window, &tab_selector(ix))
}

fn left(b: Bounds<Pixels>) -> f32 {
    f32::from(b.origin.x)
}

fn width(b: Bounds<Pixels>) -> f32 {
    f32::from(b.size.width)
}

fn tokens(cx: &mut HeadlessAppContext) -> Tokens {
    cx.update(|cx| kimbo_next::look::current(cx).theme.tokens.clone())
}

/// The device pixels of `b` (its whole device pixels).
fn pixels_of(image: &RgbaImage, scale: f32, b: Bounds<Pixels>) -> Vec<[u8; 4]> {
    let x0 = (left(b) * scale).ceil() as u32;
    let y0 = (f32::from(b.origin.y) * scale).ceil() as u32;
    let x1 = ((left(b) + width(b)) * scale).floor() as u32;
    let y1 = (f32::from(b.origin.y + b.size.height) * scale).floor() as u32;
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            out.push(image.get_pixel(x, y).0);
        }
    }
    out
}

/// How many pixels of `a` and `b` differ by more than 1 level.
fn differing(a: &[[u8; 4]], b: &[[u8; 4]]) -> usize {
    assert_eq!(a.len(), b.len(), "the boxes differ in size");
    a.iter()
        .zip(b)
        .filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 1))
        .count()
}

/// The y of a line through the pills' fill: 4 px below their top, above
/// the text.
fn fill_y() -> f32 {
    TAB_ROW_TOP + (TAB_ROW_HEIGHT - TAB_HEIGHT) / 2.0 + 4.0
}

/// How wide (logical px) the run of `fill` along [`fill_y`] is from `x0`
/// rightwards to `x1`, counting every device pixel within 2 levels.
fn fill_run(image: &RgbaImage, scale: f32, x0: f32, x1: f32, fill: [u8; 4]) -> f32 {
    let y = (fill_y() * scale) as u32;
    let n = ((x0 * scale) as u32..(x1 * scale) as u32)
        .filter(|&x| {
            let p = image.get_pixel(x, y).0;
            (0..3).all(|i| p[i].abs_diff(fill[i]) <= 2)
        })
        .count();
    n as f32 / scale
}

/// The fill of the tab in front (and of a hovered one) over the row.
fn pill_fill(t: &Tokens) -> [u8; 4] {
    composite(t.hover, composite(t.chrome, CLEAR))
}

fn write(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, ix: usize, bytes: &[u8]) {
    let view = cx.update(|cx| window.read(cx).expect("open").tabs().view(ix).clone());
    let wrote = cx.update(|cx| view.read(cx).pane().write(bytes));
    assert!(wrote, "tab {ix}'s pane took the input");
}

/// Waits (on the real clock: the pane is a real process) until `done`.
fn wait(cx: &mut HeadlessAppContext, what: &str, done: impl Fn(&mut HeadlessAppContext) -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done(cx) {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

fn label(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, ix: usize) -> String {
    cx.update(|cx| window.read(cx).expect("open").tabs().label(ix))
}

/// Saves the tab row of `image` as `<KIMBO_SHOTS>/<name>-<KIMBO_SHOT_TAG>.png`
/// when `KIMBO_SHOTS` is set.
fn save_row(image: &RgbaImage, scale: f32, name: &str) {
    let Some(dir) = std::env::var_os("KIMBO_SHOTS") else {
        return;
    };
    let tag = std::env::var("KIMBO_SHOT_TAG").unwrap_or_else(|_| "shot".into());
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    let row = image::imageops::crop_imm(
        image,
        0,
        (TAB_ROW_TOP * scale) as u32,
        image.width(),
        (TAB_ROW_HEIGHT * scale) as u32,
    )
    .to_image();
    row.save(dir.join(format!("{name}-{tag}.png")))
        .expect("shot saved");
}

// ---------------------------------------------------------------------------

/// Four tabs named like the boards' (demo-app, dev server, logs, api), the
/// first in front: each as wide as the others.
fn four_tabs_share_the_row() {
    let mut cx = app("four-tabs", false);
    let window = with_tabs(&mut cx, 4);
    dispatch(&mut cx, window, kimbo_next::SelectTab1);
    let names = ["demo-app", "dev server", "logs", "api"];
    for (ix, name) in names.iter().enumerate() {
        write(
            &mut cx,
            window,
            ix,
            format!("\\033]0;{name}\\007\n").as_bytes(),
        );
    }
    wait(&mut cx, "the four titles", |cx| {
        (0..4).all(|ix| label(cx, window, ix) == names[ix])
    });
    let image = settle(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    save_row(&image, scale, "tab-row");
    for ix in 0..4 {
        let b = tab(window, ix);
        assert_eq!(width(b), WIDTH, "tab {ix} is {b:?}");
        assert_eq!(
            left(b),
            TAB_ROW_PAD_X + ix as f32 * (WIDTH + 4.0),
            "tab {ix} is {b:?}"
        );
    }
}

/// "Fit tabs to their titles": with the setting on, a tab named "api" is
/// narrower than the shared width and still shows its whole name; a tab
/// with a long title stays at the shared width, never wider; the setting
/// off again, every tab is as wide as the others.
fn fitted_tabs_hug_their_titles() {
    let mut cx = app("tab-fit", true);
    let home = support::test_home("tab-fit-prefs");
    std::fs::create_dir_all(&home).expect("temp HOME");
    cx.update(|cx| {
        kimbo_next::settings::store::install(
            cx,
            Some(kimbo_next::data::DataPaths::from_home(&home)),
        )
    });
    let window = with_tabs(&mut cx, 3);
    let names = [
        "api",
        "logs",
        "a much longer title than any tab has room for",
    ];
    for (ix, name) in names.iter().enumerate() {
        write(
            &mut cx,
            window,
            ix,
            format!("\\033]0;{name}\\007\n").as_bytes(),
        );
    }
    wait(&mut cx, "the three titles", |cx| {
        (0..3).all(|ix| label(cx, window, ix) == names[ix])
    });
    let _ = settle(&mut cx, window);
    for ix in 0..3 {
        assert_eq!(
            width(tab(window, ix)),
            WIDTH,
            "setup: tab {ix} is shared width"
        );
    }

    cx.update(|cx| kimbo_next::settings::update(cx, |s| s.prefs.tabs_fit_titles = true));
    let image = settle(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    save_row(&image, scale, "tab-row-fitted");
    let shaped = |cx: &mut HeadlessAppContext, text: &str| {
        cx.update_window(window.into(), |_, window, _| {
            f32::from(kimbo_next::look::text::shaped_width(
                window,
                text,
                kimbo_config::look::GEIST,
                13.0,
                gpui::FontWeight::NORMAL,
            ))
        })
        .expect("window open")
    };
    let (api, logs, long) = (tab(window, 0), tab(window, 1), tab(window, 2));
    assert!(width(api) < WIDTH - 50.0, "api fits in less: {api:?}");
    assert!(width(logs) < WIDTH - 50.0, "logs fits in less: {logs:?}");
    assert!(width(api) < width(logs), "a shorter name, a narrower tab");
    assert_eq!(width(long), WIDTH, "never wider than the shared width");
    for (ix, name) in names.iter().enumerate().take(2) {
        let room = width(bounds(window, &tab_label_selector(ix)));
        let need = shaped(&mut cx, name);
        assert!(
            room >= need,
            "tab {ix}'s name needs {need} px and has {room}"
        );
    }
    // Tabs follow one another with the usual gap.
    assert_eq!(left(logs), left(api) + width(api) + 4.0);

    cx.update(|cx| kimbo_next::settings::update(cx, |s| s.prefs.tabs_fit_titles = false));
    let _ = settle(&mut cx, window);
    for ix in 0..3 {
        assert_eq!(width(tab(window, ix)), WIDTH, "setting off: tab {ix}");
    }
}

/// Tab 2's program sets a much longer title: tabs 1 and 3 keep their box
/// and their pixels, and tab 2 its size.
fn a_title_change_moves_no_other_tab() {
    let mut cx = app("tab-title", false);
    let window = with_tabs(&mut cx, 3);
    dispatch(&mut cx, window, kimbo_next::SelectTab1);
    let image = settle(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let (one, two, three) = (tab(window, 0), tab(window, 1), tab(window, 2));
    let (one_px, three_px) = (
        pixels_of(&image, scale, one),
        pixels_of(&image, scale, three),
    );

    let title = "a much longer title for the second tab";
    write(
        &mut cx,
        window,
        1,
        format!("\\033]0;{title}\\007\n").as_bytes(),
    );
    wait(&mut cx, "tab 2's title", |cx| label(cx, window, 1) == title);
    let image = settle(&mut cx, window);
    assert_eq!(tab(window, 0), one, "tab 1 moved");
    assert_eq!(tab(window, 2), three, "tab 3 moved");
    assert_eq!(tab(window, 1).size, two.size, "tab 2 changed size");
    assert_eq!(
        differing(&one_px, &pixels_of(&image, scale, one)),
        0,
        "tab 1's pixels changed"
    );
    assert_eq!(
        differing(&three_px, &pixels_of(&image, scale, three)),
        0,
        "tab 3's pixels changed"
    );
}

/// The pointer over tab 1 (behind) gives it its fill and close button:
/// tabs 2 and 3 keep their box and their pixels.
fn hover_moves_no_tab() {
    let mut cx = app("tab-hover", false);
    let window = with_tabs(&mut cx, 3);
    let t = tokens(&mut cx);
    let image = settle(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let (one, two, three) = (tab(window, 0), tab(window, 1), tab(window, 2));
    let (two_px, three_px) = (
        pixels_of(&image, scale, two),
        pixels_of(&image, scale, three),
    );

    support::move_pointer(&mut cx, window, one.center());
    let image = settle(&mut cx, window);
    assert!(
        try_bounds(window, "tab-close-0").is_some(),
        "the hovered tab shows no close button"
    );
    assert!(
        fill_run(
            &image,
            scale,
            left(one),
            left(one) + width(one),
            pill_fill(&t)
        ) > width(one) - 12.0,
        "the hovered tab has no fill"
    );
    assert_eq!(tab(window, 0), one, "tab 1 changed");
    assert_eq!(tab(window, 1), two, "tab 2 moved");
    assert_eq!(tab(window, 2), three, "tab 3 moved");
    assert_eq!(
        differing(&two_px, &pixels_of(&image, scale, two)),
        0,
        "tab 2's pixels changed"
    );
    assert_eq!(
        differing(&three_px, &pixels_of(&image, scale, three)),
        0,
        "tab 3's pixels changed"
    );
}

/// Another tab in front, and a bell's dot on a tab behind, move no tab.
fn switching_tabs_and_a_dot_move_no_tab() {
    let mut cx = app("tab-switch", false);
    let window = with_tabs(&mut cx, 3);
    let boxes = |window| (0..3).map(|ix| tab(window, ix)).collect::<Vec<_>>();
    let start = boxes(window);
    dispatch(&mut cx, window, kimbo_next::SelectTab1);
    let _ = settle(&mut cx, window);
    assert_eq!(boxes(window), start, "tab 1 in front moved a tab");
    dispatch(&mut cx, window, kimbo_next::SelectTab2);
    let _ = settle(&mut cx, window);
    assert_eq!(boxes(window), start, "tab 2 in front moved a tab");

    write(&mut cx, window, 2, b"\\007\n");
    wait(&mut cx, "the bell's badge on tab 3", |cx| {
        cx.update(|cx| {
            window.read(cx).expect("open").tabs().badge(2) == Some(kimbo_next::tabs::Badge::Bell)
        })
    });
    let _ = settle(&mut cx, window);
    assert!(
        try_bounds(window, &tab_dot_selector(2)).is_some(),
        "tab 3 shows no dot"
    );
    assert_eq!(boxes(window), start, "the dot moved a tab");
}

/// A new tab grows in: in the first frame it has no width, half a slide
/// later its fill runs part of the way, a slide later all of it.
fn a_new_tab_grows_in() {
    let mut cx = app("tab-open", false);
    let window = with_tabs(&mut cx, 2);
    let t = tokens(&mut cx);
    let scale = scale_factor(&mut cx, window);
    let second = tab(window, 1);
    let start = left(second) + width(second) + 2.0;
    let end = start + WIDTH + 8.0;

    dispatch(&mut cx, window, kimbo_next::NewTab);
    let first = frame(&mut cx, window);
    let w0 = width(tab(window, 2));
    let run0 = fill_run(&first, scale, start, end, pill_fill(&t));
    let half = after(&mut cx, window, SLIDE / 2);
    let w1 = width(tab(window, 2));
    let run1 = fill_run(&half, scale, start, end, pill_fill(&t));
    let done = after(&mut cx, window, SLIDE);
    let w2 = width(tab(window, 2));
    let run2 = fill_run(&done, scale, start, end, pill_fill(&t));
    println!("new tab width {w0} / {w1} / {w2}, fill {run0} / {run1} / {run2}");
    assert!(
        w0 <= 1.0 && run0 <= 1.0,
        "it does not start from nothing: {w0}, {run0}"
    );
    assert!(
        w1 > 10.0 && w1 < WIDTH - 10.0 && run1 > 5.0 && run1 < WIDTH - 10.0,
        "half way it is not part grown: {w1}, {run1}"
    );
    assert_eq!(w2, WIDTH, "it ends {w2} wide");
    assert!(run2 > WIDTH - 12.0, "its fill ends {run2} wide");
    assert_eq!(tab(window, 1), second, "the tab before it moved");
}

/// The middle one of three tabs (in front) closes: it shrinks out where it
/// was, its fill drawn part wide half a slide later, and the tab after it
/// slides over from its place to the closed one's.
fn close_one_of_three() {
    let mut cx = app("tab-close", false);
    let window = with_tabs(&mut cx, 3);
    dispatch(&mut cx, window, kimbo_next::SelectTab2);
    let t = tokens(&mut cx);
    let _ = settle(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let (middle, last) = (tab(window, 1), tab(window, 2));

    window
        .update(&mut cx, |root, window, cx| root.close_tab(1, window, cx))
        .expect("window open");
    cx.run_until_parked();
    let first = frame(&mut cx, window);
    let ghost0 = bounds(window, CLOSING);
    assert_eq!(ghost0, middle, "the closed tab starts where it was");
    assert_eq!(tab(window, 1), last, "the tab after it starts in place");
    assert!(
        fill_run(
            &first,
            scale,
            left(middle),
            left(middle) + WIDTH,
            pill_fill(&t)
        ) > WIDTH - 12.0,
        "the closed tab's fill is not drawn whole"
    );
    let half = after(&mut cx, window, SLIDE / 2);
    let ghost = bounds(window, CLOSING);
    let ghost1 = width(ghost);
    let slid = left(tab(window, 1));
    // Its own box only: the tab sliding in after it may be fading in.
    let run = fill_run(
        &half,
        scale,
        left(ghost),
        left(ghost) + ghost1,
        pill_fill(&t),
    );
    println!("closing width {ghost1}, fill {run}, next tab at {slid}");
    assert!(
        ghost1 > 10.0 && ghost1 < WIDTH - 10.0,
        "half way it is not part shrunk: {ghost1}"
    );
    assert!(
        run > 5.0 && run < WIDTH - 10.0,
        "half way its fill runs {run}"
    );
    assert!(
        slid < left(last) - 10.0 && slid > left(middle) + 10.0,
        "half way the next tab is at {slid}, not between {} and {}",
        left(middle),
        left(last)
    );
    let _ = after(&mut cx, window, SLIDE);
    assert!(
        try_bounds(window, CLOSING).is_none(),
        "the closed tab stayed"
    );
    assert_eq!(left(tab(window, 1)), left(middle), "the next tab's place");
}

/// With reduced motion a new tab is whole and a closed one gone in the
/// first frame.
fn reduced_motion_is_instant() {
    let mut cx = app("tab-reduce", true);
    let window = with_tabs(&mut cx, 2);
    let t = tokens(&mut cx);
    let scale = scale_factor(&mut cx, window);
    let second = tab(window, 1);

    dispatch(&mut cx, window, kimbo_next::NewTab);
    let first = frame(&mut cx, window);
    let new = tab(window, 2);
    assert_eq!(width(new), WIDTH, "the new tab is {new:?}");
    let start = left(new);
    assert!(
        fill_run(&first, scale, start, start + WIDTH, pill_fill(&t)) > WIDTH - 12.0,
        "the new tab's fill is not whole"
    );

    window
        .update(&mut cx, |root, window, cx| root.close_tab(1, window, cx))
        .expect("window open");
    cx.run_until_parked();
    let _ = frame(&mut cx, window);
    assert!(
        try_bounds(window, CLOSING).is_none(),
        "a closed tab shrinks"
    );
    assert_eq!(tab(window, 1).origin, second.origin, "the next tab slides");
}

/// Two windows: a tab opened in the one in front grows in there, and the
/// other window's tabs do not move; a tab opened in the window behind is
/// whole in its first frame (motion only where it is seen).
fn motion_only_in_the_window_in_front() {
    let mut cx = app("tab-two", false);
    let b = with_tabs(&mut cx, 2);
    let a = with_tabs(&mut cx, 2);
    activate(&mut cx, a);
    assert!(
        !cx.update_window(b.into(), |_, w, _| w.is_window_active())
            .expect("open"),
        "setup: window B is behind"
    );
    let _ = frame(&mut cx, b);
    let b_tabs: Vec<_> = (0..2).map(|ix| tab(b, ix)).collect();
    let b_image = frame(&mut cx, b);
    let scale = scale_factor(&mut cx, b);

    dispatch(&mut cx, a, kimbo_next::NewTab);
    let _ = frame(&mut cx, a);
    assert!(
        width(tab(a, 2)) <= 1.0,
        "A's new tab does not start from nothing"
    );
    let _ = after(&mut cx, a, SLIDE / 2);
    let mid = width(tab(a, 2));
    assert!(mid > 10.0 && mid < WIDTH - 10.0, "A's new tab: {mid}");
    let b_now = frame(&mut cx, b);
    for (ix, was) in b_tabs.iter().enumerate() {
        assert_eq!(tab(b, ix), *was, "B's tab {ix} moved");
        assert_eq!(
            differing(
                &pixels_of(&b_image, scale, *was),
                &pixels_of(&b_now, scale, *was)
            ),
            0,
            "B's tab {ix} changed"
        );
    }

    dispatch(&mut cx, b, kimbo_next::NewTab);
    let _ = frame(&mut cx, b);
    assert_eq!(width(tab(b, 2)), WIDTH, "B (behind) grew its tab in");
}

/// `colour` at `factor` of its own alpha.
fn thinned(colour: Color, factor: f32) -> Color {
    Color {
        a: (f32::from(colour.a) * factor).round() as u8,
        ..colour
    }
}

/// The glass tab bar in two windows (the look is shared): off, the title
/// bar and tab row are the opaque `chrome` and the bottom line is `line`;
/// on, the bar is `chrome` at `GLASS_TINT` (so the headless renderer's
/// black clear, where the window's material would be, shows through),
/// the line between the rows is gone, the bottom line is `line-strong`,
/// and the tab in front is its `hover` fill at `GLASS_FILL` over the
/// glass. Kimbo Dark and Light; the terminal below stays as it was.
fn glass_tab_bar_lets_the_material_through() {
    use kimbo_next::chrome::{GLASS_FILL, GLASS_TINT};
    let mut cx = app("glass", true);
    // A store, so each `settings::update` sees the last one's value.
    let home = support::test_home("glass-prefs");
    std::fs::create_dir_all(&home).expect("temp HOME");
    cx.update(|cx| {
        kimbo_next::settings::store::install(
            cx,
            Some(kimbo_next::data::DataPaths::from_home(&home)),
        )
    });
    let a = with_tabs(&mut cx, 2);
    let b = with_tabs(&mut cx, 1);
    let scale = scale_factor(&mut cx, a);
    let at = |x: f32, y: f32| gpui::point(px(x), px(y));
    for slug in ["kimbo-dark", "kimbo-light"] {
        cx.update(|cx| {
            kimbo_next::look::set_theme(cx, kimbo_config::look::builtin(slug).expect("built in"))
        });
        let t = tokens(&mut cx);
        let mut shots = Vec::new();
        for glass in [false, true] {
            cx.update(|cx| kimbo_next::settings::update(cx, |s| s.prefs.glass_tab_bar = glass));
            let chrome = if glass {
                thinned(t.chrome, GLASS_TINT)
            } else {
                t.chrome
            };
            let bar = composite(chrome, CLEAR);
            let edge = composite(if glass { t.line_strong } else { t.line }, bar);
            let divider = if glass { bar } else { composite(t.line, bar) };
            let what = |part: &str| format!("{slug}, glass {glass}: {part}");
            for window in [a, b] {
                let image = frame(&mut cx, window);
                let check = |x: f32, y: f32, want: [u8; 4], part: &str| {
                    support::assert_within(
                        support::pixel(&image, scale, at(x, y)),
                        want,
                        2,
                        &what(part),
                    )
                };
                check(300.0, 10.0, bar, "title bar");
                check(800.0, TAB_ROW_TOP + 4.0, bar, "tab row");
                check(
                    800.0,
                    TITLE_BAR_LINE_Y + 0.5,
                    divider,
                    "line between the rows",
                );
                check(800.0, TAB_ROW_LINE_Y + 0.5, edge, "bottom line");
                check(
                    800.0,
                    TAB_ROW_LINE_Y + 40.0,
                    composite(t.bg, CLEAR),
                    "terminal",
                );
                if window == a {
                    // Tab 2 is in front in `a`.
                    let pill = tab(a, 1);
                    let fill = if glass {
                        thinned(t.hover, GLASS_FILL)
                    } else {
                        t.hover
                    };
                    let x = left(pill) + width(pill) / 2.0;
                    check(x, fill_y(), composite(fill, bar), "tab in front");
                    shots.push(image);
                }
            }
        }
        if std::env::var_os("KIMBO_SHOTS").is_some() {
            save_glass(&mut cx, a, slug, &shots);
        }
    }
    cx.update(|cx| kimbo_next::settings::update(cx, |s| s.prefs.glass_tab_bar = false));
}

/// A stand-in for the window's material in the review pictures: the
/// headless renderer draws gpui's content only (no AppKit vibrancy), so a
/// soft wallpaper gradient under a dark or light frost takes its place.
/// An approximation for a review, not what AppKit draws.
fn backdrop(x: u32, y: u32, w: u32, h: u32, dark: bool) -> [f32; 3] {
    let u = x as f32 / w as f32;
    let v = y as f32 / h as f32;
    let stops = [
        [64.0, 120.0, 220.0],
        [170.0, 90.0, 200.0],
        [240.0, 150.0, 90.0],
    ];
    let s = (u * 0.8 + v * 0.2) * 2.0;
    let i = (s.floor() as usize).min(1);
    let f = (s - i as f32).clamp(0.0, 1.0);
    let wall: Vec<f32> = (0..3)
        .map(|c| stops[i][c] + (stops[i + 1][c] - stops[i][c]) * f)
        .collect();
    let (frost, amount) = if dark { (30.0, 0.7) } else { (245.0, 0.6) };
    [0, 1, 2].map(|c| wall[c] + (frost - wall[c]) * amount)
}

/// Saves `<KIMBO_SHOTS>/glass-<slug>-off.png` and `-on.png`: the top of
/// window `win` (title bar, tab row, a strip of terminal). `shots` are the
/// glass off and on frames. The "on" picture puts the [`backdrop`] where
/// the material would be: two more frames with `chrome` white and black
/// tell, per pixel, how much of the bar's tint shows (`w`); the tint is
/// `GLASS_TINT` of the bar's cover, so the backdrop shows through
/// `w * (1 - GLASS_TINT) / GLASS_TINT` of each pixel.
fn save_glass(
    cx: &mut HeadlessAppContext,
    win: WindowHandle<KimboWindow>,
    slug: &str,
    shots: &[RgbaImage],
) {
    use kimbo_next::chrome::GLASS_TINT;
    let dir = std::path::PathBuf::from(std::env::var_os("KIMBO_SHOTS").expect("KIMBO_SHOTS"));
    std::fs::create_dir_all(&dir).expect("shot dir");
    let scale = scale_factor(cx, win);
    let h = ((TAB_ROW_LINE_Y + 60.0) * scale) as u32;
    let crop =
        |image: &RgbaImage| image::imageops::crop_imm(image, 0, 0, image.width(), h).to_image();
    crop(&shots[0])
        .save(dir.join(format!("glass-{slug}-off.png")))
        .expect("shot saved");
    let original = cx.update(|cx| kimbo_next::look::current(cx).clone());
    let with_chrome = |cx: &mut HeadlessAppContext, v: u8| {
        let mut look = original.clone();
        look.theme.tokens.chrome = Color {
            a: original.theme.tokens.chrome.a,
            ..Color::opaque(v, v, v)
        };
        cx.update(|cx| kimbo_next::look::install(cx, look));
        crop(&frame(cx, win))
    };
    let white = with_chrome(cx, 255);
    let black = with_chrome(cx, 0);
    cx.update(|cx| kimbo_next::look::install(cx, original.clone()));
    let on = crop(&shots[1]);
    let dark = original.theme.base == kimbo_config::look::Base::Dark;
    let (w, _) = on.dimensions();
    let mut out = on.clone();
    for (x, y, p) in out.enumerate_pixels_mut() {
        let cover = (0..3)
            .map(|c| f32::from(white.get_pixel(x, y).0[c]) - f32::from(black.get_pixel(x, y).0[c]))
            .fold(0.0f32, f32::max)
            / 255.0;
        let through = cover * (1.0 - GLASS_TINT) / GLASS_TINT;
        let under = backdrop(x, y, w, h, dark);
        for c in 0..3 {
            p.0[c] = (f32::from(p.0[c]) + through * under[c])
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    out.save(dir.join(format!("glass-{slug}-on.png")))
        .expect("shot saved");
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 10] = [
        (
            "glass_tab_bar_lets_the_material_through",
            glass_tab_bar_lets_the_material_through,
        ),
        ("fitted_tabs_hug_their_titles", fitted_tabs_hug_their_titles),
        ("four_tabs_share_the_row", four_tabs_share_the_row),
        (
            "a_title_change_moves_no_other_tab",
            a_title_change_moves_no_other_tab,
        ),
        ("hover_moves_no_tab", hover_moves_no_tab),
        (
            "switching_tabs_and_a_dot_move_no_tab",
            switching_tabs_and_a_dot_move_no_tab,
        ),
        ("a_new_tab_grows_in", a_new_tab_grows_in),
        ("close_one_of_three", close_one_of_three),
        ("reduced_motion_is_instant", reduced_motion_is_instant),
        (
            "motion_only_in_the_window_in_front",
            motion_only_in_the_window_in_front,
        ),
    ];
    let names: Vec<&str> = tests.iter().map(|(name, _)| *name).collect();
    let selected = selection.select(&names);
    let mut failed = false;
    for (name, test) in tests {
        if !selected.contains(&name) {
            continue;
        }
        match panic::catch_unwind(AssertUnwindSafe(test)) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed = true;
            }
        }
    }
    support::remove_test_homes();
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
