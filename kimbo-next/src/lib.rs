//! Kimbo on GPUI. Every GPUI call stays behind Kimbo's own modules so GPUI
//! upgrades are batched in one place.

pub mod bench;
pub mod chrome;
mod controls;
pub mod engine;
pub mod look;
mod menus;
pub mod pane;
pub mod platform;
pub mod tabs;
pub mod term_view;
mod window;

use gpui::{actions, App, Application, KeyBinding, QuitMode, TaskExt as _};

pub use controls::{WindowControl, WindowControls};
pub use menus::{app_menus, APP_NAME};
pub use tabs::{PaneInfo, Tabs};
pub use term_view::{TerminalEvent, TerminalLaunch, TerminalView};
pub use window::{main_window_options, open_main_window, KimboWindow};

actions!(
    kimbo,
    [
        /// Close the window and all its tabs (red light, Window > Close).
        CloseWindow,
        /// Open a tab in front (File > New Tab, ⌘T).
        NewTab,
        /// Close the tab in front, and the window with its last tab
        /// (File > Close Tab, ⌘W).
        CloseTab,
        /// The next tab, wrapping (⌃Tab).
        NextTab,
        /// The previous tab, wrapping (⌃⇧Tab).
        PrevTab,
        /// Tabs one to nine (⌘1 to ⌘9).
        SelectTab1,
        SelectTab2,
        SelectTab3,
        SelectTab4,
        SelectTab5,
        SelectTab6,
        SelectTab7,
        SelectTab8,
        SelectTab9,
        /// Minimize the window to the Dock (yellow light, Window > Minimize, ⌘M).
        MinimizeWindow,
        /// Zoom the window (green light, Window > Zoom).
        ZoomWindow,
        /// Enter or leave native fullscreen (Window > Enter Full Screen, ⌃⌘F).
        ToggleFullscreen,
        /// Quit the app (Kimbo > Quit Kimbo, ⌘Q).
        Quit,
        /// Debug: switch to the next theme of the look's list (⌘⇧T).
        CycleTheme,
        /// Paste the clipboard into the focused terminal (⌘V).
        Paste
    ]
);

/// Registers Kimbo's key bindings, the global Quit handler and the menu bar.
/// Call once per app, before opening windows.
///
/// The menu items take their shortcuts from these bindings (gpui looks the
/// action up in the keymap when it builds each `NSMenuItem`), so ⌘Q, ⌘T,
/// ⌘W, ⌘M and ⌃⌘F stay on the menu items. Without them those keys would
/// fall through to macOS defaults. ⌘W is Close Tab (File menu), which
/// closes the window with its last tab; Window > Close (CloseWindow) has no
/// key of its own.
///
/// Installs the built-in [`look::Look`] unless one is set already, so tests
/// and `--bench` never read the user's files; [`run`] installs the user's
/// look first.
pub fn init(cx: &mut App) {
    look::fonts::register(cx);
    look::init(cx);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("cmd-1", SelectTab1, None),
        KeyBinding::new("cmd-2", SelectTab2, None),
        KeyBinding::new("cmd-3", SelectTab3, None),
        KeyBinding::new("cmd-4", SelectTab4, None),
        KeyBinding::new("cmd-5", SelectTab5, None),
        KeyBinding::new("cmd-6", SelectTab6, None),
        KeyBinding::new("cmd-7", SelectTab7, None),
        KeyBinding::new("cmd-8", SelectTab8, None),
        KeyBinding::new("cmd-9", SelectTab9, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        KeyBinding::new("cmd-shift-t", CycleTheme, None),
        KeyBinding::new("cmd-v", Paste, Some(term_view::KEY_CONTEXT)),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.set_menus(app_menus());
    // AppKit only on the main thread; gpui's test platform runs tests on
    // worker threads, where there is no composition to end.
    #[cfg(target_os = "macos")]
    if objc2::MainThreadMarker::new().is_some() {
        platform::end_composition_on_command_keys();
    }
}

/// The gpui application Kimbo runs in. It quits when its last window
/// closes, as the Tauri app does. gpui's default on macOS is
/// `QuitMode::Explicit`, which would leave a running app with no window and
/// no way back to one after the red light.
pub fn application() -> Application {
    gpui_platform::application()
        .with_assets(look::KimboAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
}

/// Starts the app and opens the main window. Blocks until the app quits.
/// The look comes from kimbo-next's folder and today's Kimbo folder (read
/// only).
pub fn run() {
    application().run(|cx| {
        let look = match look::sources::data_roots() {
            Some((own, kimbo)) => look::sources::load_look(&own, &kimbo),
            None => look::Look::builtin_default(),
        };
        look::install(cx, look);
        init(cx);
        open_main_window(cx).detach_and_log_err(cx);
        cx.activate(true);
    });
}
