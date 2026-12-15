//! The menu bar. gpui registers a top-level menu named exactly "Window" as
//! AppKit's Windows menu (`setWindowsMenu:`), which also lists open windows.

use gpui::{Menu, MenuItem};

use crate::{
    ClosePane, CloseTab, CloseWindow, MinimizeWindow, NewTab, NextTab, PrevTab, Quit, SplitDown,
    SplitRight, ToggleFullscreen, ZoomWindow,
};

/// Name of the app menu and of its Quit item.
pub const APP_NAME: &str = "Kimbo Next";

/// The app menu (Quit), the File menu (New Tab, Close Pane, Close Tab), the View menu
/// (Split Right, Split Down) and the Window
/// menu (Minimize, Zoom, Enter Full Screen, Show Next Tab, Show Previous
/// Tab, Close). Shortcuts come from the live keymap ([`crate::keys::keymap`]);
/// ⌘W sits on File > Close Pane and ⌘⇧W on File > Close Tab, so neither
/// falls through to macOS.
pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu::new(APP_NAME).items([MenuItem::action(format!("Quit {APP_NAME}"), Quit)]),
        Menu::new("File").items([
            MenuItem::action("New Tab", NewTab),
            MenuItem::separator(),
            MenuItem::action("Close Pane", ClosePane),
            MenuItem::action("Close Tab", CloseTab),
        ]),
        Menu::new("View").items([
            MenuItem::action("Split Right", SplitRight),
            MenuItem::action("Split Down", SplitDown),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Zoom", ZoomWindow),
            MenuItem::separator(),
            MenuItem::action("Enter Full Screen", ToggleFullscreen),
            MenuItem::separator(),
            MenuItem::action("Show Next Tab", NextTab),
            MenuItem::action("Show Previous Tab", PrevTab),
            MenuItem::separator(),
            MenuItem::action("Close", CloseWindow),
        ]),
    ]
}
