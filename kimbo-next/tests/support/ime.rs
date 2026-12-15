//! What an input method and the keyboard do to a real window, in-process.
//!
//! An input method talks to the focused view through `NSTextInputClient`
//! (`setMarkedText:selectedRange:replacementRange:`, `insertText:...`,
//! `unmarkText`, `firstRectForCharacterRange:actualRange:`); these helpers
//! call the same methods on gpui's own view. Keys are key down events
//! built by Core Graphics for the current keyboard layout (so they carry
//! the layout's characters and dead keys, as a real key press does),
//! wrapped as `NSEvent`s and handed to `-[NSApplication sendEvent:]`, the
//! route AppKit's event loop takes: they pass through the window's
//! `NSTextInputContext` as typed keys do. Nothing is posted to the OS: no
//! `CGEventPost`, no System Events, no input source switching.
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

/// `NSEventModifierFlagCommand`.
pub const COMMAND: usize = 1 << 20;

/// macOS virtual key codes (`kVK_*`), the same on every layout.
pub const KEY_RETURN: u16 = 36;
pub const KEY_ESCAPE: u16 = 53;
pub const KEY_UP: u16 = 126;
/// `kVK_ANSI_T`: the T key's position on an ANSI keyboard.
pub const KEY_T: u16 = 17;
/// `kVK_ANSI_E`, `kVK_ANSI_W`, `kVK_ANSI_C`.
pub const KEY_E: u16 = 14;
pub const KEY_W: u16 = 13;
pub const KEY_C: u16 = 8;
/// `NSEventModifierFlagControl`.
pub const CONTROL: usize = 1 << 18;
/// `NSEventModifierFlagShift`, `NSEventModifierFlagOption`.
pub const SHIFT: usize = 1 << 17;
pub const OPTION: usize = 1 << 19;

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

// The current keyboard layout, read with the Text Input Source and
// Unicode Utilities APIs (what AppKit's input context uses), so a dead key
// test does not depend on which layout this Mac has selected.
#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut std::ffi::c_void;
    fn TISGetInputSourceProperty(
        source: *mut std::ffi::c_void,
        key: *const std::ffi::c_void,
    ) -> *const std::ffi::c_void;
    static kTISPropertyUnicodeKeyLayoutData: *const std::ffi::c_void;
    static kTISPropertyInputSourceID: *const std::ffi::c_void;
    fn LMGetKbdType() -> u8;
    #[allow(clippy::too_many_arguments)]
    fn UCKeyTranslate(
        layout: *const std::ffi::c_void,
        key_code: u16,
        key_action: u16,
        modifier_key_state: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        max_length: usize,
        actual_length: *mut usize,
        chars: *mut u16,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataGetBytePtr(data: *const std::ffi::c_void) -> *const u8;
    fn CFRelease(object: *const std::ffi::c_void);
}

/// A dead key on the current layout and what it composes with E.
#[derive(Debug)]
pub struct DeadKey {
    /// The layout's input source id (`com.apple.keylayout.US`).
    pub layout: String,
    pub key_code: u16,
    /// `NSEventModifierFlags` held with it.
    pub modifiers: usize,
    /// What its key types ignoring modifiers (its `NSEvent`'s
    /// `charactersIgnoringModifiers`).
    pub ignoring_modifiers: String,
    /// The accent alone (the dead key, then Space).
    pub accent: String,
    /// What E alone types.
    pub base: String,
    /// The dead key, then E.
    pub composed: String,
}

/// `NSEventModifierFlags` as `UCKeyTranslate`'s modifier state
/// (Carbon `EventModifiers >> 8`).
fn uc_modifiers(flags: usize) -> u32 {
    let mut m = 0;
    if flags & SHIFT != 0 {
        m |= 2;
    }
    if flags & OPTION != 0 {
        m |= 8;
    }
    m
}

/// The current keyboard layout's key translation table.
struct Layout {
    source: *mut std::ffi::c_void,
    uchr: *const std::ffi::c_void,
    kbd: u32,
    id: String,
}

impl Layout {
    fn current() -> Option<Layout> {
        // SAFETY: Carbon calls with their documented signatures; `source`
        // is released in `drop`, the layout data lives as long as it.
        unsafe {
            let source = TISCopyCurrentKeyboardLayoutInputSource();
            if source.is_null() {
                return None;
            }
            let id = TISGetInputSourceProperty(source, kTISPropertyInputSourceID);
            let id = if id.is_null() {
                String::new()
            } else {
                (*(id as *const NSString)).to_string()
            };
            let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
            if data.is_null() {
                CFRelease(source);
                return None;
            }
            Some(Layout {
                source,
                uchr: CFDataGetBytePtr(data) as *const std::ffi::c_void,
                kbd: u32::from(LMGetKbdType()),
                id,
            })
        }
    }

    /// What key `code` with `flags` types, carrying `state` (a pending dead
    /// key) in and out.
    fn translate(&self, code: u16, flags: usize, state: &mut u32) -> String {
        let mut buf = [0u16; 8];
        let mut len = 0usize;
        // SAFETY: `uchr` is valid while `source` lives; buffers outlive the call.
        unsafe {
            UCKeyTranslate(
                self.uchr,
                code,
                0, // kUCKeyActionDown
                uc_modifiers(flags),
                self.kbd,
                0, // dead keys on
                state,
                buf.len(),
                &mut len,
                buf.as_mut_ptr(),
            );
        }
        String::from_utf16_lossy(&buf[..len])
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        // SAFETY: copied once in `current`.
        unsafe { CFRelease(self.source) }
    }
}

/// What key `code` with `flags` (`NSEventModifierFlags`) types on the
/// current layout, as its key down `NSEvent`'s `characters`.
pub fn layout_chars(code: u16, flags: usize) -> String {
    Layout::current()
        .map(|layout| layout.translate(code, flags, &mut 0))
        .unwrap_or_default()
}

/// Finds a dead key on the current layout that composes a single
/// character with E: Option+E first (US, ABC), else the first key, plain
/// or with Shift or Option, that does. `None` when the layout has none.
pub fn find_dead_key() -> Option<DeadKey> {
    let layout = Layout::current()?;
    let base = layout.translate(KEY_E, 0, &mut 0);
    let mut candidates = vec![(KEY_E, OPTION)];
    for code in 0u16..=50 {
        for flags in [0, SHIFT, OPTION, OPTION | SHIFT] {
            candidates.push((code, flags));
        }
    }
    candidates.into_iter().find_map(|(code, flags)| {
        let mut state = 0;
        if !layout.translate(code, flags, &mut state).is_empty() || state == 0 {
            return None;
        }
        let composed = layout.translate(KEY_E, 0, &mut state);
        let mut accent_state = 0;
        layout.translate(code, flags, &mut accent_state);
        let accent = layout.translate(49, 0, &mut accent_state); // kVK_Space
        (composed.chars().count() == 1 && composed != base && !accent.is_empty()).then(|| DeadKey {
            layout: layout.id.clone(),
            key_code: code,
            modifiers: flags,
            ignoring_modifiers: layout.translate(code, flags & SHIFT, &mut 0),
            accent,
            base: base.clone(),
            composed,
        })
    })
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventCreateKeyboardEvent(
        source: *const std::ffi::c_void,
        key_code: u16,
        key_down: bool,
    ) -> *mut std::ffi::c_void;
    fn CGEventSetFlags(event: *mut std::ffi::c_void, flags: u64);
}

/// `NSEventTypeKeyDown`.
const KEY_DOWN: usize = 10;

/// Presses a key with a hand-made `NSEvent` (`keyEventWithType:`) for
/// `window`, handed to `-[NSApplication sendEvent:]` in this process.
/// AppKit's input context does not translate such an event through the
/// layout: for Return and Escape with text marked it hands the key back
/// (`doCommandBySelector:`), which is what an input method does with a
/// key it does not use while composing. [`press_layout_key`] is the key
/// as the keyboard makes it.
pub fn press_key(window: &NSWindow, key_code: u16, chars: &str, modifiers: usize) {
    let event = key_event(window, key_code, chars, modifiers, false);
    // SAFETY: AppKit class method with its documented signature; main
    // thread.
    unsafe {
        let app_class = AnyClass::get(c"NSApplication").expect("NSApplication class");
        let app: Retained<AnyObject> = msg_send![app_class, sharedApplication];
        let _: () = msg_send![&*app, sendEvent: &*event];
    }
}

/// Queues a key down for `window` at the end of this app's own event
/// queue (`-[NSApplication postEvent:atStart:]`), as the window server
/// delivers a typed key: the run loop takes it with `nextEventMatchingMask:`,
/// so it is `NSApp.currentEvent` while AppKit dispatches it. `repeat` is
/// what macOS sends while the key is held down (`isARepeat`). Nothing
/// leaves this process. The key acts once the run loop runs again (a
/// timer awaited by the test).
pub fn post_key(window: &NSWindow, key_code: u16, chars: &str, modifiers: usize, repeat: bool) {
    let event = key_event(window, key_code, chars, modifiers, repeat);
    // SAFETY: AppKit class method with its documented signature; main
    // thread.
    unsafe {
        let app_class = AnyClass::get(c"NSApplication").expect("NSApplication class");
        let app: Retained<AnyObject> = msg_send![app_class, sharedApplication];
        let _: () = msg_send![&*app, postEvent: &*event, atStart: Bool::NO];
    }
}

/// A hand-made key down `NSEvent` for `window`.
fn key_event(
    window: &NSWindow,
    key_code: u16,
    chars: &str,
    modifiers: usize,
    repeat: bool,
) -> Retained<AnyObject> {
    let chars = NSString::from_str(chars);
    // SAFETY: AppKit class method with its documented signature; main
    // thread.
    unsafe {
        let event_class = AnyClass::get(c"NSEvent").expect("NSEvent class");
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
            isARepeat: Bool::new(repeat),
            keyCode: key_code
        ];
        event.expect("NSEvent keyEventWithType returned nil")
    }
}

/// A `CGEventRef`, typed so objc2 checks it against AppKit's signature.
#[repr(transparent)]
struct CGEventRef(*mut std::ffi::c_void);

// SAFETY: a pointer to the opaque `__CGEvent` struct, as AppKit declares it.
unsafe impl objc2::encode::Encode for CGEventRef {
    const ENCODING: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("__CGEvent", &[]));
}

/// Presses key `code` with `modifiers` as the keyboard does: a key down
/// event built by Core Graphics for the current layout (its characters and
/// dead key state are the layout's), wrapped as an `NSEvent` and handed to
/// `-[NSApplication sendEvent:]` in this process. The event is never
/// posted to the system (no `CGEventPost`): only this app sees it.
pub fn press_layout_key(code: u16, modifiers: usize) {
    // SAFETY: Core Graphics and AppKit calls with their documented
    // signatures, main thread; the CGEvent is released after AppKit copied
    // it into the NSEvent.
    unsafe {
        let cg = CGEventCreateKeyboardEvent(std::ptr::null(), code, true);
        assert!(!cg.is_null(), "CGEventCreateKeyboardEvent returned NULL");
        // CGEventFlags use the same bits as NSEventModifierFlags.
        CGEventSetFlags(cg, modifiers as u64);
        let event_class = AnyClass::get(c"NSEvent").expect("NSEvent class");
        let app_class = AnyClass::get(c"NSApplication").expect("NSApplication class");
        let event: Option<Retained<AnyObject>> =
            msg_send![event_class, eventWithCGEvent: CGEventRef(cg)];
        CFRelease(cg);
        let event = event.expect("NSEvent eventWithCGEvent returned nil");
        let app: Retained<AnyObject> = msg_send![app_class, sharedApplication];
        let _: () = msg_send![&*app, sendEvent: &*event];
    }
}
