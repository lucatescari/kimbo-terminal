//! The settings store on the gpui test platform: a change applies live in
//! every window (two windows for the shared globals, always checking the
//! one not touched) and is saved, off the UI thread, to Kimbo Next's own
//! folder only. Today's folder is read and never changed: every test
//! snapshots it (bytes and mtime of every file) and compares at the end.
//!
//! Panes run a real `/bin/sh` with a temporary `HOME`; keys go in through
//! gpui's `simulate_keystrokes` (no System Events). Assertions read what
//! the user sees: the bytes on disk, the rows a terminal drew, the look and
//! options each view holds, the tab counts, the menu shortcuts and toasts.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use gpui::{
    Entity, Keystroke, OperatingSystem, OwnedMenuItem, TestAppContext, VisualTestContext,
    WindowHandle,
};
use kimbo_config::bridge::{BridgeSession, TabSession, WindowSession};
use kimbo_config::look::builtin;
use kimbo_config::AppConfig;
use kimbo_next::data::DataPaths;
use kimbo_next::engine::CursorShape;
use kimbo_next::look::{self, Look, TokenKey};
use kimbo_next::palette::projects::ProjectSource;
use kimbo_next::settings::model::{self, Density, OpenOnLaunch, Settings};
use kimbo_next::settings::{self, store};
use kimbo_next::startup::Startup;
use kimbo_next::toast::{ToastInfo, ToastKind, ToastPosition};
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

const WAIT: Duration = Duration::from_secs(10);

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fresh temporary `HOME` (canonical) holding today's folder.
fn new_home() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-settings-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("temp HOME");
    let home = home.canonicalize().expect("temp HOME resolves");
    std::fs::create_dir_all(legacy(&home)).expect("today's folder");
    home
}

fn legacy(home: &Path) -> PathBuf {
    home.join("Library/Application Support/kimbo")
}

fn own(home: &Path) -> PathBuf {
    home.join("Library/Application Support/kimbo-next")
}

fn write_legacy(home: &Path, rel: &str, text: &str) {
    std::fs::write(legacy(home).join(rel), text).expect("today's file");
}

/// Every file under `dir`: its bytes and mtime.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    fn walk(path: &Path, out: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() {
            out.insert(path.to_path_buf(), (Vec::new(), SystemTime::UNIX_EPOCH));
            for e in std::fs::read_dir(path).expect("read dir").flatten() {
                walk(&e.path(), out);
            }
        } else {
            let bytes = std::fs::read(path).expect("read file");
            out.insert(path.to_path_buf(), (bytes, meta.modified().expect("mtime")));
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

/// `kimbo_next::init`, the settings store over `home`, and panes running
/// an isolated `/bin/sh` at a fixed 80 x 24 grid.
fn install(cx: &mut TestAppContext, home: &Path) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(TempHome(home.to_path_buf()));
        store::install(cx, Some(DataPaths::from_home(home)));
        let mut launch = TerminalLaunch::isolated_sh(home.join("shell-home"));
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        launch.fit_to_window = false;
        cx.set_global(launch);
    });
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx.update(open_main_window).await.expect("window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    draw(&mut vcx);
    (handle, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
    draw(vcx);
}

/// Runs until no settings save is pending.
fn wait_saved(cx: &mut TestAppContext) {
    let deadline = Instant::now() + WAIT;
    loop {
        cx.run_until_parked();
        if !cx.read(store::saves_pending) {
            return;
        }
        assert!(Instant::now() < deadline, "a settings save never finished");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn update(cx: &mut TestAppContext, f: impl FnOnce(&mut Settings)) {
    cx.update(|cx| settings::update(cx, f));
}

fn own_config(home: &Path) -> AppConfig {
    let text = std::fs::read_to_string(own(home).join("config.toml")).expect("own config.toml");
    toml::from_str(&text).expect("own config.toml parses")
}

fn own_prefs(home: &Path) -> serde_json::Value {
    let bytes = std::fs::read(own(home).join("ui-prefs.json")).expect("own ui-prefs.json");
    serde_json::from_slice(&bytes).expect("own ui-prefs.json parses")
}

fn views(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<Entity<TerminalView>> {
    handle
        .update(vcx, |root, _, _| {
            let tabs = root.tabs();
            (0..tabs.len())
                .flat_map(|ix| {
                    let panes = tabs.panes(ix);
                    panes
                        .ids()
                        .into_iter()
                        .filter_map(|id| panes.view(id).cloned())
                        .collect::<Vec<_>>()
                })
                .collect()
        })
        .expect("window open")
}

fn tab_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().len())
        .expect("window open")
}

fn front_view(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<TerminalView> {
    handle
        .update(vcx, |root, _, _| root.terminal().cloned())
        .expect("window open")
        .expect("a terminal")
}

fn shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| view.read(cx).visible_text())
}

fn wait_shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, text: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        draw(vcx);
        let rows = shown(vcx, view);
        if rows.iter().any(|r| r.contains(text)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the view never showed {text}; it shows: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn light_look() -> Look {
    Look {
        theme: builtin("kimbo-light").expect("built in"),
        ..Look::builtin_default()
    }
}

/// The shortcut gpui puts on the menu item `menu` > `title`.
fn menu_shortcut(cx: &mut TestAppContext, menu: &str, title: &str) -> Option<String> {
    cx.update(|cx| {
        let menus = cx.get_menus().expect("menus");
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let found = menus
            .into_iter()
            .find(|m| m.name.as_ref() == menu)
            .unwrap_or_else(|| panic!("no {menu} menu"));
        found
            .items
            .iter()
            .find_map(|item| match item {
                OwnedMenuItem::Action { name, action, .. } if name == title => {
                    Some(keymap.bindings_for_action(action.as_ref()).next().map(|b| {
                        b.keystrokes()
                            .iter()
                            .map(|k| k.unparse(OperatingSystem::Mac))
                            .collect::<Vec<_>>()
                            .join(" ")
                    }))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {menu} > {title}"))
    })
}

fn mac(chord: &'static str) -> String {
    Keystroke::parse(chord)
        .expect("keystroke")
        .unparse(OperatingSystem::Mac)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[gpui::test]
async fn first_change_writes_only_the_own_folder(cx: &mut TestAppContext) {
    let home = new_home();
    write_legacy(
        &home,
        "config.toml",
        "[theme]\nname = \"ocean-less\"\n\n[font]\nfamily = \"Fira Code\"\nsize = 13.0\n\n[toast]\nposition = \"top\"\n",
    );
    write_legacy(&home, "ui-prefs.json", "{\"density\":\"roomy\"}");
    let before = snapshot(&legacy(&home));
    install(cx, &home);

    update(cx, |s| s.config.cursor.style = "bar".into());
    wait_saved(cx);
    let config = own_config(&home);
    assert_eq!(config.cursor.style, "bar");
    assert_eq!(config.font.family, "Fira Code", "today's font came along");
    assert_eq!(config.font.size, 13.0);
    assert_eq!(config.toast.position, "top");
    assert_eq!(config.theme.name, "ocean-less");
    assert!(
        !own(&home).join("ui-prefs.json").exists(),
        "prefs did not change, so they were not written"
    );

    update(cx, |s| s.prefs.bell_sound = true);
    wait_saved(cx);
    let prefs = own_prefs(&home);
    assert_eq!(prefs["density"], "roomy");
    assert_eq!(prefs["bellSound"], true);
    assert_eq!(snapshot(&legacy(&home)), before, "today's folder changed");
}

#[gpui::test]
async fn theme_change_recolours_every_window(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (a, mut avcx) = open(cx).await;
    let (b, mut bvcx) = open(cx).await;
    let _ = a;

    update(cx, |s| s.config.theme.name = "kimbo-light".into());
    draw(&mut avcx);
    draw(&mut bvcx);
    assert_eq!(
        cx.read(|cx| look::current(cx).theme.slug.clone()),
        "kimbo-light"
    );
    let light = light_look();
    let bar = b
        .update(&mut bvcx, |root, _, cx| {
            root.title_bar().read(cx).background()
        })
        .expect("window B");
    assert_eq!(bar, light.rgba(TokenKey::Chrome), "B's title bar is light");
    let bg = light.theme.tokens.bg;
    for view in views(&mut bvcx, b) {
        let colors = bvcx.update(|_, cx| view.read(cx).colors().background);
        assert_eq!(
            (colors.r, colors.g, colors.b),
            (bg.r, bg.g, bg.b),
            "B's terminal is light"
        );
    }
    wait_saved(cx);
    assert_eq!(own_config(&home).theme.name, "kimbo-light");
}

#[gpui::test]
async fn font_change_reaches_every_pane_in_every_window(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (a, mut avcx) = open(cx).await;
    avcx.simulate_keystrokes("cmd-d");
    settle(&mut avcx);
    let (b, mut bvcx) = open(cx).await;
    let a_views = views(&mut avcx, a);
    assert_eq!(a_views.len(), 2, "setup: A has two panes");
    let b_views = views(&mut bvcx, b);
    let cell_before = bvcx.update(|_, cx| b_views[0].read(cx).cell_size());
    let grid_before = bvcx.update(|_, cx| b_views[0].read(cx).pane().engine().size());

    update(cx, |s| s.config.font.size = 18.0);
    draw(&mut avcx);
    draw(&mut bvcx);
    for view in a_views.iter() {
        let size = avcx.update(|_, cx| view.read(cx).font().size);
        assert_eq!(size, 18.0, "every pane of A");
    }
    let (size, cell, grid) = bvcx.update(|_, cx| {
        let v = b_views[0].read(cx);
        (v.font().size, v.cell_size(), v.pane().engine().size())
    });
    assert_eq!(size, 18.0, "B's pane");
    assert!(
        cell.width > cell_before.width && cell.height > cell_before.height,
        "B's cells grew: {cell_before:?} -> {cell:?}"
    );
    assert_eq!(grid, grid_before, "the grid keeps its size in cells");
}

#[gpui::test]
async fn opacity_and_mascot_apply_live(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (_a, mut avcx) = open(cx).await;
    let (_b, mut bvcx) = open(cx).await;

    update(cx, |s| s.prefs.background_opacity = 40);
    assert!((cx.read(|cx| look::current(cx).opacity) - 0.4).abs() < 1e-6);

    assert!(bvcx.debug_bounds("mascot-badge").is_some(), "setup: shown");
    update(cx, |s| s.config.kimbo.enabled = false);
    draw(&mut avcx);
    draw(&mut bvcx);
    assert!(avcx.debug_bounds("mascot-badge").is_none(), "gone in A");
    assert!(bvcx.debug_bounds("mascot-badge").is_none(), "gone in B");

    update(cx, |s| {
        s.config.kimbo.enabled = true;
        s.config.kimbo.corner = "top_left".into();
    });
    for vcx in [&mut avcx, &mut bvcx] {
        draw(vcx);
        let badge = vcx.debug_bounds("mascot-badge").expect("shown again");
        let size = vcx.update(|window, _| window.viewport_size());
        assert!(
            badge.origin.x < size.width / 2.0 && badge.origin.y < size.height / 2.0,
            "the badge sits top left: {badge:?} in {size:?}"
        );
    }
}

#[gpui::test]
async fn terminal_options_reach_hidden_tabs(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (h, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t");
    settle(&mut vcx);
    vcx.simulate_keystrokes("cmd-1");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, h), 2);
    let hidden = h
        .update(&mut vcx, |root, _, _| root.tabs().view(1).clone())
        .expect("window");

    update(cx, |s| {
        s.config.cursor.style = "underline".into();
        s.config.scrollback.lines = 2000;
    });
    vcx.run_until_parked();
    let options = vcx.update(|_, cx| hidden.read(cx).options().clone());
    assert_eq!(options.cursor_shape, CursorShape::Underline, "hidden tab");
    assert_eq!(options.scrollback_lines, 2000);

    vcx.simulate_keystrokes("cmd-2");
    settle(&mut vcx);
    let options = vcx.update(|_, cx| hidden.read(cx).options().clone());
    assert_eq!(options.cursor_shape, CursorShape::Underline, "once shown");
    assert_eq!(options.scrollback_lines, 2000);
}

#[gpui::test]
async fn default_shell_applies_to_new_panes_only(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let fakesh = home.join("fakesh");
    std::fs::write(&fakesh, "#!/bin/sh\necho FAKE\nexec /bin/sh \"$@\"\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fakesh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (h, mut vcx) = open(cx).await;
    let first = front_view(&mut vcx, h);

    update(cx, |s| {
        s.config.general.default_shell = fakesh.display().to_string()
    });
    vcx.simulate_keystrokes("cmd-t");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, h), 2);
    let second = front_view(&mut vcx, h);
    wait_shown(&mut vcx, &second, "FAKE");
    assert!(
        !shown(&mut vcx, &first).iter().any(|r| r.contains("FAKE")),
        "the open pane keeps its shell"
    );
}

#[gpui::test]
async fn keybindings_in_settings_drive_the_keymap(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (h, mut vcx) = open(cx).await;

    update(cx, |s| {
        s.config.keybindings.bindings =
            HashMap::from([("new_tab".to_string(), "cmd-alt-t".to_string())]);
    });
    vcx.simulate_keystrokes("cmd-alt-t");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, h), 2, "cmd-alt-t opens a tab");
    vcx.simulate_keystrokes("cmd-t");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, h), 2, "cmd-t no longer does");
    assert_eq!(menu_shortcut(cx, "File", "New Tab"), Some(mac("cmd-alt-t")));
    wait_saved(cx);
    assert_eq!(
        own_config(&home)
            .keybindings
            .bindings
            .get("new_tab")
            .map(String::as_str),
        Some("cmd-alt-t")
    );
}

#[gpui::test]
async fn burst_of_changes_lands_the_last_one(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let mut last = 0.0;
    for i in 0..50 {
        last = 8.0 + 0.5 * f64::from(i);
        update(cx, |s| s.config.font.size = last);
    }
    wait_saved(cx);
    assert_eq!(own_config(&home).font.size, last);
    assert!(cx.read(store::saves_run) <= 50);
}

#[gpui::test]
async fn reset_writes_defaults_and_applies_them(cx: &mut TestAppContext) {
    let home = new_home();
    write_legacy(&home, "config.toml", "[theme]\nname = \"kimbo-light\"\n");
    let before = snapshot(&legacy(&home));
    install(cx, &home);
    let (h, mut vcx) = open(cx).await;
    update(cx, |s| {
        s.config.theme.name = "kimbo-light".into();
        s.config.font.size = 20.0;
        s.config.keybindings.bindings =
            HashMap::from([("new_tab".to_string(), "cmd-alt-t".to_string())]);
        s.prefs.density = Density::Roomy;
    });
    wait_saved(cx);

    cx.update(store::reset);
    wait_saved(cx);
    let mut want = Settings::defaults();
    want.config.general.default_shell =
        cx.read(|cx| settings::current(cx).config.general.default_shell.clone());
    assert!(cx.read(|cx| settings::current(cx) == &want), "defaults");
    let (slug, font) = cx.read(|cx| {
        let l = look::current(cx);
        (l.theme.slug.clone(), l.font.clone())
    });
    assert_eq!(slug, "kimbo-dark");
    assert_eq!((font.family.as_str(), font.size), ("Geist Mono", 12.5));
    vcx.simulate_keystrokes("cmd-t");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, h), 2, "cmd-t opens a tab again");
    let config = own_config(&home);
    assert_eq!(config.theme.name, "kimbo-dark");
    assert_eq!(config.font.size, 12.5);
    assert!(config.keybindings.bindings.is_empty());
    assert_eq!(own_prefs(&home)["density"], "comfortable");
    assert_eq!(snapshot(&legacy(&home)), before, "today's folder changed");
}

#[gpui::test]
async fn unwritable_own_folder_toasts_once_and_keeps_live_value(cx: &mut TestAppContext) {
    let home = new_home();
    write_legacy(&home, "config.toml", "[font]\nsize = 13.0\n");
    let before = snapshot(&legacy(&home));
    install(cx, &home);
    let (h, mut vcx) = open(cx).await;
    // The own folder is a file: every write fails.
    std::fs::write(own(&home), "blocker").unwrap();

    update(cx, |s| s.config.theme.name = "kimbo-light".into());
    wait_saved(cx);
    update(cx, |s| s.config.cursor.style = "bar".into());
    wait_saved(cx);
    draw(&mut vcx);
    assert_eq!(
        cx.read(|cx| look::current(cx).theme.slug.clone()),
        "kimbo-light"
    );
    let front = front_view(&mut vcx, h);
    let shape = vcx.update(|_, cx| front.read(cx).options().cursor_shape);
    assert_eq!(shape, CursorShape::Bar, "applied live");
    let toasts = h.update(&mut vcx, |root, _, _| root.toasts()).unwrap();
    assert_eq!(
        toasts.len(),
        1,
        "one toast for two failed saves: {toasts:?}"
    );
    assert_eq!(toasts[0].kind, ToastKind::Error);
    assert_eq!(toasts[0].message, "Couldn't save settings");
    assert!(toasts[0].detail.as_deref().is_some_and(|d| !d.is_empty()));
    assert_eq!(snapshot(&legacy(&home)), before, "today's folder changed");

    std::fs::remove_file(own(&home)).unwrap();
    update(cx, |s| s.config.scrollback.lines = 3000);
    wait_saved(cx);
    let config = own_config(&home);
    assert_eq!(config.theme.name, "kimbo-light");
    assert_eq!(config.cursor.style, "bar");
    assert_eq!(config.scrollback.lines, 3000);
    assert_eq!(config.font.size, 13.0);
    let toasts = h.update(&mut vcx, |root, _, _| root.toasts()).unwrap();
    assert_eq!(toasts.len(), 1, "no new toast: {toasts:?}");
    assert_eq!(snapshot(&legacy(&home)), before, "today's folder changed");
}

#[test]
fn launch_open_mode_picks_the_first_tabs() {
    let home = new_home();
    let _cleanup = TempHome(home.clone());
    let dirs: Vec<PathBuf> = ["a", "b", "c"].iter().map(|d| home.join(d)).collect();
    for d in &dirs {
        std::fs::create_dir_all(d).unwrap();
    }
    let session = BridgeSession {
        version: 1,
        windows: [(
            "main".to_string(),
            WindowSession {
                tabs: dirs
                    .iter()
                    .map(|d| TabSession {
                        cwd: d.display().to_string(),
                        name: "t".into(),
                        user_name: None,
                    })
                    .collect(),
                active_index: 1,
                saved_at: 0,
            },
        )]
        .into_iter()
        .collect(),
    };
    write_legacy(
        &home,
        "session.json",
        &serde_json::to_string(&session).unwrap(),
    );
    let data = DataPaths::from_home(&home);
    let base = model::load(&data).settings;
    let with = |startup: OpenOnLaunch, last: Option<PathBuf>| {
        let mut s = base.clone();
        s.prefs.startup = startup;
        s.prefs.last_workspace = last;
        Startup::load(data.clone(), &s).tabs
    };
    assert_eq!(with(OpenOnLaunch::Home, None), vec![None]);
    let proj = home.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    assert_eq!(
        with(OpenOnLaunch::Workspace, Some(proj.clone())),
        vec![Some(proj)]
    );
    assert_eq!(
        with(OpenOnLaunch::Workspace, Some(home.join("gone"))),
        vec![None]
    );
    assert_eq!(
        with(OpenOnLaunch::Last, None),
        dirs.into_iter().map(Some).collect::<Vec<_>>()
    );
}

#[gpui::test]
async fn opening_a_project_records_the_last_workspace(cx: &mut TestAppContext) {
    let home = new_home();
    std::fs::create_dir_all(home.join("code-a/alpha/.git")).unwrap();
    std::fs::create_dir_all(home.join("code-a/beta")).unwrap();
    std::fs::write(home.join("code-a/beta/Cargo.toml"), "[package]\n").unwrap();
    write_legacy(
        &home,
        "config.toml",
        "[workspace]\nscan_dirs = [\"~/code-a\"]\nauto_detect = false\n",
    );
    install(cx, &home);
    cx.update(|cx| {
        cx.set_global(ProjectSource {
            home: home.clone(),
            paths: DataPaths::from_home(&home),
        })
    });
    let (h, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-o");
    vcx.run_until_parked();
    vcx.simulate_input("bet");
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, h), 2, "the project opened");
    let want = home.join("code-a/beta");
    assert_eq!(
        cx.read(|cx| settings::current(cx).prefs.last_workspace.clone()),
        Some(want.clone())
    );
    wait_saved(cx);
    assert_eq!(
        own_prefs(&home)["lastWorkspace"],
        want.display().to_string()
    );
}

/// A change made inside a window's own handler (the theme cycle, the
/// palette, the Settings dialog) reaches that window too, not only the
/// others: per-window values follow the store from each window's
/// observer.
#[gpui::test]
async fn toast_position_changed_inside_a_window_reaches_that_window(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (a, mut avcx) = open(cx).await;
    let (b, mut bvcx) = open(cx).await;
    let position = |vcx: &mut VisualTestContext, h: WindowHandle<KimboWindow>| -> ToastPosition {
        h.update(vcx, |root, _, _| root.toast_position()).unwrap()
    };
    assert_eq!(position(&mut avcx, a), ToastPosition::Bottom);

    a.update(&mut avcx, |_, _, cx| {
        settings::update(cx, |s| s.config.toast.position = "top".into())
    })
    .unwrap();
    draw(&mut avcx);
    draw(&mut bvcx);
    assert_eq!(
        position(&mut avcx, a),
        ToastPosition::Top,
        "the window that changed it"
    );
    assert_eq!(
        position(&mut bvcx, b),
        ToastPosition::Top,
        "the other window"
    );
    wait_saved(cx);
}

/// Quit after a failed save writes the file again, even with no write
/// pending.
#[gpui::test]
async fn flush_rewrites_a_file_whose_save_failed(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (_h, mut vcx) = open(cx).await;
    std::fs::write(own(&home), "blocker").unwrap();
    update(cx, |s| s.config.scrollback.lines = 5000);
    wait_saved(cx);
    draw(&mut vcx);
    std::fs::remove_file(own(&home)).unwrap();

    cx.read(store::flush_blocking);
    assert_eq!(own_config(&home).scrollback.lines, 5000);
}

// ---------------------------------------------------------------------------
// Hot reload: a real watcher on real files
// ---------------------------------------------------------------------------

const RELOAD_WITHIN: Duration = Duration::from_secs(3);

/// Runs the app (and the real watcher's thread) until `cond` holds,
/// failing after `within`.
fn wait_for(
    cx: &mut TestAppContext,
    within: Duration,
    what: &str,
    mut cond: impl FnMut(&mut TestAppContext) -> bool,
) {
    let deadline = Instant::now() + within;
    loop {
        cx.run_until_parked();
        if cond(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "{what} within {within:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn start_watch(cx: &mut TestAppContext) {
    cx.update(settings::watch::start);
}

fn write_own(home: &Path, rel: &str, text: &str) {
    std::fs::create_dir_all(own(home)).unwrap();
    std::fs::write(own(home).join(rel), text).expect("own file");
}

fn toasts_of(cx: &mut TestAppContext, h: WindowHandle<KimboWindow>) -> Vec<ToastInfo> {
    h.update(cx, |root, _, _| root.toasts())
        .expect("window open")
}

fn theme(cx: &mut TestAppContext) -> String {
    cx.read(|cx| look::current(cx).theme.slug.clone())
}

#[gpui::test]
async fn editing_own_config_applies_in_every_window(cx: &mut TestAppContext) {
    let home = new_home();
    let before = snapshot(&legacy(&home));
    install(cx, &home);
    let (a, _avcx) = open(cx).await;
    let (b, mut bvcx) = open(cx).await;
    start_watch(cx);

    write_own(
        &home,
        "config.toml",
        "[theme]\nname = \"kimbo-light\"\n\n[font]\nsize = 16.0\n\n[toast]\nposition = \"top\"\n\n[keybindings.bindings]\nnew_tab = \"cmd-alt-t\"\n",
    );
    wait_for(cx, RELOAD_WITHIN, "the light theme", |cx| {
        theme(cx) == "kimbo-light"
    });
    let b_views = views(&mut bvcx, b);
    wait_for(cx, RELOAD_WITHIN, "B's views at 16", |cx| {
        b_views
            .iter()
            .all(|v| cx.read(|cx| v.read(cx).font().size) == 16.0)
    });
    let position = b.update(cx, |root, _, _| root.toast_position()).unwrap();
    assert_eq!(position, ToastPosition::Top, "B's toasts at the top");
    bvcx.simulate_keystrokes("cmd-alt-t");
    settle(&mut bvcx);
    assert_eq!(tab_count(&mut bvcx, b), 2, "cmd-alt-t opens a tab in B");
    assert!(toasts_of(cx, a).is_empty(), "no toast in A");
    assert!(toasts_of(cx, b).is_empty(), "no toast in B");
    assert_eq!(snapshot(&legacy(&home)), before, "today's folder changed");
}

#[gpui::test]
async fn editing_todays_config_applies_while_no_own_file_exists(cx: &mut TestAppContext) {
    let home = new_home();
    write_legacy(&home, "config.toml", "[cursor]\nstyle = \"block\"\n");
    install(cx, &home);
    let (a, mut avcx) = open(cx).await;
    let (b, mut bvcx) = open(cx).await;
    start_watch(cx);

    let text = "[cursor]\nstyle = \"bar\"\n";
    write_legacy(&home, "config.toml", text);
    let all: Vec<_> = views(&mut avcx, a)
        .into_iter()
        .chain(views(&mut bvcx, b))
        .collect();
    wait_for(cx, RELOAD_WITHIN, "a bar cursor in every view", |cx| {
        all.iter()
            .all(|v| cx.read(|cx| v.read(cx).options().cursor_shape) == CursorShape::Bar)
    });
    assert!(!own(&home).join("config.toml").exists(), "nothing saved");
    assert_eq!(
        std::fs::read(legacy(&home).join("config.toml")).unwrap(),
        text.as_bytes(),
        "today's file holds only what the test wrote"
    );
}

#[gpui::test]
async fn deleting_own_config_falls_back_to_todays(cx: &mut TestAppContext) {
    let home = new_home();
    write_legacy(&home, "config.toml", "[theme]\nname = \"kimbo-light\"\n");
    write_own(&home, "config.toml", "[theme]\nname = \"kimbo-dark\"\n");
    let before = snapshot(&legacy(&home));
    install(cx, &home);
    let (_a, _avcx) = open(cx).await;
    assert_eq!(theme(cx), "kimbo-dark", "setup: the own file wins");
    start_watch(cx);

    std::fs::remove_file(own(&home).join("config.toml")).unwrap();
    wait_for(cx, RELOAD_WITHIN, "today's light theme", |cx| {
        theme(cx) == "kimbo-light"
    });
    assert_eq!(snapshot(&legacy(&home)), before, "today's folder changed");
}

/// An editor that saves by renaming a new file over config.toml: that edit
/// applies, and so does a later in-place write to the new file (the watch
/// follows the file that is there now, not the one renamed away).
#[gpui::test]
async fn edit_saved_by_rename_then_written_in_place_applies(cx: &mut TestAppContext) {
    let home = new_home();
    write_own(&home, "config.toml", "[scrollback]\nlines = 5000\n");
    install(cx, &home);
    let (_a, _avcx) = open(cx).await;
    start_watch(cx);

    let tmp = own(&home).join("config.toml.swp");
    std::fs::write(&tmp, "[scrollback]\nlines = 6000\n").unwrap();
    std::fs::rename(&tmp, own(&home).join("config.toml")).unwrap();
    wait_for(cx, RELOAD_WITHIN, "the renamed-in edit", |cx| {
        cx.read(|cx| settings::current(cx).config.scrollback.lines) == 6000
    });

    write_own(&home, "config.toml", "[scrollback]\nlines = 7000\n");
    wait_for(
        cx,
        RELOAD_WITHIN,
        "the in-place edit of the new file",
        |cx| cx.read(|cx| settings::current(cx).config.scrollback.lines) == 7000,
    );
}

#[gpui::test]
async fn editing_ui_prefs_applies(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (_a, _avcx) = open(cx).await;
    start_watch(cx);

    write_own(&home, "ui-prefs.json", "{\"backgroundOpacity\":30}");
    wait_for(cx, RELOAD_WITHIN, "opacity 0.3", |cx| {
        (cx.read(|cx| look::current(cx).opacity) - 0.3).abs() < 1e-6
    });
}

/// Review Focus 1: the store's own saves come back as file events; none
/// of them may put an older value back or show a toast.
#[gpui::test]
async fn own_writes_never_revert_newer_changes(cx: &mut TestAppContext) {
    let home = new_home();
    install(cx, &home);
    let (a, _avcx) = open(cx).await;
    let (b, _bvcx) = open(cx).await;
    start_watch(cx);

    // The first half lands as it goes (and comes back as file events);
    // the second half stays queued, so the files hold older saves of the
    // store's while newer ones are on their way.
    for i in 0..30u8 {
        update(cx, |s| {
            s.config.cursor.blink = i % 2 == 0;
            // Every save's bytes differ, so an old one on disk is not
            // among the last few the store remembers writing.
            s.config.scrollback.lines = 1000 * (usize::from(i) + 1);
            if (10..20).contains(&i) {
                s.prefs.background_opacity = (i - 9) * 10;
            }
        });
        if i < 15 {
            cx.run_until_parked();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // The worst moment for a reload: right now, before those saves ran.
    cx.update(settings::watch::reload);
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        cx.run_until_parked();
        let (blink, lines, opacity) = cx.read(|cx| {
            let s = settings::current(cx);
            (
                s.config.cursor.blink,
                s.config.scrollback.lines,
                s.prefs.background_opacity,
            )
        });
        assert!(!blink, "cursor.blink went back to true");
        assert_eq!(lines, 30_000, "scrollback went back");
        assert_eq!(opacity, 100, "opacity went back");
        assert!(toasts_of(cx, a).is_empty(), "a toast in A");
        assert!(toasts_of(cx, b).is_empty(), "a toast in B");
        std::thread::sleep(Duration::from_millis(20));
    }
    wait_saved(cx);
    assert!(!own_config(&home).cursor.blink);
    assert_eq!(own_config(&home).scrollback.lines, 30_000);
    assert_eq!(own_prefs(&home)["backgroundOpacity"], 100);
}

/// Review Focus 2: a config.toml that does not parse keeps the settings in
/// effect, toasts once per broken content, and is kept as config.toml.bak
/// before the store overwrites it.
#[gpui::test]
async fn broken_config_keeps_last_good_and_is_backed_up(cx: &mut TestAppContext) {
    let home = new_home();
    write_own(&home, "config.toml", "[theme]\nname = \"kimbo-light\"\n");
    let before = snapshot(&legacy(&home));
    install(cx, &home);
    let (a, _avcx) = open(cx).await;
    start_watch(cx);
    assert_eq!(theme(cx), "kimbo-light", "setup");

    let broken = "[theme\nname=";
    write_own(&home, "config.toml", broken);
    wait_for(cx, RELOAD_WITHIN, "the error toast", |cx| {
        !toasts_of(cx, a).is_empty()
    });
    let toasts = toasts_of(cx, a);
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert_eq!(toasts[0].kind, ToastKind::Error);
    assert_eq!(toasts[0].message, "Couldn't read config.toml");
    assert!(
        toasts[0]
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("line")),
        "the detail names the line: {toasts:?}"
    );
    assert_eq!(theme(cx), "kimbo-light", "the last good settings stay");

    // The same broken bytes again: no second toast.
    write_own(&home, "config.toml", broken);
    let quiet = Instant::now() + Duration::from_secs(1);
    while Instant::now() < quiet {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(toasts_of(cx, a).len(), 1, "one toast per broken content");

    // Fixed: applied, no new toast.
    write_own(
        &home,
        "config.toml",
        "[theme]\nname = \"kimbo-light\"\n\n[font]\nsize = 15.0\n",
    );
    wait_for(cx, RELOAD_WITHIN, "font size 15", |cx| {
        cx.read(|cx| settings::current(cx).config.font.size) == 15.0
    });
    assert_eq!(toasts_of(cx, a).len(), 1, "no toast for a good file");

    // Broken again, then a change from the app: the broken text is kept
    // before the save replaces it.
    let broken_again = "[font\nsize = 15";
    write_own(&home, "config.toml", broken_again);
    wait_for(cx, RELOAD_WITHIN, "a toast for the new broken text", |cx| {
        toasts_of(cx, a).len() == 2
    });
    update(cx, |s| s.config.cursor.style = "bar".into());
    wait_saved(cx);
    assert_eq!(
        std::fs::read(own(&home).join("config.toml.bak")).unwrap(),
        broken_again.as_bytes()
    );
    let config = own_config(&home);
    assert_eq!(config.cursor.style, "bar");
    assert_eq!(config.font.size, 15.0, "the last good settings were saved");
    assert_eq!(snapshot(&legacy(&home)), before, "today's folder changed");
}

#[gpui::test]
async fn broken_config_at_launch_toasts_and_is_backed_up(cx: &mut TestAppContext) {
    let home = new_home();
    let broken = "[theme\nname=";
    write_own(&home, "config.toml", broken);
    install(cx, &home);
    let (a, _avcx) = open(cx).await;
    let (b, _bvcx) = open(cx).await;
    start_watch(cx);

    let toasts = toasts_of(cx, a);
    assert_eq!(toasts.len(), 1, "the first window shows it: {toasts:?}");
    assert_eq!(toasts[0].kind, ToastKind::Error);
    assert_eq!(toasts[0].message, "Couldn't read config.toml");
    assert!(toasts[0]
        .detail
        .as_deref()
        .is_some_and(|d| d.contains("line")));
    assert!(toasts_of(cx, b).is_empty(), "once, not in every window");
    let mut want = Settings::defaults();
    want.config.general.default_shell =
        cx.read(|cx| settings::current(cx).config.general.default_shell.clone());
    assert!(cx.read(|cx| settings::current(cx) == &want), "defaults");

    update(cx, |s| s.config.cursor.style = "bar".into());
    wait_saved(cx);
    assert_eq!(
        std::fs::read(own(&home).join("config.toml.bak")).unwrap(),
        broken.as_bytes()
    );
    assert_eq!(own_config(&home).cursor.style, "bar");
    // The store's own save comes back as an event: no toast, no change.
    let quiet = Instant::now() + Duration::from_millis(600);
    while Instant::now() < quiet {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(toasts_of(cx, a).len(), 1);
    assert_eq!(
        cx.read(|cx| settings::current(cx).config.cursor.style.clone()),
        "bar"
    );
}

/// After a failed save the own config.toml holds older bytes (here a hand
/// edit the store never wrote). An event on ui-prefs.json alone must not
/// reload that stale config over the newer setting still waiting to be
/// saved.
#[gpui::test]
async fn failed_save_is_not_reverted_by_a_reload(cx: &mut TestAppContext) {
    let home = new_home();
    write_own(&home, "config.toml", "[scrollback]\nlines = 5000\n");
    install(cx, &home);
    let (_h, _vcx) = open(cx).await;
    assert_eq!(
        cx.read(|cx| settings::current(cx).config.scrollback.lines),
        5000
    );
    // A folder where the save's temp file goes: only config.toml fails.
    let blocker = own(&home).join(format!(".config.toml.{}.tmp", std::process::id()));
    std::fs::create_dir_all(&blocker).unwrap();
    update(cx, |s| s.config.scrollback.lines = 7000);
    wait_saved(cx);
    assert_eq!(own_config(&home).scrollback.lines, 5000, "the save failed");
    start_watch(cx);

    write_own(&home, "ui-prefs.json", r#"{"density":"roomy"}"#);
    wait_for(cx, RELOAD_WITHIN, "ui-prefs.json reloaded", |cx| {
        cx.read(|cx| settings::current(cx).prefs.density == Density::Roomy)
    });
    let end = Instant::now() + Duration::from_millis(600);
    while Instant::now() < end {
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| settings::current(cx).config.scrollback.lines),
            7000,
            "the stale config.toml came back"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_dir(&blocker).unwrap();
}

/// A failed save is retried with a backoff (1 s, then 2 s, ...) instead of
/// the hot reload looking at the file every 150 ms forever. Once the
/// retry lands, the file holds the setting and an outside edit applies.
#[gpui::test]
async fn failed_save_retries_with_backoff_then_honours_edits(cx: &mut TestAppContext) {
    let home = new_home();
    write_own(&home, "config.toml", "[scrollback]\nlines = 5000\n");
    install(cx, &home);
    let (_h, _vcx) = open(cx).await;
    let blocker = own(&home).join(format!(".config.toml.{}.tmp", std::process::id()));
    std::fs::create_dir_all(&blocker).unwrap();
    update(cx, |s| s.config.scrollback.lines = 7000);
    wait_saved(cx);
    assert_eq!(own_config(&home).scrollback.lines, 5000, "the save failed");
    let runs = cx.read(store::saves_run);
    start_watch(cx);

    // An event wakes the hot reload; with the save failed it must not keep
    // polling the file every 150 ms.
    write_own(&home, "ui-prefs.json", r#"{"density":"roomy"}"#);
    wait_for(cx, RELOAD_WITHIN, "ui-prefs.json reloaded", |cx| {
        cx.read(|cx| settings::current(cx).prefs.density == Density::Roomy)
    });
    let passes = cx.read(store::reloads_run);
    let end = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < end {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    let more = cx.read(store::reloads_run) - passes;
    assert!(
        more <= 2,
        "{more} reload passes in 1.5 s with a failed save"
    );

    // The backoff: one retry after 1 s, the next one 2 s later.
    cx.executor().advance_clock(Duration::from_millis(1050));
    wait_saved(cx);
    assert_eq!(cx.read(store::saves_run), runs + 1, "first retry after 1 s");
    cx.executor().advance_clock(Duration::from_millis(1000));
    wait_saved(cx);
    assert_eq!(cx.read(store::saves_run), runs + 1, "no retry 1 s later");
    cx.executor().advance_clock(Duration::from_millis(1050));
    wait_saved(cx);
    assert_eq!(
        cx.read(store::saves_run),
        runs + 2,
        "second retry 2 s later"
    );
    assert_eq!(own_config(&home).scrollback.lines, 5000, "still blocked");

    // Unblocked: the next retry (4 s later) lands.
    std::fs::remove_dir(&blocker).unwrap();
    cx.executor().advance_clock(Duration::from_millis(4050));
    wait_saved(cx);
    assert_eq!(cx.read(store::saves_run), runs + 3);
    assert_eq!(own_config(&home).scrollback.lines, 7000, "the retry landed");
    assert_eq!(
        cx.read(|cx| settings::current(cx).config.scrollback.lines),
        7000
    );

    // The file is clean again: an outside edit applies.
    write_own(&home, "config.toml", "[scrollback]\nlines = 9000\n");
    wait_for(cx, RELOAD_WITHIN, "the outside edit", |cx| {
        cx.read(|cx| settings::current(cx).config.scrollback.lines) == 9000
    });
}
