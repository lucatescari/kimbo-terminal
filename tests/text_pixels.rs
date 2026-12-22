//! The terminal's text overlays on the real Metal renderer: the
//! selection is painted in the `selection` token over the selected cells,
//! and an unfocused pane dims it like the rest of its colours; find
//! matches are painted in `match` under the text, the current match in
//! `match-current` with its text redrawn in `on-match-current`; a hovered
//! link is underlined in its foreground. Every check
//! reads back pixels; nothing is stubbed. Both built-in themes.
//!
//! Every window runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, printing a fixed text.
//!
//! `harness = false`, runner and helpers copied from `tests/term_pixels.rs`
//! and `tests/pane_pixels.rs`. Pass a substring to run only matching
//! tests: `cargo test --test text_pixels -- dimmed`.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{
    px, Bounds, Entity, ExternalPaths, FileDropEvent, HeadlessAppContext, InputEvent as _, Pixels,
    WindowHandle,
};
use kimbo::look::metrics::{
    BOARD_HEIGHT, BOARD_WIDTH, DROP_HINT_PAD_X, DROP_TINT_ALPHA, FIND_BAR_BOTTOM, FIND_BAR_RIGHT,
    FIND_BAR_WIDTH, FIND_TOGGLE_PAD_X, LINK_UNDERLINE_FROM_BOTTOM, UNFOCUSED_PANE_OPACITY,
};
use kimbo::look::{self, Look};
use kimbo::term_view::FindStep;
use kimbo::{KimboWindow, TerminalLaunch, TerminalView};
use kimbo_config::look::{builtin, Color, LookTheme};
use kimbo_core::text::search::FindQuery;
use kimbo_core::text::select::SelectionMode;
use kimbo_core::text::GridPoint;

use support::{activate, assert_within, capture, composite, headless, open, pixel, scale_factor};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// Prints `$0` and waits.
const SCRIPT: &str = "printf \"$0\"; exec cat >/dev/null";

const CLEAR: [u8; 4] = [0, 0, 0, 255];
const BOARD: gpui::Size<Pixels> = gpui::Size {
    width: px(BOARD_WIDTH),
    height: px(BOARD_HEIGHT),
};

fn themes() -> [LookTheme; 2] {
    [
        builtin("kimbo-dark").expect("built in"),
        builtin("kimbo-light").expect("built in"),
    ]
}

/// `c` with its alpha multiplied by the unfocused pane opacity.
fn dimmed(c: Color) -> Color {
    Color {
        a: (f32::from(c.a) * UNFOCUSED_PANE_OPACITY).round() as u8,
        ..c
    }
}

fn gp(y: isize, col: u16) -> GridPoint {
    GridPoint { y, col }
}

/// A headless app in `theme` whose panes print `text` (a `printf`
/// format).
fn app_in(theme: &LookTheme, tag: &str, text: &str) -> HeadlessAppContext {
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
        text.into(),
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

fn pane_views(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
) -> Vec<Entity<TerminalView>> {
    cx.update(|cx| {
        let panes = window.read(cx).expect("window open").tabs().panes(0);
        panes
            .ids()
            .into_iter()
            .map(|id| panes.view(id).expect("pane exists").clone())
            .collect()
    })
}

/// Draws frames until every view shows `first` on its first row.
fn wait_for(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    views: &[Entity<TerminalView>],
    first: &str,
) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        cx.run_until_parked();
        let _ = capture(cx, window);
        let ready = views.iter().all(|view| {
            cx.update(|cx| {
                view.read(cx)
                    .visible_text()
                    .first()
                    .is_some_and(|row| row == first)
            })
        });
        if ready {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the panes never showed {first:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn cell(cx: &mut HeadlessAppContext, view: &Entity<TerminalView>, col: u16) -> Bounds<Pixels> {
    cx.update(|cx| view.read(cx).cell_bounds(col, 0))
        .expect("a frame was drawn")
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

fn find(cx: &mut HeadlessAppContext, view: &Entity<TerminalView>, text: &str) {
    let query = FindQuery {
        text: text.into(),
        ..FindQuery::default()
    };
    let status =
        cx.update(|cx| view.update(cx, |view, cx| view.find(&query, FindStep::Restart, cx)));
    assert!(status.total > 0, "{text:?} was found");
}

fn select(
    cx: &mut HeadlessAppContext,
    view: &Entity<TerminalView>,
    from: GridPoint,
    to: GridPoint,
) {
    cx.update(|cx| {
        view.update(cx, |view, cx| {
            view.select(from, to, SelectionMode::Cell, cx)
        })
    });
}

/// "a    b" with cells 0 to 5 selected: a selected blank is `selection`
/// over `bg`; a cell past the selection is `bg`.
fn selection_is_drawn_over_cells() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("sel-{slug}"), "\\033[?25la    b");
        let window = open(&mut cx);
        activate(&mut cx, window);
        let view = pane_views(&mut cx, window)[0].clone();
        wait_for(&mut cx, window, std::slice::from_ref(&view), "a    b");
        let scale = scale_factor(&mut cx, window);

        let before = capture(&mut cx, window);
        let probe = cell(&mut cx, &view, 2).center();
        assert_within(
            pixel(&before, scale, probe),
            bg,
            0,
            &format!("{slug}: col 2 before selecting"),
        );

        select(&mut cx, &view, gp(0, 0), gp(0, 5));
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, probe),
            composite(t.selection, bg),
            1,
            &format!("{slug}: a selected blank"),
        );
        let past = cell(&mut cx, &view, 8).center();
        assert_within(
            pixel(&image, scale, past),
            bg,
            0,
            &format!("{slug}: col 8, not selected"),
        );
    }
}

/// A split: the selection in the unfocused (left) pane is drawn at the
/// unfocused opacity; the focused pane, not touched, shows no selection.
fn dimmed_pane_dims_its_selection() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("dim-sel-{slug}"), "\\033[?25lx");
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        dispatch(&mut cx, window, kimbo::SplitRight);
        let views = pane_views(&mut cx, window);
        assert_eq!(views.len(), 2, "the split made two panes");
        wait_for(&mut cx, window, &views, "x");
        let (left, right) = (views[0].clone(), views[1].clone());
        assert!(cx.update(|cx| left.read(cx).is_dimmed()), "left is dimmed");
        let scale = scale_factor(&mut cx, window);

        select(&mut cx, &left, gp(0, 4), gp(0, 10));
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, cell(&mut cx, &left, 6).center()),
            composite(dimmed(t.selection), bg),
            1,
            &format!("{slug}: the unfocused pane's selected blank"),
        );
        assert_within(
            pixel(&image, scale, cell(&mut cx, &right, 6).center()),
            bg,
            0,
            &format!("{slug}: the focused pane, no selection"),
        );

        // The same selection in the focused pane is at full colour.
        select(&mut cx, &right, gp(0, 4), gp(0, 10));
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, cell(&mut cx, &right, 6).center()),
            composite(t.selection, bg),
            1,
            &format!("{slug}: the focused pane's selected blank"),
        );
    }
}

/// Rows "a  b", "a  b", searched for "a  b": the lowest match is the
/// current one, so a blank in it is `match-current`; a blank in the other
/// match is `match` over `bg`. The current match is selected too;
/// the selection colour does not cover it.
fn match_and_current_match_colours() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("match-{slug}"), "\\033[?25la  b\\na  b");
        let window = open(&mut cx);
        activate(&mut cx, window);
        let view = pane_views(&mut cx, window)[0].clone();
        wait_for(&mut cx, window, std::slice::from_ref(&view), "a  b");
        let scale = scale_factor(&mut cx, window);

        find(&mut cx, &view, "a  b");
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, cell_at(&mut cx, &view, 1, 1).center()),
            composite(t.find_match_current, bg),
            1,
            &format!("{slug}: a blank in the current match"),
        );
        assert_within(
            pixel(&image, scale, cell_at(&mut cx, &view, 1, 0).center()),
            composite(t.find_match, bg),
            1,
            &format!("{slug}: a blank in the other match"),
        );
        assert_within(
            pixel(&image, scale, cell_at(&mut cx, &view, 6, 1).center()),
            bg,
            0,
            &format!("{slug}: a cell past the matches"),
        );
    }
}

/// "x█x" with the block in the default foreground: before the find
/// the block's centre is `fg`; in the current match it is redrawn in
/// `on-match-current`.
fn current_match_text_is_inverted() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("inv-{slug}"), "\\033[?25lx\u{2588}x");
        let window = open(&mut cx);
        activate(&mut cx, window);
        let view = pane_views(&mut cx, window)[0].clone();
        wait_for(&mut cx, window, std::slice::from_ref(&view), "x\u{2588}x");
        let scale = scale_factor(&mut cx, window);

        let before = capture(&mut cx, window);
        let probe = cell_at(&mut cx, &view, 1, 0).center();
        assert_within(
            pixel(&before, scale, probe),
            composite(t.fg, bg),
            1,
            &format!("{slug}: the block before the find"),
        );

        find(&mut cx, &view, "x\u{2588}x");
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, probe),
            composite(t.on_find_match_current, bg),
            1,
            &format!("{slug}: the block in the current match"),
        );
    }
}

/// "https://example.com": before the hover the pixel row 2 px above the
/// bottom of col 3 is `bg`; with the pointer on col 3 it is the link's
/// underline in `fg`; col 25, past the link, stays `bg`.
fn link_underline_on_hover() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(
            &theme,
            &format!("link-{slug}"),
            "\\033[?25lhttps://example.com",
        );
        let window = open(&mut cx);
        activate(&mut cx, window);
        let view = pane_views(&mut cx, window)[0].clone();
        wait_for(
            &mut cx,
            window,
            std::slice::from_ref(&view),
            "https://example.com",
        );
        let scale = scale_factor(&mut cx, window);
        // In the 1 px underline, 2 px above the cell's bottom, near the
        // cell's right edge (clear of the 'p' descender's stem).
        let probe = |b: Bounds<Pixels>| {
            gpui::point(
                b.origin.x + b.size.width * 0.85,
                b.origin.y + b.size.height - px(LINK_UNDERLINE_FROM_BOTTOM) + px(0.5),
            )
        };
        let (on, off) = (cell(&mut cx, &view, 3), cell(&mut cx, &view, 25));

        let before = capture(&mut cx, window);
        assert_within(
            pixel(&before, scale, probe(on)),
            bg,
            0,
            &format!("{slug}: col 3 before the hover"),
        );

        support::move_pointer(&mut cx, window, on.center());
        let image = capture(&mut cx, window);
        assert_within(
            pixel(&image, scale, probe(on)),
            composite(t.fg, bg),
            1,
            &format!("{slug}: col 3 underlined"),
        );
        assert_within(
            pixel(&image, scale, probe(off)),
            bg,
            0,
            &format!("{slug}: col 25, past the link"),
        );
    }
}

/// A 48 x 32 PNG filled with (0xe0, 0x10, 0x20).
const RED_PNG: [u8; 107] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x30, 0x00, 0x00, 0x00, 0x20, 0x08, 0x02, 0x00, 0x00, 0x00, 0xdb, 0xb6, 0x6c,
    0x4b, 0x00, 0x00, 0x00, 0x32, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0xed, 0xce, 0x41, 0x0d, 0x00,
    0x00, 0x08, 0x04, 0xa0, 0x8b, 0x60, 0x04, 0xfb, 0xa7, 0x32, 0x8a, 0x2d, 0x9c, 0x0f, 0x36, 0x02,
    0x90, 0xa9, 0x7e, 0x25, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42,
    0x42, 0x42, 0x42, 0x42, 0x42, 0x97, 0x16, 0xf5, 0x23, 0x60, 0x5b, 0x04, 0xb3, 0x45, 0x39, 0x00,
    0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];
const PNG_RED: [u8; 4] = [0xe0, 0x10, 0x20, 255];

/// Hovering the path of a PNG on row 5 draws its thumbnail above the
/// link: the image's centre is the PNG's colour, a point in the 6 px
/// padding is `surface`, and the image's bottom is above the link's cells.
fn thumbnail_drawn_above_the_link() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let file = std::path::PathBuf::from(format!(
            "/tmp/kimbo-thumb-{}-{slug}.png",
            std::process::id()
        ));
        std::fs::write(&file, RED_PNG).expect("write the PNG");
        let path = file.display().to_string();
        let mut cx = app_in(
            &theme,
            &format!("thumb-{slug}"),
            &format!("\\033[?25ltop\\r\\n\\r\\n\\r\\n\\r\\n\\r\\n{path}"),
        );
        let window = open(&mut cx);
        activate(&mut cx, window);
        let view = pane_views(&mut cx, window)[0].clone();
        wait_for(&mut cx, window, std::slice::from_ref(&view), "top");
        let scale = scale_factor(&mut cx, window);
        let link = cell_at(&mut cx, &view, 6, 5);

        let deadline = Instant::now() + OUTPUT_WAIT;
        let image = loop {
            support::move_pointer(&mut cx, window, link.center());
            let _ = capture(&mut cx, window);
            let shown = cx.update(|cx| view.read(cx).preview_image_bounds());
            if let Some(bounds) = shown {
                break bounds;
            }
            assert!(Instant::now() < deadline, "{slug}: no thumbnail");
            std::thread::sleep(Duration::from_millis(20));
        };
        let shot = capture(&mut cx, window);
        assert_eq!(image.size, gpui::size(px(48.0), px(32.0)), "{slug}");
        assert_within(
            pixel(&shot, scale, image.center()),
            PNG_RED,
            2,
            &format!("{slug}: the thumbnail's centre"),
        );
        let surface = composite(t.surface, CLEAR);
        assert_within(
            pixel(
                &shot,
                scale,
                gpui::point(image.origin.x - px(3.0), image.center().y),
            ),
            surface,
            1,
            &format!("{slug}: the padding"),
        );
        let first_row_top = cell_at(&mut cx, &view, 0, 5).origin.y;
        assert!(
            image.origin.y + image.size.height < first_row_top,
            "{slug}: the thumbnail {image:?} is not above row 5 at {first_row_top:?}"
        );
        std::fs::remove_file(&file).ok();
    }
}

/// A file drag entering the focused right pane of a split: a point of
/// that pane away from its text is `accent` at 8 % over `bg`, the centre
/// of the hint pill's left padding is `accent`, and the left pane, not
/// under the drag, stays `bg`.
fn drop_target_look() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("drop-{slug}"), "\\033[?25lx");
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        dispatch(&mut cx, window, kimbo::SplitRight);
        let views = pane_views(&mut cx, window);
        assert_eq!(views.len(), 2, "the split made two panes");
        wait_for(&mut cx, window, &views, "x");
        let (left, right) = (views[0].clone(), views[1].clone());
        let scale = scale_factor(&mut cx, window);
        // Row 3, far from the "x" and the hint in the middle.
        let away = cell_at(&mut cx, &right, 6, 3).center();
        let left_away = cell_at(&mut cx, &left, 6, 3).center();

        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(
                FileDropEvent::Entered {
                    position: away,
                    paths: ExternalPaths(["/tmp/a"].iter().map(PathBuf::from).collect()),
                }
                .to_platform_input(),
                cx,
            );
        })
        .expect("window open");
        cx.run_until_parked();
        let image = capture(&mut cx, window);
        let pill = cx
            .update(|cx| window.read(cx).expect("window open").drop_hint_bounds())
            .expect("the hint pill was laid out");
        let mut tint = t.accent;
        tint.a = (f32::from(t.accent.a) * DROP_TINT_ALPHA).round() as u8;
        let tinted = composite(tint, bg);
        assert_within(
            pixel(&image, scale, away),
            tinted,
            2,
            &format!("{slug}: the pane under the drag is tinted"),
        );
        assert_within(
            pixel(&image, scale, left_away),
            bg,
            0,
            &format!("{slug}: the other pane is not"),
        );
        let padding = gpui::point(pill.origin.x + px(DROP_HINT_PAD_X / 2.0), pill.center().y);
        assert_within(
            pixel(&image, scale, padding),
            composite(t.accent, tinted),
            1,
            &format!("{slug}: the hint pill's left padding"),
        );
    }
}

/// The find bar at 1280 x 800 with a query and `.*` on: its right edge is
/// 12 px inside the pane's and its bottom 16 px above the pane's; a point
/// left of its icon is `surface`; the `.*` toggle (on) is `active` in its
/// left padding, the `Aa` toggle (off) has no fill.
fn find_bar_look() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let bg = composite(t.bg, CLEAR);
        let mut cx = app_in(&theme, &format!("findbar-{slug}"), "\\033[?25lneedle");
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, gpui::size(px(1280.0), px(800.0)));
        let views = pane_views(&mut cx, window);
        wait_for(&mut cx, window, &views, "needle");
        dispatch(&mut cx, window, kimbo::Find);
        let bar = cx
            .update(|cx| window.read(cx).expect("window open").find_bar().cloned())
            .expect("the find bar was made");
        cx.update(|cx| {
            let field = bar.read(cx).field().clone();
            field.update(cx, |field, cx| field.set_text("ne+dle", cx));
        });
        dispatch(&mut cx, window, kimbo::term_view::find_bar::ToggleRegex);
        let _ = capture(&mut cx, window);
        let image = capture(&mut cx, window);
        assert_eq!(
            cx.update(|cx| bar.read(cx).count_text()),
            "1/1",
            "{slug}: the regex ran"
        );
        let scale = scale_factor(&mut cx, window);
        let leaf = cx
            .update(|cx| window.read(cx).expect("window open").find_leaf_bounds())
            .expect("the leaf was laid out");
        let (bar_box, case, regex) = cx.update(|cx| {
            let boxes = bar.read(cx).boxes();
            (boxes.bar.get(), boxes.case.get(), boxes.regex.get())
        });
        let bar_box = bar_box.expect("the bar was laid out");
        let (case, regex) = (case.expect("Aa laid out"), regex.expect(".* laid out"));
        let near = |a: Pixels, b: Pixels| (a - b).abs() <= px(1.0);
        assert!(
            near(bar_box.right(), leaf.right() - px(FIND_BAR_RIGHT)),
            "{slug}: bar {bar_box:?} right vs leaf {leaf:?}"
        );
        assert!(
            near(bar_box.bottom(), leaf.bottom() - px(FIND_BAR_BOTTOM)),
            "{slug}: bar {bar_box:?} bottom vs leaf {leaf:?}"
        );
        assert!(
            near(bar_box.size.width, px(FIND_BAR_WIDTH)),
            "{slug}: {bar_box:?}"
        );
        let surface = composite(t.surface, bg);
        let left = gpui::point(bar_box.left() + px(7.0), bar_box.center().y);
        assert_within(
            pixel(&image, scale, left),
            surface,
            1,
            &format!("{slug}: the bar left of its icon is surface"),
        );
        let pad =
            |b: Bounds<Pixels>| gpui::point(b.left() + px(FIND_TOGGLE_PAD_X / 2.0), b.center().y);
        assert_within(
            pixel(&image, scale, pad(regex)),
            composite(t.active, surface),
            1,
            &format!("{slug}: .* on is active"),
        );
        assert_within(
            pixel(&image, scale, pad(case)),
            surface,
            1,
            &format!("{slug}: Aa off has no fill"),
        );
    }
}

/// The bar with a regular expression that does not compile: the message
/// left of `Aa` is `red`, and the field left of it still shows the query.
/// `KIMBO_SHOTS=<dir>` saves the bar of each theme.
fn find_bar_shows_an_invalid_pattern() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("findbad-{slug}"), "\\033[?25lneedle");
        let window = open(&mut cx);
        activate(&mut cx, window);
        support::resize(&mut cx, window, BOARD);
        let views = pane_views(&mut cx, window);
        wait_for(&mut cx, window, &views, "needle");
        dispatch(&mut cx, window, kimbo::Find);
        let bar = cx
            .update(|cx| window.read(cx).expect("window open").find_bar().cloned())
            .expect("the find bar was made");
        cx.update(|cx| {
            let field = bar.read(cx).field().clone();
            field.update(cx, |field, cx| field.set_text("(ab", cx));
        });
        dispatch(&mut cx, window, kimbo::term_view::find_bar::ToggleRegex);
        let _ = capture(&mut cx, window);
        let image = capture(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        let (bar_box, case) = cx.update(|cx| {
            let boxes = bar.read(cx).boxes();
            (boxes.bar.get().unwrap(), boxes.case.get().unwrap())
        });
        let device = |v: Pixels| (f32::from(v) * scale) as u32;
        if let Some(dir) = std::env::var_os("KIMBO_SHOTS") {
            image::imageops::crop_imm(
                &image,
                device(bar_box.left()),
                device(bar_box.top()),
                device(bar_box.size.width),
                device(bar_box.size.height),
            )
            .to_image()
            .save(std::path::Path::new(&dir).join(format!("find-invalid-{slug}.png")))
            .expect("shot saved");
        }
        let near = |p: [u8; 4], c: [u8; 4]| (0..3).all(|i| p[i].abs_diff(c[i]) <= 30);
        let surface = composite(theme.tokens.surface, composite(theme.tokens.bg, CLEAR));
        let red = composite(theme.tokens.ansi[1], surface);
        let rows = device(bar_box.top() + px(8.0))..device(bar_box.bottom() - px(8.0));
        let columns = |from: Pixels, to: Pixels, is: &dyn Fn([u8; 4]) -> bool| {
            (device(from)..device(to))
                .filter(|&x| rows.clone().any(|y| is(image.get_pixel(x, y).0)))
                .collect::<Vec<_>>()
        };
        let message = columns(bar_box.left(), case.left(), &|p| near(p, red));
        let first = *message.first().expect("a red message");
        let width = (message[message.len() - 1] - first) as f32 / scale;
        assert!(width > 90.0, "{slug}: the message is {width} px wide");
        // The query starts after the icon.
        let query = columns(
            bar_box.left() + px(34.0),
            px(first as f32 / scale - 4.0),
            &|p| !near(p, surface),
        );
        assert!(!query.is_empty(), "{slug}: the field shows no text");
        let shown = (query[query.len() - 1] - query[0]) as f32 / scale;
        assert!(shown > 15.0, "{slug}: only {shown} px of the query show");
    }
}

/// WCAG relative luminance of an sRGB pixel.
fn luminance(p: [u8; 4]) -> f32 {
    let lin = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(p[0]) + 0.7152 * lin(p[1]) + 0.0722 * lin(p[2])
}

/// The WCAG contrast ratio of two pixels.
fn contrast(a: [u8; 4], b: [u8; 4]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// A primary press at `from`, a drag to `to` and the release there, through
/// gpui's real input path.
fn drag_select(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    from: gpui::Point<Pixels>,
    to: gpui::Point<Pixels>,
) {
    use gpui::{
        Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    };
    let input = |cx: &mut HeadlessAppContext, event: PlatformInput| {
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(event, cx);
        })
        .expect("window open");
        cx.run_until_parked();
    };
    support::move_pointer(cx, window, from);
    input(
        cx,
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
    );
    for k in 1..=4 {
        let t = k as f32 / 4.0;
        input(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: gpui::point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            }),
        );
    }
    input(
        cx,
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: to,
            modifiers: Modifiers::none(),
            click_count: 1,
        }),
    );
}

/// A selection, made with the mouse or with ⌘A,
/// is painted in the theme's `terminal.selectionBackground` under the
/// text. "x█x  ab" selected: a selected blank is `selection` over `bg`,
/// the block glyph (default foreground) still shows in `fg` over it, at a
/// contrast of at least 3:1 against the selection. Both built-in themes
/// (Kimbo Dark's selection, #404040, is opaque: painted over the text it
/// hid every glyph).
fn selection_is_under_the_text() {
    for theme in themes() {
        for how in ["mouse", "cmd-a"] {
            let slug = theme.slug.clone();
            let t = &theme.tokens;
            let bg = composite(t.bg, CLEAR);
            let mut cx = app_in(
                &theme,
                &format!("sel-under-{how}-{slug}"),
                "\\033[?25lx\u{2588}x  ab",
            );
            let window = open(&mut cx);
            activate(&mut cx, window);
            let view = pane_views(&mut cx, window)[0].clone();
            wait_for(
                &mut cx,
                window,
                std::slice::from_ref(&view),
                "x\u{2588}x  ab",
            );
            let scale = scale_factor(&mut cx, window);
            let block = cell(&mut cx, &view, 1).center();
            let blank = cell(&mut cx, &view, 3).center();

            match how {
                "mouse" => {
                    let from = cell(&mut cx, &view, 0);
                    let to = cell(&mut cx, &view, 6);
                    drag_select(
                        &mut cx,
                        window,
                        gpui::point(from.origin.x + px(1.0), from.center().y),
                        gpui::point(to.origin.x + to.size.width - px(1.0), to.center().y),
                    );
                }
                _ => dispatch(&mut cx, window, kimbo::SelectAll),
            }
            assert!(
                cx.update(|cx| view.read(cx).selection().is_some()),
                "{slug} ({how}): nothing selected"
            );
            let image = capture(&mut cx, window);
            let selected = composite(t.selection, bg);
            assert_within(
                pixel(&image, scale, blank),
                selected,
                1,
                &format!("{slug} ({how}): a selected blank"),
            );
            let glyph = pixel(&image, scale, block);
            assert_within(
                glyph,
                composite(t.fg, bg),
                1,
                &format!("{slug} ({how}): the selected block glyph"),
            );
            let ratio = contrast(glyph, selected);
            assert!(
                ratio >= 3.0,
                "{slug} ({how}): the glyph's contrast on the selection is {ratio:.2}"
            );
        }
    }
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 10] = [
        (
            "selection_is_drawn_over_cells",
            selection_is_drawn_over_cells,
        ),
        (
            "dimmed_pane_dims_its_selection",
            dimmed_pane_dims_its_selection,
        ),
        ("selection_is_under_the_text", selection_is_under_the_text),
        (
            "match_and_current_match_colours",
            match_and_current_match_colours,
        ),
        (
            "current_match_text_is_inverted",
            current_match_text_is_inverted,
        ),
        ("link_underline_on_hover", link_underline_on_hover),
        (
            "thumbnail_drawn_above_the_link",
            thumbnail_drawn_above_the_link,
        ),
        ("drop_target_look", drop_target_look),
        ("find_bar_look", find_bar_look),
        (
            "find_bar_shows_an_invalid_pattern",
            find_bar_shows_an_invalid_pattern,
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
