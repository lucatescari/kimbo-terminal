//! Behind-window vibrancy and the opacity setting, on a real `NSWindow`.
//!
//! Every test opens the main window through a real gpui `Application` and
//! asks AppKit about the result: the view hierarchy under the window's
//! content view, the effect view's material, and gpui's `CAMetalLayer`. The
//! opacity test reads back the real window's frame from its own Metal
//! renderer (`Window::render_to_image`), which clears to transparent black
//! for a transparent window, so the alpha it reports is the alpha the window
//! server composites over the effect view and the desktop. Nothing is
//! stubbed.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. The tests run one after another inside one app; a watchdog
//! ends the process with a failure after [`TIMEOUT`]. Pass a substring to run
//! only matching tests: `cargo test --test vibrancy -- refocus`. `--skip`,
//! `--exact` and libtest's flags with values are understood
//! (`support::runner`).

mod support;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, AsyncApp, WindowHandle};
use kimbo_config::look::builtin;
use kimbo_next::chrome::{bar_background, TITLE_BAR_HEIGHT};
use kimbo_next::{open_main_window, KimboWindow};
use objc2_app_kit::{
    NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState,
};

use support::appkit::{vibrancy, Vibrancy};
use support::to_u8;

/// Hard limit for the whole run.
const TIMEOUT: Duration = Duration::from_secs(60);
/// Limit for one activation change.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(10);

const TESTS: [&str; 4] = [
    "vibrancy_view_installed_behind_content",
    "vibrancy_survives_refocus",
    "opacity_zero_shows_desktop_through_bar",
    "window_appearance_follows_theme_type",
];

type TestResult = Result<(), String>;

fn closed(e: impl std::fmt::Display) -> String {
    format!("window closed: {e}")
}

async fn open(cx: &mut AsyncApp) -> Result<WindowHandle<KimboWindow>, String> {
    let window = cx
        .update(open_main_window)
        .await
        .map_err(|e| format!("main window did not open: {e:#}"))?;
    activate(window, cx).await?;
    Ok(window)
}

fn close(window: WindowHandle<KimboWindow>, cx: &mut AsyncApp) {
    let _ = window.update(cx, |_, window, _| window.remove_window());
}

async fn wait(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

/// Makes `window` the key window and waits until gpui reports it active,
/// then gives the activation observers a moment to run.
async fn activate(window: WindowHandle<KimboWindow>, cx: &mut AsyncApp) -> TestResult {
    // Closing a previous test's window can leave the app inactive, and a
    // window of an inactive app never becomes key.
    cx.update(|cx| cx.activate(true));
    window
        .update(cx, |_, window, _| window.activate_window())
        .map_err(closed)?;
    wait_active(window, cx, true).await
}

async fn wait_active(window: WindowHandle<KimboWindow>, cx: &mut AsyncApp, on: bool) -> TestResult {
    let started = Instant::now();
    loop {
        let active = window
            .update(cx, |_, window, _| window.is_window_active())
            .map_err(closed)?;
        if active == on {
            wait(cx, 200).await;
            return Ok(());
        }
        if started.elapsed() > ACTIVATION_TIMEOUT {
            return Err(format!(
                "window did not become {} within {ACTIVATION_TIMEOUT:?}",
                if on { "active" } else { "inactive" }
            ));
        }
        wait(cx, 50).await;
    }
}

fn read(window: WindowHandle<KimboWindow>, cx: &mut AsyncApp) -> Result<Vibrancy, String> {
    window
        .update(cx, |_, window, _| vibrancy(window))
        .map_err(closed)?
}

/// Exactly one effect view, with the Tooltip material, blurring behind the
/// window, kept active, filling the content view, and ordered behind gpui's
/// view (whose layer is the CAMetalLayer) both as a subview and as a layer.
fn check_installed(v: &Vibrancy, when: &str) -> TestResult {
    let fail = |what: String| Err(format!("{when}: {what}\n  state: {v:#?}"));
    if v.effect_views != 1 {
        return fail(format!(
            "{} NSVisualEffectViews, expected exactly 1",
            v.effect_views
        ));
    }
    if v.material != NSVisualEffectMaterial::ToolTip {
        return fail(format!("material {:?}, expected ToolTip", v.material));
    }
    if v.blending != NSVisualEffectBlendingMode::BehindWindow {
        return fail(format!("blending {:?}, expected BehindWindow", v.blending));
    }
    if v.state != NSVisualEffectState::Active {
        return fail(format!("state {:?}, expected Active", v.state));
    }
    if !v.fills_content {
        return fail("the effect view does not fill the content view".into());
    }
    if !v.gpui_layer_is_metal {
        return fail("gpui's view is not backed by a CAMetalLayer".into());
    }
    match (v.effect_index, v.gpui_index) {
        (Some(e), Some(g)) if e < g => {}
        _ => {
            return fail(
                "the effect view is not a sibling of gpui's view ordered behind it \
                 in the content view's subviews"
                    .into(),
            )
        }
    }
    match (v.effect_layer_index, v.metal_layer_index) {
        (Some(e), Some(m)) if e < m => Ok(()),
        _ => fail(
            "the effect view's layer is not below gpui's CAMetalLayer \
             in the content view layer's sublayers"
                .into(),
        ),
    }
}

/// After the window opens, its content view holds exactly one
/// `NSVisualEffectView` (material Tooltip), below gpui's Metal layer.
async fn vibrancy_view_installed_behind_content(cx: &mut AsyncApp) -> TestResult {
    let window = open(cx).await?;
    let result = check_installed(&read(window, cx)?, "after open");
    close(window, cx);
    result
}

/// Deactivating and activating the window twice re-applies vibrancy each
/// time (a new effect view replaces the old one) and never stacks a second
/// view. Two windows: B's activation is what deactivates A, and B is checked
/// as well.
async fn vibrancy_survives_refocus(cx: &mut AsyncApp) -> TestResult {
    let a = open(cx).await?;
    let b = open(cx).await?;
    wait_active(a, cx, false).await?;
    let mut last = read(a, cx)?;
    check_installed(&last, "window A after window B opened")?;

    for round in 1..=2 {
        activate(b, cx).await?;
        wait_active(a, cx, false).await?;
        activate(a, cx).await?;
        let now = read(a, cx)?;
        check_installed(&now, &format!("window A after refocus {round}"))?;
        // `last` still holds the old view retained, so the allocator cannot
        // hand its address to the new one: equal pointers really mean the
        // same view.
        if now.same_effect_view(&last) {
            return Err(format!(
                "refocus {round}: window A still has the same effect view, so vibrancy \
                 was not re-applied on activation"
            ));
        }
        if last.effect_view_attached() {
            return Err(format!(
                "refocus {round}: the replaced effect view is still in a view hierarchy"
            ));
        }
        last = now;
    }
    check_installed(&read(b, cx)?, "window B")?;
    close(a, cx);
    close(b, cx);
    Ok(())
}

/// The bar pixel at x = 300, y = 18 of a fresh frame of the real window, as
/// its own Metal renderer produces it.
async fn bar_pixel(
    window: WindowHandle<KimboWindow>,
    cx: &mut AsyncApp,
) -> Result<[u8; 4], String> {
    window
        .update(cx, |_, window, _| window.refresh())
        .map_err(closed)?;
    wait(cx, 300).await;
    window
        .update(cx, |_, window, _| {
            let image = window
                .render_to_image()
                .map_err(|e| format!("Metal read-back of the real window failed: {e:#}"))?;
            let scale = window.scale_factor();
            let at = support::pixel(
                &image,
                scale,
                gpui::point(px(300.0), px(TITLE_BAR_HEIGHT / 2.0)),
            );
            Ok(at)
        })
        .map_err(closed)?
}

/// At opacity 0 the bar's pixels are transparent (alpha < 0.05), in a
/// transparent window and a non-opaque Metal layer with the effect view
/// behind, so the window server shows the blurred desktop there. At opacity
/// 1 the pixel is the theme's bar colour at the theme's alpha.
async fn opacity_zero_shows_desktop_through_bar(cx: &mut AsyncApp) -> TestResult {
    let window = open(cx).await?;
    let v = read(window, cx)?;
    check_installed(&v, "before changing opacity")?;
    if v.window_opaque {
        return Err("the NSWindow is opaque, so nothing behind it can show".into());
    }
    if v.metal_layer_opaque {
        return Err("gpui's CAMetalLayer is opaque, so its alpha is ignored".into());
    }

    window
        .update(cx, |root, _, cx| root.set_opacity(0.0, cx))
        .map_err(closed)?;
    let clear = bar_pixel(window, cx).await?;
    // alpha < 0.05
    if f32::from(clear[3]) / 255.0 >= 0.05 {
        return Err(format!(
            "opacity 0: bar pixel at (300, 18) is rgba{clear:?}, alpha not below 0.05"
        ));
    }

    window
        .update(cx, |root, _, cx| root.set_opacity(1.0, cx))
        .map_err(closed)?;
    let theme = window
        .update(cx, |_, _, cx| kimbo_next::look::current(cx).clone())
        .map_err(closed)?;
    let solid = bar_pixel(window, cx).await?;
    let expected = to_u8(bar_background(&theme));
    close(window, cx);
    if !support::matches(solid, bar_background(&theme)) {
        return Err(format!(
            "opacity 1: bar pixel at (300, 18) is rgba{solid:?}, expected the theme's \
             bar rgba{expected:?}"
        ));
    }
    Ok(())
}

/// `NSWindow.appearance` follows the theme type (dark or light), so the
/// material is drawn in the matching variant, and a theme change does not
/// stack effect views.
async fn window_appearance_follows_theme_type(cx: &mut AsyncApp) -> TestResult {
    let window = open(cx).await?;
    // SAFETY: AppKit's appearance name constants are immutable statics.
    let (dark, light) = unsafe {
        (
            NSAppearanceNameDarkAqua.to_string(),
            NSAppearanceNameAqua.to_string(),
        )
    };
    let v = read(window, cx)?;
    if v.appearance.as_deref() != Some(dark.as_str()) {
        return Err(format!(
            "kimbo-dark: appearance {:?}, expected {dark}",
            v.appearance
        ));
    }

    let light_theme = builtin("kimbo-light").expect("builtin theme");
    window
        .update(cx, |_, _, cx| kimbo_next::look::set_theme(cx, light_theme))
        .map_err(closed)?;
    window
        .update(cx, |_, window, _| window.refresh())
        .map_err(closed)?;
    wait(cx, 300).await;
    let v = read(window, cx)?;
    close(window, cx);
    if v.appearance.as_deref() != Some(light.as_str()) {
        return Err(format!(
            "kimbo-light: appearance {:?}, expected {light}",
            v.appearance
        ));
    }
    check_installed(&v, "after switching to the light theme")
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "vibrancy_view_installed_behind_content" => {
            vibrancy_view_installed_behind_content(cx).await
        }
        "vibrancy_survives_refocus" => vibrancy_survives_refocus(cx).await,
        "opacity_zero_shows_desktop_through_bar" => {
            opacity_zero_shows_desktop_through_bar(cx).await
        }
        "window_appearance_follows_theme_type" => window_appearance_follows_theme_type(cx).await,
        other => Err(format!("unknown test {other}")),
    }
}

fn main() -> ExitCode {
    let selected = support::runner::Selection::from_args().select(&TESTS);
    if selected.is_empty() {
        return ExitCode::SUCCESS;
    }

    std::thread::spawn(|| {
        std::thread::sleep(TIMEOUT);
        eprintln!("vibrancy tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "vibrancy");
        cx.activate(true);
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut failed = false;
            for name in selected {
                match run(name, cx).await {
                    Ok(()) => println!("test {name} ... ok"),
                    Err(message) => {
                        println!("test {name} ... FAILED\n  {message}");
                        failed = true;
                    }
                }
            }
            support::exit(if failed { 101 } else { 0 });
        })
        .detach();
    });
    unreachable!("gpui Application::run returned");
}
