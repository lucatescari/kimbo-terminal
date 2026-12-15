//! Capture helpers for pixel tests on the real Metal renderer.
//!
//! # Route
//!
//! [`headless`] builds gpui's `HeadlessAppContext`: the gpui test platform
//! (deterministic scheduling, scale factor 2.0) with a real
//! `MetalHeadlessRenderer` per window and Apple's real text system. No
//! renderer is stubbed. [`capture`] forces a fresh frame and reads it back
//! with `capture_screenshot`, which renders that frame's scene with Metal
//! into an offscreen `BGRA8Unorm` texture and converts it to RGBA.
//!
//! What it does not show: anything AppKit draws (its own traffic lights,
//! vibrancy, corner mask, shadow). Those are checked on a real `NSWindow` in
//! [`appkit`].
//!
//! # Colour space and compositing
//!
//! Decided from the 0.3.0 sources (`gpui_platform_apple/src/metal_renderer.rs`)
//! and confirmed by the captures:
//!
//! - The target is `BGRA8Unorm`, not `BGRA8Unorm_sRGB`, so channel values
//!   are the theme's sRGB-encoded bytes, with no linear conversion. A `#141414`
//!   bar reads back as 20, 20, 20.
//! - The headless renderer is created opaque (`new_headless` passes
//!   `opaque = true`), so every frame starts cleared to opaque black
//!   (0, 0, 0, 255). The window's `WindowBackgroundAppearance::Transparent`
//!   does not reach the headless renderer. Captured alpha is therefore 255
//!   wherever anything is drawn and the RGB channels are already composited:
//!   they are not premultiplied values waiting for a backdrop.
//! - Blending is straight source-over on those encoded values
//!   (`src * a + dst * (1 - a)`, `SourceAlpha` / `OneMinusSourceAlpha`).
//!
//! So expectations are computed with [`over`]: a colour with alpha is
//! composited over what is drawn beneath it, down to the opaque black clear.
//! At window opacity 1.0 the bar is opaque, so the black clear never shows
//! through it. Unfocused lights (theme foreground at alpha 0.12) are
//! composited over the bar colour.
//!
//! Coordinates: tests give logical pixels; [`pixel`] multiplies by the
//! window's scale factor, never a hard-coded device size.

#![allow(dead_code)]

pub mod appkit;
pub mod ime;
pub mod runner;

use std::sync::Arc;

use gpui::{
    AnyWindowHandle, HeadlessAppContext, Modifiers, MouseMoveEvent, Pixels, PlatformInput, Point,
    Rgba, Size, WindowHandle,
};
use image::RgbaImage;
use kimbo_next::chrome::{bar_background, light_color, theme_foreground, TrafficLight};
use kimbo_next::look::{Look, TokenKey};
use kimbo_next::{open_main_window, KimboWindow};

/// Allowed difference per channel, 0..255.
pub const TOLERANCE: u8 = 2;

/// The directory holding this process's temporary shell `HOME`s.
fn test_home_root() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("kimbo-next-test-{}", std::process::id()))
}

/// A temporary `HOME` for the shells of `tag`. [`remove_test_homes`] (or
/// [`exit`]) deletes it with the others.
pub fn test_home(tag: &str) -> std::path::PathBuf {
    test_home_root().join(tag)
}

/// Deletes every `HOME` [`test_home`] handed out in this process.
pub fn remove_test_homes() {
    let _ = std::fs::remove_dir_all(test_home_root());
}

/// `std::process::exit` that first deletes the temporary `HOME`s.
pub fn exit(code: i32) -> ! {
    remove_test_homes();
    std::process::exit(code)
}

/// Makes every window this app opens run `/bin/sh` with an empty `ENV` and
/// a temporary `HOME`, never the user's shell and its config.
pub fn isolate_shell(cx: &mut gpui::App, tag: &str) {
    cx.set_global(kimbo_next::TerminalLaunch::isolated_sh(test_home(tag)));
}

/// A headless app on the real Metal renderer. Panics, with a message, when
/// this machine has no Metal device: the pixel tests must fail loudly
/// rather than skip.
pub fn headless() -> HeadlessAppContext {
    match gpui_platform::current_headless_renderer() {
        Ok(Some(_)) => {}
        Ok(None) => panic!("no headless Metal renderer on this platform; pixel tests need Metal"),
        Err(error) => panic!("no Metal device, pixel tests cannot run: {error:#}"),
    }
    let text_system = Arc::new(gpui_platform_apple::AppleTextSystem::new());
    let mut cx = HeadlessAppContext::with_platform(
        text_system,
        Arc::new(kimbo_next::look::KimboAssets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        kimbo_next::init(cx);
        isolate_shell(cx, "headless");
        // Frames here are drawn on the real clock: a blinking cursor would
        // be hidden in half of them. The blink itself is tested on the
        // test clock (`tests/term_view.rs`).
        cx.set_global(kimbo_next::term_view::TerminalOptions {
            cursor_blink: false,
            ..Default::default()
        });
        assert_eq!(
            *kimbo_next::look::current(cx),
            Look::builtin_default(),
            "init installs the built-in look, never the user's"
        );
    });
    cx
}

/// Opens a main window with the app's real options and returns its handle.
pub fn open(cx: &mut HeadlessAppContext) -> WindowHandle<KimboWindow> {
    let before = cx.update(|cx| cx.windows());
    // gpui opens windows on a task; dropping it would cancel the open.
    let opening = cx.update(open_main_window);
    cx.run_until_parked();
    drop(opening);
    let opened: Vec<AnyWindowHandle> = cx
        .update(|cx| cx.windows())
        .into_iter()
        .filter(|w| !before.contains(w))
        .collect();
    assert_eq!(opened.len(), 1, "exactly one new window opened");
    opened[0]
        .downcast::<KimboWindow>()
        .expect("root view is KimboWindow")
}

/// Makes `window` the active window. The test platform has one active window
/// at a time, so this deactivates any other.
pub fn activate(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) {
    cx.update_window(window.into(), |_, window, _| window.activate_window())
        .expect("window open");
    cx.run_until_parked();
}

/// Resizes the window's content to `size` (logical px), the way a user drag
/// reaches gpui. `Window::resize` only stores the new platform bounds; the
/// resize callback that relayouts the window is fired through the public
/// `simulate_window_scale_factor_change` at the unchanged scale factor,
/// which calls the test window's `simulate_resize` with those bounds.
pub fn resize(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, size: Size<Pixels>) {
    let scale = scale_factor(cx, window);
    cx.update_window(window.into(), |_, window, _| window.resize(size))
        .expect("window open");
    cx.simulate_window_scale_factor_change(window.into(), scale);
    cx.run_until_parked();
    let viewport = cx
        .update_window(window.into(), |_, window, _| window.viewport_size())
        .expect("window open");
    assert_eq!(viewport, size, "the window laid out at the new size");
}

pub fn scale_factor<V: 'static>(cx: &mut HeadlessAppContext, window: WindowHandle<V>) -> f32 {
    cx.update_window(window.into(), |_, window, _| window.scale_factor())
        .expect("window open")
}

/// Draws a fresh frame of `window` and reads it back from Metal, at the
/// window's scale factor (2.0 on the test platform).
pub fn capture<V: 'static>(cx: &mut HeadlessAppContext, window: WindowHandle<V>) -> RgbaImage {
    cx.update_window(window.into(), |_, window, _| window.refresh())
        .expect("window open");
    cx.run_until_parked();
    let image = cx
        .capture_screenshot(window.into())
        .expect("Metal capture of the window");
    let (scale, viewport) = cx
        .update_window(window.into(), |_, window, _| {
            (window.scale_factor(), window.viewport_size())
        })
        .expect("window open");
    let expected = (
        (f32::from(viewport.width) * scale).round() as u32,
        (f32::from(viewport.height) * scale).round() as u32,
    );
    assert_eq!(
        (image.width(), image.height()),
        expected,
        "capture size is the viewport at scale {scale}"
    );
    image
}

/// The pixel under logical point `at`.
pub fn pixel(image: &RgbaImage, scale: f32, at: Point<Pixels>) -> [u8; 4] {
    let x = (f32::from(at.x) * scale).floor() as u32;
    let y = (f32::from(at.y) * scale).floor() as u32;
    assert!(
        x < image.width() && y < image.height(),
        "({x}, {y}) is outside the {}x{} capture",
        image.width(),
        image.height()
    );
    image.get_pixel(x, y).0
}

pub fn to_u8(c: Rgba) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(c.r), q(c.g), q(c.b), q(c.a)]
}

/// Straight source-over: `top` composited over `bottom`.
pub fn over(top: Rgba, bottom: Rgba) -> Rgba {
    let a = top.a;
    let l = |t: f32, b: f32| t * a + b * (1.0 - a);
    Rgba {
        r: l(top.r, bottom.r),
        g: l(top.g, bottom.g),
        b: l(top.b, bottom.b),
        a: a + bottom.a * (1.0 - a),
    }
}

/// Opaque black: what the headless renderer clears each frame to.
pub fn clear_colour() -> Rgba {
    Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    }
}

/// Whether `actual` is `expected` (already composited, so opaque) within
/// [`TOLERANCE`] on every channel.
pub fn matches(actual: [u8; 4], expected: Rgba) -> bool {
    let expected = to_u8(expected);
    actual
        .iter()
        .zip(expected.iter())
        .all(|(a, e)| a.abs_diff(*e) <= TOLERANCE)
}

pub fn assert_pixel(actual: [u8; 4], expected: Rgba, what: &str) {
    assert!(
        matches(actual, expected),
        "{what}: got rgba{actual:?}, expected rgba{:?} (±{TOLERANCE})",
        to_u8(expected)
    );
}

/// The `Look` every window opens with: what [`headless`] installs (it
/// checks that `init` installed exactly this). The helpers below have no
/// app context, so they read this rather than the global; a test that
/// changes the look computes its own expectations.
fn installed_look() -> Look {
    Look::builtin_default()
}

pub fn theme_fg() -> Rgba {
    theme_foreground(&installed_look())
}

/// The bar as it reads back: `bar_background` at opacity 1.0 over the clear.
pub fn bar_colour() -> Rgba {
    over(bar_background(&installed_look()), clear_colour())
}

/// The content area under the bar: the `bg` token, opaque.
pub fn content_colour() -> Rgba {
    over(installed_look().rgba(TokenKey::Bg), clear_colour())
}

/// 8-bit sRGB source-over of `top` on an opaque `under`, rounded per
/// channel the way CSS composites: `round(t*a/255 + u*(255-a)/255)`.
pub fn composite(top: kimbo_config::look::Color, under: [u8; 4]) -> [u8; 4] {
    let a = f64::from(top.a);
    let mix = |t: u8, u: u8| {
        (f64::from(t) * a / 255.0 + f64::from(u) * (255.0 - a) / 255.0).round() as u8
    };
    [
        mix(top.r, under[0]),
        mix(top.g, under[1]),
        mix(top.b, under[2]),
        255,
    ]
}

/// Panics unless every RGB channel of `actual` is within `levels` of
/// `expected`.
pub fn assert_within(actual: [u8; 4], expected: [u8; 4], levels: u8, what: &str) {
    let ok = (0..3).all(|i| actual[i].abs_diff(expected[i]) <= levels);
    assert!(
        ok,
        "{what}: got rgb{:?}, expected rgb{:?} (±{levels})",
        &actual[..3],
        &expected[..3]
    );
}

/// A focused light's centre at rest (pointer away from the lights): the
/// `active` grey over the bar. The 1 px ring does not reach the centre.
pub fn focused_light(light: TrafficLight) -> Rgba {
    over(
        light_color(light, true, false, &installed_look()),
        bar_colour(),
    )
}

/// A focused light's centre while the pointer is over the light group:
/// its macOS colour over the bar.
pub fn hovered_light(light: TrafficLight) -> Rgba {
    over(
        light_color(light, true, true, &installed_look()),
        bar_colour(),
    )
}

/// An unfocused light's centre: foreground at alpha 0.12 over the bar.
pub fn unfocused_light() -> Rgba {
    over(
        light_color(TrafficLight::Close, false, false, &installed_look()),
        bar_colour(),
    )
}

/// Sends a pointer move to `window` through gpui's real input path
/// (`Window::dispatch_event`, the same entry the platform uses).
pub fn move_pointer<V: 'static>(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<V>,
    at: Point<Pixels>,
) {
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: None,
                modifiers: Modifiers::none(),
            }),
            cx,
        );
    })
    .expect("window open");
    cx.run_until_parked();
}

/// Checks that `light` is drawn exactly where `light_bounds` puts it: its
/// centre and the pixels 1 px inside each edge (left, right, top, bottom)
/// have `fill`, and the pixels 1 px outside each edge have the bar colour.
/// A centre-only probe would miss a light that moved by a few pixels.
pub fn assert_light_at(image: &RgbaImage, scale: f32, light: TrafficLight, fill: Rgba, what: &str) {
    let b = kimbo_next::chrome::light_bounds(light);
    let c = b.center();
    let (left, top) = (b.origin.x, b.origin.y);
    let (right, bottom) = (b.origin.x + b.size.width, b.origin.y + b.size.height);
    let one = gpui::px(1.0);
    let probes = [
        ("centre", c, fill),
        (
            "1 px inside the left edge",
            gpui::point(left + one, c.y),
            fill,
        ),
        (
            "1 px inside the right edge",
            gpui::point(right - one * 1.5, c.y),
            fill,
        ),
        (
            "1 px inside the top edge",
            gpui::point(c.x, top + one),
            fill,
        ),
        (
            "1 px inside the bottom edge",
            gpui::point(c.x, bottom - one * 1.5),
            fill,
        ),
        (
            "1 px left of the light",
            gpui::point(left - one, c.y),
            bar_colour(),
        ),
        (
            "1 px right of the light",
            gpui::point(right, c.y),
            bar_colour(),
        ),
        (
            "1 px above the light",
            gpui::point(c.x, top - one),
            bar_colour(),
        ),
        (
            "1 px below the light",
            gpui::point(c.x, bottom),
            bar_colour(),
        ),
    ];
    for (where_, at, expected) in probes {
        assert_pixel(
            pixel(image, scale, at),
            expected,
            &format!("{what}: {light:?} light, {where_} ({at:?})"),
        );
    }
}
