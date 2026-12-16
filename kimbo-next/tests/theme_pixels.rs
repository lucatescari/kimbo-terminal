//! Live theme switching on the real Metal renderer: one `settings::update`
//! of the theme name, made in window A, redraws every window's terminal,
//! tab row and open Settings card rings in the new colours on the next
//! frame. Each test checks window B, the one the switch was NOT made in,
//! as well as A.
//!
//! Every pane runs a real `/bin/sh` with a temporary `HOME` that prints
//! `hello` in SGR 31 red on the default background and then waits. The
//! settings store sits on a temporary `HOME` too. Colours are read back
//! from Metal and compared with the theme's tokens.
//!
//! `harness = false`, same runner as `tests/settings_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, Bounds, HeadlessAppContext, Pixels, Point, Size, WindowHandle};
use image::RgbaImage;
use kimbo_config::look::{Color, LookTheme};
use kimbo_next::data::DataPaths;
use kimbo_next::engine::conformance::row_text;
use kimbo_next::look::metrics::{BOARD_HEIGHT, BOARD_WIDTH, TAB_ROW_TOP};
use kimbo_next::look::widgets::probe;
use kimbo_next::settings;
use kimbo_next::settings_ui::{SettingsPage, SettingsView};
use kimbo_next::themes::builtin::builtin;
use kimbo_next::{KimboWindow, TerminalLaunch};

use support::{activate, assert_within, capture, composite, headless, open, pixel, scale_factor};

const CLEAR: [u8; 4] = [0, 0, 0, 255];
const SMALL: Size<Pixels> = Size {
    width: px(640.0),
    height: px(400.0),
};
const BOARD: Size<Pixels> = Size {
    width: px(BOARD_WIDTH),
    height: px(BOARD_HEIGHT),
};
/// The brief's exact values for Kimbo Classic Light.
const CLASSIC_LIGHT_BG: [u8; 4] = [0xF5, 0xF2, 0xEB, 255];
const CLASSIC_LIGHT_CHROME: [u8; 4] = [0xEC, 0xEB, 0xE4, 255];
/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);
/// A point of the tab row's own background: above the 30 px tabs (they
/// sit 7 px below the row's top) and right of the one tab and its +.
const TAB_ROW_BLANK: (f32, f32) = (400.0, TAB_ROW_TOP + 3.0);

fn theme(slug: &str) -> LookTheme {
    builtin(slug).unwrap_or_else(|| panic!("{slug} is built in"))
}

fn rgb(c: Color) -> [u8; 4] {
    [c.r, c.g, c.b, 255]
}

fn at(x: f32, y: f32) -> Point<Pixels> {
    gpui::point(px(x), px(y))
}

/// The pixel at logical `(x, y)` plus a quarter pixel.
fn px_at(image: &RgbaImage, scale: f32, x: f32, y: f32) -> [u8; 4] {
    pixel(image, scale, at(x + 0.25, y + 0.25))
}

/// A headless app with the settings store on a temporary `HOME` (in
/// kimbo-dark), whose panes print `hello` in red and then wait.
fn app(tag: &str) -> HeadlessAppContext {
    let mut cx = headless();
    probe::enable();
    probe::clear();
    let home = support::test_home(tag);
    std::fs::create_dir_all(&home).expect("temp HOME");
    cx.update(|cx| {
        settings::store::install(cx, Some(DataPaths::from_home(&home)));
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| kimbo_next::look::current(cx).theme.slug.clone()),
        "kimbo-dark",
        "the theme in effect at the start"
    );
    let mut launch = TerminalLaunch::isolated_sh(home);
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "stty -echo; printf '\\033[?25l\\033[31mhello\\033[0m'; exec cat >/dev/null".into(),
    ]);
    cx.update(|cx| {
        cx.set_global(launch);
        cx.set_reduce_motion(true);
    });
    cx
}

/// An active window of `size`, laid out.
fn window_of(cx: &mut HeadlessAppContext, size: Size<Pixels>) -> WindowHandle<KimboWindow> {
    let window = open(cx);
    activate(cx, window);
    support::resize(cx, window, size);
    window
}

fn terminal(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
) -> gpui::Entity<kimbo_next::TerminalView> {
    cx.update(|cx| {
        window
            .read(cx)
            .expect("window open")
            .terminal()
            .cloned()
            .expect("the window has a terminal")
    })
}

/// Waits until `window`'s pane shows `hello` on its first row.
fn wait_for_hello(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) {
    let view = terminal(cx, window);
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        cx.run_until_parked();
        let first = cx.update(|cx| row_text(&**view.read(cx).pane().engine(), 0));
        if first.as_deref().unwrap_or_default().starts_with("hello") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the pane never showed hello; first row: {first:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Where cell (`col`, `row`) was drawn in the last frame.
fn cell(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    col: u16,
    row: u16,
) -> Bounds<Pixels> {
    let view = terminal(cx, window);
    cx.update(|cx| view.read(cx).cell_bounds(col, row))
        .expect("a frame was drawn")
}

/// Changes the settings inside `window`'s update, so the global observers
/// run (the headless context's plain `update` does not flush them).
fn switch_theme(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, slug: &str) {
    let slug = slug.to_string();
    cx.update_window(window.into(), |_, _, cx| {
        settings::update(cx, |s| s.config.theme.name = slug)
    })
    .expect("window open");
    cx.run_until_parked();
}

/// The largest channel difference between `a` and `b`.
fn distance(a: [u8; 4], b: [u8; 4]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

/// The device pixel of `bounds` closest to `target`, and its distance.
fn nearest(
    image: &RgbaImage,
    scale: f32,
    bounds: Bounds<Pixels>,
    target: [u8; 4],
) -> ([u8; 4], u8) {
    let x0 = (f32::from(bounds.origin.x) * scale).ceil() as u32;
    let y0 = (f32::from(bounds.origin.y) * scale).ceil() as u32;
    let x1 = (f32::from(bounds.origin.x + bounds.size.width) * scale).floor() as u32;
    let y1 = (f32::from(bounds.origin.y + bounds.size.height) * scale).floor() as u32;
    let mut best = ([0, 0, 0, 0], u8::MAX);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y).0;
            let d = distance(p, target);
            if d < best.1 {
                best = (p, d);
            }
        }
    }
    best
}

/// The frame `window` shows next, without asking it to redraw: the app
/// runs until parked (drawing every window something marked dirty) and
/// the last drawn scene is read back. A window nothing refreshed keeps
/// its old frame here, where `support::capture` would force a new one.
fn next_frame(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> RgbaImage {
    cx.run_until_parked();
    cx.capture_screenshot(window.into())
        .expect("Metal capture of the window")
}

/// Checks `window`'s blank cell, `hello`'s ink and the tab row against
/// `theme`'s tokens, in the frame it shows next.
fn assert_terminal_and_tab_row(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    theme: &LookTheme,
    who: &str,
) {
    let t = &theme.tokens;
    let slug = &theme.slug;
    let image = next_frame(cx, window);
    let scale = scale_factor(cx, window);
    let blank = cell(cx, window, 12, 3).center();
    assert_within(
        pixel(&image, scale, blank),
        composite(t.bg, CLEAR),
        2,
        &format!("{who}: a blank cell is {slug}'s bg"),
    );
    let first = cell(cx, window, 0, 0);
    let last = cell(cx, window, 4, 0);
    let hello = Bounds::new(
        first.origin,
        gpui::size(
            last.origin.x + last.size.width - first.origin.x,
            first.size.height,
        ),
    );
    let red = rgb(t.ansi[1]);
    let (closest, d) = nearest(&image, scale, hello, red);
    assert!(
        d <= 2,
        "{who}: hello's ink nearest {slug}'s red {red:?} is {closest:?} (±{d})"
    );
    let (x, y) = TAB_ROW_BLANK;
    assert_within(
        px_at(&image, scale, x, y),
        composite(t.chrome, CLEAR),
        2,
        &format!("{who}: the tab row is {slug}'s chrome"),
    );
}

fn theme_switch_redraws_the_other_window() {
    let dark = theme("kimbo-dark");
    let light = theme("kimbo-classic-light");
    assert_eq!(rgb(light.tokens.bg), CLASSIC_LIGHT_BG, "classic light's bg");
    assert_eq!(
        rgb(light.tokens.chrome),
        CLASSIC_LIGHT_CHROME,
        "classic light's chrome"
    );
    assert!(
        distance(rgb(dark.tokens.ansi[1]), rgb(light.tokens.ansi[1])) > 8
            && distance(rgb(dark.tokens.bg), rgb(light.tokens.bg)) > 8
            && distance(rgb(dark.tokens.chrome), rgb(light.tokens.chrome)) > 8,
        "the two themes' red, bg and chrome differ, or the test means nothing"
    );

    let mut cx = app("switch");
    let a = window_of(&mut cx, SMALL);
    wait_for_hello(&mut cx, a);
    let b = window_of(&mut cx, SMALL);
    wait_for_hello(&mut cx, b);
    // Both windows drawn in kimbo-dark first, so their rows are cached.
    let _ = capture(&mut cx, b);
    let _ = capture(&mut cx, a);
    assert_terminal_and_tab_row(&mut cx, b, &dark, "B before");
    assert_terminal_and_tab_row(&mut cx, a, &dark, "A before");

    activate(&mut cx, a);
    switch_theme(&mut cx, a, "kimbo-classic-light");
    assert_eq!(
        cx.update(|cx| kimbo_next::look::current(cx).theme.slug.clone()),
        "kimbo-classic-light",
        "the switch reached the look"
    );
    assert_terminal_and_tab_row(&mut cx, b, &light, "B after the switch");
    assert_terminal_and_tab_row(&mut cx, a, &light, "A after the switch");

    switch_theme(&mut cx, a, "kimbo-dark");
    assert_terminal_and_tab_row(&mut cx, b, &dark, "B after switching back");
    assert_terminal_and_tab_row(&mut cx, a, &dark, "A after switching back");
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

fn open_appearance(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) {
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_action(Box::new(kimbo_next::OpenSettings), cx)
    })
    .expect("window open");
    cx.run_until_parked();
    let view = settings_view(cx, window);
    cx.update_window(window.into(), |_, window, cx| {
        view.update(cx, |v, cx| v.set_page(SettingsPage::Appearance, window, cx))
    })
    .expect("window open");
    cx.run_until_parked();
}

fn bounds(window: WindowHandle<KimboWindow>, name: &str) -> Bounds<Pixels> {
    probe::bounds(window.window_id(), name).unwrap_or_else(|| panic!("{name} was not drawn"))
}

/// A fresh frame, drawn twice, with every probed box recorded anew.
fn frame(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> RgbaImage {
    probe::clear();
    let _ = capture(cx, window);
    capture(cx, window)
}

/// Scrolls Settings' content until both cards lie inside it, and returns
/// that frame.
fn reveal(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    names: &[&str],
) -> RgbaImage {
    let mut image = frame(cx, window);
    for _ in 0..60 {
        let content = bounds(window, "settings-content");
        let c_top = f32::from(content.origin.y) + 32.0;
        let c_bottom = f32::from(content.origin.y + content.size.height) - 32.0;
        let tops: Vec<f32> = names
            .iter()
            .map(|n| f32::from(bounds(window, n).origin.y))
            .collect();
        let bottoms: Vec<f32> = names
            .iter()
            .map(|n| {
                let b = bounds(window, n);
                f32::from(b.origin.y + b.size.height)
            })
            .collect();
        let top = tops.iter().copied().fold(f32::MAX, f32::min);
        let bottom = bottoms.iter().copied().fold(f32::MIN, f32::max);
        if top >= c_top && bottom <= c_bottom {
            return image;
        }
        let dy = if bottom > c_bottom { -60.0 } else { 60.0 };
        let p = content.center();
        support::move_pointer(cx, window, p);
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                    position: p,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(dy))),
                    modifiers: gpui::Modifiers::none(),
                    touch_phase: gpui::TouchPhase::Moved,
                    source: Default::default(),
                }),
                cx,
            );
        })
        .expect("window open");
        cx.run_until_parked();
        image = frame(cx, window);
    }
    panic!("{names:?} never scrolled into view");
}

/// The first device pixel of `card`'s left ring, in the name area below
/// the preview, clear of the corners.
fn ring_pixel(image: &RgbaImage, scale: f32, card: Bounds<Pixels>) -> [u8; 4] {
    pixel(
        image,
        scale,
        at(
            f32::from(card.origin.x) + 0.25 / scale,
            f32::from(card.origin.y) + 130.0,
        ),
    )
}

fn settings_card_ring_follows_the_switch() {
    let dark = theme("kimbo-dark");
    let light = theme("kimbo-classic-light");
    const DARK_CARD: &str = "theme-card-kimbo-dark";
    const LIGHT_CARD: &str = "theme-card-kimbo-classic-light";

    let mut cx = app("ring");
    let a = window_of(&mut cx, BOARD);
    let b = window_of(&mut cx, BOARD);
    open_appearance(&mut cx, b);
    let scale = scale_factor(&mut cx, b);

    // Before: kimbo-dark's card is selected (the kit's accent ring),
    // classic light's is not.
    let image = reveal(&mut cx, b, &[DARK_CARD, LIGHT_CARD]);
    let card_of = |t: &kimbo_config::look::Tokens| {
        let ground = composite(t.bg, CLEAR);
        composite(t.surface, composite(t.surface, composite(t.scrim, ground)))
    };
    let t = &dark.tokens;
    assert_within(
        ring_pixel(&image, scale, bounds(b, DARK_CARD)),
        composite(t.accent, card_of(t)),
        1,
        "before: kimbo-dark's ring is accent",
    );
    assert_within(
        ring_pixel(&image, scale, bounds(b, LIGHT_CARD)),
        composite(t.line_strong, card_of(t)),
        1,
        "before: classic light's ring is line-strong",
    );

    activate(&mut cx, a);
    switch_theme(&mut cx, a, "kimbo-classic-light");
    // The cards did not move: the boxes probed for the frame before hold.
    let image = next_frame(&mut cx, b);
    let t = &light.tokens;
    assert_within(
        ring_pixel(&image, scale, bounds(b, LIGHT_CARD)),
        composite(t.accent, card_of(t)),
        1,
        "B after the switch: classic light's ring is its accent",
    );
    assert_within(
        ring_pixel(&image, scale, bounds(b, DARK_CARD)),
        composite(t.line_strong, card_of(t)),
        1,
        "B after the switch: kimbo-dark's ring is line-strong",
    );
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 2] = [
        (
            "theme_switch_redraws_the_other_window",
            theme_switch_redraws_the_other_window,
        ),
        (
            "settings_card_ring_follows_the_switch",
            settings_card_ring_follows_the_switch,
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
