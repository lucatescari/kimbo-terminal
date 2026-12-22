//! The menu bar. gpui registers a top-level menu named exactly "Window" as
//! AppKit's Windows menu (`setWindowsMenu:`), which also lists open windows.

use gpui::{Menu, MenuItem, OsAction, SystemMenuType};

use crate::term_view::find_bar::{FindNext, FindPrev};
use crate::{
    About, BringAllToFront, CheckForUpdates, ClearBuffer, ClosePane, CloseTab, CloseWindow, Copy,
    Find, GoToWaitingAgent, Hide, HideOthers, MinimizeWindow, NewTab, NewWindow, NextTab,
    OpenIssues, OpenSettings, OpenWebsite, Paste, PrevTab, Quit, ReopenClosedTab, SelectAll,
    ShowAll, ShowWhatsNew, SplitDown, SplitRight, ToggleCommandPalette, ToggleFullscreen,
    ToggleProjects, ZoomIn, ZoomOut, ZoomReset, ZoomWindow,
};

use crate::version::APP_NAME;

/// The app menu, File, Edit, View, Window and Help. AppKit adds one item
/// per open window to Window, titled by the window's tab in front.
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
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(format!("Hide {APP_NAME}"), Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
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
            MenuItem::separator(),
            MenuItem::action("Find…", Find),
            MenuItem::action("Next Match", FindNext),
            MenuItem::action("Previous Match", FindPrev),
            MenuItem::separator(),
            MenuItem::action("Clear Buffer", ClearBuffer),
        ]),
        Menu::new("View").items([
            MenuItem::action("Command Palette", ToggleCommandPalette),
            MenuItem::action("Projects…", ToggleProjects),
            MenuItem::separator(),
            MenuItem::action("Split Right", SplitRight),
            MenuItem::action("Split Down", SplitDown),
            MenuItem::separator(),
            MenuItem::action("Actual Size", ZoomReset),
            MenuItem::action("Bigger Text", ZoomIn),
            MenuItem::action("Smaller Text", ZoomOut),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Zoom", ZoomWindow),
            MenuItem::separator(),
            MenuItem::action("Enter Full Screen", ToggleFullscreen),
            MenuItem::separator(),
            MenuItem::action("Show Next Tab", NextTab),
            MenuItem::action("Show Previous Tab", PrevTab),
            MenuItem::action("Show Waiting Agent", GoToWaitingAgent),
            MenuItem::separator(),
            MenuItem::action("Close", CloseWindow),
            MenuItem::separator(),
            MenuItem::action("Bring All to Front", BringAllToFront),
        ]),
        Menu::new("Help").items([
            MenuItem::action("What's New", ShowWhatsNew),
            MenuItem::separator(),
            MenuItem::action(format!("{APP_NAME} Website"), OpenWebsite),
            MenuItem::action("GitHub Issues", OpenIssues),
        ]),
    ]
}

pub(crate) fn dock_menu() -> Vec<MenuItem> {
    vec![MenuItem::action("New Window", NewWindow)]
}

/// The app is "Kimbo": no text the user reads names a "Next" product.
/// Only "Show Next Tab" style navigation may say "Next".
#[cfg(test)]
mod names {
    use std::path::Path;

    use gpui::MenuItem;

    use crate::updater::manifest::Release;
    use crate::updater::{UpdateError, UpdateUi};

    /// "Next" that is not "Next tab" / "Next match" (navigation).
    fn names_next(text: &str) -> bool {
        let lower = text.to_lowercase();
        let mut rest = lower.as_str();
        while let Some(at) = rest.find("next") {
            let after = &rest[at + 4..];
            if !(after.starts_with(" tab") || after.starts_with(" match")) {
                return true;
            }
            rest = after;
        }
        false
    }

    fn item_names(items: &[MenuItem], out: &mut Vec<String>) {
        for item in items {
            match item {
                MenuItem::Action { name, .. } => out.push(name.to_string()),
                MenuItem::Submenu(menu) => {
                    out.push(menu.name.to_string());
                    item_names(&menu.items, out);
                }
                _ => {}
            }
        }
    }

    #[test]
    fn nothing_the_user_reads_says_next() {
        assert_eq!(crate::APP_NAME, "Kimbo");
        assert_eq!(crate::cli::CLI_NAME, "kimbo");
        assert_eq!(crate::cli::BUNDLE_ID, "com.kimbo.terminal");
        assert_eq!(crate::os::URL_SCHEME, "kimbo");
        assert_eq!(crate::telemetry::ENVIRONMENT, "production");

        let mut texts: Vec<String> = Vec::new();
        for menu in super::app_menus() {
            texts.push(menu.name.to_string());
            item_names(&menu.items, &mut texts);
        }
        item_names(&super::dock_menu(), &mut texts);
        texts.push(crate::window::window_title("src"));
        texts.push(crate::window::window_title(""));
        texts.push(crate::cli::version_line());
        texts.push(crate::window::open_requests::ask_body(Path::new("/tmp/x")));
        let quit = crate::confirm::copy_for(crate::confirm::ConfirmKind::Quit, &[]);
        texts.push(quit.title);
        texts.push(quit.body);
        texts.push(crate::settings_ui::pages::appearance::APP_ICON_DESC.into());
        texts.push(crate::USER_AGENT.into());

        let release = Release {
            version: "2.0.1".into(),
            build_id: None,
            url: "https://github.com/lucatescari/kimbo-terminal/releases/download/unstable/Kimbo_2.0.1_aarch64.app.tar.gz".into(),
            size: None,
            sha256: None,
            signature: "x".into(),
            notes: None,
        };
        let errors = [
            UpdateError::Offline("x".into()),
            UpdateError::Manifest("x".into()),
            UpdateError::Network("x".into()),
            UpdateError::Verify("x".into()),
            UpdateError::Disk("x".into()),
            UpdateError::Install("x".into()),
            UpdateError::Cancelled,
        ];
        let mut states = vec![
            UpdateUi::Idle,
            UpdateUi::Checking,
            UpdateUi::UpToDate,
            UpdateUi::Available(release),
            UpdateUi::Verifying,
            UpdateUi::Ready("/Applications/Kimbo.app".into()),
        ];
        states.extend(errors.iter().cloned().map(UpdateUi::Failed));
        for ui in &states {
            texts.push(crate::settings_ui::pages::about::status_line(ui));
        }

        let offenders: Vec<&String> = texts.iter().filter(|t| names_next(t)).collect();
        assert!(offenders.is_empty(), "says Next: {offenders:?}");
        // The checker itself catches the name.
        assert!(names_next(&["Quit Kimbo", "Next"].join(" ")));
        assert!(!names_next("Show Next Tab"));
    }
}
