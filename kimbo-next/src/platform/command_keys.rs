//! ⌘ shortcuts while an input method composes.
//!
//! gpui's macOS window gives every key to the window's input context first
//! while text is marked, ⌘ keys included, and the input context consumes a
//! ⌘ key without handing it back: ⌘T, ⌘W and ⌘V did nothing while a dead
//! key or an input method was composing. A local key down monitor (it runs
//! in this app only, before AppKit dispatches the event) ends the
//! composition first for a key with ⌘ held: the input context discards its
//! marked text and the view drops its own (`unmarkText`), sending nothing.
//! The key then takes the usual route to the key bindings and menus.

use std::ptr::NonNull;
use std::sync::Once;

use block2::RcBlock;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{msg_send, sel};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags};

/// Installs the monitor, once per process. Main thread only.
pub fn end_composition_on_command_keys() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let block = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit hands the monitor a valid event, on the main
            // thread.
            let flags = unsafe { event.as_ref() }.modifierFlags();
            if flags.contains(NSEventModifierFlags::Command) {
                // SAFETY: main thread (monitors run there).
                unsafe { discard_marked_text_in_key_window() };
            }
            event.as_ptr()
        });
        // SAFETY: the block returns the event it was given, a valid pointer.
        let monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &block)
        };
        // AppKit keeps the monitor until it is removed; it lives as long
        // as the app.
        std::mem::forget(monitor);
    });
}

/// Ends the composition of the key window's first responder, if it is
/// gpui's view (`GPUIView`) and has marked text, without committing it.
///
/// # Safety
///
/// Main thread only, and not while gpui's app state is borrowed (the view
/// calls back into it).
unsafe fn discard_marked_text_in_key_window() {
    let Some(app_class) = AnyClass::get(c"NSApplication") else {
        return;
    };
    // SAFETY: AppKit messages with their documented signatures; every
    // object is checked for nil, and `hasMarkedText` is sent only to a
    // responder that implements it.
    unsafe {
        let app: *mut AnyObject = msg_send![app_class, sharedApplication];
        if app.is_null() {
            return;
        }
        let window: *mut AnyObject = msg_send![app, keyWindow];
        if window.is_null() {
            return;
        }
        let responder: *mut AnyObject = msg_send![window, firstResponder];
        if responder.is_null() {
            return;
        }
        // Only gpui's own view: a text field or another window's responder
        // is not ours to unmark.
        let Some(view_class) = AnyClass::get(c"GPUIView") else {
            return;
        };
        let ours: Bool = msg_send![responder, isKindOfClass: view_class];
        if !ours.as_bool() {
            return;
        }
        let client: Bool = msg_send![responder, respondsToSelector: sel!(hasMarkedText)];
        if !client.as_bool() {
            return;
        }
        let marked: Bool = msg_send![responder, hasMarkedText];
        if !marked.as_bool() {
            return;
        }
        let context: *mut AnyObject = msg_send![responder, inputContext];
        if !context.is_null() {
            let _: () = msg_send![context, discardMarkedText];
        }
        let _: () = msg_send![responder, unmarkText];
    }
}
