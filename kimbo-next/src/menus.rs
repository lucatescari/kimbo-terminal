//! The menu bar. gpui registers a top-level menu named exactly "Window" as
//! AppKit's Windows menu (`setWindowsMenu:`), which also lists open windows.

use gpui::{Menu, MenuItem};

use crate::{CloseWindow, MinimizeWindow, Quit, ToggleFullscreen, ZoomWindow};

/// Name of the app menu and of its Quit item.
pub const APP_NAME: &str = "Kimbo";

/// The app menu (Quit) and the Window menu (Minimize, Zoom, Enter Full
/// Screen, Close). Shortcuts come from the key bindings in [`crate::init`].
pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu::new(APP_NAME).items([MenuItem::action(format!("Quit {APP_NAME}"), Quit)]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Zoom", ZoomWindow),
            MenuItem::separator(),
            MenuItem::action("Enter Full Screen", ToggleFullscreen),
            MenuItem::separator(),
            MenuItem::action("Close", CloseWindow),
        ]),
    ]
}
