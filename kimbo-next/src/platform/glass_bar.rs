//! The glass tab bar's Liquid Glass: one `NSGlassEffectView` per window,
//! across the top of the window as high as the title bar and tab row.
//!
//! Layering in the window's content view (the host, gpui's view's
//! superview), bottom to top: the vibrancy effect view
//! (`macos::apply_vibrancy`, always the bottom subview), the glass view,
//! gpui's Metal view. The bars draw no tint of their own over it
//! (`chrome::colors::bar_background`), so the glass shows through them.
//!
//! The class only exists on macOS 26 and later. It is looked up at run
//! time ([`available`]) before objc2 touches it, so older systems never
//! reach it and fall back to the tinted bars.

use anyhow::anyhow;
use gpui::{Rgba, Window};
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2::{ClassType, MainThreadMarker, Message};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSGlassEffectView, NSGlassEffectViewStyle, NSView,
    NSWindowOrderingMode,
};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Whether this Mac has `NSGlassEffectView` (macOS 26 and later).
pub fn available() -> bool {
    AnyClass::get(c"NSGlassEffectView").is_some()
}

/// Where the glass view goes in a host of `host_width` x `host_height`
/// points: across the top, `bar_height` high. `flipped`: the host's y
/// grows downwards (`-[NSView isFlipped]`), so the top is y 0; otherwise
/// the top is at `host_height`. Returns (x, y, width, height).
pub fn frame(host_width: f64, host_height: f64, bar_height: f64, flipped: bool) -> [f64; 4] {
    let height = bar_height.clamp(0.0, host_height.max(0.0));
    let y = if flipped { 0.0 } else { host_height - height };
    [0.0, y, host_width.max(0.0), height]
}

/// The autoresizing that keeps the glass view across the top as the
/// window resizes: as wide as the host, its height fixed, the margin
/// below it (the bottom margin unflipped, the top one's opposite when
/// flipped) flexible.
pub fn pin_to_top(flipped: bool) -> NSAutoresizingMaskOptions {
    let below = if flipped {
        NSAutoresizingMaskOptions::ViewMaxYMargin
    } else {
        NSAutoresizingMaskOptions::ViewMinYMargin
    };
    NSAutoresizingMaskOptions::ViewWidthSizable | below
}

/// gpui's view and its superview, the host.
fn views(window: &Window) -> anyhow::Result<(Retained<NSView>, Retained<NSView>)> {
    let handle =
        HasWindowHandle::window_handle(window).map_err(|e| anyhow!("no raw window handle: {e}"))?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err(anyhow!("raw window handle is not AppKit"));
    };
    // SAFETY: gpui's macOS window hands out its GPUIView, which lives as
    // long as the window; the caller is on the main thread.
    let gpui_view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    // SAFETY: AppKit view, main thread.
    let host =
        unsafe { gpui_view.superview() }.ok_or_else(|| anyhow!("gpui's view has no superview"))?;
    Ok((gpui_view.retain(), host))
}

/// The glass views in `host` (one, unless something went wrong).
fn glass_views(host: &NSView) -> Vec<Retained<NSView>> {
    host.subviews()
        .iter()
        .filter(|v| v.isKindOfClass(NSGlassEffectView::class()))
        .collect()
}

/// Puts the window's glass view in place: with `bar` (the bars' height
/// in points and the view's tint) one glass view across the top, made
/// the first time and updated after; with `None` no glass view. Never
/// stacks a second. Returns whether a glass view is in place. Does
/// nothing (false) where [`available`] is false. Must run on the main
/// thread.
pub fn sync(window: &Window, bar: Option<(f64, Rgba)>) -> anyhow::Result<bool> {
    if !available() {
        return Ok(false);
    }
    let mtm = MainThreadMarker::new().ok_or_else(|| anyhow!("glass needs the main thread"))?;
    let (gpui_view, host) = views(window)?;
    let mut existing = glass_views(&host).into_iter();
    let Some((height, tint)) = bar else {
        for view in existing {
            view.removeFromSuperview();
        }
        return Ok(false);
    };
    let kept = existing.next();
    for extra in existing {
        extra.removeFromSuperview();
    }
    let flipped = host.isFlipped();
    let bounds = host.bounds();
    let [x, y, w, h] = frame(bounds.size.width, bounds.size.height, height, flipped);
    let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
    let glass: Retained<NSGlassEffectView> = match kept {
        Some(view) => view
            .downcast::<NSGlassEffectView>()
            .map_err(|_| anyhow!("a glass view that is not NSGlassEffectView"))?,
        None => {
            let view = NSGlassEffectView::initWithFrame(mtm.alloc(), rect);
            view.setStyle(NSGlassEffectViewStyle::Regular);
            // Square at the bar's bottom edge; the window rounds its own
            // top corners.
            view.setCornerRadius(0.0);
            // Just below gpui's view, so above the vibrancy view (always
            // the bottom subview).
            host.addSubview_positioned_relativeTo(
                &view,
                NSWindowOrderingMode::Below,
                Some(&gpui_view),
            );
            view
        }
    };
    glass.setFrame(rect);
    glass.setAutoresizingMask(pin_to_top(flipped));
    let colour = NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(tint.r),
        f64::from(tint.g),
        f64::from(tint.b),
        f64::from(tint.a),
    );
    glass.setTintColor(Some(&colour));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_is_across_the_top() {
        // AppKit's usual content view: y grows upwards, the top is at the
        // host's height.
        assert_eq!(
            frame(1280.0, 800.0, 90.0, false),
            [0.0, 710.0, 1280.0, 90.0]
        );
        // A flipped host: the top is y 0.
        assert_eq!(frame(1280.0, 800.0, 90.0, true), [0.0, 0.0, 1280.0, 90.0]);
        // A window shorter than the bars: the glass fills it, never
        // pokes out above it.
        assert_eq!(frame(400.0, 60.0, 90.0, false), [0.0, 0.0, 400.0, 60.0]);
        assert_eq!(frame(0.0, 0.0, 90.0, false), [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn pinned_to_the_top_with_a_flexible_margin_below() {
        let up = pin_to_top(false);
        assert!(up.contains(NSAutoresizingMaskOptions::ViewWidthSizable));
        assert!(up.contains(NSAutoresizingMaskOptions::ViewMinYMargin));
        assert!(!up.contains(NSAutoresizingMaskOptions::ViewMaxYMargin));
        assert!(!up.contains(NSAutoresizingMaskOptions::ViewHeightSizable));
        let down = pin_to_top(true);
        assert!(down.contains(NSAutoresizingMaskOptions::ViewWidthSizable));
        assert!(down.contains(NSAutoresizingMaskOptions::ViewMaxYMargin));
        assert!(!down.contains(NSAutoresizingMaskOptions::ViewMinYMargin));
    }
}
