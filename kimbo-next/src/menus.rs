//! The menu bar, as today's app builds it (src-tauri/src/main.rs). gpui
//! registers a top-level menu named exactly "Window" as AppKit's Windows
//! menu (`setWindowsMenu:`), which also lists open windows.

use gpui::{Menu, MenuItem, OsAction, SystemMenuType};

use crate::{
    About, BringAllToFront, ClosePane, CloseTab, CloseWindow, Copy, MinimizeWindow, NewTab,
    NewWindow, NextTab, OpenSettings, Paste, PrevTab, Quit, ReopenClosedTab, SelectAll, SplitDown,
    SplitRight, ToggleFullscreen, ZoomWindow,
};

/// Name of the app menu and of its About and Quit items, the window
/// titles and every other place the app names itself.
pub const APP_NAME: &str = "Kimbo";

/// The HTTP user agent (update feed, theme gallery).
pub const USER_AGENT: &str = "Kimbo";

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

/// The app is "Kimbo": no text the user reads names a "Next" product (the
/// owner's rule). Only "Show Next Tab" style navigation may say "Next".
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
        texts.push(crate::os::ask_body(Path::new("/tmp/x")));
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

    /// The icons Kimbo ships are Kimbo 1's icon: the Dock pictures carry
    /// no NEXT band (a dark navy strip across the bottom of the tile, as
    /// the retired preview icon had), and the bundle icon is Kimbo 1's
    /// icns byte for byte.
    #[test]
    fn icons_are_todays_without_the_next_band() {
        fn band_pixels(png: &[u8]) -> usize {
            let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)
                .unwrap()
                .to_rgba8();
            let mut n = 0;
            for y in 780..900 {
                for x in 150..874 {
                    let p = img.get_pixel(x, y);
                    let near = |v: u8, w: u8| v.abs_diff(w) <= 6;
                    if p[3] == 255 && near(p[0], 30) && near(p[1], 30) && p[2] >= 40 && p[2] <= 52 {
                        n += 1;
                    }
                }
            }
            n
        }
        for png in [crate::app_icon::DOCK_LIGHT, crate::app_icon::DOCK_DARK] {
            assert_eq!(band_pixels(png), 0, "a NEXT band in a Dock picture");
        }
        // The detector sees a band: the light Dock picture with one drawn
        // in.
        let mut banded = image::load_from_memory(crate::app_icon::DOCK_LIGHT)
            .unwrap()
            .to_rgba8();
        for y in 780..900 {
            for x in 150..874 {
                banded.put_pixel(x, y, image::Rgba([30, 30, 46, 255]));
            }
        }
        let mut png = Vec::new();
        banded
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(band_pixels(&png) > 10_000);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            std::fs::read(root.join("packaging/Kimbo.icns")).unwrap(),
            std::fs::read(root.join("../src-tauri/icons/icon.icns")).unwrap(),
            "the bundle icon is today's"
        );
        for look in ["light", "dark"] {
            let art = std::fs::read(root.join(format!("packaging/Kimbo.icon/Assets/{look}.png")))
                .unwrap();
            let img = image::load_from_memory(&art).unwrap().to_rgba8();
            // Today's artwork has no band: the bottom row is the tile.
            let p = img.get_pixel(10, 1000);
            assert!(
                !(p[0].abs_diff(30) <= 6 && p[2].abs_diff(46) <= 6),
                "{look}: {p:?}"
            );
        }
    }
}
