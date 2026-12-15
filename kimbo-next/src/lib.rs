//! Kimbo on GPUI. Every GPUI call stays behind Kimbo's own modules so GPUI
//! upgrades are batched in one place.

pub mod bench;
pub mod chrome;
mod controls;
pub mod data;
pub mod engine;
mod menus;
pub mod pane;
pub mod platform;
pub mod self_test;
pub mod startup;
pub mod tabs;
pub mod term_view;
pub mod version;
mod window;

use gpui::{actions, App, Application, KeyBinding, QuitMode, TaskExt as _};

pub use controls::{WindowControl, WindowControls};
pub use menus::{app_menus, APP_NAME};
pub use tabs::Tabs;
pub use term_view::{TerminalEvent, TerminalLaunch, TerminalView};
pub use window::{main_window_options, open_main_window, KimboWindow, AUTOSAVE_EVERY};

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
        /// Quit the app (Kimbo Next > Quit Kimbo Next, ⌘Q).
        Quit,
        /// Debug: switch to the next built-in theme.
        CycleTheme,
        /// Paste the clipboard into the focused terminal (⌘V).
        Paste
    ]
);

/// Tests install this to count Quit requests: gpui's test platform ignores
/// `App::quit`, so nothing else shows that the app asked to quit.
#[derive(Default)]
pub struct QuitRequests(pub usize);

impl gpui::Global for QuitRequests {}

/// Registers Kimbo's key bindings, the global Quit handler and the menu bar.
/// Call once per app, before opening windows.
///
/// The menu items take their shortcuts from these bindings (gpui looks the
/// action up in the keymap when it builds each `NSMenuItem`), so ⌘Q, ⌘T,
/// ⌘W, ⌘M and ⌃⌘F stay on the menu items. Without them those keys would
/// fall through to macOS defaults. ⌘W is Close Tab (File menu), which
/// closes the window with its last tab; Window > Close (CloseWindow) has no
/// key of its own.
pub fn init(cx: &mut App) {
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
    // The window saves its session first (`KimboWindow`'s Quit handler,
    // which then lets the action bubble up to here).
    cx.on_action(|_: &Quit, cx| {
        if cx.has_global::<QuitRequests>() {
            cx.global_mut::<QuitRequests>().0 += 1;
        }
        cx.quit();
    });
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
    gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed)
}

/// Installs the [`startup::Startup`] global from `$HOME` (today's settings,
/// theme and tabs, read only) and a [`TerminalLaunch`] with its font, unless
/// one is already set. Does nothing without `$HOME`. Call before opening
/// the main window.
pub fn install_startup(cx: &mut App) {
    let Some(data) = data::DataPaths::from_env() else {
        return;
    };
    let startup = startup::Startup::load(data);
    if !cx.has_global::<TerminalLaunch>() {
        cx.set_global(TerminalLaunch {
            font: startup.config.font.clone(),
            ..Default::default()
        });
    }
    cx.set_global(startup);
}

/// Starts the app and opens the main window. Blocks until the app quits.
pub fn run() {
    let build = version::current();
    log::info!(
        "Kimbo Next {} ({})",
        build.version,
        build.build_id.as_deref().unwrap_or("no build id")
    );
    application().run(|cx| {
        init(cx);
        install_startup(cx);
        open_main_window(cx).detach_and_log_err(cx);
        cx.activate(true);
    });
}
