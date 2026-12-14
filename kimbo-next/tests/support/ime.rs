//! What an input method and the keyboard do to a real window, in-process.
//!
//! An input method talks to the focused view through `NSTextInputClient`
//! (`setMarkedText:selectedRange:replacementRange:`, `insertText:...`,
//! `unmarkText`, `firstRectForCharacterRange:actualRange:`); these helpers
//! call the same methods on gpui's own view. Keys are `NSEvent`s handed to
//! `-[NSApplication sendEvent:]`, the route AppKit's event loop takes, so
//! they pass through the window's `NSTextInputContext` as typed keys do.
//! Nothing is posted to the OS: no `CGEventPost`, no System Events, no
//! input source switching.
//!
//! Every call must run on the main thread and outside any gpui
//! `update` closure: the view calls back into the app, which must not be
//! borrowed then.

use gpui::{Bounds, Pixels};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_app_kit::{NSView, NSWindow};
use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize, NSString};

/// `NSNotFound`: "no replacement range".
const NOT_FOUND: usize = isize::MAX as usize;

/// `NSEventTypeKeyDown`.
const KEY_DOWN: usize = 10;
/// `NSEventModifierFlagCommand`.
pub const COMMAND: usize = 1 << 20;

/// macOS virtual key codes (`kVK_*`), the same on every layout.
pub const KEY_RETURN: u16 = 36;
pub const KEY_ESCAPE: u16 = 53;
pub const KEY_UP: u16 = 126;
/// `kVK_ANSI_T`: the T key's position on an ANSI keyboard.
pub const KEY_T: u16 = 17;

/// What an input method sends while composing: `text` is shown at the
/// cursor, not typed yet; `selected` is the caret within it (UTF-16).
pub fn set_marked_text(view: &NSView, text: &str, selected: std::ops::Range<usize>) {
    let text = NSString::from_str(text);
    let selected = NSRange::new(selected.start, selected.end - selected.start);
    let replacement = NSRange::new(NOT_FOUND, 0);
    // SAFETY: gpui's view implements NSTextInputClient; main thread.
    unsafe {
        let _: () = msg_send![
            view,
            setMarkedText: &*text,
            selectedRange: selected,
            replacementRange: replacement
        ];
    }
}

/// What an input method sends to commit `text`.
pub fn insert_text(view: &NSView, text: &str) {
    let text = NSString::from_str(text);
    let replacement = NSRange::new(NOT_FOUND, 0);
    // SAFETY: as above.
    unsafe {
        let _: () = msg_send![view, insertText: &*text, replacementRange: replacement];
    }
}

/// What an input method sends to drop its composition.
pub fn unmark_text(view: &NSView) {
    // SAFETY: as above.
    unsafe {
        let _: () = msg_send![view, unmarkText];
    }
}

/// Whether the view reports marked text (what AppKit asks it).
pub fn has_marked_text(view: &NSView) -> bool {
    // SAFETY: as above.
    let has: Bool = unsafe { msg_send![view, hasMarkedText] };
    has.as_bool()
}

/// Where the input method opens its candidate window for `range`, in
/// screen coordinates (origin bottom left).
pub fn first_rect(view: &NSView, range: std::ops::Range<usize>) -> NSRect {
    let range = NSRange::new(range.start, range.end - range.start);
    let mut actual = NSRange::new(0, 0);
    // SAFETY: as above; `actual` outlives the call.
    unsafe {
        msg_send![
            view,
            firstRectForCharacterRange: range,
            actualRange: &mut actual as *mut NSRange
        ]
    }
}

/// `bounds` (gpui window coordinates: logical pixels, origin top left of
/// the view) in screen coordinates, converted by AppKit itself: view to
/// window (`convertRect:toView:nil`), window to screen.
pub fn window_rect_to_screen(view: &NSView, bounds: Bounds<Pixels>) -> NSRect {
    let height = view.bounds().size.height;
    let (x, y) = (
        f64::from(f32::from(bounds.origin.x)),
        f64::from(f32::from(bounds.origin.y)),
    );
    let (w, h) = (
        f64::from(f32::from(bounds.size.width)),
        f64::from(f32::from(bounds.size.height)),
    );
    // gpui's view is not flipped: its origin is bottom left.
    let in_view = NSRect::new(NSPoint::new(x, height - y - h), NSSize::new(w, h));
    let window: Retained<NSWindow> = view.window().expect("gpui's view is in a window");
    let in_window = view.convertRect_toView(in_view, None);
    window.convertRectToScreen(in_window)
}

/// Presses a key: a key down `NSEvent` for `window`, handed to
/// `-[NSApplication sendEvent:]` in this process. `chars` is what the key
/// types (`"\r"` for Return), `modifiers` the `NSEventModifierFlags`.
pub fn press_key(window: &NSWindow, key_code: u16, chars: &str, modifiers: usize) {
    let chars = NSString::from_str(chars);
    // SAFETY: AppKit class methods with their documented signatures; main
    // thread. The event is autoreleased and used at once.
    unsafe {
        let event_class = AnyClass::get(c"NSEvent").expect("NSEvent class");
        let app_class = AnyClass::get(c"NSApplication").expect("NSApplication class");
        let number: isize = window.windowNumber();
        let event: Option<Retained<AnyObject>> = msg_send![
            event_class,
            keyEventWithType: KEY_DOWN,
            location: NSPoint::new(0.0, 0.0),
            modifierFlags: modifiers,
            timestamp: 0.0f64,
            windowNumber: number,
            context: std::ptr::null_mut::<AnyObject>(),
            characters: &*chars,
            charactersIgnoringModifiers: &*chars,
            isARepeat: Bool::NO,
            keyCode: key_code
        ];
        let event = event.expect("NSEvent keyEventWithType returned nil");
        let app: Retained<AnyObject> = msg_send![app_class, sharedApplication];
        let _: () = msg_send![&*app, sendEvent: &*event];
    }
}
