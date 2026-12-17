//! The pane look on the real Metal renderer: the divider
//! is one `line` hairline over the shared ground, the focused pane's head
//! has the dot, and the panes that are not focused draw their text, cells
//! and cursor at `UNFOCUSED_PANE_OPACITY` over a ground that is not dimmed.
//! Every check reads back pixels; nothing is stubbed.
//!
//! `harness = false`, same runner as `tests/look_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;

use gpui::{px, Bounds, Entity, HeadlessAppContext, Pixels, WindowHandle};
use image::RgbaImage;
use kimbo::look::metrics::{
    status_line_y, BOARD_HEIGHT, BOARD_WIDTH, PANE_DIVIDER, PANE_DOT, PANE_HEAD_HEIGHT,
    PANE_HEAD_PAD_X, PANE_RING_ALPHA, PANE_RING_FADE_MS, PANE_TOP, UNFOCUSED_PANE_OPACITY,
};
use kimbo::look::{self, Look};
use kimbo::panes::PaneId;
use kimbo::{KimboWindow, TerminalLaunch, TerminalView};
use kimbo_config::look::{builtin, Color, LookTheme};

use support::{activate, assert_within, capture, composite, headless, open, pixel, scale_factor};

/// Each pane prints two full blocks in the `white` ANSI colour (index 7)
/// and a space, then waits; its cursor rests on cell (3, 0), clear of the
/// blocks' antialiased right edge.
const SCRIPT: &str = "printf '%s' \"$0\"; exec cat >/dev/null";
const BLOCKS: &str = "\x1b[37m\u{2588}\u{2588}\x1b[0m ";
const CURSOR_COL: u16 = 3;
const WHITE: usize = 7;

const CLEAR: [u8; 4] = [0, 0, 0, 255];
const BOARD: gpui::Size<Pixels> = gpui::Size {
    width: px(BOARD_WIDTH),
    height: px(BOARD_HEIGHT),
};
/// A split right at 1280 px: the first pane takes 640 px, the line the
/// next one.
const DIVIDER_X: f32 = BOARD_WIDTH / 2.0;
const RIGHT_LEFT: f32 = DIVIDER_X + PANE_DIVIDER;

fn themes() -> [LookTheme; 2] {
    [
        builtin("kimbo-dark").expect("built in"),
        builtin("kimbo-light").expect("built in"),
    ]
}

/// Logical point `(x, y)`.
fn at(x: f32, y: f32) -> gpui::Point<Pixels> {
    gpui::point(px(x), px(y))
}

/// Lets the outline's fade (`PANE_RING_FADE_MS`, started by the frame
/// just drawn) run to its end. Animations run on the app's clock, which in
/// a headless app is the test clock: real time passing does not move it.
fn settle_the_outline(cx: &mut HeadlessAppContext) {
    cx.advance_clock(std::time::Duration::from_millis(PANE_RING_FADE_MS + 50));
}

/// `c` with its alpha multiplied by the unfocused pane opacity.
fn dimmed(c: Color) -> Color {
    Color {
        a: (f32::from(c.a) * UNFOCUSED_PANE_OPACITY).round() as u8,
        ..c
    }
}

/// A headless app in `theme` whose panes all print [`BLOCKS`].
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
        SCRIPT.into(),
        BLOCKS.into(),
    ]);
    cx.update(|cx| cx.set_global(launch));
    cx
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

fn ids(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> Vec<PaneId> {
    cx.update(|cx| window.read(cx).expect("window open").tabs().panes(0).ids())
}

fn focused(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> PaneId {
    cx.update(|cx| {
        window
            .read(cx)
            .expect("window open")
            .tabs()
            .panes(0)
            .active()
    })
}

fn pane_view(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    id: PaneId,
) -> Entity<TerminalView> {
    cx.update(|cx| {
        window
            .read(cx)
            .expect("window open")
            .tabs()
            .panes(0)
            .view(id)
            .expect("pane exists")
            .clone()
    })
}

/// Opens a 1280 x 800 window, splits it with `action` and waits until both
/// panes show their blocks. Returns the window and its panes in tree
/// order (the second one is focused).
fn split_window(
    cx: &mut HeadlessAppContext,
    action: impl gpui::Action,
) -> (WindowHandle<KimboWindow>, [Entity<TerminalView>; 2]) {
    let window = open(cx);
    activate(cx, window);
    support::resize(cx, window, BOARD);
    dispatch(cx, window, action);
    let ids = ids(cx, window);
    assert_eq!(ids.len(), 2, "the split made two panes");
    assert_eq!(focused(cx, window), ids[1], "the new pane is focused");
    let views = [pane_view(cx, window, ids[0]), pane_view(cx, window, ids[1])];
    wait_for_blocks(cx, window, &views);
    (window, views)
}

/// Draws frames until every view in `views` shows the blocks, its cursor
/// on (`CURSOR_COL`, 0).
fn wait_for_blocks(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    views: &[Entity<TerminalView>],
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let _ = capture(cx, window);
        let ready = views.iter().all(|view| {
            cx.update(|cx| {
                let view = view.read(cx);
                let cursor = view.pane().engine().cursor();
                view.visible_text()
                    .first()
                    .is_some_and(|row| row.starts_with("\u{2588}\u{2588}"))
                    && (cursor.x, cursor.y) == (CURSOR_COL, 0)
            })
        });
        if ready {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the panes never showed their blocks"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn cell(cx: &mut HeadlessAppContext, view: &Entity<TerminalView>, col: u16) -> Bounds<Pixels> {
    cx.update(|cx| view.read(cx).cell_bounds(col, 0))
        .expect("a frame was drawn")
}

/// The centre pixel of block cell 0 of `view`.
fn block(
    cx: &mut HeadlessAppContext,
    view: &Entity<TerminalView>,
    image: &RgbaImage,
    scale: f32,
) -> [u8; 4] {
    let bounds = cell(cx, view, 0);
    pixel(image, scale, bounds.center())
}

/// A ground cell of `view` far from its text and cursor.
fn ground(
    cx: &mut HeadlessAppContext,
    view: &Entity<TerminalView>,
    image: &RgbaImage,
    scale: f32,
) -> [u8; 4] {
    let bounds = cx
        .update(|cx| view.read(cx).cell_bounds(20, 6))
        .expect("a frame was drawn");
    pixel(image, scale, bounds.center())
}

/// The head dot's centre of the pane whose left edge is at `left`.
fn dot_centre(left: f32) -> gpui::Point<Pixels> {
    at(
        left + PANE_HEAD_PAD_X + PANE_DOT / 2.0,
        PANE_TOP + PANE_HEAD_HEIGHT / 2.0,
    )
}

fn distance(p: [u8; 4], q: [u8; 4]) -> u32 {
    (0..3).map(|i| u32::from(p[i].abs_diff(q[i]))).sum()
}

/// The pixel in `region` farthest from `ground`: the core of a glyph stem.
fn strongest_ink(
    image: &RgbaImage,
    scale: f32,
    region: Bounds<Pixels>,
    ground: [u8; 4],
) -> [u8; 4] {
    let x0 = (f32::from(region.origin.x) * scale).ceil() as u32;
    let y0 = (f32::from(region.origin.y) * scale).ceil() as u32;
    let x1 = (f32::from(region.origin.x + region.size.width) * scale).floor() as u32;
    let y1 = (f32::from(region.origin.y + region.size.height) * scale).floor() as u32;
    let mut best = ground;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y).0;
            if distance(p, ground) > distance(best, ground) {
                best = p;
            }
        }
    }
    best
}

/// The text region of the head of the pane whose left edge is at `left`,
/// for a head without the dot (its name starts at the padding).
fn head_text(left: f32) -> Bounds<Pixels> {
    Bounds::new(
        at(left + PANE_HEAD_PAD_X - 4.0, PANE_TOP + 4.0),
        gpui::size(px(80.0), px(PANE_HEAD_HEIGHT - 8.0)),
    )
}

// ---------------------------------------------------------------------------

/// The divider is one logical pixel of `line` over the ground; the pixel
/// on the unfocused pane's side is its ground, the one on the focused
/// pane's side its outline (`accent`).
fn divider_is_one_line_px() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let line = composite(t.line, bg);

        let mut cx = app_in(&theme, &format!("line-right-{slug}"));
        let (window, _) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        // The split fades the outline in.
        settle_the_outline(&mut cx);
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, at(DIVIDER_X, 400.0)),
            line,
            1,
            &format!("{slug}: right split, the divider at x 640"),
        );
        assert_within(
            pixel(&image, scale, at(DIVIDER_X - 1.0, 400.0)),
            bg,
            1,
            &format!("{slug}: right split, the ground left of the divider"),
        );
        assert_within(
            pixel(&image, scale, at(DIVIDER_X + 1.0, 400.0)),
            composite(tinted(t.accent, PANE_RING_ALPHA), bg),
            1,
            &format!("{slug}: right split, the focused pane's outline right of it"),
        );

        let mut cx = app_in(&theme, &format!("line-down-{slug}"));
        let (window, _) = split_window(&mut cx, kimbo::SplitDown);
        settle_the_outline(&mut cx);
        let image = capture(&mut cx, window);
        let content_bottom = status_line_y(BOARD_HEIGHT);
        let expected = PANE_TOP + (content_bottom - PANE_TOP) / 2.0;
        let mut rows = Vec::new();
        for y in 380..=480 {
            let p = pixel(&image, scale, at(300.0, y as f32));
            if (0..3).all(|i| p[i].abs_diff(line[i]) <= 1) {
                rows.push(y);
            }
        }
        assert_eq!(
            rows.len(),
            1,
            "{slug}: down split, rows in line colour at x 300: {rows:?}"
        );
        let y = rows[0] as f32;
        assert!(
            (y - expected).abs() <= 1.0,
            "{slug}: down split, the divider row {y} is not within 1 px of {expected}"
        );
        assert_within(
            pixel(&image, scale, at(300.0, y - 1.0)),
            bg,
            1,
            &format!("{slug}: down split, the ground above the divider"),
        );
        assert_within(
            pixel(&image, scale, at(300.0, y + 1.0)),
            composite(tinted(t.accent, PANE_RING_ALPHA), bg),
            1,
            &format!("{slug}: down split, the focused pane's outline below it"),
        );
    }
}

/// Only the focused pane's head shows the dot.
fn focused_head_has_dot_unfocused_has_none() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("dot-{slug}"));
        let (window, _) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, dot_centre(RIGHT_LEFT)),
            composite(t.fg, bg),
            1,
            &format!("{slug}: the focused (right) pane's head dot"),
        );
        assert_within(
            pixel(&image, scale, dot_centre(0.0)),
            bg,
            1,
            &format!("{slug}: no dot in the unfocused (left) pane's head"),
        );
    }
}

/// The unfocused pane's text is drawn at the unfocused opacity; the
/// ground of both panes is the same `bg`.
fn unfocused_pane_text_is_dimmed_ground_is_not() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("dim-{slug}"));
        let (window, [left, right]) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        let image = capture(&mut cx, window);
        assert_within(
            block(&mut cx, &right, &image, scale),
            composite(t.ansi[WHITE], CLEAR),
            1,
            &format!("{slug}: the focused pane's block"),
        );
        assert_within(
            block(&mut cx, &left, &image, scale),
            composite(dimmed(t.ansi[WHITE]), bg),
            1,
            &format!("{slug}: the unfocused pane's block"),
        );
        for (name, view) in [("focused", &right), ("unfocused", &left)] {
            assert_within(
                ground(&mut cx, view, &image, scale),
                bg,
                0,
                &format!("{slug}: the {name} pane's ground"),
            );
        }
    }
}

/// The unfocused pane's block cursor is a dimmed `fg-3` outline; the
/// focused pane's is a filled block in `cursor`.
fn unfocused_pane_cursor_is_fg3_outline() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("cursor-{slug}"));
        let (window, [left, right]) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        let image = capture(&mut cx, window);
        let unfocused = cell(&mut cx, &left, CURSOR_COL);
        assert_within(
            pixel(
                &image,
                scale,
                gpui::point(unfocused.origin.x + px(0.25), unfocused.center().y),
            ),
            composite(dimmed(t.fg_3), bg),
            1,
            &format!("{slug}: the unfocused cursor's left edge"),
        );
        assert_within(
            pixel(&image, scale, unfocused.center()),
            bg,
            1,
            &format!("{slug}: the unfocused cursor's centre"),
        );
        let focused = cell(&mut cx, &right, CURSOR_COL);
        for (what, at) in [
            ("centre", focused.center()),
            (
                "left edge",
                gpui::point(focused.origin.x + px(0.25), focused.center().y),
            ),
        ] {
            assert_within(
                pixel(&image, scale, at),
                composite(t.cursor, CLEAR),
                1,
                &format!("{slug}: the focused cursor's {what}"),
            );
        }
    }
}

/// The pointer over the divider turns it `accent`; moving away turns it
/// back to `line`.
fn hovered_divider_takes_the_accent() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("hover-{slug}"));
        let (window, _) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        let probe = at(DIVIDER_X, 400.0);
        support::move_pointer(&mut cx, window, probe);
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, probe),
            composite(t.accent, bg),
            1,
            &format!("{slug}: the hovered divider"),
        );
        support::move_pointer(&mut cx, window, at(300.0, 400.0));
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, probe),
            composite(t.line, bg),
            1,
            &format!("{slug}: the divider once the pointer left"),
        );
    }
}

/// Rule 3 (the `Look` is shared): two split windows, the theme switched
/// once, and window B, which nobody touched, shows the new divider,
/// unfocused text and heads.
fn theme_switch_reaches_unfocused_panes_in_both_windows() {
    let dark = builtin("kimbo-dark").expect("built in");
    let light = builtin("kimbo-light").expect("built in");
    let mut cx = app_in(&dark, "switch");
    let (b, [b_left, _]) = split_window(&mut cx, kimbo::SplitRight);
    let (a, [a_left, _]) = split_window(&mut cx, kimbo::SplitRight);
    activate(&mut cx, a);
    let scale = scale_factor(&mut cx, b);

    let before = capture(&mut cx, b);
    let d = &dark.tokens;
    let dark_bg = composite(d.bg, CLEAR);
    assert_within(
        block(&mut cx, &b_left, &before, scale),
        composite(dimmed(d.ansi[WHITE]), dark_bg),
        1,
        "B before: the unfocused pane's block",
    );

    cx.update(|cx| look::set_theme(cx, light.clone()));
    cx.run_until_parked();

    let t = &light.tokens;
    let bg = composite(t.bg, CLEAR);
    for (name, window, left) in [("B", b, &b_left), ("A", a, &a_left)] {
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, at(DIVIDER_X, 400.0)),
            composite(t.line, bg),
            1,
            &format!("window {name}: the divider after the switch"),
        );
        assert_within(
            block(&mut cx, left, &image, scale),
            composite(dimmed(t.ansi[WHITE]), bg),
            1,
            &format!("window {name}: the unfocused pane's block after the switch"),
        );
        assert_within(
            pixel(&image, scale, dot_centre(0.0)),
            bg,
            1,
            &format!("window {name}: the unfocused head's ground after the switch"),
        );
    }
    // B is not the active window: neither head has the dot, both heads'
    // text is `fg-3`.
    let image = capture(&mut cx, b);
    for (what, left) in [("left", 0.0), ("right", RIGHT_LEFT)] {
        assert_within(
            pixel(&image, scale, dot_centre(left)),
            bg,
            1,
            &format!("window B: no dot in the {what} head"),
        );
        assert_within(
            strongest_ink(&image, scale, head_text(left), bg),
            composite(t.fg_3, bg),
            3,
            &format!("window B: the {what} head's text"),
        );
    }
    // A is active: its focused (right) head has the dot in the new `fg`.
    let image = capture(&mut cx, a);
    assert_within(
        pixel(&image, scale, dot_centre(RIGHT_LEFT)),
        composite(t.fg, bg),
        1,
        "window A: the focused head's dot after the switch",
    );
}

/// Moving the focus moves the dim with it.
fn focus_change_moves_the_dim() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("move-{slug}"));
        let (window, [left, right]) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        dispatch(&mut cx, window, kimbo::FocusPaneLeft);
        let ids = ids(&mut cx, window);
        assert_eq!(focused(&mut cx, window), ids[0], "the left pane is focused");
        let image = capture(&mut cx, window);
        assert_within(
            block(&mut cx, &left, &image, scale),
            composite(t.ansi[WHITE], CLEAR),
            1,
            &format!("{slug}: the left block, now focused"),
        );
        assert_within(
            block(&mut cx, &right, &image, scale),
            composite(dimmed(t.ansi[WHITE]), bg),
            1,
            &format!("{slug}: the right block, now unfocused"),
        );
        assert_within(
            pixel(&image, scale, dot_centre(0.0)),
            composite(t.fg, bg),
            1,
            &format!("{slug}: the dot moved to the left head"),
        );
    }
}

/// Closing the focused pane hands the focus to the pane that was dimmed:
/// the survivor draws its text at full colour again.
fn closed_pane_survivor_is_not_dimmed() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let mut cx = app_in(&theme, &format!("survivor-{slug}"));
        let (window, [left, _]) = split_window(&mut cx, kimbo::SplitRight);
        let left_id = ids(&mut cx, window)[0];
        dispatch(&mut cx, window, kimbo::ClosePane);
        assert_eq!(
            ids(&mut cx, window),
            vec![left_id],
            "the left pane survives"
        );
        assert_eq!(focused(&mut cx, window), left_id, "the survivor is focused");
        wait_for_blocks(&mut cx, window, std::slice::from_ref(&left));
        let scale = scale_factor(&mut cx, window);
        let image = capture(&mut cx, window);
        assert_within(
            block(&mut cx, &left, &image, scale),
            composite(t.ansi[WHITE], CLEAR),
            1,
            &format!("{slug}: the surviving pane's block after the close"),
        );
    }
}

/// With two panes, the divider is drawn below every
/// dialog. Where the line would run through Settings (its content's top
/// padding) and through the palette (its input's top padding), the
/// pixels are the dialog's own colour, as a little to the right; with
/// the dialog closed the divider is back.
fn dialogs_cover_the_divider() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("covered-{slug}"));
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);

        // Settings: 920 x 640 centred (180, 80); its content starts at
        // x 400 with 32 px of padding, so y 90 to 110 is blank there.
        dispatch(&mut cx, window, kimbo::OpenSettings);
        let image = capture(&mut cx, window);
        for y in [92.0, 100.0, 108.0] {
            let panel = pixel(&image, scale, at(DIVIDER_X + 60.0, y));
            assert_within(
                pixel(&image, scale, at(DIVIDER_X, y)),
                panel,
                1,
                &format!("{slug}: Settings at the divider's x, y {y}"),
            );
            assert_within(
                pixel(&image, scale, at(DIVIDER_X, y)),
                pixel(&image, scale, at(DIVIDER_X - 60.0, y)),
                1,
                &format!("{slug}: Settings either side of the divider's x, y {y}"),
            );
        }
        cx.update_window(window.into(), |root, window, cx| {
            let root = root.downcast::<KimboWindow>().expect("a Kimbo window");
            root.update(cx, |root, cx| root.close_settings(window, cx));
        })
        .expect("window open");
        cx.run_until_parked();

        // The palette: 640 wide, centred, from y 112; its input's top
        // padding (18 px) is blank across.
        dispatch(&mut cx, window, kimbo::ToggleCommandPalette);
        let image = capture(&mut cx, window);
        for y in [116.0, 120.0, 126.0] {
            assert_within(
                pixel(&image, scale, at(DIVIDER_X, y)),
                pixel(&image, scale, at(DIVIDER_X + 60.0, y)),
                1,
                &format!("{slug}: the palette at the divider's x, y {y}"),
            );
        }
        dispatch(&mut cx, window, kimbo::ToggleCommandPalette);

        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, at(DIVIDER_X, 400.0)),
            composite(t.line, bg),
            1,
            &format!("{slug}: the divider once the dialogs closed"),
        );
    }
}

/// The outline of the pane whose left edge is at `left` and right edge at
/// `right` (logical px), sampled at mid height on both sides: its outer
/// line's pixels, then its inner line's.
fn outline_at(image: &RgbaImage, scale: f32, left: f32, right: f32) -> ([u8; 4], [u8; 4], [u8; 4]) {
    (
        pixel(image, scale, at(left + 0.5, 400.0)),
        pixel(image, scale, at(right - 0.5, 400.0)),
        pixel(image, scale, at(left + 1.5, 400.0)),
    )
}

fn tinted(c: Color, alpha: f32) -> Color {
    Color {
        a: (f32::from(c.a) * alpha).round() as u8,
        ..c
    }
}

/// With two panes the focused one is outlined in
/// its theme's `panel.activeBorder` (the `accent`): one pixel of the
/// accent at 60 % at its edge and, inside it, one of the accent at 14 %;
/// the other pane has none.
/// A light and a dark theme each use their own colour.
fn focused_pane_has_the_accent_outline() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let accent = composite(tinted(t.accent, PANE_RING_ALPHA), bg);
        let mut cx = app_in(&theme, &format!("ring-{slug}"));
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        let image = capture(&mut cx, window);
        let (outer_l, outer_r, inner) = outline_at(&image, scale, RIGHT_LEFT, BOARD_WIDTH);
        assert_within(outer_l, accent, 1, &format!("{slug}: focused, left edge"));
        assert_within(outer_r, accent, 1, &format!("{slug}: focused, right edge"));
        assert_within(
            inner,
            composite(tinted(t.accent, 0.14), bg),
            2,
            &format!("{slug}: focused, the inner line"),
        );
        let bottom = status_line_y(BOARD_HEIGHT);
        assert_within(
            pixel(&image, scale, at(900.0, bottom - 0.5)),
            accent,
            1,
            &format!("{slug}: focused, bottom edge"),
        );
        let (l, r, _) = outline_at(&image, scale, 0.0, DIVIDER_X);
        assert_within(l, bg, 1, &format!("{slug}: unfocused, left edge"));
        assert_within(r, bg, 1, &format!("{slug}: unfocused, right edge"));
    }
}

/// Moving the focus moves the outline, through its fade (motion on): once
/// it settled, the left pane has it and the right one does not.
fn focus_change_moves_the_outline() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let accent = composite(tinted(t.accent, PANE_RING_ALPHA), bg);
        let mut cx = app_in(&theme, &format!("ring-move-{slug}"));
        let (window, _) = split_window(&mut cx, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        dispatch(&mut cx, window, kimbo::FocusPaneLeft);
        // This frame starts the fade.
        let _ = capture(&mut cx, window);
        settle_the_outline(&mut cx);
        let image = capture(&mut cx, window);
        let (l, r, _) = outline_at(&image, scale, 0.0, DIVIDER_X);
        assert_within(l, accent, 1, &format!("{slug}: now focused, left edge"));
        assert_within(r, accent, 1, &format!("{slug}: now focused, right edge"));
        let (l, r, _) = outline_at(&image, scale, RIGHT_LEFT, BOARD_WIDTH);
        assert_within(l, bg, 1, &format!("{slug}: left the focus, left edge"));
        assert_within(r, bg, 1, &format!("{slug}: left the focus, right edge"));
    }
}

/// A single pane has no outline.
fn single_pane_has_no_outline() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("ring-single-{slug}"));
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        let only = ids(&mut cx, window)[0];
        let views = [pane_view(&mut cx, window, only)];
        wait_for_blocks(&mut cx, window, &views);
        let scale = scale_factor(&mut cx, window);
        let image = capture(&mut cx, window);
        let (l, r, inner) = outline_at(&image, scale, 0.0, BOARD_WIDTH);
        assert_within(l, bg, 1, &format!("{slug}: single pane, left edge"));
        assert_within(r, bg, 1, &format!("{slug}: single pane, right edge"));
        assert_within(inner, bg, 1, &format!("{slug}: single pane, inside"));
    }
}

/// With "Border around a single pane" on, a single pane is outlined in
/// accent; turned off again, the outline goes.
fn single_pane_outlined_with_the_setting() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let accent = composite(tinted(t.accent, PANE_RING_ALPHA), bg);
        let mut cx = app_in(&theme, &format!("ring-always-{slug}"));
        // A settings store, so the setting can change; installing it
        // applies its theme, so the test's theme goes back on after.
        let home = support::test_home(&format!("ring-always-prefs-{slug}"));
        std::fs::create_dir_all(&home).expect("temp HOME");
        cx.update(|cx| {
            kimbo::settings::store::install(cx, Some(kimbo::data::DataPaths::for_home(&home)));
            look::install(
                cx,
                Look {
                    theme: theme.clone(),
                    ..Look::builtin_default()
                },
            );
            cx.set_reduce_motion(true);
        });
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        let only = ids(&mut cx, window)[0];
        let views = [pane_view(&mut cx, window, only)];
        wait_for_blocks(&mut cx, window, &views);
        let scale = scale_factor(&mut cx, window);
        cx.update(|cx| kimbo::settings::update(cx, |s| s.prefs.pane_border_always = true));
        cx.run_until_parked();
        let image = capture(&mut cx, window);
        let (l, r, _) = outline_at(&image, scale, 0.0, BOARD_WIDTH);
        assert_within(l, accent, 1, &format!("{slug}: setting on, left edge"));
        assert_within(r, accent, 1, &format!("{slug}: setting on, right edge"));
        cx.update(|cx| kimbo::settings::update(cx, |s| s.prefs.pane_border_always = false));
        cx.run_until_parked();
        let image = capture(&mut cx, window);
        let (l, r, _) = outline_at(&image, scale, 0.0, BOARD_WIDTH);
        assert_within(l, bg, 1, &format!("{slug}: setting off, left edge"));
        assert_within(r, bg, 1, &format!("{slug}: setting off, right edge"));
    }
}

/// The outline follows a theme switch at once.
fn outline_follows_a_theme_switch() {
    let dark = builtin("kimbo-dark").expect("built in");
    let light = builtin("kimbo-light").expect("built in");
    assert_ne!(dark.tokens.accent, light.tokens.accent);
    let mut cx = app_in(&dark, "ring-switch");
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, _) = split_window(&mut cx, kimbo::SplitRight);
    let scale = scale_factor(&mut cx, window);
    cx.update(|cx| look::set_theme(cx, light.clone()));
    cx.run_until_parked();
    let bg = composite(light.tokens.bg, CLEAR);
    let image = capture(&mut cx, window);
    let (l, r, _) = outline_at(&image, scale, RIGHT_LEFT, BOARD_WIDTH);
    let accent = composite(tinted(light.tokens.accent, PANE_RING_ALPHA), bg);
    assert_within(l, accent, 1, "after the switch: left edge");
    assert_within(r, accent, 1, "after the switch: right edge");
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 14] = [
        (
            "single_pane_outlined_with_the_setting",
            single_pane_outlined_with_the_setting,
        ),
        ("divider_is_one_line_px", divider_is_one_line_px),
        (
            "focused_head_has_dot_unfocused_has_none",
            focused_head_has_dot_unfocused_has_none,
        ),
        (
            "unfocused_pane_text_is_dimmed_ground_is_not",
            unfocused_pane_text_is_dimmed_ground_is_not,
        ),
        (
            "unfocused_pane_cursor_is_fg3_outline",
            unfocused_pane_cursor_is_fg3_outline,
        ),
        (
            "hovered_divider_takes_the_accent",
            hovered_divider_takes_the_accent,
        ),
        (
            "theme_switch_reaches_unfocused_panes_in_both_windows",
            theme_switch_reaches_unfocused_panes_in_both_windows,
        ),
        ("focus_change_moves_the_dim", focus_change_moves_the_dim),
        (
            "closed_pane_survivor_is_not_dimmed",
            closed_pane_survivor_is_not_dimmed,
        ),
        ("dialogs_cover_the_divider", dialogs_cover_the_divider),
        (
            "focused_pane_has_the_accent_outline",
            focused_pane_has_the_accent_outline,
        ),
        (
            "focus_change_moves_the_outline",
            focus_change_moves_the_outline,
        ),
        ("single_pane_has_no_outline", single_pane_has_no_outline),
        (
            "outline_follows_a_theme_switch",
            outline_follows_a_theme_switch,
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
