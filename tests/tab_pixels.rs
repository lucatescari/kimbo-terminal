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
//! `<KIMBO_SHOTS>/tab-row-<KIMBO_SHOT_TAG>.png` for a review.
//!
//! `harness = false`, same runner as `tests/look_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, Bounds, HeadlessAppContext, Pixels, Size, WindowHandle};
use image::RgbaImage;
use kimbo::chrome::tab_motion::content_opacity;
use kimbo::chrome::tab_row::{
    tab_close_selector, tab_dot_selector, tab_label_selector, tab_selector,
};
use kimbo::look::metrics::{
    BOARD_HEIGHT, BOARD_WIDTH, LINE, TAB_HEIGHT, TAB_ROW_HEIGHT, TAB_ROW_PAD_X, TAB_ROW_TOP,
};
use kimbo::look::widgets::probe;
use kimbo::{KimboWindow, TerminalLaunch};
use kimbo_config::look::Tokens;

use support::{activate, capture, composite, headless, open, scale_factor};

const CLEAR: [u8; 4] = [0, 0, 0, 255];
const BOARD: Size<Pixels> = Size {
    width: px(BOARD_WIDTH),
    height: px(BOARD_HEIGHT),
};
/// Each pane prints every line it reads (an OSC title, a bell).
const SCRIPT: &str = "stty -echo; while IFS= read -r l; do printf \"$l\"; done";
/// A tab's slide (`chrome::tab_motion::TAB_SLIDE`, 150 ms).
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
    // A short launch folder of its own, so the tabs' names (and the
    // rename field's text) never depend on where the tests run from.
    let work = home.join("work");
    std::fs::create_dir_all(&work).expect("launch folder");
    let mut launch = TerminalLaunch::isolated_sh(home);
    launch.pane.cwd = Some(work);
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), SCRIPT.into()]);
    cx.update(|cx| {
        cx.set_global(launch);
        cx.set_reduce_motion(reduce);
        cx.set_global(kimbo::tab_drag::ReduceMotion(reduce));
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
        dispatch(cx, window, kimbo::NewTab);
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
    cx.update(|cx| kimbo::look::current(cx).theme.tokens.clone())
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
    faded_fill(t, 1.0)
}

/// That fill drawn at `opacity`: a tab's fill fades with its content
/// while it grows in or shrinks out (`tab_motion::content_opacity`).
fn faded_fill(t: &Tokens, opacity: f32) -> [u8; 4] {
    let mut hover = t.hover;
    hover.a = (f32::from(hover.a) * opacity.clamp(0.0, 1.0)).round() as u8;
    composite(hover, row_fill(t))
}

/// The row under the tabs.
fn row_fill(t: &Tokens) -> [u8; 4] {
    composite(t.chrome, CLEAR)
}

/// `a` and `b` are told apart by [`fill_run`] (more than 2 levels apart).
fn distinct(a: [u8; 4], b: [u8; 4]) -> bool {
    (0..3).any(|i| a[i].abs_diff(b[i]) > 2)
}

/// How wide the fill of the tab in front, `w` wide, runs along
/// [`fill_y`] when it is drawn whole: the pill's round ends (radius half
/// its height) cut into that line, and its ring ([`LINE`] wide, inside the
/// edge) cuts a little further. Less one device pixel of antialiasing at
/// each end.
fn whole_ringed_run(w: f32, scale: f32) -> f32 {
    let r = TAB_HEIGHT / 2.0;
    let pill_top = TAB_ROW_TOP + (TAB_ROW_HEIGHT - TAB_HEIGHT) / 2.0;
    let from_centre = r - (fill_y() - pill_top);
    let inside_ring = r - LINE;
    let cut = r - (inside_ring * inside_ring - from_centre * from_centre).sqrt();
    w - 2.0 * cut - 2.0 / scale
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
    dispatch(&mut cx, window, kimbo::SelectTab1);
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
        kimbo::settings::store::install(cx, Some(kimbo::data::DataPaths::for_home(&home)))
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

    cx.update(|cx| kimbo::settings::update(cx, |s| s.prefs.tabs_fit_titles = true));
    let image = settle(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    save_row(&image, scale, "tab-row-fitted");
    let shaped = |cx: &mut HeadlessAppContext, text: &str| {
        cx.update_window(window.into(), |_, window, _| {
            f32::from(kimbo::look::text::shaped_width(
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

    cx.update(|cx| kimbo::settings::update(cx, |s| s.prefs.tabs_fit_titles = false));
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
    dispatch(&mut cx, window, kimbo::SelectTab1);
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
    dispatch(&mut cx, window, kimbo::SelectTab1);
    let _ = settle(&mut cx, window);
    assert_eq!(boxes(window), start, "tab 1 in front moved a tab");
    dispatch(&mut cx, window, kimbo::SelectTab2);
    let _ = settle(&mut cx, window);
    assert_eq!(boxes(window), start, "tab 2 in front moved a tab");

    write(&mut cx, window, 2, b"\\007\n");
    wait(&mut cx, "the bell's badge on tab 3", |cx| {
        cx.update(|cx| {
            window.read(cx).expect("open").tabs().badge(2) == Some(kimbo::tabs::Badge::Bell)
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

    dispatch(&mut cx, window, kimbo::NewTab);
    let first = frame(&mut cx, window);
    let w0 = width(tab(window, 2));
    let run0 = fill_run(&first, scale, start, end, pill_fill(&t));
    let half = after(&mut cx, window, SLIDE / 2);
    let w1 = width(tab(window, 2));
    // Its fill fades in with its content once it is part open.
    let shown1 = content_opacity(w1 / WIDTH, 1.0);
    let fill1 = faded_fill(&t, shown1);
    assert!(
        distinct(fill1, row_fill(&t)),
        "half way its fill {fill1:?} at {shown1} is the row's"
    );
    let run1 = fill_run(&half, scale, start, end, fill1);
    let done = after(&mut cx, window, SLIDE);
    let w2 = width(tab(window, 2));
    let run2 = fill_run(&done, scale, start, end, pill_fill(&t));
    println!("new tab width {w0} / {w1} / {w2}, fill {run0} / {run1} (at {shown1}) / {run2}");
    assert!(
        w0 <= 1.0 && run0 <= 1.0,
        "it does not start from nothing: {w0}, {run0}"
    );
    assert!(
        w1 > 10.0 && w1 < WIDTH - 10.0 && run1 > 5.0 && run1 < WIDTH - 10.0,
        "half way it is not part grown: {w1}, {run1}"
    );
    assert!(
        shown1 > 0.0 && shown1 < 1.0,
        "half way its fill is not fading in: {shown1}"
    );
    assert_eq!(w2, WIDTH, "it ends {w2} wide");
    assert!(
        run2 >= whole_ringed_run(WIDTH, scale),
        "its fill ends {run2} wide"
    );
    assert_eq!(tab(window, 1), second, "the tab before it moved");
}

/// The middle one of three tabs (in front) closes: it shrinks out where it
/// was, its fading fill drawn part wide a quarter of a slide later, and
/// the tab after it slides over from its place to the closed one's.
fn close_one_of_three() {
    let mut cx = app("tab-close", false);
    let window = with_tabs(&mut cx, 3);
    dispatch(&mut cx, window, kimbo::SelectTab2);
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
        ) >= whole_ringed_run(WIDTH, scale),
        "the closed tab's fill is not drawn whole"
    );
    // Its fill fades out with its content as it shrinks, gone by about
    // 60 % of the slide (`tab_motion::content_opacity`): a quarter of the
    // way it still shows, part wide.
    let quarter = after(&mut cx, window, SLIDE / 4);
    let ghost = bounds(window, CLOSING);
    let shown = content_opacity(width(ghost) / WIDTH, 0.0);
    let fill = faded_fill(&t, shown);
    assert!(
        distinct(fill, row_fill(&t)),
        "a quarter of the way its fill {fill:?} at {shown} is the row's"
    );
    // Its own box only: the tab sliding in after it may be fading in.
    let run = fill_run(
        &quarter,
        scale,
        left(ghost),
        left(ghost) + width(ghost),
        fill,
    );
    println!("closing width {}, fill {run} (at {shown})", width(ghost));
    assert!(
        run > 5.0 && run < WIDTH - 10.0,
        "a quarter of the way its fill runs {run}"
    );
    let _ = after(&mut cx, window, SLIDE / 4);
    let ghost1 = width(bounds(window, CLOSING));
    let slid = left(tab(window, 1));
    println!("closing width {ghost1}, next tab at {slid}");
    assert!(
        ghost1 > 10.0 && ghost1 < WIDTH - 10.0,
        "half way it is not part shrunk: {ghost1}"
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

    dispatch(&mut cx, window, kimbo::NewTab);
    let first = frame(&mut cx, window);
    let new = tab(window, 2);
    assert_eq!(width(new), WIDTH, "the new tab is {new:?}");
    let start = left(new);
    assert!(
        fill_run(&first, scale, start, start + WIDTH, pill_fill(&t))
            >= whole_ringed_run(WIDTH, scale),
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

    dispatch(&mut cx, a, kimbo::NewTab);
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

    dispatch(&mut cx, b, kimbo::NewTab);
    let _ = frame(&mut cx, b);
    assert_eq!(width(tab(b, 2)), WIDTH, "B (behind) grew its tab in");
}

/// Renaming edits the name where it sits: no second box inside the pill
/// (the field drew a `raised` box with a 1 px `fg` ring that hugged the
/// text), the close button makes room, and the tab's outline turns
/// `fg-2`, brighter than its resting `border`.
fn renaming_edits_the_name_in_place() {
    let mut cx = app("tab-rename", true);
    let window = with_tabs(&mut cx, 2);
    let t = tokens(&mut cx);
    let scale = scale_factor(&mut cx, window);
    let rest = frame(&mut cx, window);
    let pill = tab(window, 1);
    let close = bounds(window, &tab_close_selector(1));
    let label_box = bounds(window, &tab_label_selector(1));
    let edge = |image: &RgbaImage| {
        let x = ((left(pill) + width(pill) / 2.0) * scale) as u32;
        let y = (f32::from(pill.origin.y) * scale).ceil() as u32;
        image.get_pixel(x, y).0
    };
    let resting_edge = edge(&rest);

    cx.update_window(window.into(), |_, w, cx| {
        let root = w.root::<KimboWindow>().flatten().expect("root");
        root.update(cx, |this, cx| this.start_rename(1, w, cx));
    })
    .expect("window open");
    cx.run_until_parked();
    let image = frame(&mut cx, window);
    save_row(&image, scale, "tab-rename");
    let field = bounds(window, "tab-rename");
    let fill = pill_fill(&t);

    // The field takes the label's whole room, and its last 16 px, past
    // the text, are the pill's own fill across the text's height: no box edge, no ring.
    assert!(
        (left(field) - left(label_box)).abs() <= 0.5 && width(field) >= width(label_box) - 0.5,
        "the field takes the label's place: {field:?}, the label was {label_box:?}"
    );
    let mid = f32::from(pill.origin.y) + TAB_HEIGHT / 2.0;
    let right = left(field) + width(field);
    let x0 = ((right - 16.0) * scale).ceil() as u32;
    let x1 = (right * scale).floor() as u32;
    let y0 = ((mid - 8.0) * scale) as u32;
    let y1 = ((mid + 8.0) * scale) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y).0;
            assert!(
                (0..3).all(|i| p[i].abs_diff(fill[i]) <= 2),
                "no box around the name: pixel ({x}, {y}) is {p:?}, the pill is {fill:?}"
            );
        }
    }
    assert!(
        try_bounds(window, &tab_close_selector(1)).is_none(),
        "the close button hides while renaming"
    );
    for p in pixels_of(&image, scale, close) {
        assert!(
            (0..3).all(|i| p[i].abs_diff(fill[i]) <= 2),
            "nothing drawn where the close button was: {p:?}"
        );
    }
    let lit = edge(&image);
    let luma = |p: [u8; 4]| p[0] as u32 + p[1] as u32 + p[2] as u32;
    assert!(
        luma(lit) > luma(resting_edge) + 30,
        "the outline brightens while renaming: {lit:?} at rest {resting_edge:?}"
    );
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 10] = [
        (
            "renaming_edits_the_name_in_place",
            renaming_edits_the_name_in_place,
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
