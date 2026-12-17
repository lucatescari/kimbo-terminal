//! Pixel tests of the terminal grid on the real Metal renderer.
//!
//! Every window here runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME` (never the user's shell config), on the engine
//! `KIMBO_ENGINE` picks (kimbo-vt by default). The pane's command turns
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
use kimbo::chrome::scrollbar::{SCROLLBAR_FADE, SCROLLBAR_IDLE_HIDE};
use kimbo::chrome::tab_motion::{TAB_FADE, TAB_SLIDE};
use kimbo::engine::conformance::row_text;
use kimbo::engine::EngineCursor;
use kimbo::{KimboWindow, TerminalLaunch, TerminalView};
use kimbo_config::look::TerminalFont;
use kimbo_config::look::{Color, Tokens};

use support::{
    activate, assert_pixel, assert_within, capture, headless, matches, open, scale_factor, to_u8,
};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// The tokens every window opens with (the built-in look `headless`
/// installs).
fn theme() -> Tokens {
    kimbo::look::Look::builtin_default().tokens().clone()
}

fn hex(c: Color) -> Rgba {
    let (r, g, b) = (c.r, c.g, c.b);
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: 1.0,
    }
}

fn font(size: f64) -> TerminalFont {
    TerminalFont {
        family: "Menlo".into(),
        size: size as f32,
        line_height: 1.2,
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
    font: TerminalFont,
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
    launch.font = Some(font);
    // These tests draw a fixed grid: the pane keeps `cols` x `rows`.
    launch.fit_to_window = false;
    cx.update(|cx| cx.set_global(launch));
}

/// Makes the next window's pane run `/bin/sh -c SCRIPT` at `cols` x `rows`.
fn launch_script(cx: &mut HeadlessAppContext, tag: &str, cols: u16, rows: u16, script: &str) {
    let mut launch = TerminalLaunch::isolated_sh(support::test_home(tag));
    launch.pane.cols = cols;
    launch.pane.rows = rows;
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    launch.font = Some(font(14.0));
    cx.update(|cx| cx.set_global(launch));
}

/// Opens an active window whose pane prints `format`.
fn open_term(
    cx: &mut HeadlessAppContext,
    tag: &str,
    cols: u16,
    rows: u16,
    format: &str,
    font: TerminalFont,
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

/// Two cells with SGR 41 read back as the theme's ANSI red, edge to edge;
/// the cell after them keeps the theme background.
fn text_and_background_colours_are_exact() {
    let mut cx = headless();
    let window = open_term(&mut cx, "colours", 20, 4, "\\033[41m  \\033[0m", font(14.0));
    // The format prints no text: wait for the cursor to move past it.
    let image = wait_and_capture(&mut cx, window, "two red cells", |_, cursor| cursor.x == 2);
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let red = hex(theme.ansi[1]);
    let background = hex(theme.bg);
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
    let cursor_colour = hex(theme.cursor);
    let background = hex(theme.bg);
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
    // The outline is `fg-3`, not the cursor colour.
    let edge = gpui::point(at.origin.x + px(0.5), at.center().y);
    assert_pixel(
        support::pixel(&image, scale, edge),
        hex(theme.fg_3),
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
    let background = hex(theme().bg);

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
    let background = hex(theme.bg);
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
        hex(theme.cursor),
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
    // Faint shows only with the transparent black background off (on, it
    // drops faint, as Kimbo 1 did).
    update_settings(&mut cx, window, |s| s.prefs.transparent_black_bg = false);
    let image = wait_and_capture(&mut cx, window, "the lines", |rows, _| {
        rows[2].starts_with("    .")
    });
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let fg = hex(theme.fg);
    let background = hex(theme.bg);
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
    use kimbo::term_view::{BAR_CURSOR_WIDTH, UNDERLINE_CURSOR_HEIGHT};
    let mut cx = headless();
    let window = open_term(&mut cx, "shapes", 20, 4, "\\033[6 q", font(14.0));
    let view = view(&mut cx, window);
    let shape =
        |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).pane().engine().cursor().shape);
    let image = wait_and_capture(&mut cx, window, "a bar cursor", |_, cursor| {
        cursor.shape == kimbo::engine::CursorShape::Bar
    });
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let cursor_colour = hex(theme.cursor);
    let background = hex(theme.bg);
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
        cursor.shape == kimbo::engine::CursorShape::Underline
    });
    assert_eq!(shape(&mut cx), kimbo::engine::CursorShape::Underline);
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

/// The cursor style from the settings (`cursor.style = "bar"`, through
/// the settings store) draws a bar at the cell's left edge; the cell's
/// centre stays background. No program sent DECSCUSR.
fn bar_cursor_from_settings() {
    let mut cx = headless();
    let window = open_term(&mut cx, "bar-settings", 20, 4, "", font(14.0));
    // Through a window update: the headless context's plain `update`
    // does not run the global observers that carry the change.
    cx.update_window(window.into(), |_, _, cx| {
        kimbo::settings::update(cx, |s| {
            s.config.cursor.style = "bar".into();
            // Real clock: a steady cursor, so the frame always shows it.
            s.config.cursor.blink = false;
        })
    })
    .expect("window open");
    let image = wait_and_capture(&mut cx, window, "a bar cursor", |_, cursor| {
        cursor.shape == kimbo::engine::CursorShape::Bar && (cursor.x, cursor.y) == (0, 0)
    });
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let at = cell(&mut cx, window, 0, 0);
    let mid = at.origin.y + at.size.height / 2.0;
    assert_pixel(
        support::pixel(&image, scale, gpui::point(at.origin.x + px(1.0), mid)),
        hex(theme.cursor),
        "1 px right of the cell's left edge",
    );
    assert_pixel(
        centre_pixel(&image, scale, at),
        hex(theme.bg),
        "the cell's centre",
    );
}

/// A program that sets the background (OSC 11) raises ColorsChanged; the
/// view reads the colours again and the default background repaints.
fn program_background_colour_reaches_pixels() {
    let mut cx = headless();
    let window = open_term(&mut cx, "osc11", 20, 4, "\\033[?25lok", font(14.0));
    let before = wait_and_capture(&mut cx, window, "ok", |rows, _| rows[0].starts_with("ok"));
    let scale = scale_factor(&mut cx, window);
    let theme_bg = hex(theme().bg);
    let probe = cell(&mut cx, window, 10, 2);
    assert_cell_is(&before, scale, probe, theme_bg, "before OSC 11");

    let view = view(&mut cx, window);
    cx.update(|cx| view.read(cx).pane().write(b"\\033]11;#204060\\007\n"));
    let program_bg = kimbo::engine::Rgb::new(0x20, 0x40, 0x60);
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

/// Ten rows of white blocks, then a prompt.
const BLOCKS_SCRIPT: &str = r#"stty -echo; i=0; while [ $i -lt 10 ]; do printf '\033[37m██\033[0m\n'; i=$((i+1)); done; printf 'prompt> '; exec cat >/dev/null"#;

/// Clear buffer (⌘L) repaints the rows it erased: where a white block was
/// drawn on row 5, the ground shows, and the prompt is on row 0.
fn cleared_rows_are_ground() {
    let mut cx = headless();
    launch_script(&mut cx, "clear", 20, 12, BLOCKS_SCRIPT);
    let window = open(&mut cx);
    activate(&mut cx, window);
    let before = wait_and_capture(&mut cx, window, "blocks and a prompt", |rows, _| {
        rows[10] == "prompt>"
    });
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let white = hex(theme.ansi[7]);
    let ground = hex(theme.bg);
    let probe = cell(&mut cx, window, 0, 5);
    assert_pixel(
        centre_pixel(&before, scale, probe),
        white,
        "setup: block on row 5",
    );

    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_action(Box::new(kimbo::ClearBuffer), cx)
    })
    .expect("window open");
    cx.run_until_parked();
    let after = capture(&mut cx, window);
    assert_eq!(
        screen(&mut cx, window)[0],
        "prompt>",
        "the prompt is on top"
    );
    let probe = cell(&mut cx, window, 0, 5);
    assert_pixel(
        centre_pixel(&after, scale, probe),
        ground,
        "row 5 after clear",
    );
    assert_cell_is(&after, scale, probe, ground, "cell (0, 5) after clear");
}

/// Draws a frame without reading it back.
fn draw(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) {
    cx.update_window(window.into(), |_, window, _| window.refresh())
        .expect("window open");
    cx.run_until_parked();
}

/// Moves the test clock (the view's resize debounce and hold timer run on
/// it) and runs what became due.
fn advance(cx: &mut HeadlessAppContext, by: Duration) {
    cx.background_executor.advance_clock(by);
    cx.run_until_parked();
}

/// The grid the window's content area holds: whole cells right of the
/// grid's origin up to the right padding, and below it down to the status
/// bar's line, as the user sees them.
fn fitted_grid(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> (u16, u16) {
    use kimbo::look::metrics::{status_line_y, TERMINAL_PAD_X};
    let view = view(cx, window);
    let origin = cell(cx, window, 0, 0).origin;
    let cell_size = cx.update(|cx| view.read(cx).cell_size());
    let viewport = cx
        .update_window(window.into(), |_, window, _| window.viewport_size())
        .expect("window open");
    let right = viewport.width - px(TERMINAL_PAD_X);
    let bottom = px(status_line_y(f32::from(viewport.height)));
    let cols = ((right - origin.x) / cell_size.width).floor() as u16;
    let rows = ((bottom - origin.y) / cell_size.height).floor() as u16;
    (cols, rows)
}

fn engine_size(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> (u16, u16) {
    let view = view(cx, window);
    cx.update(|cx| view.read(cx).pane().engine().size())
}

/// A new window's pane fits the content area from its first frame, with
/// no debounce (the test clock is not moved), so nothing reflows after
/// opening.
fn assert_fitted_on_open(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) {
    draw(cx, window);
    let fitted = fitted_grid(cx, window);
    assert_eq!(
        engine_size(cx, window),
        fitted,
        "the pane fits the window from its first frame"
    );
}

/// The alternate screen program in the resize test: on every SIGWINCH it
/// clears the screen and prints `stty size` and how many it got; until the
/// test creates `$HOME/clean` it also fills every other row, so stale rows
/// would show.
const WINCH_SCRIPT: &str = r#"printf '\033[?1049h\033[?25l'
n=0
winch() {
  n=$((n+1))
  printf '\033[2J\033[H'
  stty size
  printf 'winch %s' "$n"
  if [ ! -e "$HOME/clean" ]; then
    set -- $(stty size)
    i=2
    while [ "$i" -lt "$1" ]; do printf '\033[%d;1Hstale row %d' $((i+1)) "$i"; i=$((i+1)); done
  fi
}
trap winch WINCH
printf 'ready'
while :; do sleep 0.1; done"#;

/// Review Focus 2. A full-screen program on the alternate screen redraws on
/// SIGWINCH. Once its trap is in place (`ready`), a first resize makes it
/// fill the screen. A window drag through two sizes within the debounce resizes
/// the PTY once, to the last size: `stty size` reports exactly the grid the
/// content area holds, and no row drawn before the resize is still on
/// screen (every cell but the program's two lines is background, also
/// where the old, larger grid was).
fn resize_during_alt_screen_redraws_and_resizes_pty() {
    use gpui::size;
    let mut cx = headless();
    // The badge floats over the terminal's bottom right corner, which the
    // checks below expect to be terminal ground: it is turned off here.
    cx.update(|cx| {
        let mut look = kimbo::look::current(cx).clone();
        look.mascot.enabled = false;
        kimbo::look::install(cx, look);
    });
    launch_script(&mut cx, "resize", 20, 6, WINCH_SCRIPT);
    let window = open(&mut cx);
    activate(&mut cx, window);
    assert_fitted_on_open(&mut cx, window);
    // The pane was fitted on the first frame, maybe before the trap: wait
    // for it, then resize once so the program fills the screen.
    wait_and_capture(&mut cx, window, "ready", |rows, _| rows[0] == "ready");
    support::resize(&mut cx, window, size(px(850.0), px(560.0)));
    draw(&mut cx, window);
    advance(
        &mut cx,
        kimbo::term_view::RESIZE_DEBOUNCE + Duration::from_millis(10),
    );
    let (cols0, rows0) = engine_size(&mut cx, window);
    assert_eq!((cols0, rows0), fitted_grid(&mut cx, window));
    let before = wait_and_capture(&mut cx, window, "the first redraw", |rows, _| {
        rows[0] == format!("{rows0} {cols0}")
            && rows.get(1).is_some_and(|r| r.starts_with("winch "))
            && rows.last().is_some_and(|r| r.starts_with("stale row"))
    });
    // How many SIGWINCHs so far (one or two: the fit on open may have come
    // after the trap); the drag must add exactly one.
    let winches: u32 = screen(&mut cx, window)[1]
        .trim_start_matches("winch ")
        .parse()
        .expect("a count");
    let expected = format!("winch {}", winches + 1);
    std::fs::write(support::test_home("resize").join("clean"), b"").expect("marker file");
    assert_eq!(screen(&mut cx, window)[0], format!("{rows0} {cols0}"));
    let scale = scale_factor(&mut cx, window);
    let background = hex(theme().bg);
    let last_row = cell(&mut cx, window, 0, rows0 - 1);
    assert!(
        ink(&before, scale, last_row, background) > 0,
        "sanity: the stale rows are drawn before the resize"
    );

    // A drag: two sizes, the second within the debounce of the first.
    support::resize(&mut cx, window, size(px(800.0), px(500.0)));
    draw(&mut cx, window);
    advance(&mut cx, Duration::from_millis(30));
    support::resize(&mut cx, window, size(px(700.0), px(450.0)));
    draw(&mut cx, window);
    advance(&mut cx, Duration::from_millis(30));
    assert_eq!(
        engine_size(&mut cx, window),
        (cols0, rows0),
        "no resize before the size settled for 50 ms"
    );
    advance(&mut cx, Duration::from_millis(30));
    let (cols, rows) = fitted_grid(&mut cx, window);
    assert!(cols < cols0 && rows < rows0, "the grid shrank");
    assert_eq!(engine_size(&mut cx, window), (cols, rows));

    let after = wait_and_capture(&mut cx, window, "the redraw after the resize", |rows, _| {
        rows.get(1) == Some(&expected)
    });
    let text = screen(&mut cx, window);
    assert_eq!(
        text[0],
        format!("{rows} {cols}"),
        "the program sees the new size"
    );
    // One resize for the whole drag: no further SIGWINCH comes.
    std::thread::sleep(Duration::from_millis(400));
    draw(&mut cx, window);
    assert_eq!(
        screen(&mut cx, window)[1],
        expected,
        "one SIGWINCH per drag"
    );

    for row in 0..2 {
        let first = cell(&mut cx, window, 0, row);
        assert!(
            ink(&after, scale, first, background) > 0,
            "row {row} is drawn"
        );
    }
    // Everything else is background: the rest of the new grid, and the
    // strip right of and below it (down to the status bar's line), where
    // the old grid's rows were.
    let viewport = cx
        .update_window(window.into(), |_, window, _| window.viewport_size())
        .expect("window open");
    let status_line = px(kimbo::look::metrics::status_line_y(f32::from(
        viewport.height,
    )));
    let origin = cell(&mut cx, window, 0, 0).origin;
    let third = cell(&mut cx, window, 0, 2).origin;
    let rest = Bounds::new(
        third,
        gpui::size(viewport.width - origin.x, status_line - third.y),
    );
    assert_cell_is(&after, scale, rest, background, "rows 2 and below");
    let text_end = cell(&mut cx, window, 12, 0).origin;
    let right = Bounds::new(
        text_end,
        gpui::size(viewport.width - text_end.x, third.y - origin.y),
    );
    assert_cell_is(&after, scale, right, background, "right of the two lines");
}

/// The program in the hold test: for each line it reads, it begins a
/// synchronized update and changes the text on row 0 (`old`, then `new`,
/// then `two`) without ever ending it. It begins the update again every
/// 100 ms for 0.6 s, which keeps alacritty's own 150 ms limit from ending
/// it while the frame is checked; kimbo-vt holds until the renderer gives
/// up.
const HOLD_SCRIPT: &str = r#"stty -echo; printf '\033[?25lold'
for t in new two; do
  read l
  printf '\033[?2026h\r%s' "$t"
  i=0; while [ "$i" -lt 6 ]; do sleep 0.1; printf '\033[?2026h'; i=$((i+1)); done
done
while :; do sleep 1; done"#;

/// Bytes the program writes when a hold begins.
const HOLD_BYTES: u64 = b"\x1b[?2026h\rnew".len() as u64;

/// One hold of the hold test: the program begins a hold and writes `text`
/// over the frame `before` shows. Checks the frame stays `before` until the
/// view's 1 s timeout, then shows `text`; returns that frame.
fn hold_then_time_out(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    before: &RgbaImage,
    old: &str,
    text: &str,
) -> RgbaImage {
    let view = view(cx, window);
    let kimbo_vt = kimbo::engine::EngineKind::from_env() == kimbo::engine::EngineKind::KimboVt;
    let synchronized =
        |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).pane().engine().synchronized());
    let fed = |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).pane().bytes_fed());

    let fed_before = fed(cx);
    let started = Instant::now();
    cx.update(|cx| view.read(cx).pane().write(b"go\n"));
    let deadline = started + OUTPUT_WAIT;
    while !(synchronized(cx) && fed(cx) >= fed_before + HOLD_BYTES) {
        assert!(Instant::now() < deadline, "the hold for {text} never began");
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
    if kimbo_vt {
        // kimbo-vt keeps processing during a hold: drawing now would show it.
        assert_eq!(screen(cx, window)[0], text, "the engine has the new text");
    }
    let held = capture(cx, window);
    assert!(
        held.as_raw() == before.as_raw(),
        "the frame is unchanged during the hold for {text}"
    );
    // 0.9 s into the hold (test clock) the frame is still the old one.
    advance(cx, Duration::from_millis(900));
    let later = capture(cx, window);
    assert!(
        synchronized(cx),
        "the hold was still on for both checks (a loaded machine can miss alacritty's window: rerun at load < 4)"
    );
    assert!(
        later.as_raw() == before.as_raw(),
        "the frame is unchanged 0.9 s into the hold for {text}"
    );

    // alacritty's hold ends 150 ms after the program's last begin, at the
    // next call; wait that out in real time too. The program's last output
    // comes at about 0.6 s; polling draws the frames that output wakes
    // while alacritty still holds, so from then on nothing but the view's
    // timer can wake the view.
    while started.elapsed() < Duration::from_millis(1100) {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| view.read(cx).visible_text())[0],
        old,
        "no frame drew {text} before the timer (on alacritty a poll stalled past its 150 ms: rerun at load < 4)"
    );
    let frames = cx.update(|cx| view.read(cx).frames_drawn());
    advance(cx, Duration::from_millis(200));
    assert!(
        cx.update(|cx| view.read(cx).frames_drawn()) > frames,
        "the view's own timer drew a frame at 1 s, with no output to wake it"
    );
    assert_eq!(
        cx.update(|cx| view.read(cx).visible_text())[0],
        text,
        "the timed out frame shows the new text"
    );
    assert!(
        !synchronized(cx),
        "the view ended the hold in the engine (the program never did)"
    );
    let after = capture(cx, window);
    let scale = scale_factor(cx, window);
    for col in 0..3 {
        let bounds = cell(cx, window, col, 0);
        let changed = inner_pixels(before, scale, bounds)
            .iter()
            .zip(inner_pixels(&after, scale, bounds))
            .filter(|(a, b)| a.2 != b.2)
            .count();
        assert!(changed > 0, "cell ({col}, 0) shows {text}");
    }
    after
}

/// Turns the badge off: it lives (moods, motion, bubbles on the clock), so
/// tests that compare whole frames across time leave it out.
fn without_mascot(cx: &mut HeadlessAppContext) {
    cx.update(|cx| {
        let mut look = kimbo::look::current(cx).clone();
        look.mascot.enabled = false;
        kimbo::look::install(cx, look);
    });
}

/// While the program holds synchronized output, the view keeps its last
/// frame although the engine already has new text; 1 s after the hold
/// began it draws anyway, woken by its own timer, with no further output,
/// and ends the hold. A second hold after the timed out one is honoured
/// the same way.
fn synchronized_output_holds_last_frame_then_times_out() {
    let mut cx = headless();
    without_mascot(&mut cx);
    launch_script(&mut cx, "hold", 20, 4, HOLD_SCRIPT);
    let window = open(&mut cx);
    activate(&mut cx, window);
    assert_fitted_on_open(&mut cx, window);
    let before = wait_and_capture(&mut cx, window, "old", |rows, _| rows[0] == "old");
    let first = hold_then_time_out(&mut cx, window, &before, "old", "new");
    hold_then_time_out(&mut cx, window, &first, "new", "two");
}

/// 5,000 coloured lines, then nothing more (the pane stays open).
const COLOUR_FILL_SCRIPT: &str = r#"stty -echo; awk 'BEGIN { for (i = 1; i <= 5000; i++) printf "\033[3%dm%05d \033[4%dmcolour\033[0m row\n", i % 8, i, (i + 3) % 8 }'; exec cat >/dev/null"#;

/// Review Focus 5: a tab that was hidden and hibernated draws exactly the
/// same pixels when it comes back. The tab is scrolled 100 rows back into
/// its history, so the frame after the round trip is read from the
/// compressed pages (kimbo-vt) and the viewport must find the same rows.
fn hidden_tab_comes_back_pixel_identical() {
    let mut cx = headless();
    without_mascot(&mut cx);
    let mut launch = TerminalLaunch::isolated_sh(support::test_home("hibernate-a"));
    launch.pane.cols = 40;
    launch.pane.rows = 12;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        COLOUR_FILL_SCRIPT.into(),
    ]);
    launch.font = Some(font(14.0));
    launch.fit_to_window = false;
    cx.update(|cx| cx.set_global(launch));
    let window = open(&mut cx);
    activate(&mut cx, window);
    let first = view(&mut cx, window);
    wait_and_capture(&mut cx, window, "05000", |rows, _| {
        rows.iter().any(|r| r.starts_with("05000"))
    });

    // A second tab, then the first in front again: both captures below
    // show the same tab strip.
    let mut other = TerminalLaunch::isolated_sh(support::test_home("hibernate-b"));
    other.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "exec cat >/dev/null".into(),
    ]);
    other.fit_to_window = false;
    cx.update(|cx| cx.set_global(other));
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_action(Box::new(kimbo::NewTab), cx)
    })
    .expect("window open");
    cx.run_until_parked();
    let tabs = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| {
            let root = window.read(cx).expect("window open");
            (root.tabs().len(), root.tabs().active())
        })
    };
    assert_eq!(tabs(&mut cx), (2, 1), "the new tab is in front");
    let select = |cx: &mut HeadlessAppContext, ix: usize| {
        window
            .update(cx, |root, window, cx| root.activate_tab(ix, window, cx))
            .expect("window open");
        cx.run_until_parked();
    };
    select(&mut cx, 0);
    cx.update(|cx| {
        first.update(cx, |view, cx| {
            view.scroll_lines(100);
            cx.notify();
        })
    });
    draw(&mut cx, window);
    let shown = cx.update(|cx| first.read(cx).visible_text());
    assert!(
        shown[0].starts_with("04890"),
        "100 rows back the top row is 04890: {shown:#?}"
    );
    // At rest, as the tab will be when it comes back: the tab row's
    // motion (the new tab growing in, the fill and ring moving to the tab
    // in front) played out and the scroll's thumb faded out again.
    settle(
        &mut cx,
        window,
        SCROLLBAR_IDLE_HIDE + SCROLLBAR_FADE + Duration::from_millis(20),
    );
    let before = capture(&mut cx, window);
    let memory =
        |cx: &mut HeadlessAppContext| cx.update(|cx| first.read(cx).pane().engine().memory_bytes());
    let memory_before = memory(&mut cx);

    select(&mut cx, 1);
    draw(&mut cx, window);
    assert_eq!(
        cx.update(|cx| first.read(cx).row_cache().len()),
        0,
        "the hidden tab holds no shaped rows"
    );
    advance(&mut cx, Duration::from_secs(7));
    assert!(
        cx.update(|cx| window
            .read(cx)
            .expect("window open")
            .tabs()
            .is_hibernated(0)),
        "the hidden tab hibernated"
    );
    let memory_hibernated = memory(&mut cx);
    println!("hibernated tab engine memory: {memory_before} -> {memory_hibernated} bytes");
    if kimbo::engine::EngineKind::from_env() == kimbo::engine::EngineKind::KimboVt {
        assert!(
            memory_hibernated * 2 < memory_before,
            "kimbo-vt compressed the history: {memory_before} -> {memory_hibernated} bytes"
        );
    }

    select(&mut cx, 0);
    // The first frame back: below the tab row (whose fill and ring are
    // still fading over to tab 1) every pixel is as before.
    let first_back = capture(&mut cx, window);
    assert_eq!(
        cx.update(|cx| first.read(cx).viewport_offset()),
        100,
        "the viewport stayed 100 rows back"
    );
    let scale = scale_factor(&mut cx, window);
    let below_row = (kimbo::look::metrics::TAB_ROW_LINE_Y * scale) as usize;
    let width = before.width() as usize;
    let differing = before
        .pixels()
        .zip(first_back.pixels())
        .skip(below_row * width)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing, 0,
        "{differing} device pixels below the tab row differ in the first frame after hide, hibernate and show"
    );
    // The row settled, the whole window is as before.
    settle(&mut cx, window, TAB_ROW_MOTION);
    let after = capture(&mut cx, window);
    let differing = before
        .pixels()
        .zip(after.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing, 0,
        "{differing} device pixels differ after hide, hibernate and show"
    );
    assert!(before.as_raw() == after.as_raw());
}

/// Longer than the tab row's motion: its slide and its fade.
const TAB_ROW_MOTION: Duration = Duration::from_millis(170);
const _: () = assert!(
    TAB_ROW_MOTION.as_millis() > TAB_SLIDE.as_millis()
        && TAB_ROW_MOTION.as_millis() > TAB_FADE.as_millis()
);

/// Lets motion of up to `by` play out (at least the tab row's): a frame
/// (which starts it), the clock moved on by `by`, a frame.
fn settle(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, by: Duration) {
    draw(cx, window);
    advance(cx, by.max(TAB_ROW_MOTION));
    draw(cx, window);
}

/// Changes the settings inside `window`'s update, so the global observers
/// run (the headless context's plain `update` does not flush them).
fn update_settings(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    change: impl FnOnce(&mut kimbo::settings::model::Settings),
) {
    cx.update_window(window.into(), |_, _, cx| {
        kimbo::settings::update(cx, change)
    })
    .expect("window open");
    cx.run_until_parked();
}

fn family_font(family: &str) -> TerminalFont {
    TerminalFont {
        family: family.into(),
        size: 14.0,
        line_height: 1.2,
    }
}

/// Device pixels of `bounds` that differ between `a` and `b` by more than
/// `levels` in some channel.
fn differing(
    a: &RgbaImage,
    b: &RgbaImage,
    scale: f32,
    bounds: Bounds<Pixels>,
    levels: u8,
) -> usize {
    inner_pixels(a, scale, bounds)
        .into_iter()
        .filter(|(x, y, p)| {
            let q = b.get_pixel(*x, *y).0;
            (0..3).any(|i| p[i].abs_diff(q[i]) > levels)
        })
        .count()
}

/// Cells `from..=to` of row 0 as one rectangle.
fn cells(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    from: u16,
    to: u16,
) -> Bounds<Pixels> {
    let a = cell(cx, window, from, 0);
    let b = cell(cx, window, to, 0);
    Bounds::new(
        a.origin,
        gpui::size(b.origin.x + b.size.width - a.origin.x, a.size.height),
    )
}

/// Geist Mono at 13 px is 7.8 px wide, so cell edges fall between device
/// pixels, and line height 1.6 makes the cell taller than the font's own
/// ink. Block elements and powerline separators fill their cell anyway,
/// as in iTerm2 and Ghostty: a row of `█` is solid red with no seam and no
/// gap above or below, and a `` after two red cells meets them with no
/// fringe, its point reaching the cell's right edge and its corners left
/// clear.
fn block_and_powerline_glyphs_fill_their_cells() {
    let mut cx = headless();
    let geist = TerminalFont {
        family: "Geist Mono".into(),
        size: 13.0,
        line_height: 1.6,
    };
    // Row 0: six red full blocks. Row 1: two red cells, then U+E0B0 in red.
    let format = "\\033[?25l\\033[31m\\342\\226\\210\\342\\226\\210\\342\\226\\210\\342\\226\\210\\342\\226\\210\\342\\226\\210\\033[0m\\n\\033[41m  \\033[0;31m\\356\\202\\260\\033[0m";
    let window = open_term(&mut cx, "cell-glyphs", 20, 4, format, geist);
    let image = wait_and_capture(&mut cx, window, "blocks and a separator", |rows, _| {
        rows[0].starts_with("██████") && rows[1].contains('\u{e0b0}')
    });
    let scale = scale_factor(&mut cx, window);
    let theme = theme();
    let red = hex(theme.ansi[1]);
    let background = hex(theme.bg);
    let width = f32::from(cell(&mut cx, window, 0, 0).size.width) * scale;
    assert!(
        (width - width.round()).abs() > 0.1,
        "setup: the cell is {width} device pixels wide, not a whole number"
    );

    // The blocks: one solid red rectangle, seams and all.
    let first = cell(&mut cx, window, 0, 0);
    let last = cell(&mut cx, window, 5, 0);
    let blocks = Bounds::from_corners(first.origin, last.bottom_right());
    assert_cell_is(&image, scale, blocks, red, "six full blocks");

    // The separator: the red cells reach the edge on the device pixel
    // grid, and the triangle's base stands on it at full height (all but
    // its antialiased corner pixels) with no fringe between them.
    let base = cell(&mut cx, window, 2, 1);
    let edge_x = (f32::from(base.origin.x) * scale).round() as u32;
    let top = (f32::from(base.origin.y) * scale).ceil() as u32;
    let bottom = (f32::from(base.bottom_right().y) * scale).floor() as u32;
    for (x, from, to, what) in [
        (edge_x - 1, top, bottom, "the red cell's last column"),
        (edge_x, top + 2, bottom - 2, "the separator's base"),
    ] {
        for y in from..to {
            let p = image.get_pixel(x, y).0;
            assert!(
                matches(p, red),
                "{what}: device pixel ({x}, {y}) is rgba{p:?}"
            );
        }
    }
    // Its point reaches the right edge of the cell, at mid height.
    let right = (f32::from(base.bottom_right().x) * scale).floor() as u32 - 2;
    let mid = ((f32::from(base.center().y)) * scale).floor() as u32;
    assert_pixel(image.get_pixel(right, mid).0, red, "the separator's point");
    // The corners beside the point are clear.
    assert_pixel(
        image.get_pixel(right, top + 1).0,
        background,
        "top right corner",
    );
    assert_pixel(
        image.get_pixel(right, bottom - 2).0,
        background,
        "bottom right corner",
    );
}

/// With the transparent black background (the default) and the window at
/// half opacity, an SGR 40 cell shows what an empty cell shows; with the
/// setting off it is the palette's opaque black.
fn black_background_shows_the_ground() {
    let mut cx = headless();
    let window = open_term(
        &mut cx,
        "black-bg",
        20,
        4,
        "\\033[?25l\\033[40m    \\033[0m",
        font(14.0),
    );
    update_settings(&mut cx, window, |s| s.prefs.background_opacity = 50);
    let image = wait_and_capture(&mut cx, window, "the black cells", |_, cursor| {
        (cursor.x, cursor.y) == (4, 0)
    });
    let scale = scale_factor(&mut cx, window);
    let empty = centre_pixel(&image, scale, cell(&mut cx, window, 10, 2));
    let black = hex(theme().ansi[0]);
    assert!(
        !matches(empty, black),
        "setup: an empty cell rgba{empty:?} must differ from palette black"
    );
    let probe = cell(&mut cx, window, 1, 0);
    assert_within(
        centre_pixel(&image, scale, probe),
        empty,
        2,
        "SGR 40 cell with transparent black",
    );

    update_settings(&mut cx, window, |s| s.prefs.transparent_black_bg = false);
    let image = capture(&mut cx, window);
    assert_pixel(
        centre_pixel(&image, scale, probe),
        black,
        "SGR 40 cell with the setting off",
    );
}

/// The bundled JetBrainsMono Nerd Font Mono joins "->" (contextual
/// alternates): turning ligatures off redraws the two cells as plain "-"
/// and ">"; "a" and "b" keep their pixels.
fn ligatures_join_and_split_live() {
    let mut cx = headless();
    let family = kimbo::look::fonts::JETBRAINS_NERD_FAMILY;
    let window = open_term(
        &mut cx,
        "ligatures",
        20,
        4,
        "\\033[?25la->b",
        family_font(family),
    );
    let on = wait_and_capture(&mut cx, window, "a->b", |rows, _| rows[0] == "a->b");
    let scale = scale_factor(&mut cx, window);
    update_settings(&mut cx, window, |s| s.config.font.ligatures = false);
    let off = capture(&mut cx, window);
    let arrow = cells(&mut cx, window, 1, 2);
    let changed = differing(&on, &off, scale, arrow, 40);
    assert!(
        changed >= 20,
        "only {changed} pixels of \"->\" differ between ligatures on and off"
    );
    for col in [0, 3] {
        let at = cell(&mut cx, window, col, 0);
        assert_eq!(
            differing(&on, &off, scale, at, 0),
            0,
            "column {col} changed with ligatures"
        );
    }
}

/// Geist Mono's "->" ligature is one glyph one cell wide (standard
/// ligatures): the text after it stays on its own cells.
fn ligature_keeps_later_cells_on_the_grid() {
    let mut cx = headless();
    let window = open_term(
        &mut cx,
        "lig-grid",
        20,
        4,
        "\\033[?25la->b",
        family_font("Geist Mono"),
    );
    let on = wait_and_capture(&mut cx, window, "a->b", |rows, _| rows[0] == "a->b");
    let scale = scale_factor(&mut cx, window);
    update_settings(&mut cx, window, |s| s.config.font.ligatures = false);
    let off = capture(&mut cx, window);
    let arrow = cells(&mut cx, window, 1, 2);
    let changed = differing(&on, &off, scale, arrow, 40);
    assert!(
        changed >= 20,
        "setup: Geist Mono joined \"->\" ({changed} pixels differ)"
    );
    for col in [0, 3] {
        let at = cell(&mut cx, window, col, 0);
        assert_eq!(
            differing(&on, &off, scale, at, 0),
            0,
            "column {col} moved with ligatures on"
        );
    }
}

/// A ligature that ends its run (nothing after it, as `(HEAD -> main)`'s
/// arrow in its own colour) is snapped like any other: Geist Mono's "->"
/// glyph, one cell wide with its ink centred on its origin, sits over its
/// two cells, and the blank cell before it stays blank.
fn ligature_at_the_end_of_a_run_stays_on_its_cells() {
    let mut cx = headless();
    let window = open_term(
        &mut cx,
        "lig-end",
        20,
        4,
        "\\033[?25la ->",
        family_font("Geist Mono"),
    );
    let on = wait_and_capture(&mut cx, window, "a ->", |rows, _| rows[0] == "a ->");
    let scale = scale_factor(&mut cx, window);
    let blank = cell(&mut cx, window, 1, 0);
    assert_eq!(
        ink(&on, scale, blank, hex(theme().bg)),
        0,
        "the arrow's ink reaches into the blank cell before it"
    );
    update_settings(&mut cx, window, |s| s.config.font.ligatures = false);
    let off = capture(&mut cx, window);
    let arrow = cells(&mut cx, window, 2, 2);
    let changed = differing(&on, &off, scale, arrow, 40);
    assert!(
        changed >= 20,
        "setup: Geist Mono joined \"->\" ({changed} pixels differ)"
    );
}

/// A font size change made in window A redraws window B's open pane: its
/// cells grow and its glyph moves.
fn font_change_redraws_open_panes_in_both_windows() {
    let mut cx = headless();
    let a = open_term(&mut cx, "font-a", 20, 4, "\\033[?25lM", font(14.0));
    let b = open_term(&mut cx, "font-b", 20, 4, "\\033[?25lM", font(14.0));
    let before = wait_and_capture(&mut cx, b, "M", |rows, _| rows[0] == "M");
    let scale = scale_factor(&mut cx, b);
    let old = cell(&mut cx, b, 0, 0);
    let ink_before = ink(&before, scale, old, hex(theme().bg));
    assert!(ink_before > 0, "setup: B shows M");
    update_settings(&mut cx, a, |s| s.config.font.size = 18.0);
    let after = capture(&mut cx, b);
    let new = cell(&mut cx, b, 0, 0);
    assert!(
        new.size.width > old.size.width,
        "B's cell stayed {:?} wide (now {:?})",
        old.size.width,
        new.size.width
    );
    let moved = differing(&before, &after, scale, old, 40);
    assert!(moved > 0, "B's glyph did not move");
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 20] = [
        (
            "block_and_powerline_glyphs_fill_their_cells",
            block_and_powerline_glyphs_fill_their_cells,
        ),
        (
            "black_background_shows_the_ground",
            black_background_shows_the_ground,
        ),
        (
            "ligatures_join_and_split_live",
            ligatures_join_and_split_live,
        ),
        (
            "ligature_keeps_later_cells_on_the_grid",
            ligature_keeps_later_cells_on_the_grid,
        ),
        (
            "ligature_at_the_end_of_a_run_stays_on_its_cells",
            ligature_at_the_end_of_a_run_stays_on_its_cells,
        ),
        (
            "font_change_redraws_open_panes_in_both_windows",
            font_change_redraws_open_panes_in_both_windows,
        ),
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
        ("bar_cursor_from_settings", bar_cursor_from_settings),
        (
            "program_background_colour_reaches_pixels",
            program_background_colour_reaches_pixels,
        ),
        (
            "resize_during_alt_screen_redraws_and_resizes_pty",
            resize_during_alt_screen_redraws_and_resizes_pty,
        ),
        (
            "synchronized_output_holds_last_frame_then_times_out",
            synchronized_output_holds_last_frame_then_times_out,
        ),
        (
            "hidden_tab_comes_back_pixel_identical",
            hidden_tab_comes_back_pixel_identical,
        ),
        ("cleared_rows_are_ground", cleared_rows_are_ground),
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
