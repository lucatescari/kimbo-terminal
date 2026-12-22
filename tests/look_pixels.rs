//! Tests of the look on the real Metal renderer: the bundled fonts, the
//! terminal font, terminal colours that follow the shared `Look`, and the
//! title bar and tab row against the tokens. Coordinates come from
//! `look::metrics` (the headless context has no debug bounds; the layout
//! itself is checked in `tests/tab_row.rs`).
//! Nothing is stubbed: fonts are registered by `kimbo::init` and the
//! frames are drawn by gpui's `MetalHeadlessRenderer` with Apple's text
//! system.
//!
//! `harness = false`, same runner as `tests/term_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::sync::Arc;

use gpui::{
    px, Bounds, Entity, Font, FontStyle, FontWeight, HeadlessAppContext, Pixels, SharedString,
    WindowHandle,
};
use image::RgbaImage;
use kimbo::chrome::status_bar::MONO_META_ADVANCE;
use kimbo::chrome::tab_drag::ARROW_BUTTON;
use kimbo::chrome::tab_motion::{strip_room, tab_width, TAB_SLIDE};
use kimbo::chrome::{light_bounds, TrafficLight, TITLE_APP, TITLE_INSET};
use kimbo::look::badge::badge_origin;
use kimbo::look::cell_font::{cell_font, no_ligatures};
use kimbo::look::fonts::{installed_families, JETBRAINS_NERD_FAMILY};
use kimbo::look::metrics::{
    status_line_y, ACTIVITY_DOT, BADGE_HEIGHT, BADGE_WIDTH, BOARD_HEIGHT, BOARD_WIDTH, ICON_SIZE,
    NEW_TAB_BUTTON, PANE_DOT, PANE_HEAD_HEIGHT, PANE_HEAD_PAD_X, PANE_TOP, RADIUS_POPOVER,
    STATUS_BAR_HEIGHT, STATUS_PAD_X, TAB_ACTIVE_PAD_RIGHT, TAB_CLOSE, TAB_GAP, TAB_HEIGHT,
    TAB_INDEX_GAP, TAB_PAD_LEFT, TAB_ROW_HEIGHT, TAB_ROW_LINE_Y, TAB_ROW_PAD_X, TAB_ROW_TOP,
    TITLE_BAR_HEIGHT, TITLE_BAR_LINE_Y, TITLE_BAR_PAD_RIGHT, TITLE_BUTTON, TITLE_BUTTON_GAP,
};
use kimbo::look::ui::floating_layer;
use kimbo::look::{self, Look, TokenKey};
use kimbo::PaneInfo;
use kimbo::{KimboWindow, TerminalLaunch, TerminalView};
use kimbo_config::look::{
    builtin, parse, resolve, Corner, LookTheme, MascotSettings, Origin, TerminalFont,
};

use support::{activate, assert_within, capture, composite, headless, open, pixel, scale_factor};

const SCRIPT: &str = "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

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

/// Opens a window whose pane prints `format` on a fixed 20 x 4 grid, in the
/// launch's default font (`font: None`).
fn open_term(
    cx: &mut HeadlessAppContext,
    tag: &str,
    format: &str,
) -> (WindowHandle<KimboWindow>, Entity<TerminalView>) {
    open_term_in(cx, tag, format, None)
}

/// As [`open_term`], with the launch's font set to `font`.
fn open_term_in(
    cx: &mut HeadlessAppContext,
    tag: &str,
    format: &str,
    font: Option<TerminalFont>,
) -> (WindowHandle<KimboWindow>, Entity<TerminalView>) {
    let mut launch = TerminalLaunch::isolated_sh(support::test_home(tag));
    launch.pane.cols = 20;
    launch.pane.rows = 4;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        SCRIPT.into(),
        format.into(),
    ]);
    launch.fit_to_window = false;
    launch.font = font;
    cx.update(|cx| cx.set_global(launch));
    let window = open(cx);
    activate(cx, window);
    let view = view(cx, window);
    (window, view)
}

/// Draws frames until `pred` holds for the screen text, then captures.
fn wait_for_text(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) -> RgbaImage {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let image = capture(cx, window);
        let rows = cx.update(|cx| view.read(cx).visible_text());
        if pred(&rows) {
            return image;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the pane never showed {what}; screen: {rows:#?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn cell(cx: &mut HeadlessAppContext, view: &Entity<TerminalView>, col: u16) -> Bounds<Pixels> {
    cell_at(cx, view, col, 0)
}

fn cell_at(
    cx: &mut HeadlessAppContext,
    view: &Entity<TerminalView>,
    col: u16,
    row: u16,
) -> Bounds<Pixels> {
    cx.update(|cx| view.read(cx).cell_bounds(col, row))
        .expect("a frame was drawn")
}

/// The device pixels wholly inside `bounds` at `scale`.
fn inner(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>) -> Vec<[u8; 4]> {
    let x0 = (f32::from(bounds.origin.x) * scale).ceil() as u32;
    let y0 = (f32::from(bounds.origin.y) * scale).ceil() as u32;
    let x1 = (f32::from(bounds.origin.x + bounds.size.width) * scale).floor() as u32;
    let y1 = (f32::from(bounds.origin.y + bounds.size.height) * scale).floor() as u32;
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            out.push(image.get_pixel(x, y).0);
        }
    }
    assert!(!out.is_empty(), "{bounds:?} holds no whole device pixel");
    out
}

fn distance(p: [u8; 4], bg: [u8; 4]) -> u32 {
    (0..3).map(|i| u32::from(p[i].abs_diff(bg[i]))).sum()
}

/// Sum of the distance from `bg` over the cell's pixels.
fn ink_mass(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>, bg: [u8; 4]) -> u64 {
    inner(image, scale, bounds)
        .into_iter()
        .map(|p| u64::from(distance(p, bg)))
        .sum()
}

/// Pixels whose single-channel difference from `bg` exceeds 40 levels.
fn strong_ink(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>, bg: [u8; 4]) -> usize {
    inner(image, scale, bounds)
        .into_iter()
        .filter(|p| (0..3).any(|i| p[i].abs_diff(bg[i]) > 40))
        .count()
}

/// `family` at `weight`, with the terminal's features (`cell_font`'s), so
/// the resolved face differs from a cell's only by what is asked for.
fn text_font(family: &str, weight: FontWeight) -> Font {
    Font {
        family: SharedString::from(family.to_string()),
        features: no_ligatures(),
        fallbacks: None,
        weight,
        style: FontStyle::Normal,
    }
}

fn fonts_are_registered() {
    let mut cx = headless();
    let families = cx.update(|cx| installed_families(cx));
    for wanted in ["Geist", "Geist Mono", JETBRAINS_NERD_FAMILY] {
        assert!(
            families.iter().any(|f| f == wanted),
            "{wanted} is not installed; families: {families:?}"
        );
    }
    let again = cx.update(|cx| installed_families(cx));
    assert!(Arc::ptr_eq(&families, &again), "the list is read once");
    // A second registration does nothing: same cached list.
    cx.update(kimbo::look::fonts::register);
    let third = cx.update(|cx| installed_families(cx));
    assert!(Arc::ptr_eq(&families, &third), "register is idempotent");
}

fn terminal_cell_is_geist_mono_advance() {
    let mut cx = headless();
    let (_window, view) = open_term(&mut cx, "geist-advance", "x");
    let metrics = cx.update(|cx| view.read(cx).metrics().clone());
    assert_eq!(metrics.family.as_ref(), "Geist Mono");
    let text_system = cx.update(|cx| cx.text_system().clone());
    let id = text_system.resolve_font(&cell_font(&"Geist Mono".into(), false, false, false));
    let advance = text_system
        .advance(id, px(12.5), 'M')
        .expect("Geist Mono has M")
        .width;
    println!(
        "Geist Mono 12.5 px advance: {:?} (cell {:?} x {:?})",
        f32::from(advance),
        f32::from(metrics.cell_width),
        f32::from(metrics.cell_height)
    );
    assert!(
        (f32::from(advance) - 7.5).abs() < 0.01,
        "Geist Mono 12.5 px advances 7.5, got {advance:?}"
    );
    assert_eq!(metrics.cell_width, advance);
    assert_eq!(f32::from(metrics.cell_height), 20.0);
}

fn bold_cell_resolves_to_semibold_face() {
    let mut cx = headless();
    cx.update(|_| ());
    let text_system = cx.update(|cx| cx.text_system().clone());
    let bold = text_system.resolve_font(&cell_font(&"Geist Mono".into(), true, false, false));
    let semibold = text_system.resolve_font(&text_font("Geist Mono", FontWeight::SEMIBOLD));
    let regular = text_system.resolve_font(&text_font("Geist Mono", FontWeight::NORMAL));
    let menlo_bold = text_system.resolve_font(&cell_font(&"Menlo".into(), true, false, false));
    assert_eq!(bold, semibold);
    assert_ne!(bold, regular, "bold is not the regular face");
    assert_ne!(bold, menlo_bold);
}

fn bold_cell_draws_heavier_ink() {
    let mut cx = headless();
    let (window, view) = open_term(&mut cx, "bold-ink", "\\033[?25l\\033[1mMMMM\\033[0m MMMM");
    let image = wait_for_text(&mut cx, window, &view, "the M runs", |rows| {
        rows.first().is_some_and(|r| r.starts_with("MMMM MMMM"))
    });
    let scale = scale_factor(&mut cx, window);
    let bg = image
        .get_pixel(
            (f32::from(cell(&mut cx, &view, 15).center().x) * scale) as u32,
            (f32::from(cell(&mut cx, &view, 15).center().y) * scale) as u32,
        )
        .0;
    let mut bold = 0;
    let mut regular = 0;
    for col in 0..4 {
        let b = cell(&mut cx, &view, col);
        bold += ink_mass(&image, scale, b, bg);
        let r = cell(&mut cx, &view, col + 5);
        regular += ink_mass(&image, scale, r, bg);
    }
    println!("ink mass: bold {bold}, regular {regular}");
    assert!(regular > 0, "the regular run drew nothing");
    assert!(
        bold as f64 >= regular as f64 * 1.08,
        "bold ink {bold} is not at least 8 % above regular ink {regular}"
    );
}

/// The device pixels wholly inside cell `(col, row)`.
fn cell_pixels(
    cx: &mut HeadlessAppContext,
    view: &Entity<TerminalView>,
    image: &RgbaImage,
    scale: f32,
    col: u16,
    row: u16,
) -> Vec<[u8; 4]> {
    inner(image, scale, cell_at(cx, view, col, row))
}

/// Geist Mono has ligatures for `->` and `--`. With `font.ligatures`
/// off (on by default, decision A6) each cell of `->` and `--` must look
/// exactly like the same character drawn alone in the same column of
/// another row (same column, so the same subpixel offset).
fn terminal_draws_no_ligatures_when_off() {
    let mut cx = headless();
    let (window, view) = open_term(
        &mut cx,
        "ligatures",
        "\\033[?25l->--\\r\\n-  -\\r\\n >\\r\\n  -",
    );
    // Through a window update, so the global observers run.
    cx.update_window(window.into(), |_, _, cx| {
        kimbo::settings::update(cx, |s| s.config.font.ligatures = false)
    })
    .expect("window open");
    let image = wait_for_text(&mut cx, window, &view, "the four rows", |rows| {
        rows.len() >= 4 && rows[3].starts_with("  -")
    });
    let scale = scale_factor(&mut cx, window);
    // (what, col, row, the row holding the same glyph alone in that column)
    let pairs = [
        ("'-' of '->'", 0, 0, 1),
        ("'>' of '->'", 1, 0, 2),
        ("first '-' of '--'", 2, 0, 3),
        ("second '-' of '--'", 3, 0, 1),
    ];
    for (what, col, row, alone) in pairs {
        let joined = cell_pixels(&mut cx, &view, &image, scale, col, row);
        let single = cell_pixels(&mut cx, &view, &image, scale, col, alone);
        let off = differing(&joined, &single);
        println!(
            "{what}: {off} of {} pixels differ from the lone glyph",
            joined.len()
        );
        assert_eq!(
            off, 0,
            "{what} is drawn as part of a ligature: {off} pixels differ from the lone glyph"
        );
    }
}

/// Draws U+E0A0 (powerline branch) in `font` and checks it has ink in its
/// own cell and none in the next one.
fn assert_branch_glyph_stays_in_cell(tag: &str, font: Option<TerminalFont>) {
    let mut cx = headless();
    // As octal UTF-8 bytes: sh's printf has no \u.
    let (window, view) = open_term_in(&mut cx, tag, "\\033[?25l\\356\\202\\240", font);
    let image = wait_for_text(&mut cx, window, &view, "the branch glyph", |rows| {
        rows.first().is_some_and(|r| r.starts_with('\u{e0a0}'))
    });
    let scale = scale_factor(&mut cx, window);
    let bg_cell = cell(&mut cx, &view, 15);
    let bg = image
        .get_pixel(
            (f32::from(bg_cell.center().x) * scale) as u32,
            (f32::from(bg_cell.center().y) * scale) as u32,
        )
        .0;
    let own = strong_ink(&image, scale, cell(&mut cx, &view, 0), bg);
    let next = strong_ink(&image, scale, cell(&mut cx, &view, 1), bg);
    println!("{tag}: ink in its cell: {own}, in the next cell: {next}");
    assert!(own >= 20, "the glyph drew only {own} strong pixels");
    assert_eq!(next, 0, "the glyph spilled {next} pixels into column 1");
}

fn nerd_glyph_draws_inside_its_cell() {
    assert_branch_glyph_stays_in_cell("nerd", None);
}

/// The user's family is the Nerd Font itself: the glyph comes from the main
/// run, not a symbol run, and still sits in its cell.
fn nerd_glyph_in_jetbrains_nerd_family() {
    let font = TerminalFont {
        family: JETBRAINS_NERD_FAMILY.to_string(),
        size: 12.5,
        line_height: 1.6,
    };
    assert_branch_glyph_stays_in_cell("nerd-own-family", Some(font));
}

const ANSI_BLOCKS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ansi-blocks.sh");

/// A Kimbo 1 format theme file from the repo, ported through the resolver.
fn ported(slug: &str, bytes: &[u8]) -> LookTheme {
    let sparse = parse(bytes).expect("repo legacy theme parses");
    LookTheme {
        slug: format!("{slug}-ported"),
        name: sparse.name.clone(),
        base: sparse.base,
        author: sparse.author.clone(),
        version: sparse.version.clone(),
        origin: Origin::KimboLegacy(slug.into()),
        tokens: resolve(&sparse),
    }
}

/// Makes every window `cx` opens next run the ANSI block fixture on a fixed
/// 20 x 4 grid.
fn launch_blocks(cx: &mut HeadlessAppContext, tag: &str) {
    let mut launch = TerminalLaunch::isolated_sh(support::test_home(tag));
    launch.pane.cols = 20;
    launch.pane.rows = 4;
    launch.pane.command = Some(vec!["/bin/sh".into(), ANSI_BLOCKS.into()]);
    launch.fit_to_window = false;
    cx.update(|cx| cx.set_global(launch));
}

fn blocks_shown(rows: &[String]) -> bool {
    let full = "\u{2588}".repeat(16);
    rows.len() >= 2 && rows[0].starts_with(&full) && rows[1].starts_with(&full)
}

fn centre_pixel(
    cx: &mut HeadlessAppContext,
    view: &Entity<TerminalView>,
    image: &RgbaImage,
    scale: f32,
    col: u16,
    row: u16,
) -> [u8; 4] {
    let bounds = cell_at(cx, view, col, row);
    pixel(image, scale, bounds.center())
}

/// Checks the 16 blocks (both cells of each) and a ground cell far from
/// the text against `theme`'s tokens, composited over the opaque black
/// clear.
fn assert_blocks_and_ground(
    cx: &mut HeadlessAppContext,
    view: &Entity<TerminalView>,
    image: &RgbaImage,
    scale: f32,
    theme: &LookTheme,
    what: &str,
) {
    let clear = [0, 0, 0, 255];
    let tokens = &theme.tokens;
    for (i, colour) in tokens.ansi.iter().enumerate() {
        let row = (i / 8) as u16;
        let first = (i % 8) as u16 * 2;
        for col in [first, first + 1] {
            assert_within(
                centre_pixel(cx, view, image, scale, col, row),
                composite(*colour, clear),
                1,
                &format!("{what}: ANSI {i} block, cell ({col}, {row})"),
            );
        }
    }
    assert_within(
        centre_pixel(cx, view, image, scale, 18, 2),
        composite(tokens.bg, clear),
        1,
        &format!("{what}: terminal ground at cell (18, 2)"),
    );
}

fn terminal_colours_follow_tokens_for_four_themes() {
    let themes = [
        builtin("kimbo-dark").expect("built in"),
        builtin("kimbo-light").expect("built in"),
        ported(
            "kimbo-dark",
            include_bytes!("../crates/kimbo-config/src/themes/kimbo-dark.json"),
        ),
        ported(
            "kimbo-light",
            include_bytes!("../crates/kimbo-config/src/themes/kimbo-light.json"),
        ),
    ];
    for theme in themes {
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
        launch_blocks(&mut cx, &format!("blocks-{}", theme.slug));
        let window = open(&mut cx);
        activate(&mut cx, window);
        let view = view(&mut cx, window);
        let image = wait_for_text(&mut cx, window, &view, "the ANSI blocks", blocks_shown);
        let scale = scale_factor(&mut cx, window);
        assert_blocks_and_ground(&mut cx, &view, &image, scale, &theme, &theme.slug);
        let cursor = cx.update(|cx| view.read(cx).pane().engine().cursor());
        assert_eq!((cursor.x, cursor.y), (0, 3), "the fixture parks the cursor");
        assert_within(
            centre_pixel(&mut cx, &view, &image, scale, 0, 3),
            composite(theme.tokens.cursor, [0, 0, 0, 255]),
            1,
            &format!("{}: cursor block at (0, 3)", theme.slug),
        );
    }
}

/// The `Look` is shared state: two windows, the theme switched
/// once from window A's side, and window B, which nobody touched since it
/// opened, shows the new terminal colours too.
fn theme_switch_reaches_the_untouched_window() {
    let mut cx = headless();
    launch_blocks(&mut cx, "switch");
    let a = open(&mut cx);
    let b = open(&mut cx);
    activate(&mut cx, a);
    let view_a = view(&mut cx, a);
    let view_b = view(&mut cx, b);
    let dark = builtin("kimbo-dark").expect("built in");
    let _ = wait_for_text(&mut cx, a, &view_a, "the ANSI blocks in A", blocks_shown);
    let before_b = wait_for_text(&mut cx, b, &view_b, "the ANSI blocks in B", blocks_shown);
    let scale = scale_factor(&mut cx, b);
    assert_blocks_and_ground(&mut cx, &view_b, &before_b, scale, &dark, "B before");

    let light = builtin("kimbo-light").expect("built in");
    cx.update(|cx| look::set_theme(cx, light.clone()));
    cx.run_until_parked();

    let clear = [0, 0, 0, 255];
    for (name, window, view) in [("B", b, &view_b), ("A", a, &view_a)] {
        let image = capture(&mut cx, window);
        assert_within(
            centre_pixel(&mut cx, view, &image, scale, 18, 2),
            composite(light.tokens.bg, clear),
            1,
            &format!("window {name}: terminal ground after the switch"),
        );
        assert_within(
            centre_pixel(&mut cx, view, &image, scale, 2, 0),
            composite(light.tokens.ansi[1], clear),
            1,
            &format!("window {name}: ANSI red block after the switch"),
        );
    }
}

/// Kimbo Dark, Kimbo Light and the two repo legacy themes, ported.
fn four_themes() -> [LookTheme; 4] {
    [
        builtin("kimbo-dark").expect("built in"),
        builtin("kimbo-light").expect("built in"),
        ported(
            "kimbo-dark",
            include_bytes!("../crates/kimbo-config/src/themes/kimbo-dark.json"),
        ),
        ported(
            "kimbo-light",
            include_bytes!("../crates/kimbo-config/src/themes/kimbo-light.json"),
        ),
    ]
}

const CLEAR: [u8; 4] = [0, 0, 0, 255];
const BOARD: gpui::Size<Pixels> = gpui::Size {
    width: px(BOARD_WIDTH),
    height: px(BOARD_HEIGHT),
};

/// A headless app in `theme`, every pane running `/bin/sh -c script arg`.
fn app_in(theme: &LookTheme, tag: &str, script: &str, arg: &str) -> HeadlessAppContext {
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
        script.into(),
        arg.into(),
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

fn tab_count(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> usize {
    cx.update(|cx| window.read(cx).expect("window open").tabs().len())
}

/// A frame with the tab row's motion played out: a frame (which starts
/// it), the clock past a tab's slide, then the frame captured.
fn settled(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> RgbaImage {
    let _ = capture(cx, window);
    cx.advance_clock(TAB_SLIDE + std::time::Duration::from_millis(20));
    cx.run_until_parked();
    capture(cx, window)
}

/// Each tab's width in a window `window_width` wide with `n` tabs.
fn tab_width_in(window_width: f32, n: usize) -> f32 {
    tab_width(strip_room(window_width), n)
}

fn at(x: f32, y: f32) -> gpui::Point<Pixels> {
    gpui::point(px(x), px(y))
}

/// The shaped width of `text` in `family` at `size`, `weight`, as the
/// window's text system lays it out.
fn shaped_width(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    text: &str,
    family: &str,
    size: f32,
    weight: FontWeight,
) -> f32 {
    let mut font = gpui::font(SharedString::from(family.to_string()));
    font.weight = weight;
    let run = gpui::TextRun {
        len: text.len(),
        font,
        ..Default::default()
    };
    let text = SharedString::from(text.to_string());
    cx.update_window(window.into(), |_, window, _| {
        f32::from(
            window
                .text_system()
                .layout_line(text, px(size), &[run], None)
                .width,
        )
    })
    .expect("window open")
}

/// Window 1280 x 800, two tabs, the first in front: the grounds and lines
/// of both rows, the active tab's fill and ring, and a light at rest, each within 1 level of its token (over
/// what lies beneath it).
fn title_and_tab_rows_match_tokens() {
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("rows-{slug}"), "exec cat >/dev/null", "");
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        dispatch(&mut cx, window, kimbo::NewTab);
        dispatch(&mut cx, window, kimbo::SelectTab1);
        assert_eq!(tab_count(&mut cx, window), 2);
        let image = settled(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        let t = &theme.tokens;
        let chrome = composite(t.chrome, CLEAR);
        // The hairlines take `border` and the active tab `tab` (both fall
        // back to `line` and `hover`), since bffe71ff.
        let line = composite(t.border, chrome);
        let tab = composite(t.tab, chrome);
        let row_centre = TAB_ROW_TOP + TAB_ROW_HEIGHT / 2.0;
        let pill_top = TAB_ROW_TOP + (TAB_ROW_HEIGHT - TAB_HEIGHT) / 2.0;
        let first_tab_left = TAB_ROW_PAD_X;
        let samples = [
            ("title bar ground (640, 6)", at(640.0, 6.0), chrome),
            (
                "title bar line (900, 44)",
                at(900.0, TITLE_BAR_LINE_Y),
                line,
            ),
            ("tab row ground (900, 60)", at(900.0, 60.0), chrome),
            ("tab row line (900, 89)", at(900.0, TAB_ROW_LINE_Y), line),
            (
                "active tab fill, 4 px inside its left edge",
                at(first_tab_left + 4.0, row_centre),
                tab,
            ),
            // The ring along the pill's straight top edge, right of its
            // rounded end and above the text.
            (
                "active tab ring, 1 px inside its top edge",
                at(first_tab_left + TAB_HEIGHT / 2.0 + 4.0, pill_top + 0.25),
                composite(t.border, tab),
            ),
            (
                "close light centre at rest",
                light_bounds(TrafficLight::Close).center(),
                composite(t.active, chrome),
            ),
        ];
        for (what, point, expected) in samples {
            assert_within(
                pixel(&image, scale, point),
                expected,
                1,
                &format!("{slug}: {what}"),
            );
        }
    }
}

/// The Split pane icon button on the real renderer: 16 px icon in
/// `fg-2`; `hover` fill under the pointer.
fn icon_button_matches_tokens() {
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("parts-{slug}"), "exec cat >/dev/null", "");
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        let scale = scale_factor(&mut cx, window);
        let t = &theme.tokens;
        let chrome = composite(t.chrome, CLEAR);
        let image = capture(&mut cx, window);

        // The Split pane button: 32 px, 12 px right padding, 2 px gap
        // before Settings, centred in the bar.
        let left = BOARD_WIDTH - TITLE_BAR_PAD_RIGHT - 2.0 * TITLE_BUTTON - TITLE_BUTTON_GAP;
        let top = (TITLE_BAR_HEIGHT - TITLE_BUTTON) / 2.0;
        let pad = at(left + 3.0, top + TITLE_BUTTON / 2.0);
        assert_within(
            pixel(&image, scale, pad),
            chrome,
            1,
            &format!("{slug}: Split pane button at rest"),
        );
        let fg2 = composite(t.fg_2, chrome);
        let icon = Bounds::new(
            at(
                left + (TITLE_BUTTON - ICON_SIZE) / 2.0,
                top + (TITLE_BUTTON - ICON_SIZE) / 2.0,
            ),
            gpui::size(px(ICON_SIZE), px(ICON_SIZE)),
        );
        let in_fg2 = inner(&image, scale, icon)
            .into_iter()
            .filter(|p| (0..3).all(|i| p[i].abs_diff(fg2[i]) <= 2))
            .count();
        assert!(
            in_fg2 >= 4,
            "{slug}: the Split pane icon has only {in_fg2} pixels in fg-2"
        );

        support::move_pointer(&mut cx, window, at(left + TITLE_BUTTON / 2.0, 22.0));
        let hovered = capture(&mut cx, window);
        assert_within(
            pixel(&hovered, scale, pad),
            composite(t.hover, chrome),
            1,
            &format!("{slug}: Split pane button under the pointer"),
        );
    }
}

/// A view that draws one floating layer: a `surface` box with
/// `ui::floating_layer`'s edge and shadow, on the `bg` ground.
struct FloatingProbe;

const PROBE_BOX: (f32, f32, f32, f32) = (100.0, 100.0, 200.0, 100.0);

impl gpui::Render for FloatingProbe {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{div, ParentElement, Styled};
        let look = look::current(cx);
        let (x, y, w, h) = PROBE_BOX;
        div()
            .size_full()
            .relative()
            .bg(look.color(TokenKey::Bg))
            .child(floating_layer(
                look,
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(RADIUS_POPOVER))
                    .bg(look.color(TokenKey::Surface)),
            ))
    }
}

/// `ui::floating_layer` on the real renderer: the edge is `line-strong`
/// over the layer's fill, a ring in `fg` at 4 % lies just outside it, and
/// the shadow falls below the layer (the kit's `FLOATING_SHADOWS`, offset
/// down), not above it.
fn floating_layer_draws_edge_ring_and_shadow() {
    for slug in ["kimbo-dark", "kimbo-light"] {
        let theme = builtin(slug).expect("built in");
        let mut cx = app_in(
            &theme,
            &format!("floating-{slug}"),
            "exec cat >/dev/null",
            "",
        );
        let window = cx
            .open_window(gpui::size(px(400.0), px(320.0)), |_, cx| {
                gpui::AppContext::new(cx, |_| FloatingProbe)
            })
            .expect("probe window opens");
        cx.run_until_parked();
        let image = capture(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let surface = composite(t.surface, bg);
        let (x, y, w, h) = PROBE_BOX;
        let cx_ = x + w / 2.0;
        assert_within(
            pixel(&image, scale, at(cx_, y + 0.25)),
            composite(t.line_strong, surface),
            1,
            &format!("{slug}: edge, 1 px inside the top"),
        );
        assert_within(
            pixel(&image, scale, at(cx_, y + h / 2.0)),
            surface,
            1,
            &format!("{slug}: fill"),
        );
        // The ring (1 px outside the edge) against the shadowed ground
        // 2 px further out: fg at 4 % shows as a step towards fg.
        let ring = pixel(&image, scale, at(cx_, y - 0.75));
        let beyond = pixel(&image, scale, at(cx_, y - 2.75));
        let fg = [t.fg.r, t.fg.g, t.fg.b];
        let towards_fg = (0..3).all(|i| ring[i].abs_diff(fg[i]) + 2 <= beyond[i].abs_diff(fg[i]));
        assert!(
            towards_fg,
            "{slug}: no ring outside the edge: ring {ring:?}, beyond {beyond:?}"
        );
        // The shadow: darker than the ground below the layer, inside the
        // soft layer's lowered footprint (half its offset down, since
        // 8da8a94e made it `0 8px 24px` black at 0.3), and darker there
        // than 10 px above the layer.
        let soft = kimbo::ui::tokens::FLOATING_SHADOWS[1];
        let below = pixel(&image, scale, at(cx_, y + h + soft.offset_y / 2.0));
        let above = pixel(&image, scale, at(cx_, y - 10.0));
        let darkness = |p: [u8; 4]| i32::from(bg[0]) - i32::from(p[0]);
        assert!(
            darkness(below) >= 3,
            "{slug}: no shadow below the layer: {below:?} on ground {bg:?}"
        );
        assert!(
            darkness(below) > darkness(above),
            "{slug}: the shadow is not offset down: below {below:?}, above {above:?}"
        );
    }
}

/// Draws `kimbo` three times on the `chrome` ground in `fg`, 13 px as the
/// title draws it, at the same x: in Geist SemiBold, in the system font
/// SemiBold and in Geist Regular, one per 40 px band.
struct TitleFontProbe {
    x: f32,
}

const PROBE_FACES: [(&str, FontWeight); 3] = [
    ("Geist", FontWeight::SEMIBOLD),
    (".SystemUIFont", FontWeight::SEMIBOLD),
    ("Geist", FontWeight::NORMAL),
];

impl gpui::Render for TitleFontProbe {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{div, ParentElement, Styled};
        let look = look::current(cx);
        let fg = look.color(TokenKey::Fg);
        div()
            .size_full()
            .relative()
            .bg(look.color(TokenKey::Chrome))
            .children(PROBE_FACES.iter().enumerate().map(|(i, (family, weight))| {
                kimbo::look::text::desc(div())
                    .absolute()
                    .left(px(self.x))
                    .top(px(TITLE_TOP + 40.0 * i as f32))
                    .font_family(SharedString::from(family.to_string()))
                    .font_weight(*weight)
                    .text_color(fg)
                    .child(TITLE_APP)
            }))
    }
}

/// Where the title's 18 px line starts: centred in the bar.
const TITLE_TOP: f32 = (TITLE_BAR_HEIGHT - 18.0) / 2.0;

/// The first run of ink (pixels more than 40 levels from `ground`) in the
/// device box `x0..x1` by `y0..y1`, ended by a gap wider than 4 px: its
/// left column, top row, right column and bottom row.
fn first_ink(
    image: &RgbaImage,
    (x0, x1): (u32, u32),
    (y0, y1): (u32, u32),
    ground: [u8; 4],
    scale: f32,
) -> (u32, u32, u32, u32) {
    let is_ink = |x: u32, y: u32| {
        let p = image.get_pixel(x, y).0;
        (0..3).any(|i| p[i].abs_diff(ground[i]) > 40)
    };
    let columns: Vec<u32> = (x0..x1)
        .filter(|&x| (y0..y1).any(|y| is_ink(x, y)))
        .collect();
    assert!(!columns.is_empty(), "no ink in {x0}..{x1} x {y0}..{y1}");
    let gap = (4.0 * scale) as u32;
    let mut right = columns[0];
    for &x in &columns[1..] {
        if x - right > gap {
            break;
        }
        right = x;
    }
    let left = columns[0];
    let rows: Vec<u32> = (y0..y1)
        .filter(|&y| (left..=right).any(|x| is_ink(x, y)))
        .collect();
    (left, rows[0], right, *rows.last().unwrap())
}

/// The device pixels of `image` in the `w` x `h` box at `(x, y)`.
fn crop(image: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> Vec<[u8; 4]> {
    let mut out = Vec::new();
    for dy in 0..h {
        for dx in 0..w {
            out.push(image.get_pixel(x + dx, y + dy).0);
        }
    }
    out
}

/// Pixels of `a` and `b` that differ by more than 8 levels on a channel.
fn differing(a: &[[u8; 4]], b: &[[u8; 4]]) -> usize {
    a.iter()
        .zip(b)
        .filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 8))
        .count()
}

/// P3: the title's `kimbo` is drawn in Geist SemiBold 13 px.
///
/// Its ink, found by scanning the title band for pixels more than 40
/// levels from `chrome`, is as wide as Geist SemiBold shapes it (within
/// 1 px). Widths cannot tell Geist from the system font here (SemiBold
/// `kimbo` is 38.4 px in one and 38.7 px in the other), so the second
/// check compares pixels: the title's `kimbo` matches `kimbo` drawn in
/// Geist SemiBold by a probe window, and does not match it in the system
/// font or in Geist Regular. The probe is placed by the title's ink, not
/// its laid-out origin (the headless context cannot read layout bounds),
/// so a glyph may land on a neighbouring subpixel offset: up to 2 % of the
/// pixels may differ, while a wrong face differs in far more than 10 %.
fn title_text_is_geist_semibold() {
    let theme = builtin("kimbo-dark").expect("built in");
    let mut cx = app_in(&theme, "title-font", "exec cat >/dev/null", "");
    let window = open(&mut cx);
    activate(&mut cx, window);
    support::resize(&mut cx, window, BOARD);
    let image = capture(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let chrome = composite(theme.tokens.chrome, CLEAR);

    // The title band: its 18 px line, between the title's insets.
    let band = (
        (TITLE_TOP * scale) as u32,
        ((TITLE_TOP + 18.0) * scale) as u32,
    );
    let span = (
        (TITLE_INSET * scale) as u32,
        ((BOARD_WIDTH - TITLE_INSET) * scale) as u32,
    );
    let (left, top, right, bottom) = first_ink(&image, span, band, chrome, scale);
    let ink_width = (right - left + 1) as f32 / scale;
    let geist = shaped_width(
        &mut cx,
        window,
        TITLE_APP,
        "Geist",
        13.0,
        FontWeight::SEMIBOLD,
    );
    println!("kimbo ink {ink_width} px; Geist SemiBold shapes it {geist} px");
    assert!(
        (ink_width - geist).abs() <= 1.0,
        "ink {ink_width} px is not Geist SemiBold's {geist} px"
    );

    // The same word drawn by a probe in each face, starting where the
    // title's ink starts, 400 px further left (a whole number of device
    // pixels). The ink's left edge is not the text origin (the glyph's
    // side bearing lies between them), so subpixel offsets can differ a
    // little. Each word's ink is compared with the title's, aligned on the
    // ink's top-left corner, over the title ink's box.
    let ink_x = left as f32 / scale;
    let probe_x = ink_x - 400.0;
    let probe = cx
        .open_window(gpui::size(px(400.0), px(140.0)), move |_, cx| {
            gpui::AppContext::new(cx, |_| TitleFontProbe { x: probe_x })
        })
        .expect("probe window opens");
    cx.run_until_parked();
    let drawn = capture(&mut cx, probe);
    let (w, h) = (right - left + 1, bottom - top + 1);
    let title = crop(&image, left, top, w, h);
    let faces: Vec<usize> = (0..PROBE_FACES.len())
        .map(|i| {
            let line_top = TITLE_TOP + 40.0 * i as f32;
            let band = (
                (line_top * scale) as u32,
                ((line_top + 18.0) * scale) as u32,
            );
            let span = (0, (400.0 * scale) as u32);
            let (l, t, _, _) = first_ink(&drawn, span, band, chrome, scale);
            differing(&title, &crop(&drawn, l, t, w, h))
        })
        .collect();
    let total = title.len();
    println!(
        "of {total} pixels, unlike the title: Geist SemiBold {}, system SemiBold {}, Geist Regular {}",
        faces[0], faces[1], faces[2]
    );
    assert!(
        faces[0] * 50 <= total,
        "the title is not drawn like Geist SemiBold: {} of {total} pixels differ",
        faces[0]
    );
    for (face, name) in [(faces[1], "the system font"), (faces[2], "Geist Regular")] {
        assert!(
            face * 10 > total,
            "the title is drawn like {name}: only {face} of {total} pixels differ"
        );
    }
}

/// Names of many widths, each ending in a tall letter, at 1x and 2x in a
/// window with room to spare: the title's last ink is that letter, as tall
/// as the `k` of `kimbo`, not the low dots of an ellipsis.
///
/// `KIMBO_SHOTS=<dir>` saves the title bar with the first name at 2x.
fn title_is_whole_when_there_is_room() {
    const NAMES: [&str; 12] = [
        "kimbo-terminal",
        "backend",
        "kernel",
        "my-website-tool",
        "rival",
        "api-gateway-old",
        "frontend",
        "docs-journal",
        "unit-test",
        "playground",
        "notebook",
        "a-much-longer-folder-name-to-build",
    ];
    let theme = builtin("kimbo-dark").expect("built in");
    let chrome = composite(theme.tokens.chrome, CLEAR);
    let mut cx = app_in(&theme, "title-whole", SCRIPT, "ready");
    let window = open(&mut cx);
    activate(&mut cx, window);
    support::resize(&mut cx, window, BOARD);
    let view = view(&mut cx, window);
    let mut cut = Vec::new();
    for name in NAMES {
        let title = format!("\\033]0;{name}\\007\n");
        cx.update(|cx| view.read(cx).pane().write(title.as_bytes()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while cx.update(|cx| window.read(cx).expect("open").tabs().label(0)) != name {
            assert!(std::time::Instant::now() < deadline, "never named {name}");
            std::thread::sleep(std::time::Duration::from_millis(20));
            cx.run_until_parked();
        }
        for scale in [1.0, 2.0] {
            cx.simulate_window_scale_factor_change(window.into(), scale);
            cx.run_until_parked();
            let image = capture(&mut cx, window);
            if let Some(dir) = std::env::var_os("KIMBO_SHOTS") {
                if name == NAMES[0] && scale == 2.0 {
                    let height = (TITLE_BAR_HEIGHT * scale) as u32;
                    image::imageops::crop_imm(&image, 0, 0, image.width(), height)
                        .to_image()
                        .save(std::path::Path::new(&dir).join("title.png"))
                        .expect("shot saved");
                }
            }
            let is_ink = |x: u32, y: u32| {
                let p = image.get_pixel(x, y).0;
                (0..3).any(|i| p[i].abs_diff(chrome[i]) > 40)
            };
            let device = |v: f32| (v * scale) as u32;
            let rows = device(TITLE_TOP)..device(TITLE_TOP + 18.0);
            let last = (device(TITLE_INSET)..device(BOARD_WIDTH - TITLE_INSET))
                .rev()
                .find(|&x| rows.clone().any(|y| is_ink(x, y)))
                .expect("the title has ink");
            // The last letter: its ink over the 3 px up to the last column.
            let top = rows
                .clone()
                .find(|&y| (last - device(3.0)..=last).any(|x| is_ink(x, y)))
                .expect("ink");
            let bottom = rows
                .rev()
                .find(|&y| (last - device(3.0)..=last).any(|x| is_ink(x, y)))
                .expect("ink");
            let tall = (bottom - top + 1) as f32 / scale;
            if tall < 7.0 {
                cut.push(format!("{name} at {scale}x ends {tall} px tall"));
            }
        }
    }
    assert!(cut.is_empty(), "titles cut with room to spare: {cut:#?}");
}

/// Two tabs; the hidden one rings the bell. Its label keeps its name (no
/// `•` in the text) and a 6 px disc in `fg` is drawn after the label.
fn activity_dot_replaces_bell_mark() {
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(
            &theme,
            &format!("dot-{slug}"),
            "stty -echo; while IFS= read -r l; do printf \"$l\"; done",
            "",
        );
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        dispatch(&mut cx, window, kimbo::NewTab);
        let first = cx.update(|cx| window.read(cx).expect("open").tabs().view(0).clone());
        let wrote = cx.update(|cx| first.read(cx).pane().write(b"\\007\n"));
        assert!(wrote, "the hidden pane took the input");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !cx.update(|cx| {
            window.read(cx).expect("open").tabs().badge(0) == Some(kimbo::tabs::Badge::Bell)
        }) {
            assert!(
                std::time::Instant::now() < deadline,
                "{slug}: the bell never gave tab 1 activity"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
            cx.run_until_parked();
        }
        let label = cx.update(|cx| window.read(cx).expect("open").tabs().label(0));
        assert!(
            !label.contains('•'),
            "{slug}: the label {label:?} has a bullet"
        );

        let image = settled(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        // Tab 1 (behind, not hovered): the dot in its kept place, 8 px
        // before the close button's (kept too), which ends 8 px inside the
        // tab's right edge.
        let x = TAB_ROW_PAD_X + tab_width_in(BOARD_WIDTH, 2)
            - TAB_ACTIVE_PAD_RIGHT
            - TAB_CLOSE
            - TAB_INDEX_GAP
            - ACTIVITY_DOT / 2.0;
        let chrome = composite(theme.tokens.chrome, CLEAR);
        assert_within(
            pixel(&image, scale, at(x, TAB_ROW_TOP + TAB_ROW_HEIGHT / 2.0)),
            composite(theme.tokens.fg, chrome),
            1,
            &format!("{slug}: the activity dot's centre ({x}, 67)"),
        );
        // A 6 px disc, not a bar or the label: one diameter right and left
        // of its centre is the ground (a diameter leaves room for the
        // layout's rounding of the text widths).
        for dx in [-ACTIVITY_DOT, ACTIVITY_DOT] {
            assert_within(
                pixel(
                    &image,
                    scale,
                    at(x + dx, TAB_ROW_TOP + TAB_ROW_HEIGHT / 2.0),
                ),
                chrome,
                1,
                &format!("{slug}: {dx} px from the activity dot's centre"),
            );
        }
    }
}

/// Review Focus 5, pixels: at 600 x 400 with eight tabs whose titles are
/// 80 characters, the end of the row (the gap before the right arrow,
/// the arrow, the new tab button and the padding) looks exactly as it
/// does with eight short titles: no tab ink reaches past the strip.
fn narrow_window_clips_tabs_and_title() {
    let theme = builtin("kimbo-dark").expect("built in");
    let narrow = gpui::size(px(600.0), px(400.0));
    let title = format!("{:x<80}", "long-title-");
    let script = "stty -echo; printf '\\033]0;%s\\007' \"$0\"; exec cat >/dev/null";

    let capture_row = |tabs: usize, arg: &str, tag: &str| {
        let mut cx = app_in(&theme, tag, script, arg);
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, narrow);
        for _ in 1..tabs {
            dispatch(&mut cx, window, kimbo::NewTab);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let labels: Vec<String> = cx.update(|cx| {
                let tabs = window.read(cx).expect("open").tabs();
                (0..tabs.len()).map(|ix| tabs.label(ix)).collect()
            });
            if labels.len() == tabs && labels.iter().all(|l| l == arg) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "labels: {labels:?}");
            std::thread::sleep(std::time::Duration::from_millis(20));
            cx.run_until_parked();
        }
        let image = settled(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        (image, scale)
    };
    let (reference, scale) = capture_row(8, "short", "narrow-short");
    let (crowded, _) = capture_row(8, &title, "narrow-long");

    let end = TAB_ROW_PAD_X + NEW_TAB_BUTTON + ARROW_BUTTON + 2.0 * TAB_GAP;
    let region = Bounds::new(
        at(600.0 - end, TAB_ROW_TOP),
        gpui::size(px(end), px(TAB_ROW_HEIGHT)),
    );
    let a = inner(&reference, scale, region);
    let b = inner(&crowded, scale, region);
    let differing = a
        .iter()
        .zip(&b)
        .filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 1))
        .count();
    assert_eq!(
        differing, 0,
        "{differing} pixels at the end of the row changed with long titles"
    );
}

/// Every tab is as wide as the others, whatever its name, and a whole
/// number of pixels, so nothing drifts: four tabs with names of different
/// lengths, the first in front, and the new tab button's plus is centred
/// where four equal tabs and the metrics put it, within half a pixel.
fn tab_row_puts_the_new_tab_button_after_equal_tabs() {
    let theme = builtin("kimbo-dark").expect("built in");
    let script = "printf '\\033]0;%s\\007' \"$0\"; exec cat >/dev/null";
    let names = ["demo-app", "dev server", "logs", "api"];
    let mut cx = app_in(&theme, "exact-widths", script, names[0]);
    let window = open(&mut cx);
    activate(&mut cx, window);
    support::resize(&mut cx, window, BOARD);
    for name in &names[1..] {
        let mut launch = cx.update(|cx| cx.global::<TerminalLaunch>().clone());
        launch.pane.command = Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            script.into(),
            (*name).into(),
        ]);
        cx.update(|cx| cx.set_global(launch));
        dispatch(&mut cx, window, kimbo::NewTab);
    }
    dispatch(&mut cx, window, kimbo::SelectTab1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let labels: Vec<String> = cx.update(|cx| {
            (0..4)
                .map(|i| window.read(cx).expect("open").tabs().label(i))
                .collect()
        });
        if labels == names {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "tab labels: {labels:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let image = settled(&mut cx, window);
    let scale = scale_factor(&mut cx, window);

    let width = tab_width_in(BOARD_WIDTH, names.len());
    assert_eq!(width, width.round(), "a tab is a whole number of pixels");
    let expected = TAB_ROW_PAD_X + names.len() as f32 * (width + TAB_GAP) + NEW_TAB_BUTTON / 2.0;

    // The ink centroid of the plus, weighted by its distance from chrome:
    // the glyph is symmetric, so this is its centre.
    let chrome = composite(theme.tokens.chrome, CLEAR);
    let (x0, x1) = (
        ((expected - 12.0) * scale) as u32,
        ((expected + 12.0) * scale) as u32,
    );
    let (y0, y1) = (
        ((TAB_ROW_TOP + 7.0) * scale) as u32,
        ((TAB_ROW_TOP + 37.0) * scale) as u32,
    );
    let (mut sum, mut weight) = (0.0f64, 0.0f64);
    for y in y0..y1 {
        for px_x in x0..x1 {
            let w = f64::from(distance(image.get_pixel(px_x, y).0, chrome));
            sum += w * (f64::from(px_x) + 0.5);
            weight += w;
        }
    }
    assert!(weight > 0.0, "no plus drawn near x {expected}");
    let centre = (sum / weight) as f32 / scale;
    println!("plus centre {centre:.2}, expected {expected:.2}");
    assert!(
        (centre - expected).abs() <= 0.5,
        "the new tab button's plus is centred at x {centre:.2}, expected {expected:.2} (±0.5) from the tab widths"
    );
}

/// A tab behind, under the pointer, takes the `hover` fill (it has none
/// at rest). Four themes, within 1 level.
fn hovered_inactive_tab_takes_the_hover_fill() {
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("hover-{slug}"), "exec cat >/dev/null", "");
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        dispatch(&mut cx, window, kimbo::NewTab);
        assert_eq!(
            cx.update(|cx| window.read(cx).expect("open").tabs().active()),
            1,
            "the new tab is in front, the first is behind"
        );
        let scale = scale_factor(&mut cx, window);
        let chrome = composite(theme.tokens.chrome, CLEAR);
        let row_centre = TAB_ROW_TOP + TAB_ROW_HEIGHT / 2.0;
        let fill_probe = at(TAB_ROW_PAD_X + 4.0, row_centre);

        let rest = settled(&mut cx, window);
        assert_within(
            pixel(&rest, scale, fill_probe),
            chrome,
            1,
            &format!("{slug}: the tab behind has no fill at rest"),
        );
        support::move_pointer(
            &mut cx,
            window,
            at(TAB_ROW_PAD_X + TAB_PAD_LEFT, row_centre),
        );
        // The fill fades in over 120 ms.
        let hovered = settled(&mut cx, window);
        assert_within(
            pixel(&hovered, scale, fill_probe),
            composite(theme.tokens.hover, chrome),
            1,
            &format!("{slug}: the hovered tab behind, 4 px inside its left edge"),
        );
    }
}

/// The HOME this process runs with, what the status bar shortens to `~`.
fn app_home() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME is set for the tests"))
}

fn set_pane_info(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, info: PaneInfo) {
    cx.update(|cx| {
        window
            .update(cx, |root, _, cx| root.override_pane_info(Some(info), cx))
            .expect("window open")
    });
    cx.run_until_parked();
}

fn demo_info() -> PaneInfo {
    PaneInfo {
        number: 1,
        shell: "zsh".into(),
        pid: 4242,
        cwd: Some(app_home().join("demo-app")),
    }
}

/// The yellow light of the picture's title bar (PNG pixel 162, 88) in the
/// badge's box `b`, the picture at rest.
fn yellow_light(b: Bounds<Pixels>) -> gpui::Point<Pixels> {
    use kimbo::mascot::sprite::{contained_rect, PNG_SIZE};
    let (_, top, w, h) = contained_rect();
    gpui::point(
        b.origin.x + px(162.0 / PNG_SIZE.0 as f32 * w),
        b.origin.y + px(top + 88.0 / PNG_SIZE.1 as f32 * h),
    )
}

/// A colour only the picture has here: its light's yellow.
fn is_yellow(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] > 150 && p[2] < 120
}

/// The badge's box in a window `window` wide and tall, in its configured
/// corner.
fn badge_box(corner: Corner, window: gpui::Size<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        badge_origin(corner, window),
        gpui::size(px(BADGE_WIDTH), px(BADGE_HEIGHT)),
    )
}

/// 1280 x 800, the pane head showing a focused pane: every sample within
/// 1 level of its token over what lies beneath it.
fn pane_status_and_badge_match_tokens() {
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("pane-{slug}"), "exec cat >/dev/null", "");
        // The badge at rest: no greeting bubble (its shadow falls on the
        // badge) and no wave. The living mascot is pinned in
        // `parity6_pixels` and `tests/mascot.rs`.
        cx.update(|cx| {
            kimbo::mascot::view::take_app_start(cx);
            cx.set_reduce_motion(true);
        });
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        set_pane_info(&mut cx, window, demo_info());
        let image = capture(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let chrome = composite(t.chrome, CLEAR);
        let head_centre = PANE_TOP + PANE_HEAD_HEIGHT / 2.0;
        let status_line = status_line_y(BOARD_HEIGHT);
        let badge = badge_box(Corner::BottomRight, BOARD);
        let (bx, by) = (f32::from(badge.origin.x), f32::from(badge.origin.y));
        let badge_mid = by + BADGE_HEIGHT / 2.0;
        let samples = [
            ("pane head ground (900, 100)", at(900.0, 100.0), bg),
            (
                "focused head dot centre",
                at(PANE_HEAD_PAD_X + PANE_DOT / 2.0, head_centre),
                composite(t.fg, bg),
            ),
            (
                "1 px right of the dot",
                at(PANE_HEAD_PAD_X + PANE_DOT + 1.0, head_centre),
                bg,
            ),
            (
                "status bar line (640, 771)",
                at(640.0, status_line),
                composite(t.border, chrome),
            ),
            (
                "row above the status bar line (640, 770)",
                at(640.0, status_line - 1.0),
                bg,
            ),
            ("status bar ground (640, 790)", at(640.0, 790.0), chrome),
            // Around the picture: the window's ground once the drop shadow
            // (6 px blur, 2 px down) has faded.
            ("10 px left of the badge", at(bx - 10.0, badge_mid), bg),
            (
                "10 px right of the badge",
                at(bx + BADGE_WIDTH + 10.0, badge_mid),
                bg,
            ),
            (
                "10 px above the badge",
                at(bx + BADGE_WIDTH / 2.0, by - 10.0),
                bg,
            ),
            (
                "12 px below the badge",
                at(bx + BADGE_WIDTH / 2.0, by + BADGE_HEIGHT + 12.0),
                bg,
            ),
            (
                "terminal ground, top padding (900, 121)",
                at(900.0, PANE_TOP + PANE_HEAD_HEIGHT + 1.0),
                bg,
            ),
            ("terminal ground (900, 400)", at(900.0, 400.0), bg),
        ];
        for (what, point, expected) in samples {
            assert_within(
                pixel(&image, scale, point),
                expected,
                1,
                &format!("{slug}: {what}"),
            );
        }
        // The badge holds the bundled picture: its title bar's yellow light,
        // and the picture's shadow just under its bottom edge.
        let light = pixel(&image, scale, yellow_light(badge));
        assert!(
            is_yellow(light),
            "{slug}: the picture's yellow light: {light:?}"
        );
        let (_, top, _, h) = kimbo::mascot::sprite::contained_rect();
        let under = pixel(
            &image,
            scale,
            at(bx + BADGE_WIDTH / 2.0, by + top + h + 1.0),
        );
        assert!(
            (0..3).all(|i| under[i] < bg[i]),
            "{slug}: the drop shadow darkens the ground under the picture: {under:?} vs {bg:?}"
        );
    }
}

/// The status bar of a live pane: the shell's name on the left, and on the
/// right the real OS pid and the shell's real folder, at once (read when
/// the tab opened, no poll yet).
fn status_bar_shows_live_pid_and_shell() {
    let theme = builtin("kimbo-dark").expect("built in");
    let tag = "status-live";
    let mut cx = app_in(&theme, tag, "exec cat >/dev/null", "");
    let folder = support::test_home(tag).join("work-folder");
    std::fs::create_dir_all(&folder).expect("folder created");
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.cwd = Some(folder.clone());
        cx.set_global(launch);
    });
    let window = open(&mut cx);
    activate(&mut cx, window);
    support::resize(&mut cx, window, BOARD);
    let view = view(&mut cx, window);
    let pid = cx.update(|cx| view.read(cx).pane().pid());
    let shown = |cx: &mut HeadlessAppContext| {
        capture(cx, window);
        cx.update(|cx| window.read(cx).expect("open").status_text().cloned())
            .expect("the status bar was drawn")
    };
    let (left, right) = shown(&mut cx);
    assert_eq!(left, "sh", "the left text is the shell's name");
    assert!(
        right.starts_with(&format!("pid {pid} · ")) && right.ends_with("/work-folder"),
        "the right text has the real pid and folder: {right:?}"
    );

    // Both texts are drawn: ink at both ends of the bar.
    let image = capture(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let chrome = composite(theme.tokens.chrome, CLEAR);
    let top = status_line_y(BOARD_HEIGHT) + 1.0;
    let left_box = Bounds::new(
        at(STATUS_PAD_X, top),
        gpui::size(px(40.0), px(STATUS_BAR_HEIGHT)),
    );
    let right_box = Bounds::new(
        at(BOARD_WIDTH - STATUS_PAD_X - 40.0, top),
        gpui::size(px(40.0), px(STATUS_BAR_HEIGHT)),
    );
    assert!(
        strong_ink(&image, scale, left_box, chrome) > 10,
        "no shell name ink"
    );
    assert!(
        strong_ink(&image, scale, right_box, chrome) > 10,
        "no pid/cwd ink"
    );

    // The cut uses this advance: Geist Mono 11's real one.
    let advance = shaped_width(
        &mut cx,
        window,
        "MMMMMMMMMM",
        "Geist Mono",
        11.0,
        FontWeight::NORMAL,
    ) / 10.0;
    assert!(
        (advance - MONO_META_ADVANCE).abs() < 0.01,
        "Geist Mono 11 advance is {advance}, the cut assumes {MONO_META_ADVANCE}"
    );
}

/// With `[kimbo] enabled = false` nothing of the badge is drawn: its box is
/// terminal ground.
fn badge_hidden_when_disabled() {
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(
            &theme,
            &format!("nobadge-{slug}"),
            "exec cat >/dev/null",
            "",
        );
        cx.update(|cx| {
            let mut look = look::current(cx).clone();
            look.mascot = MascotSettings {
                enabled: false,
                corner: Corner::BottomRight,
            };
            look::install(cx, look);
        });
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        let image = capture(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        let bg = composite(theme.tokens.bg, CLEAR);
        let changed = inner(&image, scale, badge_box(Corner::BottomRight, BOARD))
            .into_iter()
            .filter(|p| (0..3).any(|i| p[i].abs_diff(bg[i]) > 1))
            .count();
        assert_eq!(
            changed, 0,
            "{slug}: {changed} pixels drawn in the hidden badge's box"
        );
    }
}

/// The badge sits in the corner the settings name.
fn badge_follows_the_corner_setting() {
    let theme = builtin("kimbo-dark").expect("built in");
    let mut cx = app_in(&theme, "corners", "exec cat >/dev/null", "");
    // The picture at rest: no greeting (its shake turns the picture and
    // its bubble covers the top corners' neighbours), no motion.
    cx.update(|cx| {
        kimbo::mascot::view::take_app_start(cx);
        cx.set_reduce_motion(true);
    });
    let window = open(&mut cx);
    activate(&mut cx, window);
    support::resize(&mut cx, window, BOARD);
    let scale = scale_factor(&mut cx, window);
    let bg = composite(theme.tokens.bg, CLEAR);
    let corners = [
        Corner::BottomRight,
        Corner::BottomLeft,
        Corner::TopRight,
        Corner::TopLeft,
    ];
    for corner in corners {
        cx.update(|cx| {
            let mut look = look::current(cx).clone();
            look.mascot = MascotSettings {
                enabled: true,
                corner,
            };
            look::install(cx, look);
        });
        let image = capture(&mut cx, window);
        for other in corners {
            let b = badge_box(other, BOARD);
            let shown = pixel(&image, scale, yellow_light(b));
            if other == corner {
                assert!(
                    is_yellow(shown),
                    "badge set to {corner:?}: the picture in its corner: {shown:?}"
                );
            } else {
                assert_within(
                    shown,
                    bg,
                    1,
                    &format!("badge set to {corner:?}: the {other:?} corner"),
                );
            }
        }
    }
}

/// A window that is not active draws its block cursor as a 1 px `fg-3`
/// outline over the ground.
fn unfocused_cursor_is_fg3_outline() {
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(
            &theme,
            &format!("outline-{slug}"),
            "exec cat >/dev/null",
            "",
        );
        let a = open(&mut cx);
        activate(&mut cx, a);
        let b = open(&mut cx);
        activate(&mut cx, b);
        let view = view(&mut cx, a);
        let image = capture(&mut cx, a);
        let scale = scale_factor(&mut cx, a);
        let cursor = cx.update(|cx| view.read(cx).pane().engine().cursor());
        let cell = cell_at(&mut cx, &view, cursor.x, cursor.y);
        let bg = composite(theme.tokens.bg, CLEAR);
        assert_within(
            pixel(
                &image,
                scale,
                gpui::point(cell.origin.x + px(0.25), cell.center().y),
            ),
            composite(theme.tokens.fg_3, bg),
            1,
            &format!("{slug}: the unfocused cursor's left edge"),
        );
        assert_within(
            pixel(&image, scale, cell.center()),
            bg,
            1,
            &format!("{slug}: the unfocused cursor's centre"),
        );
    }
}

/// The pixel in `region` farthest from `ground`: the core of a glyph stem,
/// where the text's own colour shows with full coverage.
fn strongest_ink(
    image: &RgbaImage,
    scale: f32,
    region: Bounds<Pixels>,
    ground: [u8; 4],
) -> [u8; 4] {
    inner(image, scale, region)
        .into_iter()
        .max_by_key(|p| distance(*p, ground))
        .expect("the region holds pixels")
}

/// Text colours of the pane head and status bar: the focused head's name
/// in `fg-2`, the unfocused head's in `fg-3`, the status bar's text in
/// `fg-3`. Each is the strongest ink pixel of its text, within 3 levels of
/// the token over its ground. No cwd, so no `fg-3` separator sits next to
/// the name.
fn head_and_status_text_colours_match_tokens() {
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("text-{slug}"), "exec cat >/dev/null", "");
        let a = open(&mut cx);
        activate(&mut cx, a);
        support::resize(&mut cx, a, BOARD);
        set_pane_info(
            &mut cx,
            a,
            PaneInfo {
                cwd: None,
                ..demo_info()
            },
        );
        let scale = scale_factor(&mut cx, a);
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let chrome = composite(t.chrome, CLEAR);
        let head = |x0: f32| {
            Bounds::new(
                at(x0, PANE_TOP + 4.0),
                gpui::size(px(80.0 - x0), px(PANE_HEAD_HEIGHT - 8.0)),
            )
        };
        // The focused head: the name starts after the dot and the gap.
        let focused_name = head(PANE_HEAD_PAD_X + PANE_DOT + 2.0);
        let status = Bounds::new(
            at(STATUS_PAD_X - 4.0, status_line_y(BOARD_HEIGHT) + 2.0),
            gpui::size(px(60.0), px(STATUS_BAR_HEIGHT - 2.0)),
        );
        let image = capture(&mut cx, a);
        let checks = [
            ("focused head text", focused_name, bg, t.fg_2),
            ("status bar text", status, chrome, t.fg_3),
        ];
        for (what, region, ground, token) in checks {
            assert_within(
                strongest_ink(&image, scale, region, ground),
                composite(token, ground),
                3,
                &format!("{slug}: {what}"),
            );
        }

        // Another window takes focus: the head has no dot and its text is
        // `fg-3`.
        let b = open(&mut cx);
        activate(&mut cx, b);
        let image = capture(&mut cx, a);
        assert_within(
            strongest_ink(&image, scale, head(PANE_HEAD_PAD_X - 4.0), bg),
            composite(t.fg_3, bg),
            3,
            &format!("{slug}: unfocused head text"),
        );
    }
}

fn mouse(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    input: gpui::PlatformInput,
) {
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_event(input, cx);
    })
    .expect("window open");
    cx.run_until_parked();
}

/// A split right at 1280 x 800: the divider is `line` over the content
/// ground at rest, `accent` under the pointer, `accent` while dragged
/// with the pointer outside the window (not hovering it), and `line`
/// again where it was dropped once the button is released.
fn pane_divider_takes_accent_on_hover_and_drag() {
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
    for theme in four_themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(
            &theme,
            &format!("divider-{slug}"),
            "exec cat >/dev/null",
            "",
        );
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        dispatch(&mut cx, window, kimbo::SplitRight);
        let scale = scale_factor(&mut cx, window);
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        // Dividers take `border` (`line` unless the theme sets it).
        let line = composite(t.border, bg);
        let accent = composite(t.accent, bg);
        // The first half takes 640 px; the 1 px line follows.
        let probe = at(640.5, 400.0);
        let check = |cx: &mut HeadlessAppContext, at: gpui::Point<Pixels>, want, what: &str| {
            let image = capture(cx, window);
            assert_within(
                pixel(&image, scale, at),
                want,
                1,
                &format!("{slug}: {what}"),
            );
        };
        check(&mut cx, probe, line, "divider at rest");
        support::move_pointer(&mut cx, window, at(642.0, 400.0));
        check(
            &mut cx,
            probe,
            accent,
            "divider under the pointer (in its grab area)",
        );
        support::move_pointer(&mut cx, window, at(300.0, 400.0));
        check(&mut cx, probe, line, "divider after the pointer left");

        let none = gpui::Modifiers::none();
        mouse(
            &mut cx,
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: probe,
                modifiers: none,
                click_count: 1,
                first_mouse: false,
            }),
        );
        for position in [at(645.5, 400.0), at(700.5, -50.0)] {
            mouse(
                &mut cx,
                window,
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: none,
                }),
            );
        }
        let moved = at(700.5, 400.0);
        check(
            &mut cx,
            moved,
            accent,
            "dragged divider, pointer outside the window",
        );
        mouse(
            &mut cx,
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at(700.5, -50.0),
                modifiers: none,
                click_count: 1,
            }),
        );
        check(&mut cx, moved, line, "dropped divider");
    }
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 25] = [
        (
            "title_is_whole_when_there_is_room",
            title_is_whole_when_there_is_room,
        ),
        ("fonts_are_registered", fonts_are_registered),
        (
            "terminal_draws_no_ligatures_when_off",
            terminal_draws_no_ligatures_when_off,
        ),
        (
            "terminal_cell_is_geist_mono_advance",
            terminal_cell_is_geist_mono_advance,
        ),
        (
            "bold_cell_resolves_to_semibold_face",
            bold_cell_resolves_to_semibold_face,
        ),
        ("bold_cell_draws_heavier_ink", bold_cell_draws_heavier_ink),
        (
            "nerd_glyph_draws_inside_its_cell",
            nerd_glyph_draws_inside_its_cell,
        ),
        (
            "nerd_glyph_in_jetbrains_nerd_family",
            nerd_glyph_in_jetbrains_nerd_family,
        ),
        (
            "terminal_colours_follow_tokens_for_four_themes",
            terminal_colours_follow_tokens_for_four_themes,
        ),
        (
            "theme_switch_reaches_the_untouched_window",
            theme_switch_reaches_the_untouched_window,
        ),
        (
            "title_and_tab_rows_match_tokens",
            title_and_tab_rows_match_tokens,
        ),
        ("icon_button_matches_tokens", icon_button_matches_tokens),
        (
            "floating_layer_draws_edge_ring_and_shadow",
            floating_layer_draws_edge_ring_and_shadow,
        ),
        ("title_text_is_geist_semibold", title_text_is_geist_semibold),
        (
            "activity_dot_replaces_bell_mark",
            activity_dot_replaces_bell_mark,
        ),
        (
            "narrow_window_clips_tabs_and_title",
            narrow_window_clips_tabs_and_title,
        ),
        (
            "tab_row_puts_the_new_tab_button_after_equal_tabs",
            tab_row_puts_the_new_tab_button_after_equal_tabs,
        ),
        (
            "hovered_inactive_tab_takes_the_hover_fill",
            hovered_inactive_tab_takes_the_hover_fill,
        ),
        (
            "pane_status_and_badge_match_tokens",
            pane_status_and_badge_match_tokens,
        ),
        (
            "status_bar_shows_live_pid_and_shell",
            status_bar_shows_live_pid_and_shell,
        ),
        ("badge_hidden_when_disabled", badge_hidden_when_disabled),
        (
            "badge_follows_the_corner_setting",
            badge_follows_the_corner_setting,
        ),
        (
            "unfocused_cursor_is_fg3_outline",
            unfocused_cursor_is_fg3_outline,
        ),
        (
            "head_and_status_text_colours_match_tokens",
            head_and_status_text_colours_match_tokens,
        ),
        (
            "pane_divider_takes_accent_on_hover_and_drag",
            pane_divider_takes_accent_on_hover_and_drag,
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
