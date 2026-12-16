//! Behind-window vibrancy on macOS: an `NSVisualEffectView` behind gpui's
//! Metal view, plus `NSWindow.appearance` from the theme type.
//!
//! Parity with the Tauri app (`src-tauri/src/commands/window.rs`): material
//! Tooltip, state Active, corner radius 14, re-applied on every activation.
//!
//! Where the view goes: gpui's raw window handle names its own `GPUIView`,
//! whose backing layer is the `CAMetalLayer`. A subview of that view would
//! get a sublayer drawn above the Metal content, so the effect view is added
//! to the view's superview (the NSWindow's content view) at the bottom of
//! its subviews, behind gpui's view. gpui itself puts its `Blurred` view in
//! the same place.

use std::ptr::NonNull;

use anyhow::{anyhow, Context as _};
use gpui::Window;
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSView,
};
use raw_window_handle::{AppKitWindowHandle, HasWindowHandle, RawWindowHandle, WindowHandle};
use window_vibrancy::{NSVisualEffectMaterial, NSVisualEffectState};

/// Corner radius of the effect view, as in the Tauri app.
const CORNER_RADIUS: f64 = 14.0;

/// The `NSVisualEffectView` material behind the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Material {
    /// What Kimbo uses (parity with the Tauri app).
    #[default]
    Tooltip,
    HudWindow,
    Sidebar,
    UnderWindowBackground,
}

impl From<Material> for NSVisualEffectMaterial {
    fn from(material: Material) -> Self {
        match material {
            Material::Tooltip => NSVisualEffectMaterial::Tooltip,
            Material::HudWindow => NSVisualEffectMaterial::HudWindow,
            Material::Sidebar => NSVisualEffectMaterial::Sidebar,
            Material::UnderWindowBackground => NSVisualEffectMaterial::UnderWindowBackground,
        }
    }
}

/// Installs the effect view behind gpui's content and sets the window's
/// appearance (dark or light). Idempotent: any effect view a previous call
/// installed is removed first, so calling it on every activation never
/// stacks views. Must run on the main thread.
///
/// Errors when the window has no AppKit handle (gpui's test platform
/// returns `NotSupported`) or AppKit refuses.
pub fn apply_vibrancy(window: &Window, material: Material, dark: bool) -> anyhow::Result<()> {
    if MainThreadMarker::new().is_none() {
        return Err(anyhow!("vibrancy needs the main thread"));
    }
    // `Window` has its own `window_handle()` (gpui's handle), so name the trait.
    let handle =
        HasWindowHandle::window_handle(window).map_err(|e| anyhow!("no raw window handle: {e}"))?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err(anyhow!("raw window handle is not AppKit"));
    };
    // SAFETY: gpui's macOS window hands out its GPUIView, which lives as long
    // as the window; we are on the main thread.
    let gpui_view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    let ns_window = gpui_view
        .window()
        .ok_or_else(|| anyhow!("gpui's view is not in a window"))?;
    // SAFETY: AppKit view, main thread.
    let host: Retained<NSView> =
        unsafe { gpui_view.superview() }.ok_or_else(|| anyhow!("gpui's view has no superview"))?;

    // SAFETY: AppKit's appearance name constants are immutable statics.
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    let appearance = NSAppearance::appearanceNamed(name);
    ns_window.setAppearance(appearance.as_deref());

    // window-vibrancy works on the view a raw handle names; point it at the
    // host (content) view rather than gpui's view.
    // SAFETY: `host` is a live NSView retained for the rest of this function.
    let host_handle = unsafe {
        WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(
            NonNull::from(&*host).cast(),
        )))
    };
    while window_vibrancy::clear_vibrancy(host_handle).context("removing the old effect view")? {}
    window_vibrancy::apply_vibrancy(
        host_handle,
        material.into(),
        Some(NSVisualEffectState::Active),
        Some(CORNER_RADIUS),
    )
    .context("installing the effect view")
}

/// `-[NSApplication orderFrontStandardAboutPanel:]`, on the main thread
/// only.
pub(super) fn show_about_panel() {
    let Some(mtm) = MainThreadMarker::new() else {
        log::debug!("About panel: not on the main thread");
        return;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    app.orderFrontStandardAboutPanel(None);
}

/// `-[NSApplication isActive]`, on the main thread only.
pub(super) fn app_is_active() -> bool {
    MainThreadMarker::new()
        .is_some_and(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).isActive())
}

thread_local! {
    /// The sound playing: `NSSound` stops when its last reference goes,
    /// so the latest one is kept until the next replaces it.
    static PLAYING: std::cell::RefCell<Option<Retained<objc2_app_kit::NSSound>>> =
        const { std::cell::RefCell::new(None) };
}

/// Plays `wav` with `NSSound initWithData:` then `play` (asynchronous).
/// Nothing off the main thread or for data AppKit cannot read.
pub(super) fn play_wav(wav: Vec<u8>) {
    use objc2::AllocAnyThread as _;
    if MainThreadMarker::new().is_none() {
        return;
    }
    let data = objc2_foundation::NSData::from_vec(wav);
    let Some(sound) = objc2_app_kit::NSSound::initWithData(objc2_app_kit::NSSound::alloc(), &data)
    else {
        log::debug!("bell: AppKit could not read the beep");
        return;
    };
    sound.play();
    PLAYING.with(|p| *p.borrow_mut() = Some(sound));
}

/// The user's alert sound (`NSBeep`, AppKit's own function; declared here
/// so objc2-app-kit needs no further feature). Main thread only.
pub(super) fn alert_sound() {
    extern "C" {
        fn NSBeep();
    }
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: NSBeep takes no arguments and is called on the main thread.
    unsafe { NSBeep() };
}

/// Whether AppKit is dispatching a key down that repeats because the key
/// is held (`NSApp.currentEvent.isARepeat`). gpui hands such a repeat to
/// the keymap as a fresh press. False off the main thread.
pub(super) fn key_is_held() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    app.currentEvent().is_some_and(|event| {
        event.r#type() == objc2_app_kit::NSEventType::KeyDown && event.isARepeat()
    })
}

/// `NSApp.applicationIconImage = [[NSImage alloc] initWithData:png]`, or
/// `nil` (the bundle's icon) for `None`. Main thread only.
pub(super) fn set_app_icon(png: Option<&'static [u8]>) {
    use objc2::AllocAnyThread as _;
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    let image = match png {
        None => None,
        Some(png) => {
            let data = objc2_foundation::NSData::with_bytes(png);
            match objc2_app_kit::NSImage::initWithData(objc2_app_kit::NSImage::alloc(), &data) {
                Some(image) => Some(image),
                None => {
                    log::warn!("app icon: AppKit could not read the picture");
                    return;
                }
            }
        }
    };
    // SAFETY: on the main thread (checked above); a nil image restores the
    // bundle's icon, as AppKit documents.
    unsafe { app.setApplicationIconImage(image.as_deref()) };
}
