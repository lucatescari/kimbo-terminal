//! The seam between Kimbo's title bar and the OS window manager.
//!
//! Every window-control request (title bar, menus, keyboard) goes through
//! [`perform`]. In the app it calls the real gpui `Window` methods. Tests
//! install [`WindowControls::recording`] as a gpui global, because the gpui
//! test platform panics on `start_window_move`, `minimize` and `zoom` and
//! records nothing for `titlebar_double_click`. `toggle_fullscreen` goes
//! through here too, so menu and keyboard tests observe every window
//! command the same way (see `docs/gpui-api-notes.md`).
//! Keep this to exactly these six calls.

use gpui::{AnyWindowHandle, App, Global, Window};

/// One request to the window manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowControl {
    /// Begin a native window drag from the current mouse-down event.
    StartMove,
    /// Run the user's "double-click a window's title bar to" setting.
    TitlebarDoubleClick,
    Minimize,
    Zoom,
    /// Enter or leave native fullscreen.
    ToggleFullscreen,
    Close,
}

/// Where window-control requests go. Absent global means [`Self::Native`].
pub enum WindowControls {
    /// Call the real window methods.
    Native,
    /// Record each request with the window it came from, and do nothing.
    Recording(Vec<(AnyWindowHandle, WindowControl)>),
}

impl Global for WindowControls {}

impl WindowControls {
    pub fn recording() -> Self {
        Self::Recording(Vec::new())
    }

    /// Requests recorded for `window`, oldest first. Empty for `Native`.
    pub fn calls_for(&self, window: AnyWindowHandle) -> Vec<WindowControl> {
        match self {
            Self::Native => Vec::new(),
            Self::Recording(calls) => calls
                .iter()
                .filter(|(w, _)| *w == window)
                .map(|(_, c)| *c)
                .collect(),
        }
    }
}

/// Sends `control` for `window` to the installed sink.
pub(crate) fn perform(control: WindowControl, window: &mut Window, cx: &mut App) {
    if cx.has_global::<WindowControls>() {
        if let WindowControls::Recording(calls) = cx.global_mut::<WindowControls>() {
            calls.push((window.window_handle(), control));
            return;
        }
    }
    match control {
        WindowControl::StartMove => window.start_window_move(),
        WindowControl::TitlebarDoubleClick => window.titlebar_double_click(),
        WindowControl::Minimize => window.minimize_window(),
        WindowControl::Zoom => window.zoom_window(),
        WindowControl::ToggleFullscreen => window.toggle_fullscreen(),
        WindowControl::Close => window.remove_window(),
    }
}
