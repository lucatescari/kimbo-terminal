//! Pixel tests on the real Metal renderer: inline images, the
//! scrollbar and the mascot's motion.
//!
//! Every pane runs `/bin/sh` with an empty `ENV` and a temporary `HOME`;
//! it hides the cursor, turns echo off and prints each line the test
//! writes as a `printf` format, so an OSC 1337 image goes to the engine
//! as sent. Nothing is stubbed: the frame is drawn by gpui's
//! `MetalHeadlessRenderer` and read back (see `support`).
//!
//! `harness = false` as `tests/term_pixels.rs`. Pass a substring to run
//! only matching tests: `cargo test --test parity6_pixels -- quadrant`.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{point, px, size, Bounds, Entity, HeadlessAppContext, Pixels, WindowHandle};
use kimbo::{KimboWindow, TerminalLaunch, TerminalView};

use support::{activate, assert_within, capture, headless, open, pixel, scale_factor};

/// gpui samples images with a linear filter, so a 2 px image drawn 17 px
/// wide is exact only at its texel centres. A quadrant centre lands within
/// a fraction of a device pixel of one (the image's bounds snap to device
/// pixels), which blends in a few levels of the neighbour: 8 levels (3 %)
/// allows that and still tells the four colours apart.
const FILTER_LEVELS: u8 = 8;

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// No cursor (it would cover cell (0, 0)), no echo, then each line as a
/// format.
const SCRIPT: &str =
    "stty -echo; printf '\\033[?25l'; while IFS= read -r l; do printf \"$l\"; done";

const QUADRANTS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];

/// A 2 x 2 PNG: red, green on top; blue, white below.
fn quadrant_png() -> Vec<u8> {
    let mut img = image::RgbaImage::new(2, 2);
    for (i, [r, g, b]) in QUADRANTS.iter().enumerate() {
        img.put_pixel(i as u32 % 2, i as u32 / 2, image::Rgba([*r, *g, *b, 255]));
    }
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("png encoded");
    out.into_inner()
}

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// The `printf` format of the quadrant image at the cursor, 2 x 1 cells,
/// stretched to them.
fn image_line() -> String {
    format!(
        "\\033]1337;File=inline=1;width=2;height=1;preserveAspectRatio=0:{}\\007\n",
        b64(&quadrant_png())
    )
}

fn launch(cx: &mut HeadlessAppContext, tag: &str, fixed: Option<(u16, u16)>) {
    let mut launch = TerminalLaunch::isolated_sh(support::test_home(tag));
    if let Some((cols, rows)) = fixed {
        launch.pane.cols = cols;
        launch.pane.rows = rows;
        launch.fit_to_window = false;
    }
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), SCRIPT.into()]);
    cx.update(|cx| cx.set_global(launch));
}

fn active_view(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
) -> Entity<TerminalView> {
    cx.update(|cx| {
        window
            .read(cx)
            .expect("window open")
            .terminal()
            .cloned()
            .expect("the window has a terminal")
    })
}

/// Draws frames until `pred` holds for `view`.
fn wait_for(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&TerminalView) -> bool,
) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        cx.run_until_parked();
        let _ = capture(cx, window);
        if cx.update(|cx| pred(view.read(cx))) {
            return;
        }
        let shown = cx.update(|cx| view.read(cx).visible_text());
        assert!(
            Instant::now() < deadline,
            "never saw {what}; shown: {shown:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn ready(view: &TerminalView) -> bool {
    !view.pane().engine().cursor().visible
}

fn send(cx: &mut HeadlessAppContext, view: &Entity<TerminalView>, line: &str) {
    let sent = cx.update(|cx| view.update(cx, |v, cx| v.send_input(line.as_bytes(), cx)));
    assert!(sent, "the pane took the input");
}

/// The centres of the four quadrants of `bounds`: top left, top right,
/// bottom left, bottom right.
fn quadrant_centres(bounds: Bounds<Pixels>) -> [gpui::Point<Pixels>; 4] {
    let (w, h) = (bounds.size.width, bounds.size.height);
    let at = |fx: f32, fy: f32| point(bounds.origin.x + w * fx, bounds.origin.y + h * fy);
    [
        at(0.25, 0.25),
        at(0.75, 0.25),
        at(0.25, 0.75),
        at(0.75, 0.75),
    ]
}

/// Of the device pixels around `at` (3 x 3), the one closest to
/// `expected`: the pixel nearest the texel centre, whichever way the bounds
/// snapped.
fn nearest_pixel(
    image: &image::RgbaImage,
    scale: f32,
    at: gpui::Point<Pixels>,
    expected: [u8; 4],
) -> [u8; 4] {
    let (cx, cy) = (
        (f32::from(at.x) * scale) as i64,
        (f32::from(at.y) * scale) as i64,
    );
    let distance = |p: [u8; 4]| -> u32 {
        p.iter()
            .zip(expected)
            .map(|(a, b)| u32::from(a.abs_diff(b)))
            .max()
            .unwrap_or(0)
    };
    let mut best = image.get_pixel(cx as u32, cy as u32).0;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let p = image.get_pixel((cx + dx) as u32, (cy + dy) as u32).0;
            if distance(p) < distance(best) {
                best = p;
            }
        }
    }
    best
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// A 2 x 2 red/green/blue/white PNG at cell (0, 0), 2 x 1 cells: it covers
/// exactly those cells and each quadrant reads back as its colour.
fn image_pixels_land_on_their_cells() {
    let mut cx = headless();
    launch(&mut cx, "image-quadrants", Some((20, 5)));
    let window = open(&mut cx);
    activate(&mut cx, window);
    let view = active_view(&mut cx, window);
    wait_for(&mut cx, window, &view, "the pane ready", ready);
    send(&mut cx, &view, &image_line());
    wait_for(&mut cx, window, &view, "the image drawn", |v| {
        v.drawn_images().len() == 1
    });
    let image = capture(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let (drawn, c00, cell) = cx.update(|cx| {
        let v = view.read(cx);
        (
            v.drawn_images()[0],
            v.cell_bounds(0, 0).expect("a frame"),
            v.cell_size(),
        )
    });
    assert_eq!(
        drawn,
        Bounds::new(c00.origin, size(cell.width * 2.0, cell.height)),
        "the image covers cells (0, 0) and (1, 0)"
    );
    let names = [
        "top left red",
        "top right green",
        "bottom left blue",
        "bottom right white",
    ];
    for ((at, [r, g, b]), name) in quadrant_centres(drawn).iter().zip(QUADRANTS).zip(names) {
        let colour = [r, g, b, 255];
        assert_within(
            nearest_pixel(&image, scale, *at, colour),
            colour,
            FILTER_LEVELS,
            name,
        );
    }
}

/// Two panes in one window share its atlas: an image in the focused pane
/// leaves the other pane's pixels exactly as they were, and only the
/// focused pane keeps it.
fn image_in_one_pane_leaves_the_other_alone() {
    let mut cx = headless();
    launch(&mut cx, "image-two-panes", None);
    let window = open(&mut cx);
    activate(&mut cx, window);
    support::resize(&mut cx, window, size(px(1280.0), px(800.0)));
    let left = active_view(&mut cx, window);
    wait_for(&mut cx, window, &left, "the left pane ready", ready);
    send(&mut cx, &left, "left pane text\\n\n");
    wait_for(&mut cx, window, &left, "the left text", |v| {
        v.visible_text()
            .first()
            .is_some_and(|r| r == "left pane text")
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_action(Box::new(kimbo::SplitRight), cx)
    })
    .expect("window open");
    cx.run_until_parked();
    let right = active_view(&mut cx, window);
    assert_ne!(
        right.entity_id(),
        left.entity_id(),
        "the split focused a new pane"
    );
    wait_for(&mut cx, window, &right, "the right pane ready", ready);

    let scale = scale_factor(&mut cx, window);
    // The left pane's grid area as drawn (its engine may not have taken
    // the split's size yet: the resize is debounced).
    let left_area = cx.update(|cx| {
        let v = left.read(cx);
        let first = v.cell_bounds(0, 0).expect("a frame");
        Bounds::new(first.origin, v.grid_area().expect("a frame"))
    });
    let crop = |image: &image::RgbaImage| -> Vec<[u8; 4]> {
        let x0 = (f32::from(left_area.origin.x) * scale) as u32;
        let y0 = (f32::from(left_area.origin.y) * scale) as u32;
        let x1 = (f32::from(left_area.bottom_right().x) * scale) as u32;
        let y1 = (f32::from(left_area.bottom_right().y) * scale) as u32;
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| image.get_pixel(x, y).0))
            .collect()
    };
    let before = crop(&capture(&mut cx, window));

    send(&mut cx, &right, &image_line());
    wait_for(&mut cx, window, &right, "the image drawn", |v| {
        v.drawn_images().len() == 1
    });
    let after_image = capture(&mut cx, window);
    let drawn = cx.update(|cx| right.read(cx).drawn_images()[0]);
    assert!(
        drawn.origin.x > left_area.bottom_right().x,
        "in the right pane"
    );
    assert_within(
        pixel(&after_image, scale, quadrant_centres(drawn)[0]),
        [255, 0, 0, 255],
        FILTER_LEVELS,
        "the right pane's image",
    );
    assert!(
        crop(&after_image) == before,
        "the left pane is unchanged by the right pane's image"
    );
    assert!(
        cx.update(|cx| left.read(cx).images()).is_empty(),
        "the left pane keeps no image"
    );
    // Drawn again, after a reshape of the left pane's rows with the image in
    // the atlas, the left pane is still the same.
    cx.update(|cx| left.update(cx, |v, _| v.clear_row_cache()));
    assert!(
        crop(&capture(&mut cx, window)) == before,
        "the left pane is unchanged after reshaping its rows"
    );
}

/// History to scroll into, then as [`SCRIPT`].
const SEQ_SCRIPT: &str =
    "stty -echo; printf '\\033[?25l'; seq 1 300; while IFS= read -r l; do printf \"$l\"; done";

fn rgba(p: [u8; 4]) -> gpui::Rgba {
    gpui::Rgba {
        r: f32::from(p[0]) / 255.0,
        g: f32::from(p[1]) / 255.0,
        b: f32::from(p[2]) / 255.0,
        a: f32::from(p[3]) / 255.0,
    }
}

/// In a window split in two, `scroll_lines` in the focused pane
/// shows its thumb: once faded in, the thumb's centre is `fg` at 24 % over
/// the pane's ground, and the pixel 1 px right of the thumb (in the 2 px
/// inset, under the focused pane's outline) is what that column is above
/// the thumb. The other pane's scrollbar strip stays ground.
fn thumb_pixels() {
    use kimbo::look::{Look, TokenKey};
    let mut cx = headless();
    let mut launch = TerminalLaunch::isolated_sh(support::test_home("thumb"));
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), SEQ_SCRIPT.into()]);
    // No mascot: its greeting and its reaction to the split (a bubble with
    // a shadow) fall on the right pane's scrollbar inset in the
    // bottom-right corner, depending on timing. The scrollbar is under test.
    cx.update(|cx| {
        cx.set_global(launch);
        kimbo::mascot::view::take_app_start(cx);
    });
    let window = open(&mut cx);
    cx.update(|cx| {
        let mut look = kimbo::look::current(cx).clone();
        look.mascot.enabled = false;
        kimbo::look::install(cx, look);
    });
    activate(&mut cx, window);
    support::resize(&mut cx, window, size(px(1280.0), px(800.0)));
    let has_300 = |v: &TerminalView| v.visible_text().iter().any(|r| r == "300");
    let left = active_view(&mut cx, window);
    wait_for(&mut cx, window, &left, "seq in the left pane", has_300);
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_action(Box::new(kimbo::SplitRight), cx)
    })
    .expect("window open");
    cx.run_until_parked();
    let right = active_view(&mut cx, window);
    assert_ne!(right.entity_id(), left.entity_id(), "a new pane");
    wait_for(&mut cx, window, &right, "seq in the right pane", has_300);

    cx.update(|cx| {
        right.update(cx, |v, cx| {
            v.scroll_lines(10);
            cx.notify();
        })
    });
    let _ = capture(&mut cx, window);
    cx.advance_clock(Duration::from_millis(200));
    let image = capture(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let bar = cx
        .update(|cx| right.read(cx).drawn_scrollbar())
        .expect("the thumb is drawn");
    assert!(
        cx.update(|cx| left.read(cx).drawn_scrollbar()).is_none(),
        "no thumb in the other pane"
    );

    // The ground: the thumb's column, above the thumb.
    let x = bar.thumb.center().x;
    let ground = pixel(&image, scale, point(x, bar.track.top() + px(4.0)));
    assert!(
        bar.track.top() + px(4.0) < bar.thumb.top(),
        "above the thumb"
    );
    let mut fg = Look::builtin_default().rgba(TokenKey::Fg);
    fg.a *= kimbo::chrome::scrollbar::THUMB_ALPHA;
    let expected = support::to_u8(support::over(fg, rgba(ground)));
    assert_within(
        pixel(&image, scale, bar.thumb.center()),
        expected,
        2,
        "the thumb's centre: fg at 24 % over the ground",
    );
    assert_ne!(expected, ground, "the thumb shows against the ground");
    // The inset is the pane's edge, where the focused pane draws its
    // outline over the ground: `PANE_RING_ALPHA` of the accent, its outer
    // line, in the last column. Beside the thumb it is exactly what it is
    // above the thumb: the thumb does not reach into it.
    let inset = bar.thumb.right() + px(1.0);
    let inset_above = pixel(&image, scale, point(inset, bar.track.top() + px(4.0)));
    let mut outline = Look::builtin_default().rgba(TokenKey::Accent);
    outline.a *= kimbo::look::metrics::PANE_RING_ALPHA;
    assert_within(
        inset_above,
        support::to_u8(support::over(outline, rgba(ground))),
        1,
        "the inset above the thumb: the focused pane's outline over the ground",
    );
    assert_within(
        pixel(&image, scale, point(inset, bar.thumb.center().y)),
        inset_above,
        0,
        "1 px right of the thumb, in the inset",
    );

    // The other pane: every pixel of its thumb's column is its ground.
    let (left_right, top, bottom) = cx.update(|cx| {
        let v = left.read(cx);
        let origin = v.cell_bounds(0, 0).expect("a frame").origin;
        let area = v.grid_area().expect("a frame");
        (
            origin.x + area.width + px(kimbo::look::metrics::TERMINAL_PAD_X),
            origin.y,
            origin.y + area.height,
        )
    });
    let column = left_right - px(5.0);
    let left_ground = pixel(&image, scale, point(column, top + px(4.0)));
    let mut y = top + px(4.0);
    while y < bottom - px(4.0) {
        assert_within(
            pixel(&image, scale, point(column, y)),
            left_ground,
            0,
            "the other pane's scrollbar strip",
        );
        y += px(2.0);
    }
}

/// The badge's resting box with room for its motion and shadow around it
/// (the bounce rises 12 px), in device pixels of `image`.
fn badge_patch(image: &image::RgbaImage, scale: f32, window: gpui::Size<Pixels>) -> Vec<[u8; 4]> {
    use kimbo::look::metrics::{BADGE_HEIGHT, BADGE_WIDTH};
    let origin =
        kimbo::chrome::mascot::badge_origin(kimbo_config::look::Corner::BottomRight, window);
    let room = kimbo::mascot::sprite::ROOM;
    let (x0, y0) = (
        ((f32::from(origin.x) - room) * scale) as u32,
        ((f32::from(origin.y) - room) * scale) as u32,
    );
    let (w, h) = (
        ((BADGE_WIDTH + 2.0 * room) * scale) as u32,
        ((BADGE_HEIGHT + 2.0 * room) * scale) as u32,
    );
    // Clipped to the window: the room reaches past its right edge.
    let (x1, y1) = ((x0 + w).min(image.width()), (y0 + h).min(image.height()));
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            out.push(image.get_pixel(x, y).0);
        }
    }
    out
}

/// The badge's pixels in frames drawn over 200 ms of the app's clock
/// (five, 50 ms apart), with the mood held at Happy.
fn happy_badge_frames(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
) -> Vec<Vec<[u8; 4]>> {
    let mascot = cx.update(|cx| window.read(cx).expect("window open").mascot().clone());
    cx.update(|cx| mascot.update(cx, |m, cx| m.force_mood(kimbo::mascot::Mood::Happy, cx)));
    let scale = scale_factor(cx, window);
    let size = cx
        .update_window(window.into(), |_, w, _| w.viewport_size())
        .expect("window open");
    let mut frames = Vec::new();
    for i in 0..5 {
        if i > 0 {
            cx.advance_clock(Duration::from_millis(50));
        }
        let image = capture(cx, window);
        frames.push(badge_patch(&image, scale, size));
    }
    let shown = cx.update(|cx| {
        let m = mascot.read(cx);
        (m.mood_shown(), m.shown_image())
    });
    assert_eq!(
        shown,
        (
            Some(kimbo::mascot::Mood::Happy),
            Some(kimbo::mascot::Picture::Happy)
        ),
        "the badge showed Happy's picture throughout"
    );
    frames
}

/// Reduce motion on, mood Happy: the badge's pixels stay the same over
/// 200 ms. Off: they change (the bounce). A sample of five frames, since
/// any loop draws the same pose twice at some pair of moments.
fn reduced_motion_freezes_the_mascot() {
    let mut cx = headless();
    launch(&mut cx, "mascot-motion", None);
    // No greeting: its wave (priority over Happy) and bubble would be in
    // the way of the mood under test.
    cx.update(|cx| {
        kimbo::mascot::view::take_app_start(cx);
        cx.set_reduce_motion(true);
    });
    let window = open(&mut cx);
    activate(&mut cx, window);
    let still = happy_badge_frames(&mut cx, window);
    assert!(
        still.iter().all(|f| *f == still[0]),
        "reduce motion: the badge moved"
    );

    cx.update(|cx| cx.set_reduce_motion(false));
    let moving = happy_badge_frames(&mut cx, window);
    assert!(
        moving.iter().any(|f| *f != moving[0]),
        "motion on: the badge stood still over 200 ms"
    );

    // Kimbo's own reduce motion setting freezes it too.
    cx.update(|cx| cx.set_global(kimbo::tab_drag::ReduceMotion(true)));
    let still = happy_badge_frames(&mut cx, window);
    assert!(
        still.iter().all(|f| *f == still[0]),
        "Kimbo's reduce motion: the badge moved"
    );
}

// ---------------------------------------------------------------------------
// The mascot's picture (the bundled kimbo_*.png)
// ---------------------------------------------------------------------------

/// The window point of PNG pixel `(px, py)` of the picture at rest in the
/// bottom right corner, moved by `pose` about the box's centre.
fn picture_point(
    window: gpui::Size<Pixels>,
    (px_x, px_y): (f32, f32),
    pose: kimbo::mascot::motion::Transform,
) -> gpui::Point<Pixels> {
    use kimbo::mascot::sprite::{contained_rect, BOX, PNG_SIZE};
    let origin =
        kimbo::chrome::mascot::badge_origin(kimbo_config::look::Corner::BottomRight, window);
    let (_, top, w, h) = contained_rect();
    let x = px_x / PNG_SIZE.0 as f32 * w;
    let y = top + px_y / PNG_SIZE.1 as f32 * h;
    let (mx, my) = pose.apply((x - BOX / 2.0, y - BOX / 2.0));
    point(origin.x + px(mx + BOX / 2.0), origin.y + px(my + BOX / 2.0))
}

/// The yellow light in the picture's title bar (PNG pixels).
const YELLOW_LIGHT: (f32, f32) = (162.0, 88.0);

fn is_yellow(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] > 150 && p[2] < 120
}

/// Pixels of `image` inside the picture's eye region (PNG pixels 110 to
/// 570 across, 190 to 350 down) at rest, in the bottom right corner.
fn eye_region(image: &image::RgbaImage, scale: f32, window: gpui::Size<Pixels>) -> Vec<[u8; 4]> {
    let rest = kimbo::mascot::motion::Transform::IDENTITY;
    let a = picture_point(window, (110.0, 190.0), rest);
    let b = picture_point(window, (570.0, 350.0), rest);
    let mut out = Vec::new();
    for y in (f32::from(a.y) * scale) as u32..(f32::from(b.y) * scale) as u32 {
        for x in (f32::from(a.x) * scale) as u32..(f32::from(b.x) * scale) as u32 {
            out.push(image.get_pixel(x, y).0);
        }
    }
    out
}

/// Two windows each draw the bundled picture (its yellow title bar light, a
/// colour only the PNG has, inside the badge's box), and Happy in one
/// shows another picture (the eyes differ) while the other stays Normal.
fn mascot_picture_in_two_windows() {
    let mut cx = headless();
    launch(&mut cx, "mascot-picture", None);
    cx.update(|cx| {
        kimbo::mascot::view::take_app_start(cx);
        cx.set_reduce_motion(true);
    });
    let a = open(&mut cx);
    let b = open(&mut cx);
    let size_of = |cx: &mut HeadlessAppContext, w: WindowHandle<KimboWindow>| {
        cx.update_window(w.into(), |_, w, _| w.viewport_size())
            .expect("window open")
    };
    let mascot = |cx: &mut HeadlessAppContext, w: WindowHandle<KimboWindow>| {
        cx.update(|cx| w.read(cx).expect("window open").mascot().clone())
    };
    let happy = mascot(&mut cx, b);
    cx.update(|cx| happy.update(cx, |m, cx| m.force_mood(kimbo::mascot::Mood::Happy, cx)));
    activate(&mut cx, b);
    let image_b = capture(&mut cx, b);
    activate(&mut cx, a);
    let image_a = capture(&mut cx, a);
    let rest = kimbo::mascot::motion::Transform::IDENTITY;
    for (name, w, image, picture) in [
        ("A", a, &image_a, kimbo::mascot::Picture::Normal),
        ("B", b, &image_b, kimbo::mascot::Picture::Happy),
    ] {
        let scale = scale_factor(&mut cx, w);
        let size = size_of(&mut cx, w);
        let light = pixel(image, scale, picture_point(size, YELLOW_LIGHT, rest));
        assert!(
            is_yellow(light),
            "window {name}: the picture's yellow light: {light:?}"
        );
        let m = mascot(&mut cx, w);
        assert_eq!(
            cx.update(|cx| m.read(cx).shown_image()),
            Some(picture),
            "window {name}"
        );
    }
    let scale = scale_factor(&mut cx, a);
    let (eyes_a, eyes_b) = (
        eye_region(&image_a, scale, size_of(&mut cx, a)),
        eye_region(&image_b, scale, size_of(&mut cx, b)),
    );
    let differ = eyes_a
        .iter()
        .zip(&eyes_b)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 60))
        .count();
    assert!(
        differ > 150,
        "Happy shows another picture than Idle: {differ} pixels differ"
    );

    // To look at: the corner of each window, if asked for.
    if let Some(dir) = std::env::var_os("KIMBO_MASCOT_SHOTS") {
        let dir = std::path::PathBuf::from(dir);
        for (file, w, image) in [
            ("mascot-idle.png", a, &image_a),
            ("mascot-happy.png", b, &image_b),
        ] {
            let scale = scale_factor(&mut cx, w);
            let size = size_of(&mut cx, w);
            let o =
                kimbo::chrome::mascot::badge_origin(kimbo_config::look::Corner::BottomRight, size);
            let (x0, y0) = (
                ((f32::from(o.x) - 160.0).max(0.0) * scale) as u32,
                ((f32::from(o.y) - 90.0).max(0.0) * scale) as u32,
            );
            let crop =
                image::imageops::crop_imm(image, x0, y0, image.width() - x0, image.height() - y0)
                    .to_image();
            crop.save(dir.join(file)).expect("screenshot written");
        }
    }
}

/// A second skin made of the bundled pictures: its normal picture is
/// the bundled happy one, so Idle in it draws other eyes.
static MIRROR: kimbo::mascot::Skin = kimbo::mascot::Skin {
    id: "test-mirror",
    name: "Mirror",
    pictures: [
        "mascot/kimbo_happy.png",
        "mascot/kimbo_surprised.png",
        "mascot/kimbo_normal.png",
    ],
};

/// Choosing a skin redraws the mascot in both windows from that skin's
/// pictures: Idle in two windows draws the Classic eyes, then after the
/// switch both draw other eyes (the skin's normal picture), while the
/// mascot still shows its Normal expression.
fn skin_switch_redraws_the_mascot_in_two_windows() {
    kimbo::mascot::skin::register(&MIRROR);
    let mut cx = headless();
    launch(&mut cx, "mascot-skin", None);
    let home = support::test_home("mascot-skin-prefs");
    std::fs::create_dir_all(&home).expect("temp HOME");
    cx.update(|cx| {
        kimbo::settings::store::install(cx, Some(kimbo::data::DataPaths::for_home(&home)));
        kimbo::mascot::view::take_app_start(cx);
        cx.set_reduce_motion(true);
    });
    cx.run_until_parked();
    let a = open(&mut cx);
    let b = open(&mut cx);
    let size_of = |cx: &mut HeadlessAppContext, w: WindowHandle<KimboWindow>| {
        cx.update_window(w.into(), |_, w, _| w.viewport_size())
            .expect("window open")
    };
    let eyes = |cx: &mut HeadlessAppContext, w: WindowHandle<KimboWindow>| {
        activate(cx, w);
        let image = capture(cx, w);
        let scale = scale_factor(cx, w);
        let size = size_of(cx, w);
        eye_region(&image, scale, size)
    };
    let differ = |p: &[[u8; 4]], q: &[[u8; 4]]| {
        p.iter()
            .zip(q)
            .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 60))
            .count()
    };
    let before = [eyes(&mut cx, a), eyes(&mut cx, b)];
    assert!(
        differ(&before[0], &before[1]) < 20,
        "both windows start with the same picture"
    );
    cx.update(|cx| kimbo::settings::update(cx, |s| s.prefs.kimbo_skin = "test-mirror".into()));
    cx.run_until_parked();
    for (i, (name, w)) in [("A", a), ("B", b)].into_iter().enumerate() {
        let after = eyes(&mut cx, w);
        let changed = differ(&before[i], &after);
        assert!(
            changed > 150,
            "window {name}: the new skin's picture shows ({changed} pixels differ)"
        );
        let m = cx.update(|cx| w.read(cx).expect("window open").mascot().clone());
        assert_eq!(
            cx.update(|cx| m.read(cx).shown_source()),
            Some("mascot/kimbo_happy.png"),
            "window {name}: drawn from the skin's normal picture"
        );
        assert_eq!(
            cx.update(|cx| m.read(cx).shown_image()),
            Some(kimbo::mascot::Picture::Normal),
            "window {name}: still the Normal expression"
        );
    }
}

/// The body's motion moves the picture's pixels: Happy's bounce draws the
/// yellow light 12 px higher at 30 % of its 1.2 s loop, and Wave's shake
/// turns it 10 degrees at 20 %, where the frame at rest had it elsewhere.
fn mascot_motion_moves_the_picture() {
    use kimbo::mascot::motion::{body, Transform};
    use kimbo::mascot::Mood;
    let mut cx = headless();
    launch(&mut cx, "mascot-motion-pixels", None);
    cx.update(|cx| {
        kimbo::mascot::view::take_app_start(cx);
    });
    let window = open(&mut cx);
    activate(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let size = cx
        .update_window(window.into(), |_, w, _| w.viewport_size())
        .expect("window open");
    let mascot = cx.update(|cx| window.read(cx).expect("window open").mascot().clone());
    for (mood, at_ms, t) in [(Mood::Happy, 360, 0.3), (Mood::Wave, 240, 0.2)] {
        cx.update(|cx| mascot.update(cx, |m, cx| m.force_mood(mood, cx)));
        // The loop starts with this frame.
        let first = capture(&mut cx, window);
        let rest_at = picture_point(size, YELLOW_LIGHT, Transform::IDENTITY);
        assert!(
            is_yellow(pixel(&first, scale, rest_at)),
            "{mood:?}: at rest first"
        );
        cx.advance_clock(Duration::from_millis(at_ms));
        let later = capture(&mut cx, window);
        let pose = body(mood).pose(t);
        assert_ne!(pose, Transform::IDENTITY);
        let moved_at = picture_point(size, YELLOW_LIGHT, pose);
        let seen = cx.update(|cx| mascot.read(cx).last_pose());
        assert_eq!(seen, pose, "{mood:?}: the frame drew the keyframe pose");
        assert!(
            is_yellow(pixel(&later, scale, moved_at)),
            "{mood:?}: the light moved to {moved_at:?}: {:?}",
            pixel(&later, scale, moved_at)
        );
        assert!(
            !is_yellow(pixel(&later, scale, rest_at)),
            "{mood:?}: and left {rest_at:?}"
        );
        // Let the reaction run out before the next mood.
        cx.advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
    }
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 7] = [
        (
            "skin_switch_redraws_the_mascot_in_two_windows",
            skin_switch_redraws_the_mascot_in_two_windows,
        ),
        (
            "image_pixels_land_on_their_cells",
            image_pixels_land_on_their_cells,
        ),
        (
            "image_in_one_pane_leaves_the_other_alone",
            image_in_one_pane_leaves_the_other_alone,
        ),
        ("thumb_pixels", thumb_pixels),
        (
            "reduced_motion_freezes_the_mascot",
            reduced_motion_freezes_the_mascot,
        ),
        (
            "mascot_picture_in_two_windows",
            mascot_picture_in_two_windows,
        ),
        (
            "mascot_motion_moves_the_picture",
            mascot_motion_moves_the_picture,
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
