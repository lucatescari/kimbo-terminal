//! The menu bar, as today's app builds it (src-tauri/src/main.rs). gpui
//! registers a top-level menu named exactly "Window" as AppKit's Windows
//! menu (`setWindowsMenu:`), which also lists open windows.

use gpui::{Menu, MenuItem, OsAction, SystemMenuType};

use crate::{
    About, BringAllToFront, ClosePane, CloseTab, CloseWindow, Copy, MinimizeWindow, NewTab,
    NewWindow, NextTab, OpenSettings, Paste, PrevTab, Quit, ReopenClosedTab, SelectAll, SplitDown,
    SplitRight, ToggleFullscreen, ZoomWindow,
};

/// Name of the app menu and of its About and Quit items.
pub const APP_NAME: &str = "Kimbo Next";

/// The app menu (About, Settings…, Services, Quit), File (New Window, New
/// Tab, Close Pane, Close Tab, Reopen Closed Tab), Edit (Copy, Paste,
/// Select All), View (Split Right, Split Down) and Window (Minimize, Zoom,
/// Enter Full Screen, Show Next Tab, Show Previous Tab, Close, Bring All to
/// Front, then AppKit's one item per open window, titled by the window's
/// tab in front).
///
/// Shortcuts come from the live keymap ([`crate::keys::keymap`]), so each
/// key sits on its menu item and never falls through to a macOS default.
/// gpui validates every item with `is_action_available`: an item whose
/// action has no handler, such as Reopen Closed Tab while the window has
/// no closed tab or Copy without a selection, shows disabled but keeps its
/// key.
pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu::new(APP_NAME).items([
            MenuItem::action(format!("About {APP_NAME}"), About),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(format!("Quit {APP_NAME}"), Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Window", NewWindow),
            MenuItem::action("New Tab", NewTab),
            MenuItem::separator(),
            MenuItem::action("Close Pane", ClosePane),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Reopen Closed Tab", ReopenClosedTab),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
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
            MenuItem::separator(),
            MenuItem::action("Bring All to Front", BringAllToFront),
        ]),
    ]
}

/// The Dock icon's menu: New Window.
pub fn dock_menu() -> Vec<MenuItem> {
    vec![MenuItem::action("New Window", NewWindow)]
}
