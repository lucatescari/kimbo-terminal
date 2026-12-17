//! Shortcut capture for the Keybinds page (today's `capturing` guard).
//!
//! Starting a capture suspends the keymap ([`keymap::suspend`]) and moves
//! the keys to the capture element, whose capture-phase key handler takes
//! every key, ⌘ chords included: it stops propagation and prevents the
//! default, so neither the terminal, the app's shortcuts nor AppKit's menu
//! key equivalents act on it. Modifier presses and key repeats wait;
//! Escape cancels; a key without ⌘ ends it with a toast; any other chord
//! is offered to [`keymap::rebind`], saved through the settings store on
//! success and toasted on refusal. Every end resumes the keymap. One
//! capture at a time: starting another ends the first.

use std::collections::HashMap;

use gpui::{App, Context, FocusHandle, KeyDownEvent, Window};

use crate::keys::keymap::{self, RebindError};
use crate::keys::Chord;
use crate::settings;
use crate::toast::Toast;
use crate::window::KimboWindow;

/// What the row shows while it captures.
pub const PROMPT: &str = "Press keys…";

struct Active {
    /// The registry id being rebound.
    id: &'static str,
    /// Where the keys go back to when the capture ends from the keyboard.
    back: FocusHandle,
}

/// One page's capture state.
pub struct KeyCapture {
    focus: FocusHandle,
    active: Option<Active>,
}

impl KeyCapture {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Dropped mid-capture (the window went), the keymap still comes back.
        cx.on_release(|this: &mut Self, cx: &mut App| {
            if this.active.take().is_some() {
                keymap::resume(cx);
            }
        })
        .detach();
        KeyCapture {
            focus: cx.focus_handle(),
            active: None,
        }
    }

    /// The capture element's focus handle.
    pub fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// The id being captured, if any.
    pub fn capturing(&self) -> Option<&'static str> {
        self.active.as_ref().map(|a| a.id)
    }

    /// Starts capturing a new chord for `id`; `back` gets the keys when it
    /// ends from the keyboard. A running capture ends first.
    pub fn start(
        &mut self,
        id: &'static str,
        back: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end(cx);
        keymap::suspend(cx);
        self.active = Some(Active { id, back });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Ends a running capture without a change and resumes the keymap.
    /// Returns where the keys were to go back to.
    pub fn end(&mut self, cx: &mut Context<Self>) -> Option<FocusHandle> {
        let active = self.active.take()?;
        keymap::resume(cx);
        cx.notify();
        Some(active.back)
    }

    /// Ends a running capture and gives the keys back to its row.
    pub fn end_and_refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(back) = self.end(cx) {
            window.focus(&back, cx);
        }
    }

    /// The capture element's key handler (capture phase). Every key stops
    /// here.
    pub fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.prevent_default();
        let Some(id) = self.capturing() else {
            return;
        };
        // A held key's repeats are not a second chord.
        if event.is_held {
            return;
        }
        let ks = &event.keystroke;
        if ks.is_modifier_key() {
            return;
        }
        if ks.key == "escape" && !ks.modifiers.modified() {
            self.end_and_refocus(window, cx);
            return;
        }
        if !ks.modifiers.platform {
            self.end_and_refocus(window, cx);
            toast(RebindError::MustIncludeCmd.to_string(), window, cx);
            return;
        }
        // ⌘ with a key no chord can hold (`-`): keep waiting.
        let Some(chord) = Chord::from_keystroke(ks) else {
            return;
        };
        // Rebound while still suspended: the keymap applies once, at the
        // resume.
        let result = keymap::rebind(cx, id, &chord);
        self.end_and_refocus(window, cx);
        match result {
            Ok(()) => {
                let bindings: HashMap<String, String> = keymap::overrides(cx).into_iter().collect();
                settings::update(cx, move |s| s.config.keybindings.bindings = bindings);
            }
            Err(e) => toast(e.to_string(), window, cx),
        }
    }
}

/// An info toast in the capture's own window.
fn toast(message: String, window: &mut Window, cx: &mut App) {
    if let Some(Some(root)) = window.root::<KimboWindow>() {
        root.update(cx, |root, cx| {
            root.show_toast(Toast::info(message), cx);
        });
    } else {
        crate::toast::show(cx, Toast::info(message));
    }
}
