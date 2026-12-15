//! Pixel tests of the self-drawn title bar on the real Metal renderer, plus
//! fullscreen and resize robustness.
//!
//! No renderer is stubbed. The first seven tests (light colours, bar
//! height, resize, two windows, hover glyphs, theme recolour, startup from
//! today's data) draw through gpui's
//! `MetalHeadlessRenderer` (`support::headless`) and read the frame back; the
//! last one opens a real `NSWindow` through a real gpui `Application`, enters
//! and leaves native fullscreen, and asks AppKit about its own buttons.
//!
//! This target has `harness = false` because a real gpui `Application` must
//! run on the process's main thread, which libtest never gives a test. The
//! runner below runs the headless tests first and the app test last (it
//! ends the process). Pass a substring to run only matching tests:
//! `cargo test --test pixels -- resize`. `--skip`, `--exact` and libtest's
//! flags with values are understood (`support::runner`).

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, size, AsyncApp, KeyDownEvent, Keystroke, PlatformInput, Size, WindowHandle};
use kimbo_config::look::builtin;
use kimbo_next::chrome::glyphs::{glyph_color, glyph_shape, GlyphShape, GLYPH_STROKE_WIDTH};
use kimbo_next::chrome::{
    bar_background, light_bounds, light_group_bounds, TrafficLight, GLYPH_FADE, TITLE_BAR_HEIGHT,
};
use kimbo_next::look::metrics::{LIGHT_CENTRE_Y, TAB_ROW_TOP, TITLE_BAR_LINE_Y};
use kimbo_next::look::{self, Look};
use kimbo_next::{open_main_window, KimboWindow};

use support::{
    activate, assert_light_at, assert_pixel, assert_within, bar_colour, capture, composite,
    focused_light, headless, hovered_light, move_pointer, open, pixel, resize, scale_factor,
    unfocused_light,
};

/// Every light sits exactly in its `light_bounds` (edge probes). At rest
/// (pointer away from the lights) each is the `active` grey with a 1 px
/// `line-strong` ring; with the pointer over the group (in the gap between
/// two lights, so no light is brightened) each has its macOS colour.
fn light_centres_have_exact_colours() {
    let mut cx = headless();
    let window = open(&mut cx);
    activate(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    assert_eq!(scale, 2.0, "pixel tests run at scale factor 2.0");

    move_pointer(&mut cx, window, gpui::point(px(300.0), px(LIGHT_CENTRE_Y)));
    let image = capture(&mut cx, window);
    let look = Look::builtin_default();
    let chrome = support::to_u8(bar_colour());
    let active = composite(look.tokens().active, chrome);
    let ring = composite(look.tokens().line_strong, active);
    for light in TrafficLight::ALL {
        assert_light_at(&image, scale, light, focused_light(light), "at rest");
        assert_within(
            pixel(&image, scale, light_bounds(light).center()),
            active,
            1,
            &format!("{light:?} centre at rest is the active token"),
        );
        // The ring at the top of the light, where its edge is level.
        let b = light_bounds(light);
        let top = gpui::point(b.center().x, b.origin.y + px(0.25));
        assert_within(
            pixel(&image, scale, top),
            ring,
            1,
            &format!("{light:?} ring at rest is line-strong over active"),
        );
    }

    let gap = gpui::point(
        light_bounds(TrafficLight::Close).right() + px(4.0),
        px(LIGHT_CENTRE_Y),
    );
    assert!(light_group_bounds().contains(&gap));
    move_pointer(&mut cx, window, gap);
    let image = capture(&mut cx, window);
    for light in TrafficLight::ALL {
        assert_pixel(
            pixel(&image, scale, light_bounds(light).center()),
            hovered_light(light),
            &format!("{light:?} centre with the group hovered"),
        );
    }
}

/// The bar covers rows 0..44 (logical) in `chrome`, row 44 is its 1 px
/// `line` (composited over `chrome`, as the boards draw it), and row 45
/// is the tab row's `chrome`.
fn bar_is_44px_tall_with_hairline() {
    let mut cx = headless();
    let window = open(&mut cx);
    activate(&mut cx, window);
    let image = capture(&mut cx, window);
    let scale = scale_factor(&mut cx, window);

    let bar = bar_colour();
    let chrome = support::to_u8(bar);
    let line = composite(Look::builtin_default().tokens().line, chrome);
    assert_ne!(line, chrome, "the line must differ from chrome to be seen");
    // Away from the lights, the title and the buttons.
    for x in [200.0, 600.0] {
        for y in [0.0, 22.0, TITLE_BAR_HEIGHT - 1.0] {
            assert_pixel(
                pixel(&image, scale, gpui::point(px(x), px(y))),
                bar,
                &format!("x {x}, y {y} (bar)"),
            );
        }
        let hairline = pixel(&image, scale, gpui::point(px(x), px(TITLE_BAR_LINE_Y)));
        assert_within(
            hairline,
            line,
            1,
            &format!("x {x}, y {TITLE_BAR_LINE_Y} (the bar's line)"),
        );
        assert_within(
            pixel(&image, scale, gpui::point(px(x), px(TAB_ROW_TOP))),
            chrome,
            1,
            &format!("x {x}, y {TAB_ROW_TOP} (the tab row's chrome)"),
        );
    }
}

/// Resizing the window keeps every light where it was, in its colour, and
/// the bar spans the new width.
fn lights_survive_resize() {
    let mut cx = headless();
    let window = open(&mut cx);
    activate(&mut cx, window);

    for new_size in [size(px(900.0), px(600.0)), size(px(600.0), px(400.0))] {
        resize(&mut cx, window, new_size);
        let image = capture(&mut cx, window);
        let scale = scale_factor(&mut cx, window);
        assert_eq!(
            (image.width(), image.height()),
            device_size(new_size, scale),
            "the capture has the new window size"
        );
        for light in TrafficLight::ALL {
            assert_light_at(
                &image,
                scale,
                light,
                focused_light(light),
                &format!("at {new_size:?}"),
            );
        }
        let right_edge = gpui::point(new_size.width - px(1.0), px(TITLE_BAR_HEIGHT / 2.0));
        assert_pixel(
            pixel(&image, scale, right_edge),
            bar_colour(),
            &format!("bar at the right edge at {new_size:?}"),
        );
    }
}

/// Two windows: deactivating one greys only its lights. The test platform
/// has one active window at a time, like AppKit's key window, so activating
/// window B is what deactivates window A. Both windows' pixels are checked
/// each time, so focus state leaking between windows fails the test.
fn two_windows_keep_independent_focus_state() {
    let mut cx = headless();
    let a = open(&mut cx);
    let b = open(&mut cx);
    assert_ne!(a, b);

    let check = |cx: &mut gpui::HeadlessAppContext,
                 window: WindowHandle<KimboWindow>,
                 focused: bool,
                 name: &str| {
        let image = capture(cx, window);
        let scale = scale_factor(cx, window);
        for light in TrafficLight::ALL {
            let expected = if focused {
                focused_light(light)
            } else {
                unfocused_light()
            };
            assert_pixel(
                pixel(&image, scale, light_bounds(light).center()),
                expected,
                &format!(
                    "window {name} ({}) {light:?} light",
                    if focused { "focused" } else { "unfocused" }
                ),
            );
        }
    };

    // Sanity: the two expectations really differ, so the test can tell them apart.
    assert!(!support::matches(
        support::to_u8(focused_light(TrafficLight::Close)),
        unfocused_light()
    ));

    activate(&mut cx, a);
    activate(&mut cx, b); // deactivates A
    check(&mut cx, a, false, "A");
    check(&mut cx, b, true, "B");

    activate(&mut cx, a); // deactivates B
    check(&mut cx, a, true, "A");
    check(&mut cx, b, false, "B");
}

// ---------------------------------------------------------------------------
// Glyphs and theme recolour, in pixels.
// ---------------------------------------------------------------------------

/// Sends a key press to `window` through gpui's real keyboard path, so the
/// keymap and key dispatch run as for a typed key.
fn press_keys(
    cx: &mut gpui::HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    keys: &'static str,
) {
    let keystroke = Keystroke::parse(keys).expect("valid keystroke");
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke,
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
    })
    .expect("window open");
    cx.run_until_parked();
}

/// Whether a light-local logical point is inside a glyph's ink.
type Coverage = Box<dyn Fn((f32, f32)) -> bool>;

/// A logical point inside `light`'s glyph whose whole device pixel at
/// `scale` is covered by the glyph, so the pixel reads the glyph colour at
/// full coverage (no antialiased edge).
///
/// Strokes (close, minimize): a quarter of the way along the first segment,
/// away from where the close strokes cross. Every corner of the device pixel
/// holding that point must lie within half the stroke width of the segment.
/// Fills (zoom): the centroid of the first triangle, with every corner of
/// its device pixel inside the triangle.
fn glyph_probe(light: TrafficLight, scale: f32) -> gpui::Point<gpui::Pixels> {
    let origin = light_bounds(light).origin;
    let (ox, oy) = (f32::from(origin.x), f32::from(origin.y));
    let (local, covered): ((f32, f32), Coverage) = match glyph_shape(light) {
        GlyphShape::Lines(lines) => {
            let [(ax, ay), (bx, by)] = lines[0];
            let t = 0.25;
            let p = (ax + (bx - ax) * t, ay + (by - ay) * t);
            let half = GLYPH_STROKE_WIDTH / 2.0;
            (
                p,
                Box::new(move |(x, y)| {
                    // Distance from (x, y) to the segment a..b.
                    let (dx, dy) = (bx - ax, by - ay);
                    let u = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                    let (cx, cy) = (ax + dx * u, ay + dy * u);
                    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() <= half
                }),
            )
        }
        GlyphShape::Fills(polygons) => {
            let tri = polygons[0].clone();
            assert_eq!(tri.len(), 3, "zoom glyph pieces are triangles");
            let n = tri.len() as f32;
            let c = (
                tri.iter().map(|p| p.0).sum::<f32>() / n,
                tri.iter().map(|p| p.1).sum::<f32>() / n,
            );
            (
                c,
                Box::new(move |(x, y)| {
                    let side = |(ax, ay): (f32, f32), (bx, by): (f32, f32)| {
                        (bx - ax) * (y - ay) - (by - ay) * (x - ax)
                    };
                    let s = [
                        side(tri[0], tri[1]),
                        side(tri[1], tri[2]),
                        side(tri[2], tri[0]),
                    ];
                    s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0)
                }),
            )
        }
    };
    // The device pixel that `support::pixel` reads for this point, as a
    // square in light-local logical units.
    let dev = |v: f32| (v * scale).floor();
    let (px0, py0) = (dev(ox + local.0), dev(oy + local.1));
    let corner = |dx: f32, dy: f32| ((px0 + dx) / scale - ox, (py0 + dy) / scale - oy);
    for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        assert!(
            covered(corner(dx, dy)),
            "{light:?}: device pixel ({px0}, {py0}) at scale {scale} is not fully inside the glyph"
        );
    }
    gpui::point(px(ox + local.0), px(oy + local.1))
}

/// With the pointer over the light group (in the gap between two lights, so
/// no light is brightened), after the 120 ms fade each light's glyph is
/// painted: a pixel on the close ×, the minimize − and a zoom triangle has
/// the glyph colour rgba(0, 0, 0, 0.55) composited over the light's macOS
/// colour. Before the hover the same pixels are the plain grey of a light
/// at rest.
fn glyphs_paint_over_lights_on_hover() {
    let mut cx = headless();
    let window = open(&mut cx);
    activate(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let probes: Vec<(TrafficLight, gpui::Point<gpui::Pixels>)> = TrafficLight::ALL
        .iter()
        .map(|l| (*l, glyph_probe(*l, scale)))
        .collect();

    // The pointer starts on the bar, away from the lights and the title.
    move_pointer(&mut cx, window, gpui::point(px(300.0), px(18.0)));
    let before = capture(&mut cx, window);
    for (light, at) in &probes {
        assert_pixel(
            pixel(&before, scale, *at),
            focused_light(*light),
            &format!("{light:?} glyph pixel {at:?} before hover"),
        );
    }

    // Between close and minimize: inside the group, on no light.
    let gap = gpui::point(
        light_bounds(TrafficLight::Close).right() + px(4.0),
        px(LIGHT_CENTRE_Y),
    );
    move_pointer(&mut cx, window, gap);
    cx.advance_clock(GLYPH_FADE + Duration::from_millis(30));
    let after = capture(&mut cx, window);
    for (light, at) in &probes {
        let expected = support::over(glyph_color(), hovered_light(*light));
        // Sanity: the two expectations differ by far more than the tolerance.
        assert!(!support::matches(
            support::to_u8(expected),
            hovered_light(*light)
        ));
        assert_pixel(
            pixel(&after, scale, *at),
            expected,
            &format!("{light:?} glyph pixel {at:?} after hovering the group for 150 ms"),
        );
    }
}

/// ⌘⇧T (typed through gpui's keyboard path) switches kimbo-dark to
/// kimbo-light, and the next frame draws the bar at x = 300, y = 22 in the
/// light theme's bar colour, without reopening the window.
fn theme_cycle_recolours_bar_pixels() {
    let mut cx = headless();
    let window = open(&mut cx);
    activate(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    let at = gpui::point(px(300.0), px(TITLE_BAR_HEIGHT / 2.0));

    let dark = capture(&mut cx, window);
    assert_pixel(pixel(&dark, scale, at), bar_colour(), "kimbo-dark bar");

    press_keys(&mut cx, window, "cmd-shift-t");
    let name = cx.update(|cx| look::current(cx).theme.name.clone());
    let light = Look {
        theme: builtin("kimbo-light").expect("builtin theme"),
        ..Look::builtin_default()
    };
    assert_eq!(
        name, light.theme.name,
        "cmd-shift-t moves kimbo-dark to kimbo-light"
    );

    let expected = support::over(bar_background(&light), support::clear_colour());
    assert!(
        !support::matches(support::to_u8(expected), bar_colour()),
        "the two themes' bars must differ for this test to mean anything"
    );
    let recoloured = capture(&mut cx, window);
    assert_pixel(
        pixel(&recoloured, scale, at),
        expected,
        "bar at (300, 22) after cmd-shift-t",
    );
}

/// A window that starts from today's Kimbo data (a `legacy` folder with a
/// config naming a custom theme and a session with three tabs) draws its
/// bar in that theme's colour, opens the three tabs, and writes nothing:
/// the `own` folder does not exist after opening.
///
/// The bar is probed at x 300 in the middle of the 1c bar (y 22 of 44),
/// away from the lights and the title. Its colour is the theme file's
/// `titleBar.background`, which the 1c look reads as the `chrome` token.
fn startup_from_legacy_data_colours_bar_and_opens_tabs() {
    use kimbo_config::bridge::{BridgeSession, TabSession, WindowSession};
    use kimbo_config::JsonTheme;
    use kimbo_next::data::DataPaths;
    use kimbo_next::look::metrics::TITLE_BAR_HEIGHT;
    use kimbo_next::startup::{self, Startup};

    let root = support::test_home("startup-legacy");
    let legacy = root.join("legacy");
    let own = root.join("own");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(legacy.join("themes")).expect("legacy dir");
    std::fs::write(
        legacy.join("config.toml"),
        "[theme]\nname = \"fixture-red\"\n\n[font]\nsize = 17.0\n",
    )
    .expect("config");
    let mut fixture = JsonTheme::builtin("kimbo-dark").expect("builtin theme");
    fixture.name = "Fixture Red".into();
    fixture.theme_type = "dark".into();
    fixture
        .colors
        .insert("titleBar.background".into(), "#aa2233".into());
    std::fs::write(
        legacy.join("themes/fixture-red.json"),
        serde_json::to_vec(&fixture).expect("theme json"),
    )
    .expect("theme");
    let mut tabs = Vec::new();
    for name in ["a", "b", "c"] {
        let dir = root.join("work").join(name);
        std::fs::create_dir_all(&dir).expect("tab dir");
        tabs.push(TabSession {
            cwd: dir.display().to_string(),
            name: name.into(),
            user_name: None,
        });
    }
    let session = BridgeSession {
        version: 1,
        windows: [(
            "main".to_string(),
            WindowSession {
                tabs,
                active_index: 0,
                saved_at: 0,
            },
        )]
        .into_iter()
        .collect(),
    };
    std::fs::write(
        legacy.join("session.json"),
        serde_json::to_vec(&session).expect("session json"),
    )
    .expect("session");

    let mut cx = headless();
    let startup = Startup::load(DataPaths::new(legacy.clone(), own.clone()));
    cx.update(|cx| startup::install(cx, startup));
    let window = open(&mut cx);
    activate(&mut cx, window);
    let window_tabs_len = cx
        .update(|cx| window.read(cx).map(|root| root.tabs().len()))
        .expect("window open");
    assert_eq!(window_tabs_len, 3, "one tab per saved tab");

    let image = capture(&mut cx, window);
    let scale = scale_factor(&mut cx, window);
    // `#aa2233`, the fixture's `titleBar.background`, opaque.
    let expected = support::over(gpui::rgb(0xaa2233), support::clear_colour());
    assert!(
        !support::matches(support::to_u8(expected), bar_colour()),
        "fixture bar must differ from kimbo-dark"
    );
    assert_pixel(
        pixel(
            &image,
            scale,
            gpui::point(px(300.0), px(TITLE_BAR_HEIGHT / 2.0)),
        ),
        expected,
        "bar uses today's theme",
    );
    assert!(!own.exists(), "reading today's data wrote nothing");
}

fn device_size(size: Size<gpui::Pixels>, scale: f32) -> (u32, u32) {
    (
        (f32::from(size.width) * scale).round() as u32,
        (f32::from(size.height) * scale).round() as u32,
    )
}

// ---------------------------------------------------------------------------
// Fullscreen round trip on a real NSWindow.
// ---------------------------------------------------------------------------

/// Hard limit for the whole app test. A watchdog thread ends the process with
/// a failure if it is exceeded, so a stuck transition cannot hang CI.
const APP_TEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Limit for a single fullscreen transition.
const TRANSITION_TIMEOUT: Duration = Duration::from_secs(15);

/// Where the design puts each light's left edge, in logical px.
const LIGHT_LEFTS: [(TrafficLight, f32); 3] = [
    (TrafficLight::Close, 16.0),
    (TrafficLight::Minimize, 36.0),
    (TrafficLight::Zoom, 56.0),
];

const FULLSCREEN_TEST: &str = "native_buttons_hidden_after_fullscreen_round_trip";

/// Opens the main window in a real gpui app, toggles native fullscreen on and
/// off, and checks that AppKit's own traffic lights stay hidden and Kimbo's
/// lights are still drawn at x = 16, 36 and 56. Never returns: ends the process
/// with the test result, failing it as well when `earlier_failed`.
fn native_buttons_hidden_after_fullscreen_round_trip(earlier_failed: bool) -> ! {
    std::thread::spawn(|| {
        std::thread::sleep(APP_TEST_TIMEOUT);
        eprintln!("test {FULLSCREEN_TEST} ... FAILED (timed out after {APP_TEST_TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "fullscreen");
        let opening = open_main_window(cx);
        cx.activate(true);
        cx.spawn(async move |cx: &mut AsyncApp| {
            let result = match opening.await {
                Ok(window) => fullscreen_round_trip(window, cx).await,
                Err(error) => Err(format!("main window did not open: {error:#}")),
            };
            match result {
                Ok(()) => {
                    println!("test {FULLSCREEN_TEST} ... ok");
                    support::exit(if earlier_failed { 101 } else { 0 });
                }
                Err(message) => {
                    println!("test {FULLSCREEN_TEST} ... FAILED\n  {message}");
                    support::exit(101);
                }
            }
        })
        .detach();
    });
    unreachable!("gpui Application::run returned");
}

async fn fullscreen_round_trip(
    window: WindowHandle<KimboWindow>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    settle(window, cx).await?;
    support::appkit::check_native_buttons_hidden(window, cx)
        .map_err(|e| format!("before fullscreen: {e}"))?;

    let windowed = window_size(window, cx)?;
    toggle_fullscreen(window, cx, true).await?;
    let fullscreen = window_size(window, cx)?;
    // Proves the window really entered fullscreen, not just flipped a flag.
    if fullscreen.width <= windowed.width || fullscreen.height <= windowed.height {
        return Err(format!(
            "fullscreen size {fullscreen:?} is not larger than the windowed {windowed:?}"
        ));
    }
    toggle_fullscreen(window, cx, false).await?;
    let restored = window_size(window, cx)?;
    if restored != windowed {
        return Err(format!(
            "after fullscreen the window is {restored:?}, not its windowed {windowed:?}"
        ));
    }

    support::appkit::check_native_buttons_hidden(window, cx)
        .map_err(|e| format!("after the fullscreen round trip: {e}"))?;
    support::appkit::check_lights_at(window, cx, LIGHT_LEFTS)
        .await
        .map_err(|e| format!("after the fullscreen round trip: {e}"))?;

    // A live resize of the real window, down to the minimum size.
    let smaller = size(px(600.0), px(400.0));
    window
        .update(cx, |_, window, _| window.resize(smaller))
        .map_err(|e| format!("window closed: {e}"))?;
    settle(window, cx).await?;
    let resized = window
        .update(cx, |_, window, _| window.viewport_size())
        .map_err(|e| format!("window closed: {e}"))?;
    if resized != smaller {
        return Err(format!("resize to {smaller:?} gave {resized:?}"));
    }
    support::appkit::check_native_buttons_hidden(window, cx)
        .map_err(|e| format!("after resizing the real window: {e}"))?;
    support::appkit::check_lights_at(window, cx, LIGHT_LEFTS)
        .await
        .map_err(|e| format!("after resizing the real window: {e}"))
}

fn window_size(
    window: WindowHandle<KimboWindow>,
    cx: &mut AsyncApp,
) -> Result<Size<gpui::Pixels>, String> {
    window
        .update(cx, |_, window, _| window.bounds().size)
        .map_err(|e| format!("window closed: {e}"))
}

async fn toggle_fullscreen(
    window: WindowHandle<KimboWindow>,
    cx: &mut AsyncApp,
    on: bool,
) -> Result<(), String> {
    window
        .update(cx, |_, window, _| window.toggle_fullscreen())
        .map_err(|e| format!("window closed: {e}"))?;
    let started = Instant::now();
    loop {
        let now = window
            .update(cx, |_, window, _| window.is_fullscreen())
            .map_err(|e| format!("window closed: {e}"))?;
        if now == on {
            break;
        }
        if started.elapsed() > TRANSITION_TIMEOUT {
            return Err(format!(
                "fullscreen did not turn {} within {TRANSITION_TIMEOUT:?}",
                if on { "on" } else { "off" }
            ));
        }
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
    settle(window, cx).await
}

/// Waits until the window's bounds stop changing, so AppKit's fullscreen
/// animation (which runs after the style mask flips) has finished.
async fn settle(window: WindowHandle<KimboWindow>, cx: &mut AsyncApp) -> Result<(), String> {
    const STABLE_FOR: Duration = Duration::from_millis(700);
    let started = Instant::now();
    let mut last = None;
    let mut stable_since = Instant::now();
    loop {
        let bounds = window
            .update(cx, |_, window, _| window.bounds())
            .map_err(|e| format!("window closed: {e}"))?;
        if last != Some(bounds) {
            last = Some(bounds);
            stable_since = Instant::now();
        } else if stable_since.elapsed() >= STABLE_FOR {
            return Ok(());
        }
        if started.elapsed() > TRANSITION_TIMEOUT {
            return Err(format!(
                "window bounds still changing after {TRANSITION_TIMEOUT:?}"
            ));
        }
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
}

// ---------------------------------------------------------------------------
// Runner.
// ---------------------------------------------------------------------------

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();

    let headless_tests: [(&str, fn()); 7] = [
        (
            "light_centres_have_exact_colours",
            light_centres_have_exact_colours,
        ),
        (
            "bar_is_44px_tall_with_hairline",
            bar_is_44px_tall_with_hairline,
        ),
        ("lights_survive_resize", lights_survive_resize),
        (
            "two_windows_keep_independent_focus_state",
            two_windows_keep_independent_focus_state,
        ),
        (
            "glyphs_paint_over_lights_on_hover",
            glyphs_paint_over_lights_on_hover,
        ),
        (
            "theme_cycle_recolours_bar_pixels",
            theme_cycle_recolours_bar_pixels,
        ),
        (
            "startup_from_legacy_data_colours_bar_and_opens_tabs",
            startup_from_legacy_data_colours_bar_and_opens_tabs,
        ),
    ];

    let mut names: Vec<&str> = headless_tests.iter().map(|(name, _)| *name).collect();
    names.push(FULLSCREEN_TEST);
    let selected = selection.select(&names);

    let mut failed = false;
    for (name, test) in headless_tests {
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

    if selected.contains(&FULLSCREEN_TEST) {
        // Ends the process, failing it if a headless test failed too.
        native_buttons_hidden_after_fullscreen_round_trip(failed);
    }
    support::remove_test_homes();
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
