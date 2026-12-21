//! What lies behind a window: the vibrancy material and the blur probe.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{px, size, Bounds, WeakEntity, Window};

use crate::look::{Look, TokenKey};
use crate::KimboWindow;

/// Applies behind-window vibrancy. AppKit can leave the material stuck
/// after a Cmd-Tab, so this runs on open and on every activation;
/// `apply_vibrancy` replaces the previous effect view instead of stacking
/// another. gpui's test window has
/// no AppKit handle, so the error is only logged.
pub(super) fn refresh_vibrancy(window: &Window, dark: bool) {
    #[cfg(target_os = "macos")]
    if let Err(error) =
        crate::platform::apply_vibrancy(window, crate::platform::Material::default(), dark)
    {
        log::debug!("vibrancy not applied: {error:#}");
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, dark);
}

/// `KIMBO_BLUR_PROBE=1` at start: a diagnostic that lays a blurred,
/// tinted panel (`platform::scrim_probe`) over every window this process
/// opens.
pub(super) fn blur_probe_requested() -> bool {
    std::env::var_os("KIMBO_BLUR_PROBE").is_some_and(|v| v == "1")
}

/// Attaches the blur probe with a 400 x 240 hole in the centre, tinted with
/// the theme's `scrim`, and sets its blur radius once AppKit has built the
/// backdrop layer (a display pass later).
pub(super) fn attach_blur_probe(look: &Look, window: &mut Window, cx: &mut Context<KimboWindow>) {
    #[cfg(target_os = "macos")]
    {
        use crate::platform::scrim_probe;
        let viewport = window.viewport_size();
        let hole = size(px(400.0), px(240.0));
        let origin = gpui::point(
            (viewport.width - hole.width) / 2.0,
            (viewport.height - hole.height) / 2.0,
        );
        let tint = look.rgba(TokenKey::Scrim);
        if let Err(error) = scrim_probe::attach(window, Bounds::new(origin, hole), tint) {
            log::warn!("blur probe not attached: {error:#}");
            return;
        }
        cx.spawn_in(
            window,
            async move |_: WeakEntity<KimboWindow>, cx: &mut gpui::AsyncWindowContext| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                cx.update(|window, _| {
                    let set = scrim_probe::set_blur_radius(window, scrim_probe::RADIUS);
                    log::info!("blur probe radius set on {set} backdrop layer(s)");
                })
                .ok();
            },
        )
        .detach();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (look, window, cx);
}
