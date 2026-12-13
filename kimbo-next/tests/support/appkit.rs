//! Checks against a real `NSWindow` opened by a real gpui `Application`.
//! Must run on the main thread inside that app (foreground tasks do).

use std::time::Duration;

use gpui::{point, px, AsyncApp, Rgba, Window, WindowHandle};
use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow, NSWindowButton};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use kimbo_next::chrome::{TrafficLight, LIGHT_DIAMETER, TITLE_BAR_HEIGHT};
use kimbo_next::KimboWindow;

use super::{matches, over, to_u8};

fn ns_window(window: &Window) -> Result<Retained<NSWindow>, String> {
    // `Window` has its own `window_handle()` (gpui's handle), so name the trait.
    let handle =
        HasWindowHandle::window_handle(window).map_err(|e| format!("no raw window handle: {e}"))?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err("raw window handle is not AppKit".into());
    };
    // SAFETY: gpui's macOS window hands out its content NSView, which lives
    // as long as the window, and this runs on the main thread.
    let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    view.window()
        .ok_or_else(|| "content view has no NSWindow".into())
}

/// AppKit's own close, minimize and zoom buttons must not be visible, and
/// the title bar container gpui hides (the close button's superview's
/// superview, `gpui_platform_macos` `titlebar_container`) must be hidden.
pub fn check_native_buttons_hidden(
    window: WindowHandle<KimboWindow>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    window
        .update(cx, |_, window, _| {
            let ns_window = ns_window(window)?;
            for (name, kind) in [
                ("close", NSWindowButton::CloseButton),
                ("minimize", NSWindowButton::MiniaturizeButton),
                ("zoom", NSWindowButton::ZoomButton),
            ] {
                let button = ns_window
                    .standardWindowButton(kind)
                    .ok_or_else(|| format!("NSWindow has no {name} button"))?;
                if !button.isHiddenOrHasHiddenAncestor() {
                    return Err(format!("AppKit's own {name} button is visible"));
                }
            }
            let close = ns_window
                .standardWindowButton(NSWindowButton::CloseButton)
                .ok_or("NSWindow has no close button")?;
            // SAFETY: AppKit views, main thread.
            let container = unsafe { close.superview().and_then(|v| v.superview()) }
                .ok_or("close button has no title bar container")?;
            if !container.isHidden() {
                return Err("AppKit's title bar container is not hidden".into());
            }
            Ok(())
        })
        .map_err(|e| format!("window closed: {e}"))?
}

/// Draws a fresh frame of the real window, reads it back from its Metal
/// renderer, and checks along the light row that each light starts at its
/// given left edge (logical px): bar colour 1 px left of it, light colour
/// 1 px inside it and at its centre, bar colour 1 px past its right edge.
/// Expectations come from the title bar's own state (focused or not), so
/// this checks position, not focus.
pub async fn check_lights_at(
    window: WindowHandle<KimboWindow>,
    cx: &mut AsyncApp,
    lefts: [(TrafficLight, f32); 3],
) -> Result<(), String> {
    window
        .update(cx, |_, window, _| window.refresh())
        .map_err(|e| format!("window closed: {e}"))?;
    // Let the display link draw the refreshed frame.
    cx.background_executor()
        .timer(Duration::from_millis(300))
        .await;
    window
        .update(cx, |root, window, cx| {
            let image = window
                .render_to_image()
                .map_err(|e| format!("Metal read-back of the real window failed: {e:#}"))?;
            let scale = window.scale_factor();
            let bar = root.title_bar().read(cx);
            // The real window clears to transparent black; the bar is opaque
            // at opacity 1.0, so it reads back as its own colour.
            let bar_colour = bar.background();
            let y = TITLE_BAR_HEIGHT / 2.0;
            for (light, left) in lefts {
                let light_colour = over(bar.light_fill(light), bar_colour);
                let probes: [(&str, f32, Rgba); 4] = [
                    ("1 px left of the light", left - 1.0, bar_colour),
                    ("1 px inside the light", left + 1.0, light_colour),
                    (
                        "the light centre",
                        left + LIGHT_DIAMETER / 2.0,
                        light_colour,
                    ),
                    (
                        "1 px right of the light",
                        left + LIGHT_DIAMETER + 1.0,
                        bar_colour,
                    ),
                ];
                for (what, x, expected) in probes {
                    let at = point(px(x), px(y));
                    let dx = (x * scale).floor() as u32;
                    let dy = (y * scale).floor() as u32;
                    if dx >= image.width() || dy >= image.height() {
                        return Err(format!("{at:?} is outside the capture"));
                    }
                    let actual = image.get_pixel(dx, dy).0;
                    if !matches(actual, expected) {
                        return Err(format!(
                            "{light:?} light not at x = {left}: at {what} (x {x}, scale {scale}) \
                             got rgba{actual:?}, expected rgba{:?}",
                            to_u8(expected)
                        ));
                    }
                }
            }
            Ok(())
        })
        .map_err(|e| format!("window closed: {e}"))?
}
