//! Kimbo on GPUI. Every GPUI call stays behind Kimbo's own modules so GPUI
//! upgrades are batched in one place.

pub mod chrome;
mod controls;
pub mod platform;
mod window;

use gpui::{actions, App, KeyBinding, TaskExt as _};

pub use controls::{WindowControl, WindowControls};
pub use window::{main_window_options, open_main_window, KimboWindow};

actions!(
    kimbo,
    [
        /// Close the window (red light).
        CloseWindow,
        /// Minimize the window to the Dock (yellow light).
        MinimizeWindow,
        /// Zoom the window (green light).
        ZoomWindow,
        /// Debug: switch to the next built-in theme.
        CycleTheme
    ]
);

/// Registers Kimbo's key bindings. Call once per app, before opening windows.
pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-shift-t", CycleTheme, None)]);
}

/// Starts the app and opens the main window. Blocks until the app quits.
pub fn run() {
    gpui_platform::application().run(|cx| {
        init(cx);
        open_main_window(cx).detach_and_log_err(cx);
        cx.activate(true);
    });
}
