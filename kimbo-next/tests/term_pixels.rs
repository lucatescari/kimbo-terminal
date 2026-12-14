//! Pixel tests of the terminal grid on the real Metal renderer.
//!
//! Every window here runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME` (never the user's shell config), on the engine
//! `KIMBO_NEXT_ENGINE` picks (kimbo-vt by default). The pane's command turns
//! off echo, prints a fixed `printf` format and then prints every line the
//! test writes to it as another `printf` format, so the grid is
//! deterministic and the test can send more output later. Nothing is
//! stubbed: the frame is drawn by gpui's `MetalHeadlessRenderer` with
//! Apple's text system and read back (see `support`).
//!
//! `harness = false` for the same reason as `tests/pixels.rs` (its runner
//! and helpers are shared). Pass a substring to run only matching tests:
//! `cargo test --test term_pixels -- wide`.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, Bounds, Entity, HeadlessAppContext, Pixels, Rgba, WindowHandle};
use image::RgbaImage;
use kimbo_config::config::FontConfig;
use kimbo_config::{JsonResolvedTheme, JsonTheme};
use kimbo_next::engine::conformance::row_text;
use kimbo_next::engine::EngineCursor;
use kimbo_next::{KimboWindow, TerminalLaunch, TerminalView};

use support::{activate, assert_pixel, capture, headless, matches, open, scale_factor, to_u8};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// The theme every window opens with.
fn theme() -> JsonResolvedTheme {
    JsonTheme::builtin("kimbo-dark")
        .expect("builtin theme")
        .resolve()
}

fn hex(value: &str) -> Rgba {
    let (r, g, b) = kimbo_config::theme::parse_hex(value).expect("theme hex");
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: 1.0,
    }
}

fn font(size: f64) -> FontConfig {
    FontConfig {
        family: "Menlo".into(),
        size,
        line_height: 1.2,
        ligatures: false,
    }
}

/// The script every pane runs: no echo, the first format (`$0`), then each
/// line written to the pane as a format of its own.
const SCRIPT: &str = "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

/// Makes the next window's pane run `printf FORMAT` at `cols` x `rows`.
fn launch(
    cx: &mut HeadlessAppContext,
    tag: &str,
    cols: u16,
    rows: u16,
    format: &str,
    font: FontConfig,
) {
    let mut launch = TerminalLaunch::isolated_sh(support::test_home(tag));
    launch.pane.cols = cols;
    launch.pane.rows = rows;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        SCRIPT.into(),
        format.into(),
    ]);
    launch.font = font;
    cx.update(|cx| cx.set_global(launch));
}

/// Opens an active window whose pane prints `format`.
fn open_term(
    cx: &mut HeadlessAppContext,
    tag: &str,
    cols: u16,
    rows: u16,
    format: &str,
    font: FontConfig,
) -> WindowHandle<KimboWindow> {
    launch(cx, tag, cols, rows, format, font);
    let window = open(cx);
    activate(cx, window);
    window
}

fn view(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> Entity<TerminalView> {
    cx.update(|cx| {
        window
            .read(cx)
            .expect("window open")
            .terminal()
            .cloned()
            .expect("the window has a terminal")
    })
}

/// The pane's screen as text, one string per row.
fn screen(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> Vec<String> {
    let view = view(cx, window);
    cx.update(|cx| {
        let view = view.read(cx);
        let engine = view.pane().engine();
        let (_, rows) = engine.size();
        (0..rows as isize)
            .map(|y| row_text(&**engine, y).unwrap_or_default())
            .collect()
    })
}

/// Waits until the screen and cursor satisfy `pred`, then draws a frame
/// and returns its capture.
fn wait_and_capture(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    what: &str,
    pred: impl Fn(&[String], EngineCursor) -> bool,
) -> RgbaImage {
    let deadline = Instant::now() + OUTPUT_WAIT;
    let view = view(cx, window);
    loop {
        cx.run_until_parked();
        let rows = screen(cx, window);
        let cursor = cx.update(|cx| view.read(cx).pane().engine().cursor());
        if pred(&rows, cursor) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the pane never showed {what}; screen: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    capture(cx, window)
}

/// Where cell (`col`, `row`) was drawn in the last frame.
fn cell(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    col: u16,
    row: u16,
) -> Bounds<Pixels> {
    let view = view(cx, window);
    cx.update(|cx| view.read(cx).cell_bounds(col, row))
        .expect("a frame was drawn")
}

/// The device pixels wholly inside `bounds` at `scale` (the edge pixels a
/// neighbour may share are left out).
fn inner_pixels(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>) -> Vec<(u32, u32, [u8; 4])> {
    let x0 = (f32::from(bounds.origin.x) * scale).ceil() as u32;
    let y0 = (f32::from(bounds.origin.y) * scale).ceil() as u32;
    let x1 = (f32::from(bounds.origin.x + bounds.size.width) * scale).floor() as u32;
    let y1 = (f32::from(bounds.origin.y + bounds.size.height) * scale).floor() as u32;
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            out.push((x, y, image.get_pixel(x, y).0));
        }
    }
    assert!(!out.is_empty(), "{bounds:?} holds no whole device pixel");
    out
}

fn centre_pixel(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>) -> [u8; 4] {
    support::pixel(image, scale, bounds.center())
}

/// Every whole device pixel of `bounds` is `colour`.
fn assert_cell_is(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>, colour: Rgba, what: &str) {
    for (x, y, p) in inner_pixels(image, scale, bounds) {
        assert!(
            matches(p, colour),
            "{what}: device pixel ({x}, {y}) is rgba{p:?}, expected rgba{:?}",
            to_u8(colour)
        );
    }
}

/// Pixels of `bounds` that differ from `background` (glyph ink).
fn ink(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>, background: Rgba) -> usize {
    inner_pixels(image, scale, bounds)
        .into_iter()
        .filter(|(_, _, p)| !matches(*p, background))
        .count()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Two cells with SGR 41 read back as the theme's `ansi_red`, edge to edge;
/// the cell after them keeps the theme background.
fn text_and_background_colours_are_exact() {
    let mut cx = headless();
    let window = open_term(&mut cx, "colours", 20, 4, "\\033[41m  \\033[0m", font(14.0));
    // The format prints no text: wait for the cursor to move past it.
    let image = wait_and_capture(&mut cx, window, "two red cells", |_, cursor| cursor.x == 2);
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let red = hex(&theme.ansi_red);
    let background = hex(&theme.background);
    assert!(
        !matches(to_u8(red), background),
        "red differs from the background"
    );

    for col in 0..2 {
        let bounds = cell(&mut cx, window, col, 0);
        assert_pixel(
            centre_pixel(&image, scale, bounds),
            red,
            &format!("centre of cell ({col}, 0)"),
        );
        assert_cell_is(&image, scale, bounds, red, &format!("cell ({col}, 0)"));
    }
    // Past the cursor: plain background.
    let after = cell(&mut cx, window, 5, 0);
    assert_cell_is(&image, scale, after, background, "cell (5, 0)");
}

/// After `printf 'a\n'` the cursor is a block at (0, 1) in `theme.cursor`,
/// filling its cell; the cell to its right is background. In an inactive
/// window the block is hollow: the centre shows the background.
fn cursor_block_covers_its_cell() {
    let mut cx = headless();
    let window = open_term(&mut cx, "cursor", 20, 4, "a\\n", font(14.0));
    let image = wait_and_capture(&mut cx, window, "a", |rows, _| rows[0].starts_with('a'));
    let view = view(&mut cx, window);
    let cursor = cx.update(|cx| view.read(cx).pane().engine().cursor());
    assert_eq!((cursor.x, cursor.y), (0, 1), "the cursor sits at (0, 1)");

    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let cursor_colour = hex(&theme.cursor);
    let background = hex(&theme.background);
    assert!(!matches(to_u8(cursor_colour), background));

    let at = cell(&mut cx, window, 0, 1);
    assert_cell_is(
        &image,
        scale,
        at,
        cursor_colour,
        "active window: cursor cell (0, 1)",
    );
    let right = cell(&mut cx, window, 1, 1);
    assert_cell_is(
        &image,
        scale,
        right,
        background,
        "cell (1, 1) right of the cursor",
    );
    let above = cell(&mut cx, window, 1, 0);
    assert_cell_is(&image, scale, above, background, "cell (1, 0)");

    // Another window takes focus: this one's cursor turns hollow.
    let other = open_term(&mut cx, "cursor-other", 20, 4, "", font(14.0));
    assert_ne!(other, window);
    let image = capture(&mut cx, window);
    assert_pixel(
        centre_pixel(&image, scale, at),
        background,
        "inactive window: the hollow cursor's centre",
    );
    let edge = gpui::point(at.origin.x + px(0.5), at.center().y);
    assert_pixel(
        support::pixel(&image, scale, edge),
        cursor_colour,
        "inactive window: the hollow cursor's left edge",
    );
}

/// At 10 columns `printf '123456789😀'` wraps the emoji to the next row:
/// column 9 of row 0 stays background, and the emoji inks both of its
/// cells on row 1 and nothing past them. A CJK character at columns 0-1
/// leaves column 2 untouched.
fn wide_glyph_at_right_edge_draws_two_cells() {
    let mut cx = headless();
    // The cursor is hidden so it never sits in a checked cell.
    let window = open_term(
        &mut cx,
        "wide",
        10,
        4,
        "\\033[?25l123456789😀\\r\\n中",
        font(14.0),
    );
    let image = wait_and_capture(
        &mut cx,
        window,
        "the emoji and the CJK character",
        |rows, _| rows[2].starts_with('中'),
    );
    let rows = screen(&mut cx, window);
    assert_eq!(rows[0].trim_end(), "123456789", "row 0");
    assert!(
        rows[1].starts_with('😀'),
        "the emoji wrapped to row 1: {rows:?}"
    );

    let scale = scale_factor(&mut cx, window);
    let background = hex(&theme().background);

    let col9 = cell(&mut cx, window, 9, 0);
    assert_cell_is(&image, scale, col9, background, "row 0, column 9 (spacer)");
    // Sanity: the narrow text before it is drawn.
    let col8 = cell(&mut cx, window, 8, 0);
    assert!(
        ink(&image, scale, col8, background) > 0,
        "the 9 in column 8 is drawn"
    );

    for (row, what) in [(1, "emoji"), (2, "CJK character")] {
        for col in 0..2 {
            let bounds = cell(&mut cx, window, col, row);
            assert!(
                ink(&image, scale, bounds, background) > 0,
                "the {what} inks its cell ({col}, {row})"
            );
        }
        let col2 = cell(&mut cx, window, 2, row);
        assert_cell_is(
            &image,
            scale,
            col2,
            background,
            &format!("column 2 of row {row}, after the {what}"),
        );
    }
}

/// After a first frame, moving to row 3 and printing `x` reshapes exactly
/// one row, and that row's pixels change while the others stay.
fn damage_redraws_only_changed_rows() {
    let mut cx = headless();
    // The cursor is hidden: it moves with the write, and its old and new
    // cells would change pixels on rows the write did not touch.
    let window = open_term(
        &mut cx,
        "damage",
        20,
        6,
        "\\033[?25lone\\r\\ntwo\\r\\nthree\\r\\nfour",
        font(14.0),
    );
    let before = wait_and_capture(&mut cx, window, "four rows", |rows, _| {
        rows[3].starts_with("four")
    });
    // A second frame with nothing new: every row is a cache hit.
    let view = view(&mut cx, window);
    let misses = |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).row_cache().misses());
    let frames = |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).frames_drawn());
    let settled = misses(&mut cx);
    let frames_before = frames(&mut cx);
    let again = capture(&mut cx, window);
    assert!(frames(&mut cx) > frames_before, "a frame was drawn");
    assert_eq!(misses(&mut cx), settled, "an unchanged frame shapes no row");
    assert_eq!(
        again.as_raw(),
        before.as_raw(),
        "an unchanged frame looks the same"
    );
    let cached = cx.update(|cx| view.read(cx).row_cache().len());
    assert_eq!(cached, 6, "one cached row per screen row");

    // Row 3 (1-based) is row 2: "three" becomes "xhree".
    let frames_before = frames(&mut cx);
    cx.update(|cx| view.read(cx).pane().write(b"\\033[3;1Hx\n"));
    // The pane's waker alone brings a new frame: nothing here asks for one.
    let deadline = Instant::now() + OUTPUT_WAIT;
    while frames(&mut cx) == frames_before {
        assert!(
            Instant::now() < deadline,
            "no frame was drawn after the output; the waker did not redraw the view"
        );
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    let after = wait_and_capture(&mut cx, window, "the x", |rows, _| {
        rows[2].starts_with("xhree")
    });
    assert_eq!(
        misses(&mut cx) - settled,
        1,
        "exactly one row was shaped again"
    );
    assert_eq!(cx.update(|cx| view.read(cx).row_cache().len()), 6);

    let scale = scale_factor(&mut cx, window);
    let row_band = |cx: &mut HeadlessAppContext, row: u16| {
        let first = cell(cx, window, 0, row);
        let last = cell(cx, window, 19, row);
        Bounds::new(
            first.origin,
            gpui::size(
                last.origin.x + last.size.width - first.origin.x,
                first.size.height,
            ),
        )
    };
    let band2 = row_band(&mut cx, 2);
    let changed = inner_pixels(&before, scale, band2)
        .iter()
        .zip(inner_pixels(&after, scale, band2))
        .filter(|(a, b)| a.2 != b.2)
        .count();
    assert!(changed > 0, "row 2 shows the x");
    for row in [0, 1, 3, 4, 5] {
        let band = row_band(&mut cx, row);
        let differing = inner_pixels(&before, scale, band)
            .iter()
            .zip(inner_pixels(&after, scale, band))
            .filter(|(a, b)| a.2 != b.2)
            .count();
        assert_eq!(
            differing, 0,
            "row {row} is unchanged ({differing} pixels differ)"
        );
    }
}

/// Two windows with different text share gpui's glyph atlas. Changing the
/// font size in A must leave B's pixels exactly as they were, also after
/// B draws again.
fn two_views_share_glyphs_without_corrupting_each_other() {
    let mut cx = headless();
    // Cursors hidden: opening B moves focus, which would turn A's cursor
    // hollow and is not what this test is about.
    let a = open_term(
        &mut cx,
        "shared-a",
        30,
        4,
        "\\033[?25lalpha ABC 123\\r\\nshared glyphs",
        font(14.0),
    );
    let a_before = wait_and_capture(&mut cx, a, "A's text", |rows, _| {
        rows[1].starts_with("shared")
    });
    let b = open_term(
        &mut cx,
        "shared-b",
        30,
        4,
        "\\033[?25lbravo XYZ 789\\r\\nshared glyphs",
        font(14.0),
    );
    let b_before = wait_and_capture(&mut cx, b, "B's text", |rows, _| {
        rows[1].starts_with("shared")
    });

    let view_a = view(&mut cx, a);
    let cell_a = cx.update(|cx| view_a.read(cx).cell_size());
    a.update(&mut cx, |root, window, cx| {
        let terminal = root.terminal().cloned().expect("terminal");
        terminal.update(cx, |terminal, cx| {
            terminal.set_font(&font(22.0), window, cx)
        });
    })
    .expect("window open");
    let a_after = capture(&mut cx, a);
    let cell_a_after = cx.update(|cx| view_a.read(cx).cell_size());
    assert!(
        cell_a_after.width > cell_a.width && cell_a_after.height > cell_a.height,
        "A's cells grew: {cell_a:?} -> {cell_a_after:?}"
    );
    assert_ne!(
        a_after.as_raw(),
        a_before.as_raw(),
        "A redrew at the new size"
    );

    // B is drawn again from its cached rows, and again after a reshape.
    let b_after = capture(&mut cx, b);
    assert!(
        b_after.as_raw() == b_before.as_raw(),
        "B is unchanged after A's font change"
    );
    let view_b = view(&mut cx, b);
    cx.update(|cx| {
        // Reshape every row of B with the atlas A just filled.
        view_b.update(cx, |terminal, _| terminal.clear_row_cache());
    });
    let b_reshaped = capture(&mut cx, b);
    assert!(
        b_reshaped.as_raw() == b_before.as_raw(),
        "B is unchanged after reshaping its rows"
    );
}

/// The device rows of `bounds` whose whole width is `colour`.
fn full_rows(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>, colour: Rgba) -> Vec<u32> {
    let pixels = inner_pixels(image, scale, bounds);
    let mut rows: Vec<u32> = pixels.iter().map(|(_, y, _)| *y).collect();
    rows.dedup();
    rows.into_iter()
        .filter(|row| {
            pixels
                .iter()
                .filter(|(_, y, _)| y == row)
                .all(|(_, _, p)| matches(*p, colour))
        })
        .collect()
}

/// Concealed (SGR 8) cells show only their background: underline and
/// strikethrough on them are hidden too, and a block cursor on a
/// concealed character is solid cursor colour (the character is not
/// redrawn on it).
fn concealed_text_stays_hidden_under_the_cursor() {
    let mut cx = headless();
    let window = open_term(
        &mut cx,
        "concealed",
        20,
        4,
        "\\033[8;4;9mYY\\033[0m\\r\\n\\033[8mX\\033[0m\\b",
        font(14.0),
    );
    let image = wait_and_capture(&mut cx, window, "the concealed X", |rows, cursor| {
        rows[1].starts_with('X') && (cursor.x, cursor.y) == (0, 1)
    });
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let background = hex(&theme.background);
    for col in 0..2 {
        let bounds = cell(&mut cx, window, col, 0);
        assert_cell_is(
            &image,
            scale,
            bounds,
            background,
            &format!("concealed underlined, struck-through cell ({col}, 0)"),
        );
    }
    let under_cursor = cell(&mut cx, window, 0, 1);
    assert_cell_is(
        &image,
        scale,
        under_cursor,
        hex(&theme.cursor),
        "block cursor on a concealed X",
    );
}

/// Underline sits in the lower half of its cell, strikethrough near the
/// middle, both a full device row of the foreground; faint draws the
/// underline at half alpha over the background.
fn underline_strikethrough_and_faint_pixels() {
    let mut cx = headless();
    // Spaces carry only the lines, so no glyph ink gets in the way.
    let window = open_term(
        &mut cx,
        "lines",
        20,
        4,
        "\\033[?25l\\033[4m    \\033[0m\\r\\n\\033[9m    \\033[0m\\r\\n\\033[2;4m    \\033[0m.",
        font(14.0),
    );
    let image = wait_and_capture(&mut cx, window, "the lines", |rows, _| {
        rows[2].starts_with("    .")
    });
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let fg = hex(&theme.foreground);
    let background = hex(&theme.background);
    let faint = support::over(Rgba { a: 0.5, ..fg }, background);
    assert!(!matches(support::to_u8(faint), fg) && !matches(support::to_u8(faint), background));

    let band = |cx: &mut HeadlessAppContext, row: u16| {
        let first = cell(cx, window, 0, row);
        let last = cell(cx, window, 3, row);
        Bounds::new(
            first.origin,
            gpui::size(
                last.origin.x + last.size.width - first.origin.x,
                first.size.height,
            ),
        )
    };
    let in_cell = |bounds: Bounds<Pixels>, rows: &[u32]| -> Vec<f32> {
        rows.iter()
            .map(|y| {
                (*y as f32 / scale - f32::from(bounds.origin.y)) / f32::from(bounds.size.height)
            })
            .collect()
    };

    let underline = band(&mut cx, 0);
    let rows = full_rows(&image, scale, underline, fg);
    assert!(
        !rows.is_empty(),
        "the underline is a full row of the foreground"
    );
    assert!(
        in_cell(underline, &rows).iter().all(|f| *f > 0.5),
        "the underline is in the lower half: {:?}",
        in_cell(underline, &rows)
    );
    assert!(
        full_rows(&image, scale, underline, background).len() > rows.len(),
        "the rest of the underlined cells is background"
    );

    let strike = band(&mut cx, 1);
    let rows = full_rows(&image, scale, strike, fg);
    assert!(
        !rows.is_empty(),
        "the strikethrough is a full row of the foreground"
    );
    assert!(
        in_cell(strike, &rows)
            .iter()
            .all(|f| *f > 0.25 && *f < 0.75),
        "the strikethrough is near the middle: {:?}",
        in_cell(strike, &rows)
    );

    let faint_band = band(&mut cx, 2);
    assert!(
        !full_rows(&image, scale, faint_band, faint).is_empty(),
        "the faint underline is the foreground at half alpha over the background"
    );
    assert!(
        full_rows(&image, scale, faint_band, fg).is_empty(),
        "no row of the faint cells has the full foreground"
    );
}

/// DECSCUSR 6 draws a bar at the cell's left edge, DECSCUSR 4 a line at its
/// bottom; the rest of the cell stays background.
fn bar_and_underline_cursor_shapes() {
    use kimbo_next::term_view::{BAR_CURSOR_WIDTH, UNDERLINE_CURSOR_HEIGHT};
    let mut cx = headless();
    let window = open_term(&mut cx, "shapes", 20, 4, "\\033[6 q", font(14.0));
    let view = view(&mut cx, window);
    let shape =
        |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).pane().engine().cursor().shape);
    let image = wait_and_capture(&mut cx, window, "a bar cursor", |_, cursor| {
        cursor.shape == kimbo_next::engine::CursorShape::Bar
    });
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let cursor_colour = hex(&theme.cursor);
    let background = hex(&theme.background);
    let at = cell(&mut cx, window, 0, 0);
    let w = px(BAR_CURSOR_WIDTH);
    assert_cell_is(
        &image,
        scale,
        Bounds::new(at.origin, gpui::size(w, at.size.height)),
        cursor_colour,
        "bar cursor",
    );
    assert_cell_is(
        &image,
        scale,
        Bounds::new(
            gpui::point(at.origin.x + w, at.origin.y),
            gpui::size(at.size.width - w, at.size.height),
        ),
        background,
        "the cell right of the bar",
    );

    cx.update(|cx| view.read(cx).pane().write(b"\\033[4 q\n"));
    let image = wait_and_capture(&mut cx, window, "an underline cursor", |_, cursor| {
        cursor.shape == kimbo_next::engine::CursorShape::Underline
    });
    assert_eq!(shape(&mut cx), kimbo_next::engine::CursorShape::Underline);
    let h = px(UNDERLINE_CURSOR_HEIGHT);
    assert_cell_is(
        &image,
        scale,
        Bounds::new(
            gpui::point(at.origin.x, at.origin.y + at.size.height - h),
            gpui::size(at.size.width, h),
        ),
        cursor_colour,
        "underline cursor",
    );
    assert_cell_is(
        &image,
        scale,
        Bounds::new(at.origin, gpui::size(at.size.width, at.size.height - h)),
        background,
        "the cell above the underline cursor",
    );
}

/// A program that sets the background (OSC 11) raises ColorsChanged; the
/// view reads the colours again and the default background repaints.
fn program_background_colour_reaches_pixels() {
    let mut cx = headless();
    let window = open_term(&mut cx, "osc11", 20, 4, "\\033[?25lok", font(14.0));
    let before = wait_and_capture(&mut cx, window, "ok", |rows, _| rows[0].starts_with("ok"));
    let scale = scale_factor(&mut cx, window);
    let theme_bg = hex(&theme().background);
    let probe = cell(&mut cx, window, 10, 2);
    assert_cell_is(&before, scale, probe, theme_bg, "before OSC 11");

    let view = view(&mut cx, window);
    cx.update(|cx| view.read(cx).pane().write(b"\\033]11;#204060\\007\n"));
    let program_bg = kimbo_next::engine::Rgb::new(0x20, 0x40, 0x60);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while cx.update(|cx| view.read(cx).pane().engine().colors().background) != program_bg {
        assert!(
            Instant::now() < deadline,
            "the engine never took the OSC 11 colour"
        );
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    let after = capture(&mut cx, window);
    let expected = Rgba {
        r: f32::from(0x20u8) / 255.0,
        g: f32::from(0x40u8) / 255.0,
        b: f32::from(0x60u8) / 255.0,
        a: 1.0,
    };
    assert_cell_is(&after, scale, probe, expected, "after OSC 11");
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 9] = [
        (
            "text_and_background_colours_are_exact",
            text_and_background_colours_are_exact,
        ),
        ("cursor_block_covers_its_cell", cursor_block_covers_its_cell),
        (
            "wide_glyph_at_right_edge_draws_two_cells",
            wide_glyph_at_right_edge_draws_two_cells,
        ),
        (
            "damage_redraws_only_changed_rows",
            damage_redraws_only_changed_rows,
        ),
        (
            "two_views_share_glyphs_without_corrupting_each_other",
            two_views_share_glyphs_without_corrupting_each_other,
        ),
        (
            "concealed_text_stays_hidden_under_the_cursor",
            concealed_text_stays_hidden_under_the_cursor,
        ),
        (
            "underline_strikethrough_and_faint_pixels",
            underline_strikethrough_and_faint_pixels,
        ),
        (
            "bar_and_underline_cursor_shapes",
            bar_and_underline_cursor_shapes,
        ),
        (
            "program_background_colour_reaches_pixels",
            program_background_colour_reaches_pixels,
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
