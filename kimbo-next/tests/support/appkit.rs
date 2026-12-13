//! Checks against a real `NSWindow` opened by a real gpui `Application`.
//! Must run on the main thread inside that app (foreground tasks do).

use std::time::Duration;

use gpui::{point, px, AsyncApp, Rgba, Window, WindowHandle};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, Message};
use objc2_app_kit::{
    NSAppearanceCustomization, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowButton,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use kimbo_next::chrome::{TrafficLight, LIGHT_DIAMETER, TITLE_BAR_HEIGHT};
use kimbo_next::KimboWindow;

use super::{matches, over, to_u8};

/// gpui's own view (`GPUIView`): the NSView the raw window handle names.
/// Its backing layer is gpui's `CAMetalLayer`.
pub fn gpui_view(window: &Window) -> Result<Retained<NSView>, String> {
    // `Window` has its own `window_handle()` (gpui's handle), so name the trait.
    let handle =
        HasWindowHandle::window_handle(window).map_err(|e| format!("no raw window handle: {e}"))?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err("raw window handle is not AppKit".into());
    };
    // SAFETY: gpui's macOS window hands out its NSView, which lives as long
    // as the window, and this runs on the main thread.
    let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    Ok(view.retain())
}

pub fn ns_window(window: &Window) -> Result<Retained<NSWindow>, String> {
    gpui_view(window)?
        .window()
        .ok_or_else(|| "gpui's view has no NSWindow".into())
}

/// Every `NSVisualEffectView` in the subtree under `root`, `root` included.
pub fn effect_views(root: &NSView) -> Vec<Retained<NSVisualEffectView>> {
    let mut found = Vec::new();
    let mut stack = vec![root.retain()];
    while let Some(view) = stack.pop() {
        stack.extend(view.subviews().to_vec());
        if let Ok(effect) = view.downcast::<NSVisualEffectView>() {
            found.push(effect);
        }
    }
    found
}

/// What the real window's view hierarchy looks like, read from AppKit.
#[derive(Debug)]
pub struct Vibrancy {
    /// `NSVisualEffectView`s anywhere under the window's content view.
    pub effect_views: usize,
    /// The first effect view, retained. Holding it keeps the object alive,
    /// so its address cannot be reused by a later view while this value
    /// exists; compare with [`Vibrancy::same_effect_view`], never by a
    /// stored address.
    pub effect_view: Retained<NSVisualEffectView>,
    pub material: NSVisualEffectMaterial,
    pub blending: NSVisualEffectBlendingMode,
    pub state: NSVisualEffectState,
    /// The effect view fills the content view.
    pub fills_content: bool,
    /// Indices in the content view's `subviews` (back to front) of the effect
    /// view and of gpui's view, when both are direct subviews.
    pub effect_index: Option<usize>,
    pub gpui_index: Option<usize>,
    /// The same order one level down: indices of the effect view's layer and
    /// gpui's Metal layer in the content view layer's `sublayers`.
    pub effect_layer_index: Option<usize>,
    pub metal_layer_index: Option<usize>,
    /// gpui's view is backed by a `CAMetalLayer`.
    pub gpui_layer_is_metal: bool,
    pub metal_layer_opaque: bool,
    pub window_opaque: bool,
    /// `NSWindow.appearance.name`, `None` when the window follows the system.
    pub appearance: Option<String>,
}

fn position<T: objc2::Message, U: objc2::Message>(
    items: &[Retained<T>],
    item: &U,
) -> Option<usize> {
    let target = item as *const U as *const AnyObject;
    items
        .iter()
        .position(|i| Retained::as_ptr(i) as *const AnyObject == target)
}

impl Vibrancy {
    /// Whether both reads saw the same effect view object. Both values hold
    /// their view retained, so equal pointers mean the same live object.
    pub fn same_effect_view(&self, other: &Vibrancy) -> bool {
        Retained::as_ptr(&self.effect_view) == Retained::as_ptr(&other.effect_view)
    }

    /// Whether this read's effect view is still in a view hierarchy.
    pub fn effect_view_attached(&self) -> bool {
        // SAFETY: AppKit view, main thread.
        unsafe { self.effect_view.superview() }.is_some()
    }
}

/// Reads the vibrancy state of the real window. Fails when there is not
/// exactly one effect view (so the caller sees the count).
pub fn vibrancy(window: &Window) -> Result<Vibrancy, String> {
    let gpui = gpui_view(window)?;
    let ns_window = ns_window(window)?;
    let content = ns_window
        .contentView()
        .ok_or("NSWindow has no content view")?;
    let effects = effect_views(&content);
    let Some(effect) = effects.first() else {
        return Err(format!(
            "no NSVisualEffectView under the window's content view (found {})",
            effects.len()
        ));
    };
    let subviews = content.subviews().to_vec();

    // SAFETY: AppKit and Core Animation objects, main thread. `layer` and
    // `sublayers` return nil or retained-by-caller-autoreleased objects.
    let (gpui_layer_is_metal, metal_layer_opaque, effect_layer_index, metal_layer_index) = unsafe {
        let metal_class = AnyClass::get(c"CAMetalLayer").ok_or("no CAMetalLayer class")?;
        let gpui_layer: Option<Retained<AnyObject>> = msg_send![&*gpui, layer];
        let gpui_layer = gpui_layer.ok_or("gpui's view has no layer")?;
        let is_metal: bool = msg_send![&*gpui_layer, isKindOfClass: metal_class];
        let opaque: bool = msg_send![&*gpui_layer, isOpaque];
        let effect_layer: Option<Retained<AnyObject>> = msg_send![&**effect, layer];
        let content_layer: Option<Retained<AnyObject>> = msg_send![&*content, layer];
        let (effect_layer_index, metal_layer_index) = match (content_layer, effect_layer) {
            (Some(content_layer), Some(effect_layer)) => {
                let sublayers: Option<Retained<objc2_foundation::NSArray<AnyObject>>> =
                    msg_send![&*content_layer, sublayers];
                let sublayers = sublayers.map(|s| s.to_vec()).unwrap_or_default();
                (
                    position(&sublayers, &*effect_layer),
                    position(&sublayers, &*gpui_layer),
                )
            }
            _ => (None, None),
        };
        (is_metal, opaque, effect_layer_index, metal_layer_index)
    };

    Ok(Vibrancy {
        effect_views: effects.len(),
        effect_view: effect.clone(),
        material: effect.material(),
        blending: effect.blendingMode(),
        state: effect.state(),
        fills_content: effect.frame() == content.bounds(),
        effect_index: position(&subviews, &**effect),
        gpui_index: position(&subviews, &*gpui),
        effect_layer_index,
        metal_layer_index,
        gpui_layer_is_metal,
        metal_layer_opaque,
        window_opaque: ns_window.isOpaque(),
        appearance: ns_window.appearance().map(|a| a.name().to_string()),
    })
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
