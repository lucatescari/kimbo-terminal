//! Kimbo on GPUI. Every GPUI call stays behind Kimbo's own modules so GPUI
//! upgrades are batched in one place.

pub mod chrome;
mod controls;
pub mod engine;
mod menus;
pub mod pane;
pub mod platform;
pub mod term_view;
mod window;

use gpui::{actions, App, Application, KeyBinding, QuitMode, TaskExt as _};

pub use controls::{WindowControl, WindowControls};
pub use menus::{app_menus, APP_NAME};
pub use term_view::{TerminalLaunch, TerminalView};
pub use window::{main_window_options, open_main_window, KimboWindow};

actions!(
    kimbo,
    [
        /// Close the window (red light, Window > Close, ⌘W).
        CloseWindow,
        /// Minimize the window to the Dock (yellow light, Window > Minimize, ⌘M).
        MinimizeWindow,
        /// Zoom the window (green light, Window > Zoom).
        ZoomWindow,
        /// Enter or leave native fullscreen (Window > Enter Full Screen, ⌃⌘F).
        ToggleFullscreen,
        /// Quit the app (Kimbo > Quit Kimbo, ⌘Q).
        Quit,
        /// Debug: switch to the next built-in theme.
        CycleTheme,
        /// Paste the clipboard into the focused terminal (⌘V).
        Paste
    ]
);

/// Registers Kimbo's key bindings, the global Quit handler and the menu bar.
/// Call once per app, before opening windows.
///
/// The menu items take their shortcuts from these bindings (gpui looks the
/// action up in the keymap when it builds each `NSMenuItem`), so ⌘Q, ⌘W, ⌘M
/// and ⌃⌘F stay on the menu items. Without them those keys would fall
/// through to macOS defaults.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        KeyBinding::new("cmd-shift-t", CycleTheme, None),
        KeyBinding::new("cmd-v", Paste, Some(term_view::KEY_CONTEXT)),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.set_menus(app_menus());
}

/// The gpui application Kimbo runs in. It quits when its last window
/// closes, as the Tauri app does. gpui's default on macOS is
/// `QuitMode::Explicit`, which would leave a running app with no window and
/// no way back to one after the red light.
pub fn application() -> Application {
    gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed)
}

/// Starts the app and opens the main window. Blocks until the app quits.
pub fn run() {
    application().run(|cx| {
        init(cx);
        open_main_window(cx).detach_and_log_err(cx);
        cx.activate(true);
    });
}
