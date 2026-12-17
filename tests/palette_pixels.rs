//! The command palette on the real Metal renderer: where the scrim, the
//! panel, the rows, the key caps and the chips land and in which colours,
//! in Kimbo Dark and Kimbo Light, at the board's size (1280 x 800) and in
//! the smallest window (600 x 400). The headless Metal context has no
//! debug bounds, so positions come from `look::metrics` and from scanning
//! the captured frame; every claim is a pixel read back from Metal.
//!
//! `harness = false`, same runner as `tests/pane_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;

use gpui::{px, HeadlessAppContext, Keystroke, Pixels, Point, Size, WindowHandle};
use image::RgbaImage;
use kimbo::look::metrics::{
    palette_frame, BOARD_HEIGHT, BOARD_WIDTH, LINE, LIST_ROW_HEIGHT, LIST_ROW_PAD_X,
    PALETTE_CHIP_ROW_HEIGHT, PALETTE_FOOTER_HEIGHT, PALETTE_GROUP_PAD_BOTTOM,
    PALETTE_GROUP_PAD_TOP_FIRST, PALETTE_INPUT_HEIGHT, PALETTE_LIST_PAD, PALETTE_TOP,
    RADIUS_DIALOG,
};
use kimbo::look::{self, Look};
use kimbo::{KimboWindow, TerminalLaunch};
use kimbo_config::look::{builtin, LookTheme};

use support::{activate, assert_within, capture, composite, headless, open, pixel, scale_factor};

const CLEAR: [u8; 4] = [0, 0, 0, 255];
const BOARD: Size<Pixels> = Size {
    width: px(BOARD_WIDTH),
    height: px(BOARD_HEIGHT),
};
const MIN_WINDOW: Size<Pixels> = Size {
    width: px(600.0),
    height: px(400.0),
};

/// The dialog's 1 px edge, inside its bounds.
const EDGE: f32 = 1.0;
/// The label line of a group label (`text::label`, 12 / 18).
const GROUP_LABEL_LINE: f32 = 18.0;
/// The first row's top in the board window with an empty query: dialog top,
/// edge, input row, chip row, divider, list padding, first group label.
const LIST_TOP: f32 = PALETTE_TOP + EDGE + PALETTE_INPUT_HEIGHT + PALETTE_CHIP_ROW_HEIGHT + 1.0;
const ROW0_GROUPED: f32 = LIST_TOP
    + PALETTE_LIST_PAD
    + PALETTE_GROUP_PAD_TOP_FIRST
    + GROUP_LABEL_LINE
    + PALETTE_GROUP_PAD_BOTTOM;
/// The first row's top when the list has no group labels (a query).
const ROW0_FILTERED: f32 = LIST_TOP + PALETTE_LIST_PAD;

fn themes() -> [LookTheme; 2] {
    [
        builtin("kimbo-dark").expect("built in"),
        builtin("kimbo-light").expect("built in"),
    ]
}

fn at(x: f32, y: f32) -> Point<Pixels> {
    gpui::point(px(x), px(y))
}

/// A headless app in `theme`, panes running a quiet `cat`.
fn app_in(theme: &LookTheme, tag: &str) -> HeadlessAppContext {
    let mut cx = headless();
    cx.update(|cx| {
        look::install(
            cx,
            Look {
                theme: theme.clone(),
                ..Look::builtin_default()
            },
        )
    });
    let mut launch = TerminalLaunch::isolated_sh(support::test_home(tag));
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "exec cat >/dev/null".into(),
    ]);
    cx.update(|cx| {
        cx.set_global(launch);
        // These frames check where things rest. The palette now fades
        // and rises in, and its selection fades between rows, on a clock
        // these frames never advance; reduced motion puts them at rest at
        // once (the motion has tests of its own, in settings_pixels and
        // the kit's lib tests).
        cx.set_reduce_motion(true);
    });
    cx
}

/// A window of `size`, active, with its first frame drawn.
fn board(cx: &mut HeadlessAppContext, size: Size<Pixels>) -> WindowHandle<KimboWindow> {
    let window = open(cx);
    activate(cx, window);
    support::resize(cx, window, size);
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

fn open_palette(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) {
    dispatch(cx, window, kimbo::ToggleCommandPalette);
    assert!(
        cx.update(|cx| window.read(cx).expect("window open").palette().is_some()),
        "the palette is open"
    );
}

fn key(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, keys: &str) {
    for k in keys.split_whitespace() {
        let keystroke =
            Keystroke::parse(Box::leak(k.to_string().into_boxed_str())).expect("a keystroke");
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx)
        })
        .expect("window open");
        cx.run_until_parked();
    }
}

/// Types `text` into the focused query field, one key at a time.
fn type_text(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, text: &str) {
    for c in text.chars() {
        key(cx, window, &c.to_string());
    }
}

/// Draws twice, so a scroll the first frame asked for has happened.
fn settled(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> RgbaImage {
    let _ = capture(cx, window);
    capture(cx, window)
}

/// The pixel at logical `(x, y)` plus a quarter pixel, inside the device
/// pixel that holds the logical point.
fn px_at(image: &RgbaImage, scale: f32, x: f32, y: f32) -> [u8; 4] {
    pixel(image, scale, at(x + 0.25, y + 0.25))
}

fn close(a: [u8; 4], b: [u8; 4], levels: u8) -> bool {
    (0..3).all(|i| a[i].abs_diff(b[i]) <= levels)
}

/// The first and last logical row, from `y0` to before `y1`, whose pixel in
/// column `x` is `colour` within `levels`: the vertical extent of a fill.
fn run_in_column(
    image: &RgbaImage,
    scale: f32,
    x: f32,
    y0: f32,
    y1: f32,
    colour: [u8; 4],
    levels: u8,
) -> Option<(f32, f32)> {
    let mut found: Option<(f32, f32)> = None;
    let mut y = y0;
    while y < y1 {
        if close(px_at(image, scale, x, y), colour, levels) {
            found = Some(match found {
                Some((first, _)) => (first, y + 1.0),
                None => (y, y + 1.0),
            });
        }
        y += 1.0;
    }
    found
}

/// The pixel in `[x0, x1) x [y0, y1)` farthest from `ground` (sum of the
/// channel differences), sampled on device pixels.
fn most_contrasting(
    image: &RgbaImage,
    scale: f32,
    (x0, x1): (f32, f32),
    (y0, y1): (f32, f32),
    ground: [u8; 4],
) -> [u8; 4] {
    let step = 1.0 / scale;
    let mut best = ground;
    let distance = |p: [u8; 4]| {
        (0..3)
            .map(|i| u32::from(p[i].abs_diff(ground[i])))
            .sum::<u32>()
    };
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let p = px_at(image, scale, x, y);
            if distance(p) > distance(best) {
                best = p;
            }
            x += step;
        }
        y += step;
    }
    best
}

fn base_under_scrim(t: &kimbo_config::look::Tokens, before: [u8; 4]) -> [u8; 4] {
    composite(t.scrim, before)
}

fn surface_of(t: &kimbo_config::look::Tokens, before: [u8; 4]) -> [u8; 4] {
    composite(t.surface, base_under_scrim(t, before))
}

/// Each test runs for both themes; `body` gets the theme, a fresh app and
/// its board-size window with the palette open.
fn for_themes(
    name: &str,
    size: Size<Pixels>,
    mut body: impl FnMut(&LookTheme, &mut HeadlessAppContext, WindowHandle<KimboWindow>, RgbaImage),
) {
    for theme in themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("{name}-{slug}"));
        let window = board(&mut cx, size);
        let before = capture(&mut cx, window);
        open_palette(&mut cx, window);
        body(&theme, &mut cx, window, before);
    }
}

/// The scrim covers the whole window, title bar included, as a colour
/// over what was there.
fn scrim_covers_the_window() {
    for_themes("scrim", BOARD, |theme, cx, window, before| {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let scale = scale_factor(cx, window);
        let after = capture(cx, window);
        for (x, y) in [(100.0, 700.0), (1200.0, 60.0)] {
            assert_within(
                pixel(&after, scale, at(x, y)),
                composite(t.scrim, pixel(&before, scale, at(x, y))),
                1,
                &format!("{slug}: scrim over ({x}, {y})"),
            );
        }
    });
}

/// The panel is where the board has it: 640 wide, left 320, top 112, and
/// its inside is `surface`.
fn panel_sits_where_the_board_has_it() {
    for_themes("panel", BOARD, |theme, cx, window, before| {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let scale = scale_factor(cx, window);
        let after = capture(cx, window);
        let surface = surface_of(t, pixel(&before, scale, at(860.0, 121.0)));
        assert_within(
            pixel(&after, scale, at(860.0, 121.0)),
            surface,
            1,
            &format!("{slug}: interior pixel (860, 121)"),
        );
        // The edge: the first and last logical column of `surface` along a
        // blank row of the input, then the 1 px edge outside each.
        let y = 150.0;
        let first = (0..1280)
            .map(|x| x as f32)
            .find(|x| close(px_at(&after, scale, *x, y), surface, 1))
            .expect("a surface column");
        let last = (0..1280)
            .rev()
            .map(|x| x as f32)
            .find(|x| close(px_at(&after, scale, *x, y), surface, 1))
            .expect("a surface column");
        assert_eq!(
            (first, last),
            (320.0 + EDGE, 960.0 - EDGE - 1.0),
            "{slug}: the panel's inside spans x 321 to 958 (x 320 to 960 with its edge)"
        );
        // Top and the list: the panel starts at y 112 and the list is 404.
        let top = (0..300)
            .map(|y| y as f32)
            .find(|y| close(px_at(&after, scale, 860.0, *y), surface, 1))
            .expect("a surface row");
        assert_eq!(
            top,
            PALETTE_TOP + EDGE,
            "{slug}: the panel's inside starts at y 113"
        );
    });
}

/// How much of a gpui box shadow covers `p` (0 to 1), as gpui's Metal
/// shadow shader computes it: Raph Levien's blurred rounded rect, blur
/// `s = sigma * sqrt 2` with sigma the shadow's blur radius, for the rect
/// at `origin` of `size` with every corner `radius`.
fn shadow_cover(
    p: (f32, f32),
    origin: (f32, f32),
    size: (f32, f32),
    radius: f32,
    sigma: f32,
) -> f64 {
    fn erf7(x: f64) -> f64 {
        let x = x.clamp(-10.0, 10.0) * (2.0 / std::f64::consts::PI.sqrt());
        let xx = x * x;
        let x = x + (0.24295 + (0.03395 + 0.0104 * xx) * xx) * (x * xx);
        x / (1.0 + x * x).sqrt()
    }
    let (w, h, r) = (f64::from(size.0), f64::from(size.1), f64::from(radius));
    let s = (f64::from(sigma) * 2f64.sqrt()).max(1e-6);
    let min_edge = w.min(h);
    let r0 = (r * r + 1.15 * 1.15 * s * s).sqrt().min(min_edge / 2.0);
    let r1 = (r * r + 4.0 * s * s).sqrt().min(min_edge / 2.0);
    let (hx, hy) = (w / s / 2.0, h / s / 2.0);
    let delta = 1.25 * s * ((-hx * hx).exp() - (-hy * hy).exp());
    let (aw, ah) = (w + delta.min(0.0), h - delta.max(0.0));
    let scale = 0.5 * erf7((aw.max(ah) - 0.5 * r) / s / 2.0);
    let exponent = 2.0 * r1 / r0;
    let centre = (f64::from(origin.0) + w / 2.0, f64::from(origin.1) + h / 2.0);
    let p0 = (
        (f64::from(p.0) - centre.0).abs() - (aw / 2.0 - r1),
        (f64::from(p.1) - centre.1).abs() - (ah / 2.0 - r1),
    );
    let p1 = (p0.0.max(0.0), p0.1.max(0.0));
    let d_pos = if p1.0 > 0.0 && p1.1 > 0.0 {
        (p1.0.powf(exponent) + p1.1.powf(exponent)).powf(1.0 / exponent)
    } else {
        p1.0 + p1.1
    };
    let d = d_pos + p0.0.max(p0.1).min(0.0) - r1;
    scale * (erf7((min_edge + d) / s) - erf7(d / s))
}

/// The panel's corners are round: the pixel just inside the square corner
/// is the ground under the floating layer's shadows, not `surface`.
fn panel_corners_are_round() {
    for_themes("corners", BOARD, |theme, cx, window, before| {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let scale = scale_factor(cx, window);
        let after = capture(cx, window);
        let ground = base_under_scrim(t, pixel(&before, scale, at(322.0, 114.0)));
        let got = pixel(&after, scale, at(322.0, 114.0));
        let surface = surface_of(t, pixel(&before, scale, at(322.0, 114.0)));
        assert!(
            !close(got, surface, 1),
            "{slug}: (322, 114) is surface: the corner is square"
        );
        // The kit's FLOATING_SHADOWS (black, `0 1px 2px` and `0 8px 24px`
        // at 0.3 since 8da8a94e) darken the ground here: the expected pixel
        // is the ground under both, each as gpui covers this device
        // pixel's centre. The 4 % ring reaches 1 px out; this pixel is
        // about 7 px outside the rounded corner, so it has none.
        let (left, width, list) = palette_frame(BOARD_WIDTH, BOARD_HEIGHT);
        let height = PALETTE_INPUT_HEIGHT
            + PALETTE_CHIP_ROW_HEIGHT
            + LINE
            + list
            + PALETTE_FOOTER_HEIGHT
            + 2.0 * EDGE;
        let centre = |v: f32| ((v * scale).floor() + 0.5) / scale;
        let p = (centre(322.0), centre(114.0));
        let keep: f64 = kimbo::ui::tokens::FLOATING_SHADOWS
            .iter()
            .map(|l| {
                let origin = (left, PALETTE_TOP + l.offset_y);
                let cover = shadow_cover(p, origin, (width, height), RADIUS_DIALOG, l.blur);
                1.0 - f64::from(l.alpha) * cover
            })
            .product();
        let shadowed = ground.map(|c| (f64::from(c) * keep).round() as u8);
        let shadowed = [shadowed[0], shadowed[1], shadowed[2], 255];
        assert_within(got, shadowed, 2, &format!("{slug}: the corner pixel"));
        assert!(
            (0..3).all(|i| got[i] <= ground[i] + 1),
            "{slug}: the shadow only darkens: got {got:?} over {ground:?}"
        );
    });
}

/// Row 0 (selected) is `hover` over `surface` with a `raised` key cap
/// inside its 1 px line; row 1 is `surface`. Rows sit where the metrics put
/// them (the fill is scanned in a column and must match).
fn selected_row_and_its_key_caps() {
    for_themes("rows", BOARD, |theme, cx, window, before| {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let scale = scale_factor(cx, window);
        let after = capture(cx, window);
        let surface = surface_of(t, pixel(&before, scale, at(860.0, 121.0)));
        let hover = composite(t.hover, surface);
        let right = 960.0 - EDGE - PALETTE_LIST_PAD;
        let x = right - 140.0;
        let (top, bottom) = run_in_column(&after, scale, x, LIST_TOP, LIST_TOP + 404.0, hover, 1)
            .expect("the selected row is drawn");
        assert_eq!(
            (top, bottom - top),
            (ROW0_GROUPED, LIST_ROW_HEIGHT),
            "{slug}: row 0 sits under the first group label and is 40 high"
        );
        let centre = top + LIST_ROW_HEIGHT / 2.0;
        assert_within(
            px_at(&after, scale, x, centre),
            hover,
            1,
            &format!("{slug}: row 0 fill"),
        );
        assert_within(
            px_at(&after, scale, x, centre + LIST_ROW_HEIGHT),
            surface,
            1,
            &format!("{slug}: row 1 is not selected"),
        );
        // The last key cap of row 0 (⌘T): 20 wide, ending LIST_ROW_PAD_X
        // inside the row. Two pixels in from its left edge is inside the
        // 1 px line.
        let cap_right = right - LIST_ROW_PAD_X;
        let raised = composite(t.raised, hover);
        assert_within(
            px_at(&after, scale, cap_right - 20.0 + 2.0, centre),
            raised,
            1,
            &format!("{slug}: the last key cap's fill"),
        );
        assert_within(
            px_at(&after, scale, cap_right - 20.0 - 1.5, centre),
            hover,
            1,
            &format!("{slug}: the gap between the caps shows the row"),
        );
        assert_within(
            px_at(&after, scale, cap_right - 40.0 - 3.0 + 2.0, centre),
            raised,
            1,
            &format!("{slug}: the first key cap's fill"),
        );
    });
}

/// The selected mode's chip is an `accent` pill, the others a `line-strong`
/// ring over `surface`.
fn chips_show_the_mode() {
    for_themes("chips", BOARD, |theme, cx, window, before| {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let scale = scale_factor(cx, window);
        let after = capture(cx, window);
        let surface = surface_of(t, pixel(&before, scale, at(860.0, 121.0)));
        let centre = PALETTE_TOP + EDGE + PALETTE_INPUT_HEIGHT + 15.0;
        let commands_left = 320.0 + EDGE + 18.0;
        assert_within(
            px_at(&after, scale, commands_left + 6.0, centre),
            composite(t.accent, surface),
            1,
            &format!("{slug}: the Commands chip is accent"),
        );
        // The ring edges along the chip row: vertical 1 px lines in
        // `line-strong` (checked on three rows near the centre, so text
        // does not count): Projects left and right, Tabs left and right.
        let ring = composite(t.line_strong, surface);
        let mut edges: Vec<f32> = Vec::new();
        let mut x = commands_left + 40.0;
        // Stops short of the dialog's own right edge at x 959.
        while x < 950.0 {
            let on_ring = [-1.0, 0.0, 1.0]
                .iter()
                .all(|dy| close(px_at(&after, scale, x, centre + dy), ring, 2));
            if on_ring && edges.last().is_none_or(|last| x - last > 1.0) {
                edges.push(x);
            }
            x += 0.5;
        }
        // A glyph stem can look like a ring edge. The Tabs chip's left edge
        // is the one 6 px (the chip gap) plus its own 1 px after the
        // Projects chip's right ring starts.
        let tabs_left = edges
            .windows(2)
            .find(|pair| (6.5..=8.0).contains(&(pair[1] - pair[0])))
            .map(|pair| pair[1])
            .unwrap_or_else(|| panic!("{slug}: no chip gap between ring edges {edges:?}"));
        assert_within(
            px_at(&after, scale, tabs_left, centre),
            ring,
            2,
            &format!("{slug}: the Tabs chip's ring"),
        );
        assert_within(
            px_at(&after, scale, tabs_left + 6.0, centre),
            surface,
            1,
            &format!("{slug}: the Tabs chip is not filled"),
        );
    });
}

/// The divider above the list and the footer's top line are each one
/// `line` pixel row over `surface`.
fn footer_and_divider_lines() {
    for_themes("lines", BOARD, |theme, cx, window, before| {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let scale = scale_factor(cx, window);
        let after = capture(cx, window);
        let surface = surface_of(t, pixel(&before, scale, at(860.0, 121.0)));
        let line = composite(t.line, surface);
        let x = 700.0;
        assert_within(
            px_at(&after, scale, x, LIST_TOP - 1.0),
            line,
            1,
            &format!("{slug}: the divider above the list"),
        );
        assert_within(
            px_at(&after, scale, x, LIST_TOP - 3.0),
            surface,
            1,
            &format!("{slug}: surface above the divider"),
        );
        let footer = LIST_TOP + 404.0;
        assert_within(
            px_at(&after, scale, x, footer),
            line,
            1,
            &format!("{slug}: the footer's top line"),
        );
        assert_within(
            px_at(&after, scale, x, footer - 1.0),
            surface,
            1,
            &format!("{slug}: surface above the footer line"),
        );
    });
}

/// The empty field shows the placeholder in `fg-3`; typed text is `fg`.
fn query_and_placeholder_ink() {
    for_themes("ink", BOARD, |theme, cx, window, before| {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let scale = scale_factor(cx, window);
        let surface = surface_of(t, pixel(&before, scale, at(860.0, 121.0)));
        // The field: after the 18 px icon and 12 px gap, one 24 px line.
        let x0 = 320.0 + EDGE + 22.0 + 18.0 + 12.0;
        // Past the caret (a 1 px `fg` bar at the field's left edge).
        let field = (x0 + 3.0, x0 + 200.0);
        let rows = (PALETTE_TOP + EDGE + 18.0, PALETTE_TOP + EDGE + 18.0 + 24.0);
        let empty = capture(cx, window);
        assert_within(
            most_contrasting(&empty, scale, field, rows, surface),
            composite(t.fg_3, surface),
            24,
            &format!("{slug}: the placeholder is fg-3"),
        );
        type_text(cx, window, "new");
        let typed = capture(cx, window);
        assert_within(
            most_contrasting(&typed, scale, field, rows, surface),
            composite(t.fg, surface),
            24,
            &format!("{slug}: typed text is fg"),
        );
    });
}

/// A command without a handler draws dimmed in `fg-3`; with one, in `fg`.
fn dimmed_rows_draw_in_fg3() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let mut cx = app_in(&theme, &format!("dimmed-{slug}"));
        let window = board(&mut cx, BOARD);
        let before = capture(&mut cx, window);
        open_palette(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        type_text(&mut cx, window, "copy");
        let first = cx.update(|cx| {
            let palette = window
                .read(cx)
                .expect("window open")
                .palette()
                .expect("open");
            palette.read(cx).labels().first().map(|l| l.to_string())
        });
        assert_eq!(first.as_deref(), Some("Copy selection"), "{slug}: row 0");
        let surface = surface_of(t, pixel(&before, scale, at(860.0, 121.0)));
        let hover = composite(t.hover, surface);
        // Row 0 is "Copy selection" (selected, so `hover` behind its label).
        // Its handler applies only while text is selected, so with nothing
        // selected it is unavailable.
        // Its label starts after the 12 px padding, 16 px icon and 12 px gap.
        let x0 = 320.0 + EDGE + PALETTE_LIST_PAD + LIST_ROW_PAD_X + 16.0 + 12.0;
        let label = (x0, x0 + 90.0);
        let rows = (ROW0_FILTERED + 10.0, ROW0_FILTERED + 30.0);
        let dimmed = settled(&mut cx, window);
        assert_within(
            pixel(&dimmed, scale, at(x0 + 400.0, ROW0_FILTERED + 20.0)),
            hover,
            1,
            &format!("{slug}: row 0 is the selected row"),
        );
        assert_within(
            most_contrasting(&dimmed, scale, label, rows, hover),
            composite(t.fg_3, hover),
            24,
            &format!("{slug}: no handler, the label is fg-3"),
        );
        cx.update(|cx| {
            cx.on_action(|_: &kimbo::Copy, _| {});
        });
        let live = settled(&mut cx, window);
        assert_within(
            most_contrasting(&live, scale, label, rows, hover),
            composite(t.fg, hover),
            24,
            &format!("{slug}: with a handler, the label is fg"),
        );
    }
}

/// Review Focus 2: in the smallest window the panel keeps a 16 px margin,
/// its list shrinks and scrolls, and the last row, reached with the arrow
/// key, is fully visible and drawn selected.
fn palette_fits_the_min_window_and_keeps_selection_visible() {
    for_themes("minwin", MIN_WINDOW, |theme, cx, window, before| {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let scale = scale_factor(cx, window);
        let after = capture(cx, window);
        let surface = surface_of(t, pixel(&before, scale, at(300.0, 121.0)));
        let line = composite(t.line, surface);
        let y = 150.0;
        let first = (0..600)
            .map(|x| x as f32)
            .find(|x| close(px_at(&after, scale, *x, y), surface, 1))
            .expect("a surface column");
        let last = (0..600)
            .rev()
            .map(|x| x as f32)
            .find(|x| close(px_at(&after, scale, *x, y), surface, 1))
            .expect("a surface column");
        // Panel left 16 (edge at 16, inside from 17), width 568 (to 584).
        assert_eq!(first, 16.0 + EDGE, "{slug}: left margin 16");
        assert_eq!(last, 584.0 - EDGE - 1.0, "{slug}: right margin 16");
        // The bottom: the last `surface` row of a blank column, then the
        // 1 px edge, must end at or above 400 - 16.
        let x = 300.0;
        let last_surface = (0..400)
            .rev()
            .map(|y| y as f32)
            .find(|y| close(px_at(&after, scale, x, *y), surface, 1))
            .expect("a surface row");
        let panel_bottom = last_surface + 1.0 + EDGE;
        assert!(
            panel_bottom <= 400.0 - 16.0,
            "{slug}: the panel ends at y {panel_bottom}, below the 16 px margin (y 384)"
        );
        // The list: from the divider to the footer's top line.
        let footer_line = (LIST_TOP as i32 + 1..400)
            .map(|y| y as f32)
            .find(|y| close(px_at(&after, scale, x, *y), line, 1))
            .expect("the footer's top line");
        assert_eq!(
            footer_line - LIST_TOP,
            129.0,
            "{slug}: the list is 129 high"
        );
        // Arrow to the last row; it must be selected, drawn whole and
        // inside the list.
        let rows = cx.update(|cx| {
            window
                .read(cx)
                .expect("window open")
                .palette()
                .expect("open")
                .read(cx)
                .labels()
                .len()
        });
        for _ in 0..rows - 1 {
            key(cx, window, "down");
        }
        let scrolled = settled(cx, window);
        let hover = composite(t.hover, surface);
        let probe = 584.0 - EDGE - PALETTE_LIST_PAD - 60.0;
        let (top, bottom) = run_in_column(&scrolled, scale, probe, LIST_TOP, footer_line, hover, 1)
            .expect("the selected row is drawn");
        assert_eq!(
            bottom - top,
            LIST_ROW_HEIGHT,
            "{slug}: the selected last row is drawn whole ({top} to {bottom})"
        );
        assert!(
            top >= LIST_TOP && bottom <= footer_line,
            "{slug}: the selected row ({top} to {bottom}) is inside the list ({LIST_TOP} to {footer_line})"
        );
    });
}

/// A theme switch recolours a palette that is open in a window the switch
/// did not start from.
fn theme_switch_recolours_an_open_palette_in_both_windows() {
    let [dark, light] = themes();
    let mut cx = app_in(&dark, "switch");
    let a = board(&mut cx, BOARD);
    let b = board(&mut cx, BOARD);
    let before_b = capture(&mut cx, b);
    open_palette(&mut cx, a);
    open_palette(&mut cx, b);
    activate(&mut cx, a);
    let scale = scale_factor(&mut cx, b);
    let tb = &dark.tokens;
    let dark_surface = surface_of(tb, pixel(&before_b, scale, at(860.0, 121.0)));
    assert_within(
        pixel(&capture(&mut cx, b), scale, at(860.0, 121.0)),
        dark_surface,
        1,
        "dark: B's panel before the switch",
    );
    cx.update(|cx| look::set_theme(cx, light.clone()));
    cx.run_until_parked();
    let t = &light.tokens;
    let image = capture(&mut cx, b);
    // B was not touched: its ground is the light window under the light scrim.
    let ground = composite(t.bg, CLEAR);
    let surface = composite(t.surface, composite(t.scrim, ground));
    assert_within(
        pixel(&image, scale, at(860.0, 121.0)),
        surface,
        1,
        "light: B's panel interior after the switch",
    );
    assert_within(
        px_at(&image, scale, 811.0, ROW0_GROUPED + 20.0),
        composite(t.hover, surface),
        1,
        "light: B's selected row after the switch",
    );
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 10] = [
        ("scrim_covers_the_window", scrim_covers_the_window),
        (
            "panel_sits_where_the_board_has_it",
            panel_sits_where_the_board_has_it,
        ),
        ("panel_corners_are_round", panel_corners_are_round),
        (
            "selected_row_and_its_key_caps",
            selected_row_and_its_key_caps,
        ),
        ("chips_show_the_mode", chips_show_the_mode),
        ("footer_and_divider_lines", footer_and_divider_lines),
        ("query_and_placeholder_ink", query_and_placeholder_ink),
        ("dimmed_rows_draw_in_fg3", dimmed_rows_draw_in_fg3),
        (
            "palette_fits_the_min_window_and_keeps_selection_visible",
            palette_fits_the_min_window_and_keeps_selection_visible,
        ),
        (
            "theme_switch_recolours_an_open_palette_in_both_windows",
            theme_switch_recolours_an_open_palette_in_both_windows,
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
