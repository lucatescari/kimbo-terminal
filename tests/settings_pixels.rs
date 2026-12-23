//! Settings, the welcome popup and toasts on the real Metal renderer: where
//! the dialog, its nav, rows and controls, the toast pill and the welcome
//! card land and in which colours, in Kimbo Dark and Kimbo Light, at the
//! board's size (1280 x 800) and in the smallest window (600 x 400).
//!
//! Positions come from the app's layout probe (`ui::probe`,
//! the headless context cannot read gpui's debug bounds) and from the
//! metrics; every colour claim is a pixel read back from Metal. Colours
//! are the tokens of the theme in effect, composited the way the renderer
//! does (`support::composite`).
//!
//! `harness = false`, same runner as `tests/palette_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;

use gpui::{
    px, Bounds, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, ScrollDelta, ScrollEvent, Size, TouchPhase, WindowHandle,
};
use image::RgbaImage;
use kimbo::data::DataPaths;
use kimbo::look::metrics::{
    BOARD_HEIGHT, BOARD_WIDTH, DISABLED_OPACITY, LINE, LISTBOX_OPTION_HEIGHT, LISTBOX_PAD,
    SLIDER_KNOB, SLIDER_KNOB_RING, SLIDER_WIDTH, SWITCH_INSET, SWITCH_KNOB, SWITCH_WIDTH,
    TOAST_BOTTOM, TOAST_HEIGHT, TOAST_ICON, TOAST_PAD_LEFT, TOAST_WIDTH,
};
use kimbo::settings;
use kimbo::settings::model::Density;
use kimbo::settings_ui::{row_selector, SettingsPage, SettingsView};
use kimbo::toast::Toast;
use kimbo::ui::probe;
use kimbo::{KimboWindow, TerminalLaunch};
use kimbo_config::community::{CommunityThemeEntry, ManifestSwatches};
use kimbo_config::look::{builtin, Color, LookTheme, Tokens};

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
/// A blank point of the content (its top padding, right of the heading).
const CONTENT_BLANK: (f32, f32) = (700.0, 120.0);
/// A point of the nav's left padding, beside the items.
const NAV_BLANK: (f32, f32) = (190.0, 400.0);

const SHOW_WELCOME: &str = "Show welcome on startup";
const CURSOR_BLINK: &str = "Cursor blink";
const TRANSPARENT_BLACK: &str = "Transparent black background";
const OPEN_ON_LAUNCH: &str = "Open on launch";
const DEFAULT_SHELL: &str = "Default shell";
const OPACITY: &str = "Background opacity";

fn themes() -> [LookTheme; 2] {
    [
        builtin("kimbo-dark").expect("built in"),
        builtin("kimbo-light").expect("built in"),
    ]
}

fn at(x: f32, y: f32) -> Point<Pixels> {
    gpui::point(px(x), px(y))
}

/// The pixel at logical `(x, y)` plus a quarter pixel, inside the device
/// pixel that holds the logical point.
fn px_at(image: &RgbaImage, scale: f32, x: f32, y: f32) -> [u8; 4] {
    pixel(image, scale, at(x + 0.25, y + 0.25))
}

fn rect(b: Bounds<Pixels>) -> (f32, f32, f32, f32) {
    (
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    )
}

fn centre_y(b: Bounds<Pixels>) -> f32 {
    f32::from(b.origin.y) + f32::from(b.size.height) / 2.0
}

fn left(b: Bounds<Pixels>) -> f32 {
    f32::from(b.origin.x)
}

fn top(b: Bounds<Pixels>) -> f32 {
    f32::from(b.origin.y)
}

fn bottom(b: Bounds<Pixels>) -> f32 {
    f32::from(b.origin.y + b.size.height)
}

fn right(b: Bounds<Pixels>) -> f32 {
    f32::from(b.origin.x + b.size.width)
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    left(inner) >= left(outer)
        && top(inner) >= top(outer)
        && right(inner) <= right(outer)
        && bottom(inner) <= bottom(outer)
}

/// A headless app with the settings store on a temporary `HOME`, in
/// `theme`, panes running a quiet `cat`, the layout probe on.
fn app_in(theme: &LookTheme, tag: &str) -> HeadlessAppContext {
    let mut cx = headless();
    probe::enable();
    probe::clear();
    let home = support::test_home(tag);
    std::fs::create_dir_all(&home).expect("temp HOME");
    let slug = theme.slug.clone();
    cx.update(|cx| {
        kimbo::settings_apply::install(cx, Some(DataPaths::for_home(&home)));
        settings::update(cx, |s| s.config.theme.name = slug);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| kimbo::look::current(cx).theme.slug.clone()),
        theme.slug,
        "the theme in effect"
    );
    let mut launch = TerminalLaunch::isolated_sh(home);
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "exec cat >/dev/null".into(),
    ]);
    cx.update(|cx| {
        cx.set_global(launch);
        // The toast's slide runs on the real clock; at rest at once.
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

fn settings_view(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
) -> gpui::Entity<SettingsView> {
    cx.update(|cx| {
        window
            .read(cx)
            .expect("window open")
            .settings_view()
            .cloned()
    })
    .expect("Settings is open")
}

/// Opens Settings with ⌘,'s action and shows `page`.
fn open_settings(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    page: SettingsPage,
) {
    dispatch(cx, window, kimbo::OpenSettings);
    let view = settings_view(cx, window);
    cx.update_window(window.into(), |_, window, cx| {
        view.update(cx, |v, cx| v.set_page(page, window, cx))
    })
    .expect("window open");
    cx.run_until_parked();
}

/// A fresh frame, drawn twice (a listbox is placed from the frame
/// before), with every probed box recorded anew.
fn frame(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> RgbaImage {
    probe::clear();
    let _ = capture(cx, window);
    capture(cx, window)
}

fn bounds(window: WindowHandle<KimboWindow>, name: &str) -> Bounds<Pixels> {
    probe::bounds(window.window_id(), name).unwrap_or_else(|| panic!("{name} was not drawn"))
}

/// The probe name of the shown page's row titled `title`: rows are probed
/// by index, and an index moves when rows move between pages.
fn row_titled(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    title: &str,
) -> String {
    let _ = frame(cx, window);
    let view = settings_view(cx, window);
    let ix = cx
        .update(|cx| {
            view.read(cx)
                .rows_shown()
                .iter()
                .position(|(t, _)| t.as_ref() == title)
        })
        .unwrap_or_else(|| panic!("no row titled {title}"));
    row_selector(ix)
}

/// Shows `page` in the Settings that is already open (⌘,'s action
/// toggles, so a second `open_settings` would close it).
fn show_page(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, page: SettingsPage) {
    let view = settings_view(cx, window);
    cx.update_window(window.into(), |_, window, cx| {
        view.update(cx, |v, cx| v.set_page(page, window, cx))
    })
    .expect("window open");
    cx.run_until_parked();
}

fn input(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, event: PlatformInput) {
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_event(event, cx);
    })
    .expect("window open");
    cx.run_until_parked();
}

/// A primary click at `p`, through gpui's real input path.
fn click(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, p: Point<Pixels>) {
    support::move_pointer(cx, window, p);
    input(
        cx,
        window,
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: p,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
    );
    input(
        cx,
        window,
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: p,
            modifiers: Modifiers::none(),
            click_count: 1,
        }),
    );
}

/// One wheel step over the content at `p`: down (`dy` < 0) or up. The
/// pointer moves there first, as a real wheel's pointer is.
fn wheel(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    p: Point<Pixels>,
    dy: f32,
) {
    support::move_pointer(cx, window, p);
    input(
        cx,
        window,
        PlatformInput::Scroll(ScrollEvent {
            position: p,
            delta: ScrollDelta::Pixels(gpui::point(px(0.0), px(dy))),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: Default::default(),
        }),
    );
}

/// Scrolls the content until `name` lies inside it (inside its 32 px
/// padding), and returns the frame that shows it.
fn reveal(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, name: &str) -> RgbaImage {
    let mut image = frame(cx, window);
    for _ in 0..60 {
        let content = bounds(window, "settings-content");
        let target = bounds(window, name);
        if top(target) >= top(content) + 32.0 && bottom(target) <= bottom(content) - 32.0 {
            return image;
        }
        let dy = if bottom(target) > bottom(content) - 32.0 {
            -60.0
        } else {
            60.0
        };
        wheel(cx, window, content.center(), dy);
        image = frame(cx, window);
    }
    panic!("{name} never scrolled into view");
}

/// `colour` with its alpha scaled, as gpui's `opacity` draws it.
fn dimmed(colour: Color, opacity: f32) -> Color {
    Color {
        a: (f32::from(colour.a) * opacity).round() as u8,
        ..colour
    }
}

/// The dialog's `surface` over the scrim over what was there.
fn surface_of(t: &Tokens, before: [u8; 4]) -> [u8; 4] {
    composite(t.surface, composite(t.scrim, before))
}

/// Each test runs for both themes; `body` gets the theme, a fresh app, its
/// window of `size` with Settings open at `page`, and the frame before.
fn for_themes(
    name: &str,
    size: Size<Pixels>,
    page: SettingsPage,
    mut body: impl FnMut(&LookTheme, &mut HeadlessAppContext, WindowHandle<KimboWindow>, RgbaImage),
) {
    for theme in themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("{name}-{slug}"));
        let window = board(&mut cx, size);
        let before = capture(&mut cx, window);
        open_settings(&mut cx, window, page);
        body(&theme, &mut cx, window, before);
    }
}

/// The content's `surface` as drawn in `image` (checked against the
/// tokens in `dialog_sits_where_the_board_has_it`).
fn content_surface(image: &RgbaImage, scale: f32) -> [u8; 4] {
    px_at(image, scale, CONTENT_BLANK.0, CONTENT_BLANK.1)
}

fn dialog_sits_where_the_board_has_it() {
    for_themes(
        "dialog",
        BOARD,
        SettingsPage::General,
        |theme, cx, window, before| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            let after = frame(cx, window);
            assert_eq!(
                rect(bounds(window, "settings-dialog")),
                (180.0, 80.0, 920.0, 640.0),
                "{slug}: the dialog's box"
            );
            let (cx0, cy0) = CONTENT_BLANK;
            let surface = surface_of(t, px_at(&before, scale, cx0, cy0));
            assert_within(
                px_at(&after, scale, cx0, cy0),
                surface,
                1,
                &format!("{slug}: the content's blank ({cx0}, {cy0}) is surface"),
            );
            let (nx, ny) = NAV_BLANK;
            let nav_surface = surface_of(t, px_at(&before, scale, nx, ny));
            let chrome = composite(t.chrome, nav_surface);
            assert_within(
                px_at(&after, scale, nx, ny),
                chrome,
                1,
                &format!("{slug}: the nav ({nx}, {ny}) is chrome"),
            );
            assert_within(
                px_at(&after, scale, 400.0, ny),
                composite(t.line, chrome),
                1,
                &format!("{slug}: the nav's right edge at x 400 is line over chrome"),
            );
            assert_within(
                px_at(&after, scale, 401.0, ny),
                surface_of(t, px_at(&before, scale, 401.0, ny)),
                1,
                &format!("{slug}: x 401 is the content's surface"),
            );
        },
    );
}

fn scrim_covers_the_window() {
    for_themes(
        "scrim",
        BOARD,
        SettingsPage::General,
        |theme, cx, window, before| {
            let slug = &theme.slug;
            let scale = scale_factor(cx, window);
            let after = frame(cx, window);
            // Both points are far from the dialog, past its shadow, so only
            // the scrim darkens them.
            for (x, y) in [(40.0, 700.0), (1200.0, 60.0)] {
                assert_within(
                    px_at(&after, scale, x, y),
                    composite(theme.tokens.scrim, px_at(&before, scale, x, y)),
                    1,
                    &format!("{slug}: scrim over ({x}, {y})"),
                );
            }
        },
    );
}

fn current_nav_item_and_others() {
    for_themes(
        "nav",
        BOARD,
        SettingsPage::General,
        |theme, cx, window, before| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            let after = frame(cx, window);
            let general = bounds(window, &SettingsPage::General.nav_selector());
            let font = bounds(window, &SettingsPage::Font.nav_selector());
            let x = left(general) + 4.0;
            let chrome = |y: f32| composite(t.chrome, surface_of(t, px_at(&before, scale, x, y)));
            let gy = centre_y(general);
            assert_within(
                px_at(&after, scale, x, gy),
                composite(t.hover, chrome(gy)),
                1,
                &format!("{slug}: the current item (General) has the hover fill"),
            );
            let fy = centre_y(font);
            assert_within(
                px_at(&after, scale, x, fy),
                chrome(fy),
                1,
                &format!("{slug}: another item (Font) shows the nav's chrome"),
            );
        },
    );
}

fn switch_on_and_off_colours() {
    for_themes(
        "switch",
        BOARD,
        SettingsPage::Appearance,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            cx.update(|cx| settings::update(cx, |s| s.prefs.transparent_black_bg = false));
            cx.run_until_parked();
            let on_name = format!("switch:{CURSOR_BLINK}");
            let image = reveal(cx, window, &on_name);
            let surface = content_surface(&image, scale);
            let on = bounds(window, &on_name);
            let cy = centre_y(on);
            let accent = composite(t.accent, surface);
            assert_within(
                px_at(&image, scale, left(on) + 4.0, cy),
                accent,
                1,
                &format!("{slug}: an on switch's track is accent"),
            );
            let knob_x = left(on) + SWITCH_WIDTH - SWITCH_INSET - SWITCH_KNOB / 2.0;
            assert_within(
                px_at(&image, scale, knob_x, cy),
                composite(t.on_accent, accent),
                1,
                &format!("{slug}: an on switch's knob is on-accent, at the right"),
            );
            let off_name = format!("switch:{TRANSPARENT_BLACK}");
            let image = reveal(cx, window, &off_name);
            let off = bounds(window, &off_name);
            let cy = centre_y(off);
            let active = composite(t.active, surface);
            // The off knob covers the left; the track shows at the right.
            assert_within(
                px_at(&image, scale, right(off) - 6.0, cy),
                active,
                1,
                &format!("{slug}: an off switch's track is active"),
            );
            assert_within(
                px_at(
                    &image,
                    scale,
                    left(off) + SWITCH_INSET + SWITCH_KNOB / 2.0,
                    cy,
                ),
                composite(t.fg_3, active),
                1,
                &format!("{slug}: an off switch's knob is fg-3, at the left"),
            );
        },
    );
}

fn select_and_listbox_draw_above_rows() {
    for_themes(
        "listbox",
        BOARD,
        SettingsPage::General,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            let closed = frame(cx, window);
            let surface = content_surface(&closed, scale);
            let select = bounds(window, &format!("select:{OPEN_ON_LAUNCH}"));
            let shell = bounds(window, &format!("select:{DEFAULT_SHELL}"));
            let shell_probe = (left(shell) + 6.0, centre_y(shell));
            assert_within(
                px_at(&closed, scale, shell_probe.0, shell_probe.1),
                composite(t.raised, surface),
                1,
                &format!("{slug}: the Default shell select before"),
            );
            click(cx, window, select.center());
            let open = frame(cx, window);
            let list = bounds(window, &format!("listbox:{OPEN_ON_LAUNCH}"));
            let option_top =
                |ix: usize| top(list) + LINE + LISTBOX_PAD + ix as f32 * LISTBOX_OPTION_HEIGHT;
            // Above the option's text line, clear of the glyphs.
            let x = left(list) + LINE + LISTBOX_PAD + 100.0;
            let listbox_surface = composite(t.surface, surface);
            assert_within(
                px_at(&open, scale, x, option_top(0) + 4.0),
                composite(t.hover, listbox_surface),
                1,
                &format!("{slug}: the selected option has the hover fill"),
            );
            assert_within(
                px_at(&open, scale, x, option_top(1) + 4.0),
                listbox_surface,
                1,
                &format!("{slug}: an unselected option is surface"),
            );
            assert!(
                shell.intersects(&list),
                "{slug}: the listbox {list:?} lies over the Default shell select {shell:?}"
            );
            assert_within(
                px_at(&open, scale, shell_probe.0, shell_probe.1),
                listbox_surface,
                1,
                &format!("{slug}: the Default shell select is hidden under the listbox"),
            );
            // The bottom edge: the device pixel row just above the bottom.
            assert_within(
                pixel(&open, scale, at(x, bottom(list) - 0.5 / scale)),
                composite(t.line_strong, listbox_surface),
                1,
                &format!("{slug}: the listbox's bottom edge is line-strong"),
            );
        },
    );
}

fn slider_track_and_knob() {
    for_themes(
        "slider",
        BOARD,
        SettingsPage::Appearance,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            cx.update(|cx| settings::update(cx, |s| s.prefs.background_opacity = 60));
            cx.run_until_parked();
            let name = format!("slider-track:{OPACITY}");
            let image = reveal(cx, window, &name);
            let surface = content_surface(&image, scale);
            let track = bounds(window, &name);
            let cy = centre_y(track);
            let knob = left(track) + SLIDER_WIDTH * 0.6;
            let active = composite(t.active, surface);
            assert_within(
                px_at(&image, scale, left(track) + 30.0, cy),
                composite(t.accent, active),
                1,
                &format!("{slug}: the track left of the knob is accent"),
            );
            assert_within(
                px_at(&image, scale, knob + SLIDER_KNOB / 2.0 + 10.0, cy),
                active,
                1,
                &format!("{slug}: the track right of the knob is active"),
            );
            let knob_fill = composite(t.surface, active);
            assert_within(
                px_at(&image, scale, knob, cy),
                knob_fill,
                1,
                &format!("{slug}: the knob's centre is surface"),
            );
            // Its ring: 1.5 px (3 device pixels), read at the knob's top,
            // above the 4 px track (surface behind it). The first device row is
            // the circle's anti-aliased edge; the second is all ring.
            assert!(SLIDER_KNOB_RING * scale >= 2.0);
            assert_within(
                pixel(&image, scale, at(knob, top(track) + 1.5 / scale)),
                composite(t.accent, knob_fill),
                1,
                &format!("{slug}: the knob's ring is accent"),
            );
        },
    );
}

fn theme_cards_preview_their_theme() {
    let light = builtin("kimbo-light").expect("built in");
    for_themes(
        "cards",
        BOARD,
        SettingsPage::Appearance,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            let image = reveal(cx, window, "theme-card-kimbo-light");
            let surface = content_surface(&image, scale);
            let card = bounds(window, "theme-card-kimbo-light");
            // Below the preview's text, above its bottom line (112 high).
            let (x, y) = (
                left(card) + f32::from(card.size.width) / 2.0,
                top(card) + 100.0,
            );
            assert_within(
                px_at(&image, scale, x, y),
                composite(light.tokens.bg, composite(t.surface, surface)),
                1,
                &format!("{slug}: Kimbo Light's preview is Kimbo Light's bg"),
            );
            let selected = format!("theme-card-{slug}");
            let image = reveal(cx, window, &selected);
            let card = bounds(window, &selected);
            // Its left edge, in the name area (below the preview, clear of
            // the corners).
            assert_within(
                pixel(
                    &image,
                    scale,
                    at(left(card) + 0.25 / scale, top(card) + 130.0),
                ),
                composite(t.accent, composite(t.surface, surface)),
                1,
                &format!("{slug}: the selected card's ring is accent"),
            );
        },
    );
}

/// Saves `image` as `<KIMBO_SHOTS>/<name>-<KIMBO_SHOT_TAG>.png` when
/// `KIMBO_SHOTS` is set (before and after pictures for a review; not an
/// assertion).
fn save_shot(image: &RgbaImage, name: &str) {
    let Some(dir) = std::env::var_os("KIMBO_SHOTS") else {
        return;
    };
    let tag = std::env::var("KIMBO_SHOT_TAG").unwrap_or_else(|_| "shot".into());
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    image
        .save(dir.join(format!("{name}-{tag}.png")))
        .expect("shot saved");
}

/// A community index entry with its own background, for the gallery's
/// cards in [`theme_card_corners_show_what_is_behind`].
fn corner_entry(slug: &str, kind: &str, bg: &str, fg: &str) -> CommunityThemeEntry {
    CommunityThemeEntry {
        slug: slug.into(),
        name: slug.into(),
        theme_type: kind.into(),
        author: "@ada".into(),
        version: "1.0.0".into(),
        swatches: ManifestSwatches {
            background: bg.into(),
            foreground: fg.into(),
            accent: "#33aa55".into(),
            cursor: fg.into(),
        },
        download_url: format!("https://raw.githubusercontent.com/x/y/main/{slug}.json"),
    }
}

/// A theme card is rounded, and gpui clips children to a box, not to its
/// rounded corners: the preview must round its own top corners, or its
/// colour shows outside the card's curve (a light preview in a dark app
/// had four white corners sticking out). Just inside each corner of every
/// installed card and every gallery card, outside the curve, the pixel is
/// what is behind the card, in Kimbo Dark (with a light theme's and a
/// light gallery theme's card) and in Kimbo Light (with a dark one's).
/// The selected card, with its thicker ring, is among them.
fn theme_card_corners_show_what_is_behind() {
    use kimbo::themes::catalog::{self, FakeCatalog};
    let index = kimbo_config::community::CommunityIndex {
        generated: "2026-12-16".into(),
        themes: vec![
            corner_entry("corner-paper", "light", "#FAFAFA", "#202020"),
            corner_entry("corner-ink", "dark", "#050505", "#F0F0F0"),
        ],
    };
    // The point checked: this far in from both edges of a corner. The
    // curve (radius 16) is 4.7 px in from the corner along the diagonal,
    // so the point lies 3 px outside it, clear of its antialiasing.
    const IN: f32 = 2.0;
    // Every corner of both themes is checked (and both pictures saved)
    // before the test fails, so one run shows every corner that leaks.
    let mut leaks = Vec::new();
    for theme in themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("corners-{slug}"));
        let fake = std::sync::Arc::new(FakeCatalog {
            index: Some(index.clone()),
            ..FakeCatalog::default()
        });
        cx.update(|cx| catalog::init(cx, fake));
        let window = board(&mut cx, BOARD);
        open_settings(&mut cx, window, SettingsPage::Appearance);
        let scale = scale_factor(&mut cx, window);
        let mut cards: Vec<String> = kimbo::themes::builtin::BUILTIN_SLUGS
            .iter()
            .map(|s| format!("theme-card-{s}"))
            .collect();
        cards.push("gallery-card-corner-paper".into());
        cards.push("gallery-card-corner-ink".into());
        for name in &cards {
            let image = reveal(&mut cx, window, name);
            if name == "theme-card-kimbo-dark" {
                save_shot(&image, &format!("theme-grid-{slug}"));
            }
            let card = bounds(window, name);
            // What is behind the cards: the content's right padding beside
            // the card. A fixed point of the content can lie on another
            // card once the page has scrolled.
            let content = bounds(window, "settings-content");
            let behind = px_at(&image, scale, right(content) - 8.0, centre_y(card));
            let (l, t, r, b) = (left(card), top(card), right(card), bottom(card));
            // `px_at` reads a quarter pixel right of and below the point.
            let corners = [
                ("top left", l + IN, t + IN),
                ("top right", r - IN - 1.0, t + IN),
                ("bottom left", l + IN, b - IN - 1.0),
                ("bottom right", r - IN - 1.0, b - IN - 1.0),
            ];
            for (corner, x, y) in corners {
                let got = px_at(&image, scale, x, y);
                if (0..3).any(|i| got[i].abs_diff(behind[i]) > 2) {
                    leaks.push(format!(
                        "{slug}: {name}'s {corner} corner is {got:?}, not {behind:?} behind it"
                    ));
                }
            }
        }
        cx.update(catalog::init_offline);
    }
    assert!(
        leaks.is_empty(),
        "colour outside the cards' rounded corners:\n{}",
        leaks.join("\n")
    );
}

/// A test-only Settings row whose control is "Coming soon": every row of
/// the app went live, but the widget stays
/// for the next one, so its look is checked on a fixture row drawn with the
/// app's own `settings_row`, `coming_soon_for` and `switch` on `surface`.
struct ComingSoonFixture;

/// The fixture row's title (and its switch's label).
const SOON_FIXTURE: &str = "Fixture row";
/// A blank point of the fixture's `surface`, below the row.
const SOON_BLANK: (f32, f32) = (20.0, 140.0);

impl gpui::Render for ComingSoonFixture {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{div, ParentElement, Styled};
        use kimbo::ui::{coming_soon_for, settings_row, switch};
        let surface = kimbo::look::current(cx).color(kimbo_config::look::TokenKey::Surface);
        div()
            .size_full()
            .bg(surface)
            .p(px(24.0))
            .child(settings_row(
                SOON_FIXTURE,
                None,
                coming_soon_for(
                    SOON_FIXTURE,
                    switch("soon-fixture", true, true, SOON_FIXTURE),
                ),
                true,
                Density::Comfortable,
            ))
    }
}

fn coming_soon_tag_and_dimmed_control() {
    for theme in themes() {
        let slug = &theme.slug;
        let t = &theme.tokens;
        let mut cx = app_in(&theme, &format!("soon-{slug}"));
        let window = cx
            .open_window(gpui::size(px(600.0), px(200.0)), |_, cx| {
                gpui::AppContext::new(cx, |_| ComingSoonFixture)
            })
            .expect("fixture window opens");
        cx.run_until_parked();
        probe::clear();
        let _ = capture(&mut cx, window);
        let image = capture(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        let surface = px_at(&image, scale, SOON_BLANK.0, SOON_BLANK.1);
        assert_within(
            surface,
            composite(t.surface, CLEAR),
            1,
            &format!("{slug}: the fixture's ground is surface"),
        );
        let found = |name: &str| {
            probe::bounds(window.window_id(), name)
                .unwrap_or_else(|| panic!("{name} was not drawn"))
        };
        let switch = found(&format!("switch:{SOON_FIXTURE}"));
        assert_within(
            px_at(&image, scale, left(switch) + 4.0, centre_y(switch)),
            composite(dimmed(t.accent, DISABLED_OPACITY), surface),
            2,
            &format!("{slug}: the dimmed switch's track is accent at 0.55 over surface"),
        );
        let tag = found(&format!("coming-soon:{SOON_FIXTURE}"));
        assert!(
            left(tag) < left(switch),
            "{slug}: the tag sits before the control"
        );
        assert_within(
            pixel(&image, scale, at(left(tag) + 0.25 / scale, centre_y(tag))),
            composite(t.line_strong, surface),
            1,
            &format!("{slug}: the Coming soon tag's ring is line-strong, not dimmed"),
        );
    }
}

/// The Claude Code page on Metal: an on switch is accent; the rate-limit
/// switch (off) is drawn plain; the sound switch is dimmed while both
/// notifications are off; the hooks status is drawn in the content.
fn claude_page_rows_and_dimmed_controls() {
    for_themes(
        "claude",
        BOARD,
        SettingsPage::ClaudeCode,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            let hud = format!("switch:{}", "Show Claude HUD when claude is running");
            let image = reveal(cx, window, &hud);
            let surface = content_surface(&image, scale);
            let on = bounds(window, &hud);
            assert_within(
                px_at(&image, scale, left(on) + 4.0, centre_y(on)),
                composite(t.accent, surface),
                1,
                &format!("{slug}: the HUD switch is on (accent)"),
            );
            let rate = "switch:Show Claude rate limits".to_string();
            let image = reveal(cx, window, &rate);
            let off = bounds(window, &rate);
            assert_within(
                px_at(&image, scale, right(off) - 6.0, centre_y(off)),
                composite(t.active, surface),
                2,
                &format!("{slug}: the rate-limit switch's track at full opacity"),
            );
            let sound = "switch:Play sound on macOS notification".to_string();
            let image = reveal(cx, window, &sound);
            let s = bounds(window, &sound);
            assert_within(
                px_at(&image, scale, right(s) - 6.0, centre_y(s)),
                composite(dimmed(t.active, DISABLED_OPACITY), surface),
                2,
                &format!("{slug}: the sound switch is dimmed with both notifications off"),
            );
            let _ = reveal(cx, window, "claude-hooks-status");
            let status = bounds(window, "claude-hooks-status");
            let content = bounds(window, "settings-content");
            assert!(
                inside(status, content),
                "{slug}: the hooks status is drawn in the content"
            );
        },
    );
}

fn density_moves_the_lines() {
    for_themes(
        "density",
        BOARD,
        SettingsPage::General,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            let image = frame(cx, window);
            let surface = content_surface(&image, scale);
            let line = composite(t.line, surface);
            let row = bounds(window, &row_selector(0));
            let x = left(row) + 200.0;
            let old_y = bottom(row) - 0.5;
            assert_within(
                px_at(&image, scale, x, old_y - 0.25),
                line,
                1,
                &format!("{slug}: comfortable: the line under row 0"),
            );
            cx.update(|cx| settings::update(cx, |s| s.prefs.density = Density::Roomy));
            cx.run_until_parked();
            let image = frame(cx, window);
            let new_row = bounds(window, &row_selector(0));
            assert_eq!(
                bottom(new_row) - bottom(row),
                8.0,
                "{slug}: roomy: row 0 ends 8 px lower"
            );
            assert_within(
                px_at(&image, scale, x, old_y + 8.0 - 0.25),
                line,
                1,
                &format!("{slug}: roomy: the line 8 px lower"),
            );
            assert_within(
                px_at(&image, scale, x, old_y - 0.25),
                surface,
                1,
                &format!("{slug}: roomy: no line at the old place"),
            );
        },
    );
}

fn toast_pill_where_the_board_has_it() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let mut cx = app_in(&theme, &format!("toast-{slug}"));
        let window = board(&mut cx, BOARD);
        let scale = scale_factor(&mut cx, window);
        let before = capture(&mut cx, window);
        let id = window
            .update(&mut cx, |root, _, cx| {
                root.show_toast(Toast::success("Theme applied").detail("kimbo-dark"), cx)
            })
            .expect("window open");
        cx.run_until_parked();
        let image = frame(&mut cx, window);
        let toast = bounds(window, &format!("toast-{}", id.0));
        assert_eq!(
            rect(toast),
            (
                (BOARD_WIDTH - TOAST_WIDTH) / 2.0,
                BOARD_HEIGHT - TOAST_BOTTOM - TOAST_HEIGHT,
                TOAST_WIDTH,
                TOAST_HEIGHT
            ),
            "{slug}: the toast's box (490, 716, 300, 52)"
        );
        let cy = centre_y(toast);
        // Right of the text, left of the pill's round end.
        let (bx, by) = (right(toast) - 30.0, cy);
        let surface = composite(t.surface, px_at(&before, scale, bx, by));
        assert_within(
            px_at(&image, scale, bx, by),
            surface,
            1,
            &format!("{slug}: the toast's inside is surface"),
        );
        // The icon slot: 22 px after the 1 px edge and the 16 px pad. The
        // icon is Lucide's circle-check stroke with no filled ball behind
        // it, so 5 px left of its centre (inside the ring, clear of the
        // check) is the pill's surface. Its stroke colours are checked in
        // claude_pixels' toast_icons_are_coloured_by_meaning.
        let circle_cx = left(toast) + LINE + TOAST_PAD_LEFT + TOAST_ICON / 2.0;
        let ground = composite(t.surface, px_at(&before, scale, circle_cx - 5.0, cy));
        assert_within(
            px_at(&image, scale, circle_cx - 5.0, cy),
            ground,
            1,
            &format!("{slug}: no filled ball behind the success icon"),
        );
        assert_within(
            px_at(&image, scale, circle_cx - TOAST_ICON / 2.0 - 3.0, cy),
            ground,
            1,
            &format!("{slug}: surface left of the circle"),
        );
    }
}

fn welcome_where_the_board_has_it() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        let mut cx = app_in(&theme, &format!("welcome-{slug}"));
        let window = board(&mut cx, BOARD);
        let scale = scale_factor(&mut cx, window);
        let before = capture(&mut cx, window);
        window
            .update(&mut cx, |root, window, cx| root.show_welcome(window, cx))
            .expect("window open");
        cx.run_until_parked();
        let image = icon_drawn(&mut cx, window, "welcome-logo");
        let card = bounds(window, "welcome");
        assert_eq!(
            (left(card), f32::from(card.size.width), top(card)),
            (380.0, 520.0, 140.0),
            "{slug}: the welcome card's x, width and top"
        );
        let card_surface = |x: f32, y: f32| surface_of(t, px_at(&before, scale, x, y));
        // The logo: 44 px, after the 1 px edge and the 28 px pad. It is
        // the app icon: its light frame at the left edge, its dark screen
        // inside.
        let logo = bounds(window, "welcome-logo");
        assert_eq!(
            (left(logo), top(logo), f32::from(logo.size.width)),
            (left(card) + LINE + 28.0, top(card) + LINE + 28.0, 44.0),
            "{slug}: the logo's place and size"
        );
        assert_within(
            px_at(&image, scale, left(logo) + 4.0, top(logo) + 22.0),
            ICON_FRAME,
            8,
            &format!("{slug}: the logo's light frame"),
        );
        let (sx, sy) = icon_screen(logo);
        assert_within(
            px_at(&image, scale, sx, sy),
            ICON_SCREEN,
            8,
            &format!("{slug}: the logo's dark screen"),
        );
        let ok = bounds(window, "welcome-ok");
        let (ox, oy) = (left(ok) + 6.0, centre_y(ok));
        assert_within(
            px_at(&image, scale, ox, oy),
            composite(t.accent, card_surface(ox, oy)),
            1,
            &format!("{slug}: Got it is accent"),
        );
    }
}

fn settings_fit_the_min_window() {
    for_themes(
        "minwin",
        MIN_WINDOW,
        // The longest page of rows (nine): its last row starts below the
        // fold of a 600 x 400 window.
        SettingsPage::Appearance,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let _ = frame(cx, window);
            let dialog = bounds(window, "settings-dialog");
            assert_eq!(
                rect(dialog),
                (16.0, 16.0, 568.0, 368.0),
                "{slug}: the dialog in a 600 x 400 window"
            );
            let close = bounds(window, "settings-close");
            assert!(
                inside(close, dialog),
                "{slug}: Close {close:?} lies inside the dialog {dialog:?}"
            );
            let last = row_selector(8);
            let content = bounds(window, "settings-content");
            assert!(
                !inside(bounds(window, &last), content),
                "{slug}: the last row starts out of view"
            );
            let _ = reveal(cx, window, &last);
            let content = bounds(window, "settings-content");
            let row = bounds(window, &last);
            assert!(
                inside(row, content),
                "{slug}: after scrolling, the last row {row:?} lies inside the content {content:?}"
            );
        },
    );
}

/// Every pixel of `image` in the box `x0..x1` by `y0..y1` (points) is
/// `want`, give or take 1.
fn assert_blank(
    image: &RgbaImage,
    scale: f32,
    (x0, x1): (f32, f32),
    (y0, y1): (f32, f32),
    want: [u8; 4],
    what: &str,
) {
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            assert_within(
                px_at(image, scale, x, y),
                want,
                1,
                &format!("{what} at ({x}, {y})"),
            );
            x += 1.0;
        }
        y += 1.0;
    }
}

const CRASH: &str = "Send anonymous crash reports";

/// The crash report row's long description wraps inside its column: it
/// takes more than one line, the gap before the switch and everything
/// under the switch stay the content's surface (it ran on under the
/// switch, cut off at the edge), and the switch sits centred on the text.
fn long_description_wraps_beside_its_control() {
    for_themes(
        "wrap",
        BOARD,
        SettingsPage::Advanced,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let scale = scale_factor(cx, window);
            let row_name = row_titled(cx, window, CRASH);
            let image = reveal(cx, window, &row_name);
            let surface = content_surface(&image, scale);
            let row = bounds(window, &row_name);
            let control = bounds(window, &format!("switch:{CRASH}"));
            // Pad 14 twice, the 18 px title, 2, then 16 px lines.
            assert!(
                f32::from(row.size.height) >= 28.0 + 18.0 + 2.0 + 2.0 * 16.0,
                "{slug}: the description takes two lines or more ({row:?})"
            );
            assert!(
                (centre_y(control) - centre_y(row)).abs() <= 1.0,
                "{slug}: the switch {control:?} is centred on the row {row:?}"
            );
            assert!(
                (right(control) - right(row)).abs() <= 0.5,
                "{slug}: the switch ends the row"
            );
            let gap = kimbo::look::metrics::SETTINGS_ROW_GAP;
            // The knob's own lift (`RAISED_SHADOW`, blur 2) reaches past
            // the switch's edge, as over and under it: 3 px stay clear.
            assert_blank(
                &image,
                scale,
                (left(control) - gap + 1.0, left(control) - 3.0),
                (top(row) + 1.0, bottom(row) - 2.0),
                surface,
                &format!("{slug}: the gap before the switch"),
            );
            assert_blank(
                &image,
                scale,
                (left(control), right(control)),
                (bottom(control) + 3.0, bottom(row) - 2.0),
                surface,
                &format!("{slug}: under the switch"),
            );
            assert_blank(
                &image,
                scale,
                (left(control), right(control)),
                (top(row) + 1.0, top(control) - 3.0),
                surface,
                &format!("{slug}: over the switch"),
            );
        },
    );
}

/// In the smallest window every row of every page stacks its control
/// under its text and nothing runs past it: the content's right padding
/// beside each row is the surface, and each row's control lies inside it.
fn no_row_overflows_the_narrowest_settings() {
    for theme in themes() {
        let slug = theme.slug.clone();
        let mut cx = app_in(&theme, &format!("narrow-{slug}"));
        let window = board(&mut cx, MIN_WINDOW);
        open_settings(&mut cx, window, SettingsPage::ALL[0]);
        for page in SettingsPage::ALL {
            show_page(&mut cx, window, page);
            // The rows shown are recorded as the page is drawn.
            let _ = frame(&mut cx, window);
            let view = settings_view(&mut cx, window);
            let count = cx.update(|cx| view.read(cx).rows_shown().len());
            let scale = scale_factor(&mut cx, window);
            for ix in 0..count {
                let name = row_selector(ix);
                let image = reveal(&mut cx, window, &name);
                let surface = content_surface_narrow(&image, scale, window);
                let row = bounds(window, &name);
                let content = bounds(window, "settings-content");
                assert!(
                    right(row) <= right(content),
                    "{slug} {page:?} row {ix}: {row:?} inside {content:?}"
                );
                assert_blank(
                    &image,
                    scale,
                    (right(row) + 2.0, right(content) - 8.0),
                    (top(row) + 1.0, bottom(row) - 1.0),
                    surface,
                    &format!("{slug} {page:?} row {ix}: right of the row"),
                );
            }
        }
    }
}

/// The content's surface in a narrow window: a point of its top padding.
fn content_surface_narrow(
    image: &RgbaImage,
    scale: f32,
    window: WindowHandle<KimboWindow>,
) -> [u8; 4] {
    let content = bounds(window, "settings-content");
    px_at(image, scale, right(content) - 8.0, top(content) + 8.0)
}

/// The app icon's light frame and dark screen: colours of the PNG that
/// no theme token has.
const ICON_FRAME: [u8; 4] = [237, 237, 234, 255];
const ICON_SCREEN: [u8; 4] = [39, 47, 58, 255];

/// A point of the icon's dark screen in the box `logo`.
fn icon_screen(logo: Bounds<Pixels>) -> (f32, f32) {
    let size = f32::from(logo.size.width);
    (left(logo) + 0.35 * size, top(logo) + 0.40 * size)
}

/// Frames until the app icon in the probed box `name` shows (the PNG
/// decodes off the main thread), and that frame.
fn icon_drawn(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    name: &str,
) -> RgbaImage {
    let scale = scale_factor(cx, window);
    let mut image = frame(cx, window);
    for _ in 0..50 {
        let (x, y) = icon_screen(bounds(window, name));
        let got = px_at(&image, scale, x, y);
        if (0..3).all(|i| got[i].abs_diff(ICON_SCREEN[i]) <= 8) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
        image = frame(cx, window);
    }
    image
}

/// The About page's icon box shows the app icon's PNG, not text: its
/// light frame near the top left corner and its dark screen inside.
fn about_icon_is_the_app_icon() {
    for_themes(
        "about-icon",
        BOARD,
        SettingsPage::About,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let scale = scale_factor(cx, window);
            let image = icon_drawn(cx, window, "about-logo");
            let logo = bounds(window, "about-logo");
            assert_eq!(
                f32::from(logo.size.width),
                44.0,
                "{slug}: the icon box is 44 px"
            );
            let (x, y) = icon_screen(logo);
            assert_within(
                px_at(&image, scale, x, y),
                ICON_SCREEN,
                8,
                &format!("{slug}: the icon's dark screen"),
            );
            let size = f32::from(logo.size.width);
            assert_within(
                px_at(
                    &image,
                    scale,
                    left(logo) + 0.14 * size,
                    top(logo) + 0.14 * size,
                ),
                ICON_FRAME,
                8,
                &format!("{slug}: the icon's light frame"),
            );
        },
    );
}

/// Turns the kit's motion on (the suite runs reduced) for the window in
/// front, which is active, so it may move.
fn motion_on(cx: &mut HeadlessAppContext) {
    cx.update(|cx| {
        cx.set_reduce_motion(false);
        cx.set_global(kimbo::ui::motion::ReduceMotion(false));
    });
}

/// Moves the test clock on by `ms` and draws a fresh frame.
fn after(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, ms: u64) -> RgbaImage {
    cx.background_executor()
        .advance_clock(std::time::Duration::from_millis(ms));
    cx.run_until_parked();
    frame(cx, window)
}

/// The knob's centre, from the track's left edge.
fn knob_centre(window: WindowHandle<KimboWindow>, label: &str) -> f32 {
    let track = bounds(window, &format!("switch:{label}"));
    let knob = bounds(window, &format!("switch-knob:{label}"));
    left(knob) + f32::from(knob.size.width) / 2.0 - left(track)
}

/// A click on a switch glides its knob: 40 ms in, the knob is drawn
/// between its two rests; once the glide has played it rests on the other
/// side, and the track is accent when on.
fn switch_knob_glides_mid_frame() {
    for_themes(
        "glide",
        BOARD,
        SettingsPage::General,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            motion_on(cx);
            let image = reveal(cx, window, &format!("switch:{SHOW_WELCOME}"));
            let scale = scale_factor(cx, window);
            let surface = content_surface(&image, scale);
            let start = knob_centre(window, SHOW_WELCOME);
            let (off, on) = (
                SWITCH_INSET + SWITCH_KNOB / 2.0,
                SWITCH_WIDTH - SWITCH_INSET - SWITCH_KNOB / 2.0,
            );
            assert!(
                (start - off).abs() < 0.5 || (start - on).abs() < 0.5,
                "{slug}: the knob rests at a side ({start})"
            );
            let end = if (start - off).abs() < 0.5 { on } else { off };
            let track = bounds(window, &format!("switch:{SHOW_WELCOME}"));
            click(cx, window, track.center());
            let _ = frame(cx, window);
            let _ = after(cx, window, 40);
            let mid = knob_centre(window, SHOW_WELCOME);
            assert!(
                mid > off + 1.0 && mid < on - 1.0,
                "{slug}: 40 ms in, the knob is on its way ({mid}, rests {off} and {on})"
            );
            let image = after(cx, window, 400);
            let rest = knob_centre(window, SHOW_WELCOME);
            assert!(
                (rest - end).abs() < 0.5,
                "{slug}: the knob came to rest at {end} ({rest})"
            );
            if end == on {
                let track = bounds(window, &format!("switch:{SHOW_WELCOME}"));
                assert_within(
                    px_at(&image, scale, left(track) + 5.0, centre_y(track)),
                    composite(t.accent, surface),
                    2,
                    &format!("{slug}: the track is accent once on"),
                );
            }
        },
    );
}

/// With reduced motion the same click puts the knob at its new rest in
/// the very next frame, no clock moved.
fn reduced_motion_makes_the_kit_instant() {
    for_themes(
        "instant",
        BOARD,
        SettingsPage::General,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let _ = reveal(cx, window, &format!("switch:{SHOW_WELCOME}"));
            let start = knob_centre(window, SHOW_WELCOME);
            let track = bounds(window, &format!("switch:{SHOW_WELCOME}"));
            click(cx, window, track.center());
            let _ = frame(cx, window);
            let now = knob_centre(window, SHOW_WELCOME);
            assert!(
                (now - start).abs() > SWITCH_WIDTH - 2.0 * SWITCH_INSET - SWITCH_KNOB - 0.5,
                "{slug}: the knob moved all the way at once ({start} to {now})"
            );
        },
    );
}

const DENSITY_ID: &str = "appearance-density";

/// The segmented control's accent pill slides from Comfortable to Roomy:
/// between them 40 ms in, under Roomy once at rest, where Roomy's left
/// edge is accent and Comfortable's the track's raised fill.
fn segmented_pill_slides_mid_frame() {
    for_themes(
        "segmented",
        BOARD,
        SettingsPage::Appearance,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            motion_on(cx);
            let pill = format!("segmented-pill:{DENSITY_ID}");
            let image = reveal(cx, window, &pill);
            let scale = scale_factor(cx, window);
            let surface = content_surface(&image, scale);
            let start = left(bounds(window, &pill));
            let comfortable = bounds(window, "chip:Comfortable");
            assert!(
                (start - left(comfortable)).abs() < 1.0,
                "{slug}: the pill starts under Comfortable"
            );
            let roomy = bounds(window, "chip:Roomy");
            click(cx, window, roomy.center());
            let _ = frame(cx, window);
            let _ = after(cx, window, 40);
            let mid = left(bounds(window, &pill));
            assert!(
                mid > start + 1.0 && mid < left(roomy) - 1.0,
                "{slug}: 40 ms in, the pill is between ({start} < {mid} < {})",
                left(roomy)
            );
            let image = after(cx, window, 400);
            let rest = bounds(window, &pill);
            assert!(
                (left(rest) - left(roomy)).abs() < 1.0,
                "{slug}: the pill rests under Roomy"
            );
            assert_within(
                px_at(&image, scale, left(roomy) + 3.0, centre_y(roomy)),
                composite(t.accent, surface),
                2,
                &format!("{slug}: under Roomy is accent"),
            );
            assert_within(
                px_at(
                    &image,
                    scale,
                    left(comfortable) + 3.0,
                    centre_y(comfortable),
                ),
                composite(t.raised, surface),
                2,
                &format!("{slug}: Comfortable shows the track's raised fill"),
            );
        },
    );
}

const POSITION_LABEL: &str = "Notification position";

/// The select's menu opens from its anchor: 40 ms in, its panel is
/// smaller than the menu's box and partly see-through over the content;
/// once open, it fills the box.
fn select_menu_opening_frames() {
    for_themes(
        "select-open",
        BOARD,
        SettingsPage::Appearance,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            motion_on(cx);
            let trigger_name = format!("select:{POSITION_LABEL}");
            let _ = reveal(cx, window, &trigger_name);
            let trigger = bounds(window, &trigger_name);
            click(cx, window, trigger.center());
            let _ = frame(cx, window);
            let _ = after(cx, window, 40);
            let full = bounds(window, &format!("listbox:{POSITION_LABEL}"));
            let panel = bounds(window, &format!("listbox-panel:{POSITION_LABEL}"));
            // It grows from `ENTER_SCALE` of its box, both ways alike:
            // 40 ms in, it is on its way (a 74 px tall menu has under
            // 3 px to grow, so the scale is checked, not a pixel margin).
            let sw = f32::from(panel.size.width) / f32::from(full.size.width);
            let sh = f32::from(panel.size.height) / f32::from(full.size.height);
            let from = kimbo::ui::tokens::ENTER_SCALE;
            assert!(
                sw >= from - 0.005 && sw < 0.995 && sh >= from - 0.005 && sh < 0.995,
                "{slug}: 40 ms in, the panel {panel:?} is still growing inside {full:?}"
            );
            assert!(
                (sw - sh).abs() < 0.01,
                "{slug}: the panel {panel:?} grows evenly inside {full:?}"
            );
            let _ = after(cx, window, 400);
            let full = bounds(window, &format!("listbox:{POSITION_LABEL}"));
            let panel = bounds(window, &format!("listbox-panel:{POSITION_LABEL}"));
            assert!(
                (f32::from(panel.size.height) - f32::from(full.size.height)).abs() < 1.0
                    && (left(panel) - left(full)).abs() < 1.0
                    && (top(panel) - top(full)).abs() < 1.0,
                "{slug}: open, the panel {panel:?} fills its box {full:?}"
            );
        },
    );
}

/// The skin picker's single Classic card is selected: ringed in accent
/// just inside its edge (the kit's card draws its ring over the card,
/// [`CARD_SELECTED_RING`](kimbo::look::metrics::CARD_SELECTED_RING) wide),
/// in both themes.
fn skin_card_ring_is_accent() {
    for_themes(
        "skin-card",
        BOARD,
        SettingsPage::Kimbo,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let image = reveal(cx, window, "skin-card:classic");
            let scale = scale_factor(cx, window);
            let surface = content_surface(&image, scale);
            let card = bounds(window, "skin-card:classic");
            // The middle of the ring: a device pixel it covers whole.
            let x = left(card) + kimbo::look::metrics::CARD_SELECTED_RING / 2.0;
            assert_within(
                pixel(&image, scale, at(x, centre_y(card))),
                composite(t.accent, composite(t.surface, surface)),
                2,
                &format!("{slug}: the selected card's ring is accent"),
            );
        },
    );
}

/// The select menu's shadow falls off smoothly: along a line out from the
/// menu's right edge every channel only rises back to the ground (the
/// shadow darkens toward the menu), and in the dark theme, where 8-bit
/// banding showed, no two neighbouring device pixels differ by more than
/// one level.
fn select_shadow_falls_off_without_bands() {
    for_themes(
        "shadow",
        BOARD,
        SettingsPage::Appearance,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let dark = theme.tokens.bg.r < 128;
            let trigger_name = format!("select:{POSITION_LABEL}");
            let _ = reveal(cx, window, &trigger_name);
            let trigger = bounds(window, &trigger_name);
            click(cx, window, trigger.center());
            let image = frame(cx, window);
            let scale = scale_factor(cx, window);
            let menu = bounds(window, &format!("listbox:{POSITION_LABEL}"));
            let y = centre_y(menu);
            // Past the 1 px ring, out over the content's right padding.
            let (from, to) = ((right(menu) + 2.0) * scale, (right(menu) + 34.0) * scale);
            let line: Vec<[u8; 4]> = (from as u32..to as u32)
                .map(|x| image.get_pixel(x, (y * scale) as u32).0)
                .collect();
            for pair in line.windows(2) {
                let (near, far) = (pair[0], pair[1]);
                for c in 0..3 {
                    assert!(
                        far[c] >= near[c],
                        "{slug}: the shadow darkens again going out: {near:?} then {far:?}"
                    );
                    if dark {
                        assert!(
                            near[c].abs_diff(far[c]) <= 1,
                            "{slug}: a band in the shadow: {near:?} then {far:?} (line {line:?})"
                        );
                    }
                }
            }
            let (first, last) = (line[0], line[line.len() - 1]);
            assert!(
                (0..3).any(|c| last[c] > first[c]),
                "{slug}: there is a shadow by the menu: {first:?} vs ground {last:?}"
            );
        },
    );
}

/// The theme card (Appearance) and the skin card (Kimbo) are one
/// component: their selected
/// rings sample the same colours, device pixel by device pixel, from the
/// outer edge into the card, so they have the same width and colour.
fn theme_and_skin_card_rings_match() {
    for_themes(
        "rings",
        BOARD,
        SettingsPage::Appearance,
        |theme, cx, window, _| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            let sample = |cx: &mut HeadlessAppContext, name: &str| {
                let image = reveal(cx, window, name);
                let card = bounds(window, name);
                save_shot(&image, &format!("{slug}-{}", name.replace(':', "-")));
                let n = (kimbo::look::metrics::CARD_SELECTED_RING * scale).round() as u32 + 2;
                let x0 = (left(card) * scale).round() as u32;
                let y = ((top(card) + 130.0) * scale) as u32;
                let px: Vec<[u8; 4]> = (0..n).map(|i| image.get_pixel(x0 + i, y).0).collect();
                (px, content_surface(&image, scale))
            };
            let (theme_ring, surface) = sample(cx, &format!("theme-card-{slug}"));
            // The skin cards are on the Kimbo page.
            let view = settings_view(cx, window);
            cx.update_window(window.into(), |_, window, cx| {
                view.update(cx, |v, cx| v.set_page(SettingsPage::Kimbo, window, cx))
            })
            .expect("window open");
            cx.run_until_parked();
            let (skin_ring, _) = sample(cx, "skin-card:classic");
            let ring = composite(t.accent, composite(t.surface, surface));
            let inner = composite(t.surface, surface);
            let width = (kimbo::look::metrics::CARD_SELECTED_RING * scale).round() as usize;
            for (i, (a, b)) in theme_ring.iter().zip(&skin_ring).enumerate() {
                assert_within(
                    *a,
                    *b,
                    1,
                    &format!("{slug}: device pixel {i} of the two rings"),
                );
                let want = if i < width { ring } else { inner };
                assert_within(
                    *a,
                    want,
                    2,
                    &format!("{slug}: device pixel {i} of the ring"),
                );
            }
        },
    );
}

fn theme_switch_recolours_open_settings_in_both_windows() {
    let [dark, light] = themes();
    let mut cx = app_in(&dark, "switch-both");
    let a = board(&mut cx, BOARD);
    let b = board(&mut cx, BOARD);
    open_settings(&mut cx, a, SettingsPage::Appearance);
    open_settings(&mut cx, b, SettingsPage::Appearance);
    activate(&mut cx, a);
    let scale = scale_factor(&mut cx, b);
    let _ = reveal(&mut cx, a, "theme-card-kimbo-light");
    let card = bounds(a, "theme-card-kimbo-light");
    click(&mut cx, a, card.center());
    assert_eq!(
        cx.update(|cx| kimbo::look::current(cx).theme.slug.clone()),
        "kimbo-light",
        "the click picked Kimbo Light"
    );
    let image = frame(&mut cx, b);
    let t = &light.tokens;
    let ground = composite(t.bg, CLEAR);
    let surface = composite(t.surface, composite(t.scrim, ground));
    let (x, y) = CONTENT_BLANK;
    assert_within(
        px_at(&image, scale, x, y),
        surface,
        1,
        "light: B's content after the switch",
    );
    let (nx, ny) = NAV_BLANK;
    assert_within(
        px_at(&image, scale, nx, ny),
        composite(t.chrome, surface),
        1,
        "light: B's nav after the switch",
    );
}

/// How far in from each edge the corner probe sits: well outside the
/// `RADIUS_DIALOG` arc (a point `d` in on both axes is outside it while
/// `d < r (1 - 1/sqrt 2)`, about 7 px at 24), clear of the 1 px border
/// and its ring.
const CORNER_IN: f32 = 2.5;
/// How far outside the dialog the reference pixel for a corner sits.
const OUTSIDE: f32 = 1.5;
/// How far a corner probe may stray from its reference: the dialog's
/// soft `0 8 24` shadow changes a little over the few px between them.
const CORNER_LEVELS: u8 = 6;

/// Saves a crop of `image` around the dialog's four corners when
/// `KIMBO_CORNER_CROPS` names a directory (for the PR's before and after).
fn save_corner_crops(image: &RgbaImage, scale: f32, dialog: Bounds<Pixels>, tag: &str) {
    let Some(dir) = std::env::var_os("KIMBO_CORNER_CROPS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("crop directory");
    let side = 48.0;
    let (x0, y0, w, h) = rect(dialog);
    for (corner, cx, cy) in [
        ("top-left", x0 - 8.0, y0 - 8.0),
        ("top-right", x0 + w + 8.0 - side, y0 - 8.0),
        ("bottom-left", x0 - 8.0, y0 + h + 8.0 - side),
        ("bottom-right", x0 + w + 8.0 - side, y0 + h + 8.0 - side),
    ] {
        let crop = image::imageops::crop_imm(
            image,
            (cx * scale) as u32,
            (cy * scale) as u32,
            (side * scale) as u32,
            (side * scale) as u32,
        )
        .to_image();
        let big = image::imageops::resize(
            &crop,
            crop.width() * 4,
            crop.height() * 4,
            image::imageops::FilterType::Nearest,
        );
        big.save(dir.join(format!("{tag}-{corner}.png")))
            .expect("save crop");
    }
}

/// The dialog is rounded at all four corners on every page, scrolled to
/// the top and to the end, at the board's size and in the smallest
/// window: just inside the corner square but outside the `RADIUS_DIALOG`
/// arc the frame shows the scrim (and the dialog's shadow), never the
/// fill of the dialog, its nav or its content.
fn dialog_corners_are_rounded() {
    let mut wrong = Vec::new();
    for theme in themes() {
        let slug = theme.slug.clone();
        let t = &theme.tokens;
        for (size_name, size) in [("board", BOARD), ("min", MIN_WINDOW)] {
            let mut cx = app_in(&theme, &format!("corners-{slug}-{size_name}"));
            let window = board(&mut cx, size);
            let before = capture(&mut cx, window);
            let scale = scale_factor(&mut cx, window);
            dispatch(&mut cx, window, kimbo::OpenSettings);
            let view = settings_view(&mut cx, window);
            for page in SettingsPage::ALL {
                cx.update_window(window.into(), |_, window, cx| {
                    view.update(cx, |v, cx| v.set_page(page, window, cx))
                })
                .expect("window open");
                cx.run_until_parked();
                for scrolled in [false, true] {
                    let mut after = frame(&mut cx, window);
                    if scrolled {
                        let content = bounds(window, "settings-content");
                        for _ in 0..40 {
                            wheel(&mut cx, window, content.center(), -200.0);
                        }
                        after = frame(&mut cx, window);
                    }
                    let dialog = bounds(window, "settings-dialog");
                    let state = if scrolled { "end" } else { "top" };
                    if page == SettingsPage::Appearance && size_name == "board" {
                        save_corner_crops(&after, scale, dialog, &format!("{slug}-{state}"));
                    }
                    let (x0, y0, w, h) = rect(dialog);
                    let (x1, y1) = (x0 + w, y0 + h);
                    let d = CORNER_IN;
                    // Each corner probe and its reference just outside the
                    // dialog, diagonally out from the same corner. Both lie
                    // in the scrim and in the same soft falloff of the
                    // dialog's shadow, so the probe is the scrim over what
                    // was there, darkened by the shadow as the reference is.
                    for (corner, (x, y), (ox, oy)) in [
                        ("top left", (x0 + d, y0 + d), (x0 - OUTSIDE, y0 - OUTSIDE)),
                        (
                            "top right",
                            (x1 - d - 0.5, y0 + d),
                            (x1 + OUTSIDE - 0.5, y0 - OUTSIDE),
                        ),
                        (
                            "bottom left",
                            (x0 + d, y1 - d - 0.5),
                            (x0 - OUTSIDE, y1 + OUTSIDE - 0.5),
                        ),
                        (
                            "bottom right",
                            (x1 - d - 0.5, y1 - d - 0.5),
                            (x1 + OUTSIDE - 0.5, y1 + OUTSIDE - 0.5),
                        ),
                    ] {
                        let got = px_at(&after, scale, x, y);
                        let scrim = composite(t.scrim, px_at(&before, scale, x, y));
                        let shade = {
                            let drawn = px_at(&after, scale, ox, oy);
                            let scrim = composite(t.scrim, px_at(&before, scale, ox, oy));
                            [0, 1, 2].map(|i| i16::from(drawn[i]) - i16::from(scrim[i]))
                        };
                        let expected =
                            [0, 1, 2].map(|i| (i16::from(scrim[i]) + shade[i]).clamp(0, 255) as u8);
                        if (0..3).any(|i| got[i].abs_diff(expected[i]) > CORNER_LEVELS) {
                            wrong.push(format!(
                                "{slug} {size_name} {page:?} ({state}): the {corner} corner \
                                 at ({x}, {y}) shows rgb{:?}, not the shaded scrim rgb{:?} \
                                 (surface is rgb{:?}, chrome rgb{:?})",
                                &got[..3],
                                expected,
                                [t.surface.r, t.surface.g, t.surface.b],
                                [t.chrome.r, t.chrome.g, t.chrome.b],
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "square corners:\n{}", wrong.join("\n"));
}

/// Types into the search of the open Settings and draws the results.
fn search_for(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    query: &str,
) -> RgbaImage {
    let view = settings_view(cx, window);
    cx.update(|cx| {
        let field = view.read(cx).search_field().clone();
        field.update(cx, |field, cx| field.set_text(query, cx));
    });
    frame(cx, window)
}

/// The results stand inside the nav, over Close, the first one filled as
/// the selected one. A click on it marks the setting on its page.
fn search_results_and_the_mark() {
    for_themes(
        "search",
        BOARD,
        SettingsPage::General,
        |theme, cx, window, before| {
            let slug = &theme.slug;
            let t = &theme.tokens;
            let scale = scale_factor(cx, window);
            let start = frame(cx, window);
            save_shot(&start, &format!("search-start-{slug}"));
            let after = search_for(cx, window, "notif");
            save_shot(&after, &format!("search-results-{slug}"));
            let nav = bounds(window, "settings-nav");
            let list = bounds(window, "settings-results");
            assert!(inside(list, nav), "{slug}: {list:?} is in {nav:?}");
            assert!(bottom(list) <= top(bounds(window, "settings-close")));
            let chrome =
                |x: f32, y: f32| composite(t.chrome, surface_of(t, px_at(&before, scale, x, y)));
            let first = bounds(window, "settings-result-0");
            let second = bounds(window, "settings-result-1");
            let x = left(first) + 4.0;
            assert_within(
                px_at(&after, scale, x, centre_y(first)),
                composite(t.hover, chrome(x, centre_y(first))),
                1,
                &format!("{slug}: the first result is selected"),
            );
            assert_within(
                px_at(&after, scale, x, centre_y(second)),
                chrome(x, centre_y(second)),
                1,
                &format!("{slug}: the second is not"),
            );

            let _ = search_for(cx, window, "crash");
            click(cx, window, bounds(window, "settings-result-0").center());
            let _ = frame(cx, window);
            let marked = frame(cx, window);
            save_shot(&marked, &format!("search-mark-{slug}"));
            let mark = bounds(window, "settings-mark");
            assert!(inside(mark, bounds(window, "settings-content")));
            let surface = content_surface(&marked, scale);
            let at_mark = px_at(&marked, scale, left(mark) + 4.0, centre_y(mark));
            assert_within(
                at_mark,
                composite(t.hover, surface),
                1,
                &format!("{slug}: the mark's fill"),
            );
            assert_ne!(at_mark, surface, "{slug}: the mark can be seen");
        },
    );
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 27] = [
        ("search_results_and_the_mark", search_results_and_the_mark),
        ("dialog_corners_are_rounded", dialog_corners_are_rounded),
        (
            "select_shadow_falls_off_without_bands",
            select_shadow_falls_off_without_bands,
        ),
        (
            "theme_and_skin_card_rings_match",
            theme_and_skin_card_rings_match,
        ),
        ("switch_knob_glides_mid_frame", switch_knob_glides_mid_frame),
        (
            "reduced_motion_makes_the_kit_instant",
            reduced_motion_makes_the_kit_instant,
        ),
        (
            "segmented_pill_slides_mid_frame",
            segmented_pill_slides_mid_frame,
        ),
        ("select_menu_opening_frames", select_menu_opening_frames),
        ("skin_card_ring_is_accent", skin_card_ring_is_accent),
        ("about_icon_is_the_app_icon", about_icon_is_the_app_icon),
        (
            "long_description_wraps_beside_its_control",
            long_description_wraps_beside_its_control,
        ),
        (
            "no_row_overflows_the_narrowest_settings",
            no_row_overflows_the_narrowest_settings,
        ),
        (
            "dialog_sits_where_the_board_has_it",
            dialog_sits_where_the_board_has_it,
        ),
        ("scrim_covers_the_window", scrim_covers_the_window),
        ("current_nav_item_and_others", current_nav_item_and_others),
        ("switch_on_and_off_colours", switch_on_and_off_colours),
        (
            "select_and_listbox_draw_above_rows",
            select_and_listbox_draw_above_rows,
        ),
        ("slider_track_and_knob", slider_track_and_knob),
        (
            "theme_cards_preview_their_theme",
            theme_cards_preview_their_theme,
        ),
        (
            "theme_card_corners_show_what_is_behind",
            theme_card_corners_show_what_is_behind,
        ),
        (
            "coming_soon_tag_and_dimmed_control",
            coming_soon_tag_and_dimmed_control,
        ),
        ("density_moves_the_lines", density_moves_the_lines),
        (
            "claude_page_rows_and_dimmed_controls",
            claude_page_rows_and_dimmed_controls,
        ),
        (
            "toast_pill_where_the_board_has_it",
            toast_pill_where_the_board_has_it,
        ),
        (
            "welcome_where_the_board_has_it",
            welcome_where_the_board_has_it,
        ),
        ("settings_fit_the_min_window", settings_fit_the_min_window),
        (
            "theme_switch_recolours_open_settings_in_both_windows",
            theme_switch_recolours_open_settings_in_both_windows,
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
