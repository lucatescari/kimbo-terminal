//! The blur probe (spike 1c, ruling 5): can a native view blur gpui's own
//! content behind a dialog? gpui 0.3.0 has no backdrop blur, so this tries
//! an AppKit `NSVisualEffectView` that blends within the window, ordered
//! above gpui's Metal view, with a clear hole where the dialog would be.
//!
//! Only `KIMBO_NEXT_BLUR_PROBE=1` at start attaches it (see `window.rs`);
//! no menu or key reaches it. Clicks pass through: the view's `hitTest:`
//! answers nil, so AppKit asks the view under it (gpui's). Keys never
//! depended on it: they go to the first responder, gpui's view.
//!
//! The view tree: the window's content view holds the behind-window
//! vibrancy view (bottom), gpui's view, then this probe (top). The probe's
//! `maskImage` is opaque everywhere but the hole; a tint view inside it,
//! a layer-hosting `CAShapeLayer` filled even-odd, lays the `scrim` colour
//! over the blur outside the hole. Neither follows a later resize: it is a
//! probe, not the dialog layer.
//!
//! The radius: AppKit picks the material's blur. Kimbo's spec wants 6 px,
//! which only Core Animation's private filter on the view's backdrop layer
//! (`filters.gaussianBlur.inputRadius`) sets. [`set_blur_radius`] sets it
//! when such a layer and filter exist (AppKit builds the layer a display
//! pass after [`attach`]) and [`blur_radius`] reads it back; an Objective-C
//! exception from either is caught and logged.

use anyhow::{anyhow, Context as _};
use block2::RcBlock;
use gpui::{Bounds, Pixels, Rgba, Window};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{define_class, msg_send, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBezierPath, NSColor, NSImage, NSView, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindingRule,
    NSWindowOrderingMode,
};
use objc2_foundation::{NSNumber, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// The blur radius Kimbo's spec asks for behind dialogs, in points.
pub const RADIUS: f64 = 6.0;

/// The key path of the private blur radius on a backdrop layer.
const RADIUS_KEY_PATH: &str = "filters.gaussianBlur.inputRadius";

define_class!(
    /// The probe: an `NSVisualEffectView` that never takes a click.
    #[unsafe(super(NSVisualEffectView, NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "KimboScrimProbeView"]
    struct ProbeView;

    impl ProbeView {
        /// nil: not this view nor anything in it, so AppKit hit tests the
        /// next view down (gpui's).
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

/// A `CGColorRef` / `CGPathRef`, typed so objc2 checks the encoding.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct CgRef<const COLOR: bool>(*mut std::ffi::c_void);

// SAFETY: pointers to the opaque `CGColor` / `CGPath` structs, as Core
// Animation declares them.
unsafe impl objc2::encode::Encode for CgRef<true> {
    const ENCODING: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColor", &[]));
}
// SAFETY: as above.
unsafe impl objc2::encode::Encode for CgRef<false> {
    const ENCODING: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGPath", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> *mut std::ffi::c_void;
    fn CGColorRelease(color: *mut std::ffi::c_void);
    fn CGPathCreateMutable() -> *mut std::ffi::c_void;
    fn CGPathAddRect(path: *mut std::ffi::c_void, transform: *const std::ffi::c_void, rect: NSRect);
    fn CGPathRelease(path: *mut std::ffi::c_void);
}

/// gpui's view and the window's content view (its superview).
fn views(window: &Window) -> anyhow::Result<(Retained<NSView>, Retained<NSView>)> {
    // `Window` has its own `window_handle()` (gpui's handle), so name the trait.
    let handle =
        HasWindowHandle::window_handle(window).map_err(|e| anyhow!("no raw window handle: {e}"))?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err(anyhow!("raw window handle is not AppKit"));
    };
    // SAFETY: gpui's macOS window hands out its GPUIView, which lives as long
    // as the window; callers are on the main thread.
    let gpui: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    // SAFETY: AppKit view, main thread.
    let content =
        unsafe { gpui.superview() }.ok_or_else(|| anyhow!("gpui's view has no superview"))?;
    Ok((objc2::Message::retain(gpui), content))
}

/// `hole` (window logical coordinates, top left origin) in `view`'s own
/// coordinates, which are bottom left unless the view is flipped.
fn hole_in(view: &NSView, hole: Bounds<Pixels>) -> NSRect {
    let h = view.bounds().size.height;
    let (x, y) = (
        f64::from(f32::from(hole.origin.x)),
        f64::from(f32::from(hole.origin.y)),
    );
    let (w, hh) = (
        f64::from(f32::from(hole.size.width)),
        f64::from(f32::from(hole.size.height)),
    );
    let y = if view.isFlipped() { y } else { h - y - hh };
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, hh))
}

/// An image the size of `bounds`, opaque everywhere but `hole` (in the
/// image's own bottom left coordinates).
fn mask_image(bounds: NSRect, hole: NSRect) -> Retained<NSImage> {
    let draw = RcBlock::new(move |rect: NSRect| -> Bool {
        let path = NSBezierPath::bezierPathWithRect(rect);
        path.appendBezierPathWithRect(hole);
        path.setWindingRule(NSWindingRule::EvenOdd);
        NSColor::blackColor().set();
        path.fill();
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(bounds.size, false, &draw)
}

/// A layer-hosting view whose `CAShapeLayer` fills `bounds` minus `hole`
/// with `tint`.
fn tint_view(
    mtm: MainThreadMarker,
    bounds: NSRect,
    hole: NSRect,
    tint: Rgba,
) -> anyhow::Result<Retained<NSView>> {
    let view = NSView::initWithFrame(NSView::alloc(mtm), bounds);
    view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    let shape_class = AnyClass::get(c"CAShapeLayer").context("no CAShapeLayer class")?;
    // SAFETY: Core Animation and Core Graphics calls with their documented
    // signatures, main thread. The layer copies (retains) the path and the
    // colour, so both are released here.
    unsafe {
        let layer: Retained<AnyObject> = msg_send![shape_class, layer];
        let path = CGPathCreateMutable();
        CGPathAddRect(path, std::ptr::null(), bounds);
        CGPathAddRect(path, std::ptr::null(), hole);
        let _: () = msg_send![&*layer, setPath: CgRef::<false>(path)];
        CGPathRelease(path);
        let rule = NSString::from_str("even-odd");
        let _: () = msg_send![&*layer, setFillRule: &*rule];
        let color = CGColorCreateSRGB(
            f64::from(tint.r),
            f64::from(tint.g),
            f64::from(tint.b),
            f64::from(tint.a),
        );
        let _: () = msg_send![&*layer, setFillColor: CgRef::<true>(color)];
        CGColorRelease(color);
        // setLayer before setWantsLayer: a layer-hosting view.
        let _: () = msg_send![&*view, setLayer: &*layer];
        view.setWantsLayer(true);
    }
    Ok(view)
}

/// The probe views in `content`'s subviews.
fn probes(content: &NSView) -> Vec<Retained<NSView>> {
    content
        .subviews()
        .to_vec()
        .into_iter()
        .filter(|v| v.isKindOfClass(ProbeView::class()))
        .collect()
}

/// Every layer under `layer` (included) whose class name has `Backdrop`.
fn backdrop_layers(layer: &AnyObject) -> Vec<Retained<AnyObject>> {
    let mut found = Vec::new();
    let mut stack = vec![objc2::Message::retain(layer)];
    while let Some(layer) = stack.pop() {
        if layer.class().name().to_string_lossy().contains("Backdrop") {
            found.push(layer.clone());
        }
        // SAFETY: `sublayers` is a CALayer property returning nil or an
        // NSArray of CALayers; main thread.
        let subs: Option<Retained<objc2_foundation::NSArray<AnyObject>>> =
            unsafe { msg_send![&*layer, sublayers] };
        stack.extend(subs.map(|s| s.to_vec()).unwrap_or_default());
    }
    found
}

/// Whether `layer`'s `filters` hold one named `gaussianBlur`, so the key
/// path names a filter that exists.
fn has_gaussian_blur(layer: &AnyObject) -> bool {
    // SAFETY: CALayer's `filters` is nil or an NSArray; each CAFilter's
    // `name` is read only when it responds to `name`, and converted only
    // when it is an NSString. Main thread.
    unsafe {
        let filters: Option<Retained<objc2_foundation::NSArray<AnyObject>>> =
            msg_send![layer, filters];
        filters.is_some_and(|filters| {
            filters.to_vec().iter().any(|f| {
                let responds: Bool = msg_send![&**f, respondsToSelector: objc2::sel!(name)];
                if !responds.as_bool() {
                    return false;
                }
                let name: Option<Retained<AnyObject>> = msg_send![&**f, name];
                name.and_then(|n| n.downcast::<NSString>().ok())
                    .is_some_and(|n| n.to_string() == "gaussianBlur")
            })
        })
    }
}

fn probe_layer(window: &Window) -> Option<Retained<AnyObject>> {
    let (_, content) = views(window).ok()?;
    let probe = probes(&content).into_iter().next()?;
    // SAFETY: NSView's `layer`, main thread.
    unsafe { msg_send![&*probe, layer] }
}

/// Runs a KVC call on the private key path, catching an Objective-C
/// exception (logged, then `None`) so AppKit changing its layers cannot
/// abort the app.
fn kvc<R>(what: &str, call: impl FnOnce() -> R + std::panic::UnwindSafe) -> Option<R> {
    match objc2::exception::catch(call) {
        Ok(value) => Some(value),
        Err(exception) => {
            log::warn!("blur probe: {what} {RADIUS_KEY_PATH} raised {exception:?}");
            None
        }
    }
}

/// Sets the private blur radius on the probe's backdrop layers that have a
/// `gaussianBlur` filter. Returns how many took it.
pub fn set_blur_radius(window: &Window, radius: f64) -> usize {
    let Some(layer) = probe_layer(window) else {
        return 0;
    };
    let key = NSString::from_str(RADIUS_KEY_PATH);
    let value = NSNumber::new_f64(radius);
    let mut set = 0;
    for backdrop in backdrop_layers(&layer) {
        if !has_gaussian_blur(&backdrop) {
            continue;
        }
        let call = std::panic::AssertUnwindSafe(|| {
            // SAFETY: CALayer KVC on a filter the layer holds (checked
            // above), inside an exception catch; main thread.
            let _: () = unsafe { msg_send![&*backdrop, setValue: &*value, forKeyPath: &*key] };
        });
        if kvc("setting", call).is_some() {
            set += 1;
        }
    }
    set
}

/// The private blur radius on the probe's first backdrop layer with a
/// `gaussianBlur` filter; `None` when there is no probe, no such layer, no
/// such filter, or the read raised.
pub fn blur_radius(window: &Window) -> Option<f64> {
    let layer = probe_layer(window)?;
    let key = NSString::from_str(RADIUS_KEY_PATH);
    let backdrop = backdrop_layers(&layer)
        .into_iter()
        .find(|l| has_gaussian_blur(l))?;
    let call = std::panic::AssertUnwindSafe(|| {
        // SAFETY: as in `set_blur_radius`.
        let value: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*backdrop, valueForKeyPath: &*key] };
        value
    });
    kvc("reading", call)
        .flatten()
        .and_then(|v| v.downcast::<NSNumber>().ok())
        .map(|v| v.as_f64())
}

/// Adds the probe above gpui's view, filling the content view: blur within
/// the window (material HUDWindow, kept active), clear in `hole` (window
/// logical coordinates), `tint` (the theme's `scrim`) outside it. Replaces
/// a probe a previous call added. Must run on the main thread.
pub fn attach(window: &Window, hole: Bounds<Pixels>, tint: Rgba) -> anyhow::Result<()> {
    let mtm = MainThreadMarker::new().ok_or_else(|| anyhow!("the probe needs the main thread"))?;
    let (gpui, content) = views(window)?;
    detach(window);
    let bounds = content.bounds();
    let hole = hole_in(&content, hole);

    let probe = mtm.alloc::<ProbeView>().set_ivars(());
    // SAFETY: NSVisualEffectView's designated initializer.
    let probe: Retained<ProbeView> = unsafe { msg_send![super(probe), initWithFrame: bounds] };
    let effect: &NSVisualEffectView = &probe;
    effect.setMaterial(NSVisualEffectMaterial::HUDWindow);
    effect.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
    effect.setState(NSVisualEffectState::Active);
    effect.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    effect.setMaskImage(Some(&mask_image(bounds, hole)));
    let tint = tint_view(
        mtm,
        NSRect::new(NSPoint::new(0.0, 0.0), bounds.size),
        hole,
        tint,
    )?;
    effect.addSubview(&tint);
    content.addSubview_positioned_relativeTo(effect, NSWindowOrderingMode::Above, Some(&gpui));

    effect.displayIfNeeded();
    let set = set_blur_radius(window, RADIUS);
    log::info!("blur probe attached; private radius set on {set} backdrop layer(s)");
    Ok(())
}

/// Removes every probe [`attach`] added. Leaves the vibrancy view and
/// gpui's view alone.
pub fn detach(window: &Window) {
    if let Ok((_, content)) = views(window) {
        for probe in probes(&content) {
            probe.removeFromSuperview();
        }
    }
}
