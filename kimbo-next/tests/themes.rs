//! The installed theme grid on Settings > Appearance, on the gpui test
//! platform: every installed theme as a card, search and the Dark / Light
//! filter, picking a card in one window and seeing it in another, the
//! two-click uninstall and the author link; then the community gallery
//! (over a `FakeCatalog` with the fixture index: dracula, forest,
//! catppuccin-latte), Import from file and Create theme.
//!
//! Every test installs the settings store and the theme library on a
//! temporary `HOME` holding two own themes (`forest`, dark, by
//! RubenNunez, green accent; `lightroot`, light) and one in today's
//! folder (`nord`). Panes run a real `/bin/sh` (`TerminalLaunch::
//! isolated_sh`). The assertions read what the user sees: where the cards
//! are drawn, which cards are drawn, the files on disk, the colour the
//! other window's terminal paints.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, Bounds, Entity, Modifiers, Pixels, Rgba, TestAppContext, VisualTestContext,
    WindowHandle,
};
use kimbo_next::data::DataPaths;
use kimbo_next::settings::model::ThemePickerMode;
use kimbo_next::settings_ui::{SettingsPage, SettingsView};
use kimbo_next::themes::catalog::{self, FakeCatalog};
use kimbo_next::themes::library::ThemeLibrary;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// Every theme the grid lists, in its order.
const ALL: [&str; 7] = [
    "kimbo-dark",
    "kimbo-light",
    "kimbo-classic-dark",
    "kimbo-classic-light",
    "forest",
    "lightroot",
    "nord",
];

const FOREST_BG: u32 = 0x1b2b1b;

struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn own_themes(home: &std::path::Path) -> std::path::PathBuf {
    home.join("Library/Application Support/kimbo-next/themes")
}

/// The three themes: two own, one in today's folder.
fn write_themes(home: &std::path::Path) {
    let own = own_themes(home);
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(
        own.join("forest.json"),
        format!(
            r##"{{"name":"Forest","base":"dark","author":"RubenNunez","version":"1.0","tokens":{{"bg":"#{FOREST_BG:06x}","accent":"#3fa34d"}}}}"##
        ),
    )
    .unwrap();
    std::fs::write(
        own.join("lightroot.json"),
        r##"{"name":"lightroot","base":"light","tokens":{"bg":"#f4f1ea"}}"##,
    )
    .unwrap();
    let legacy = home.join("Library/Application Support/kimbo/themes");
    std::fs::create_dir_all(&legacy).unwrap();
    let mut nord = kimbo_config::JsonTheme::builtin("kimbo-dark").expect("builtin theme");
    nord.name = "Nord".into();
    nord.theme_type = "dark".into();
    std::fs::write(
        legacy.join("nord.json"),
        serde_json::to_vec_pretty(&nord).unwrap(),
    )
    .unwrap();
}

/// The store and the theme library on a temporary `HOME` with the three
/// themes; returns the `HOME`.
fn install(cx: &mut TestAppContext) -> std::path::PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-themes-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("temp HOME");
    let home = home.canonicalize().expect("temp HOME resolves");
    write_themes(&home);
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(TempHome(home.clone()));
        let data = DataPaths::from_home(&home);
        kimbo_next::settings::store::install(cx, Some(data.clone()));
        ThemeLibrary::init(cx, data);
        let mut launch = TerminalLaunch::isolated_sh(home.clone());
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        launch.pane.command = Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "stty -echo; printf 'ready\\n'; cat".into(),
        ]);
        cx.set_global(launch);
    });
    home
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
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

fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

fn drawn(vcx: &mut VisualTestContext, name: &str) -> Option<Bounds<Pixels>> {
    draw(vcx);
    vcx.debug_bounds(selector(name.to_string()))
}

fn bounds(vcx: &mut VisualTestContext, name: &str) -> Bounds<Pixels> {
    drawn(vcx, name).unwrap_or_else(|| panic!("{name} was not drawn"))
}

fn wheel(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>, lines: f32) {
    vcx.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Lines(point(0.0, lines)),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw(vcx);
}

/// Scrolls the page until `name` lies inside the content's visible area
/// (inside its 32 px vertical padding) and returns its bounds.
fn reveal(vcx: &mut VisualTestContext, name: &str) -> Bounds<Pixels> {
    const PAD_Y: f32 = 32.0;
    for _ in 0..100 {
        let b = bounds(vcx, name);
        let c = bounds(vcx, "settings-content");
        if b.top() >= c.top() + px(PAD_Y) && b.bottom() <= c.bottom() - px(PAD_Y) {
            return b;
        }
        let lines = if b.bottom() > c.bottom() - px(PAD_Y) {
            -1.0
        } else {
            1.0
        };
        wheel(vcx, c.center(), lines);
    }
    panic!("{name} never scrolled into view");
}

fn click_at(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    vcx.simulate_click(at, Modifiers::none());
    settle(vcx);
}

fn click_on(vcx: &mut VisualTestContext, name: &str) {
    let b = reveal(vcx, name);
    click_at(vcx, b.center());
}

fn hover(vcx: &mut VisualTestContext, name: &str) {
    let b = reveal(vcx, name);
    vcx.simulate_mouse_move(b.center(), None, Modifiers::none());
    settle(vcx);
}

fn board_size(vcx: &mut VisualTestContext) {
    vcx.simulate_resize(gpui::size(px(1280.0), px(800.0)));
    settle(vcx);
}

fn settings(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Option<Entity<SettingsView>> {
    handle
        .update(vcx, |root, _, _| root.settings_view().cloned())
        .expect("window open")
}

/// Settings open at Appearance in the board's window size.
fn open_appearance(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<SettingsView> {
    board_size(vcx);
    handle
        .update(vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::Appearance), window, cx)
        })
        .unwrap();
    draw(vcx);
    settings(vcx, handle).expect("Settings is open")
}

fn value_shown(
    vcx: &mut VisualTestContext,
    view: &Entity<SettingsView>,
    label: &str,
) -> Option<String> {
    vcx.update(|_, cx| view.read(cx).value_shown(label, cx))
}

/// The theme cards drawn, of the ones the grid can list.
fn cards_drawn(vcx: &mut VisualTestContext) -> Vec<&'static str> {
    draw(vcx);
    ALL.into_iter()
        .filter(|slug| {
            vcx.debug_bounds(selector(format!("theme-card-{slug}")))
                .is_some()
        })
        .collect()
}

/// Clicks the search field and types `text` after clearing it.
fn search(vcx: &mut VisualTestContext, text: &str) {
    click_on(vcx, "theme-search");
    vcx.simulate_keystrokes("cmd-a backspace");
    if !text.is_empty() {
        vcx.simulate_input(text);
    }
    settle(vcx);
}

fn theme_slug(vcx: &mut VisualTestContext) -> String {
    vcx.update(|_, cx| kimbo_next::look::current(cx).theme.slug.clone())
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

fn wait_ready(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        let rows = vcx.update(|_, cx| view.read(cx).visible_text());
        if rows.iter().any(|r| r.contains("ready")) {
            return;
        }
        assert!(Instant::now() < deadline, "the shell never said ready");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn hex(c: u32) -> Rgba {
    gpui::rgb(c)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[gpui::test]
async fn grid_lists_all_installed_themes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    open_appearance(&mut vcx, handle);
    let mut placed: Vec<(f32, f32, &str)> = ALL
        .iter()
        .map(|slug| {
            let b = bounds(&mut vcx, &format!("theme-card-{slug}"));
            (f32::from(b.top()), f32::from(b.left()), *slug)
        })
        .collect();
    placed.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let order: Vec<&str> = placed.iter().map(|p| p.2).collect();
    assert_eq!(order, ALL, "reading order");
    // Three columns.
    assert_eq!(placed[0].0, placed[2].0);
    assert!(placed[3].0 > placed[0].0);
    assert_eq!(placed[3].1, placed[0].1);
}

#[gpui::test]
async fn search_and_filter_narrow_the_grid(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let terminal = front_view(&mut vcx, handle);
    wait_ready(&mut vcx, &terminal);
    let view = open_appearance(&mut vcx, handle);
    search(&mut vcx, "forest");
    assert_eq!(cards_drawn(&mut vcx), ["forest"]);
    assert_eq!(
        value_shown(&mut vcx, &view, "Search themes").as_deref(),
        Some("forest")
    );
    search(&mut vcx, "");
    assert_eq!(cards_drawn(&mut vcx), ALL);
    search(&mut vcx, "@ruben");
    assert_eq!(cards_drawn(&mut vcx), ["forest"]);
    search(&mut vcx, "green");
    assert_eq!(cards_drawn(&mut vcx), ["forest"], "its accent is green");
    search(&mut vcx, "");
    // The typing went to the field, never to the terminal.
    let rows = vcx.update(|_, cx| terminal.read(cx).visible_text());
    assert!(
        !rows
            .iter()
            .any(|r| r.contains("forest") || r.contains("ruben")),
        "the terminal received keys: {rows:#?}"
    );

    click_on(&mut vcx, "theme-filter");
    vcx.simulate_keystrokes("down down enter");
    settle(&mut vcx);
    assert_eq!(
        cards_drawn(&mut vcx),
        ["kimbo-light", "kimbo-classic-light", "lightroot"]
    );
    let mode = vcx.update(|_, cx| kimbo_next::settings::current(cx).prefs.theme_picker_mode);
    assert_eq!(mode, ThemePickerMode::Light);
    assert_eq!(
        value_shown(&mut vcx, &view, "Filter themes").as_deref(),
        Some("Light themes")
    );

    // Reopened, the filter is still Light; the query is not kept.
    vcx.simulate_keystrokes("cmd-,");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none(), "Settings closed");
    let view = open_appearance(&mut vcx, handle);
    assert_eq!(
        value_shown(&mut vcx, &view, "Filter themes").as_deref(),
        Some("Light themes")
    );
    assert_eq!(
        cards_drawn(&mut vcx),
        ["kimbo-light", "kimbo-classic-light", "lightroot"]
    );

    assert!(drawn(&mut vcx, "theme-empty").is_none());
    search(&mut vcx, "zzz");
    assert!(cards_drawn(&mut vcx).is_empty());
    let line = reveal(&mut vcx, "theme-empty");
    let grid = bounds(&mut vcx, "appearance-themes");
    assert_eq!(line.left(), grid.left(), "the line spans the grid");
    assert_eq!(line.right(), grid.right(), "the line spans the grid");
    assert_eq!(
        value_shown(&mut vcx, &view, "theme-empty").as_deref(),
        Some("No themes match your search.")
    );
}

#[gpui::test]
async fn clicking_a_card_applies_it_everywhere(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    open_appearance(&mut vcx_a, a);
    let b_view = open_appearance(&mut vcx_b, b);
    click_on(&mut vcx_a, "theme-card-forest");
    let name = vcx_a.update(|_, cx| kimbo_next::settings::current(cx).config.theme.name.clone());
    assert_eq!(name, "forest");
    assert_eq!(theme_slug(&mut vcx_b), "forest");
    settle(&mut vcx_b);
    let terminal_b = front_view(&mut vcx_b, b);
    let bg = vcx_b.update(|_, cx| terminal_b.read(cx).background());
    assert_eq!(bg, hex(FOREST_BG), "B's terminal paints Forest");
    assert_eq!(
        value_shown(&mut vcx_b, &b_view, "Theme").as_deref(),
        Some("forest"),
        "B's grid selects Forest"
    );
    assert!(drawn(&mut vcx_b, "theme-active:forest").is_some());

    // Keys: Tab to the Forest card, Space picks it back after a change.
    vcx_a.update(|_, cx| {
        kimbo_next::settings::update(cx, |s| s.config.theme.name = "kimbo-dark".into())
    });
    settle(&mut vcx_a);
    let view_a = settings(&mut vcx_a, a).unwrap();
    for _ in 0..40 {
        let focused = vcx_a.update(|window, cx| {
            view_a
                .read(cx)
                .focused_control(window, cx)
                .map(|s| s.to_string())
        });
        if focused.as_deref() == Some("Forest") {
            break;
        }
        vcx_a.simulate_keystrokes("tab");
        draw(&mut vcx_a);
    }
    vcx_a.simulate_keystrokes("space");
    settle(&mut vcx_a);
    assert_eq!(theme_slug(&mut vcx_a), "forest", "Space picks the card");
    assert!(settings(&mut vcx_a, a).is_some(), "Settings stays open");
}

#[gpui::test]
async fn uninstall_needs_two_clicks_within_three_seconds(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let view = open_appearance(&mut vcx_a, a);
    open_appearance(&mut vcx_b, b);
    let file = own_themes(&home).join("forest.json");

    assert!(drawn(&mut vcx_a, "theme-uninstall-forest").is_none());
    hover(&mut vcx_a, "theme-card-forest");
    let x = bounds(&mut vcx_a, "theme-uninstall-forest");
    let card = bounds(&mut vcx_a, "theme-card-forest");
    assert!(card.contains(&x.center()), "the X sits on its card");
    assert_eq!(x.size.width, px(20.0));
    assert_eq!(
        value_shown(&mut vcx_a, &view, "theme-uninstall-forest").as_deref(),
        Some("X")
    );
    click_at(&mut vcx_a, x.center());
    assert_eq!(
        value_shown(&mut vcx_a, &view, "theme-uninstall-forest").as_deref(),
        Some("Delete?")
    );
    let armed = bounds(&mut vcx_a, "theme-uninstall-forest");
    assert!(armed.size.width > px(20.0), "the Delete? pill: {armed:?}");
    assert!(file.exists(), "one click removes nothing");
    assert_eq!(
        theme_slug(&mut vcx_a),
        "kimbo-dark",
        "the X is not the card"
    );

    // Leaving the card keeps it armed; 3 s later it is an X again.
    hover(&mut vcx_a, "theme-card-kimbo-dark");
    assert_eq!(
        value_shown(&mut vcx_a, &view, "theme-uninstall-forest").as_deref(),
        Some("Delete?")
    );
    vcx_a.executor().advance_clock(Duration::from_millis(3100));
    settle(&mut vcx_a);
    hover(&mut vcx_a, "theme-card-forest");
    assert_eq!(
        value_shown(&mut vcx_a, &view, "theme-uninstall-forest").as_deref(),
        Some("X")
    );
    assert!(file.exists());

    // Two clicks within the time: gone, from disk and from both grids.
    let x = bounds(&mut vcx_a, "theme-uninstall-forest");
    click_at(&mut vcx_a, x.center());
    let x = bounds(&mut vcx_a, "theme-uninstall-forest");
    click_at(&mut vcx_a, x.center());
    assert!(!file.exists(), "the second click removes the file");
    assert!(!cards_drawn(&mut vcx_a).contains(&"forest"));
    settle(&mut vcx_b);
    assert!(
        !cards_drawn(&mut vcx_b).contains(&"forest"),
        "B's grid drops it too"
    );
    assert_eq!(theme_slug(&mut vcx_a), "kimbo-dark");

    // Today's folder and the built-ins offer no X.
    for slug in ["nord", "kimbo-dark", "kimbo-classic-light"] {
        hover(&mut vcx_a, &format!("theme-card-{slug}"));
        assert!(
            drawn(&mut vcx_a, &format!("theme-uninstall-{slug}")).is_none(),
            "{slug} shows an X"
        );
    }
    assert!(home
        .join("Library/Application Support/kimbo/themes/nord.json")
        .exists());
}

#[gpui::test]
async fn a_failed_uninstall_shows_an_error_toast(cx: &mut TestAppContext) {
    let home = install(cx);
    // lightroot becomes a link into a folder elsewhere: the remove refuses.
    let elsewhere = home.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let file = own_themes(&home).join("lightroot.json");
    std::fs::rename(&file, elsewhere.join("lightroot.json")).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("lightroot.json"), &file).unwrap();
    cx.update(ThemeLibrary::reload);
    let (a, mut vcx) = open(cx).await;
    open_appearance(&mut vcx, a);
    hover(&mut vcx, "theme-card-lightroot");
    let x = bounds(&mut vcx, "theme-uninstall-lightroot");
    click_at(&mut vcx, x.center());
    let x = bounds(&mut vcx, "theme-uninstall-lightroot");
    click_at(&mut vcx, x.center());
    let toasts = a
        .update(&mut vcx, |root, _, _| root.toasts())
        .expect("window open");
    let toast = toasts
        .iter()
        .find(|t| t.message == "Couldn't remove theme")
        .unwrap_or_else(|| panic!("no error toast: {toasts:?}"));
    assert_eq!(toast.kind, kimbo_next::toast::ToastKind::Error);
    assert!(toast.detail.is_some(), "the reason is shown");
    assert!(std::fs::symlink_metadata(&file).is_ok(), "the link stays");
    assert!(cards_drawn(&mut vcx).contains(&"lightroot"));
}

#[gpui::test]
async fn author_link_opens_github(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    open_appearance(&mut vcx, a);
    click_on(&mut vcx, "theme-author-forest");
    assert_eq!(
        vcx.opened_url().as_deref(),
        Some("https://github.com/RubenNunez")
    );
    assert_eq!(
        theme_slug(&mut vcx),
        "kimbo-dark",
        "the link is not the card"
    );
    // Built-ins without a GitHub login have no link.
    assert!(drawn(&mut vcx, "theme-author-lightroot").is_none());
}

/// Tabs until the page control labelled `label` has the keys.
fn tab_to(vcx: &mut VisualTestContext, view: &Entity<SettingsView>, label: &str) {
    for _ in 0..40 {
        let focused = vcx.update(|window, cx| {
            view.read(cx)
                .focused_control(window, cx)
                .map(|s| s.to_string())
        });
        if focused.as_deref() == Some(label) {
            return;
        }
        vcx.simulate_keystrokes("tab");
        draw(vcx);
    }
    panic!("Tab never reached {label}");
}

#[gpui::test]
async fn keyboard_uninstall_with_delete_on_a_focused_card(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_appearance(&mut vcx, a);
    let file = own_themes(&home).join("forest.json");
    // Keep the pointer off every card, so only the focus can show the X.
    vcx.simulate_mouse_move(point(px(1.0), px(1.0)), None, Modifiers::none());
    settle(&mut vcx);
    tab_to(&mut vcx, &view, "Forest");
    assert_eq!(
        value_shown(&mut vcx, &view, "theme-uninstall-forest").as_deref(),
        Some("X"),
        "a focused own card shows its X"
    );
    vcx.simulate_keystrokes("backspace");
    settle(&mut vcx);
    assert_eq!(
        value_shown(&mut vcx, &view, "theme-uninstall-forest").as_deref(),
        Some("Delete?"),
        "the first Delete arms it"
    );
    assert!(file.exists(), "one key removes nothing");
    vcx.simulate_keystrokes("delete");
    settle(&mut vcx);
    assert!(!file.exists(), "the second key removes the file");
    assert!(!cards_drawn(&mut vcx).contains(&"forest"));
    assert_eq!(theme_slug(&mut vcx), "kimbo-dark");

    // A built-in and a theme in today's folder offer nothing.
    for (label, slug) in [("Kimbo Dark", "kimbo-dark"), ("Nord", "nord")] {
        tab_to(&mut vcx, &view, label);
        assert!(value_shown(&mut vcx, &view, &format!("theme-uninstall-{slug}")).is_none());
        vcx.simulate_keystrokes("backspace");
        settle(&mut vcx);
        vcx.simulate_keystrokes("backspace");
        settle(&mut vcx);
        assert!(
            value_shown(&mut vcx, &view, &format!("theme-uninstall-{slug}")).is_none(),
            "{slug} shows an X"
        );
        assert!(cards_drawn(&mut vcx).contains(&slug));
    }
    assert!(home
        .join("Library/Application Support/kimbo/themes/nord.json")
        .exists());
}

/// The page control that has the keys.
fn focused(vcx: &mut VisualTestContext, view: &Entity<SettingsView>) -> Option<String> {
    draw(vcx);
    vcx.update(|window, cx| {
        view.read(cx)
            .focused_control(window, cx)
            .map(|s| s.to_string())
    })
}

/// Backspace arms the focused card, Delete removes it.
fn delete_focused(vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes("backspace");
    settle(vcx);
    vcx.simulate_keystrokes("delete");
    settle(vcx);
}

fn name_of(vcx: &mut VisualTestContext, slug: &str) -> String {
    vcx.update(|_, cx| {
        ThemeLibrary::installed(cx)
            .iter()
            .find(|t| t.slug == slug)
            .map(|t| t.name.clone())
            .expect("theme installed")
    })
}

#[gpui::test]
async fn keyboard_uninstall_moves_the_focus_to_a_neighbour(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_appearance(&mut vcx, a);
    vcx.simulate_mouse_move(point(px(1.0), px(1.0)), None, Modifiers::none());
    settle(&mut vcx);

    // The next card.
    tab_to(&mut vcx, &view, "Forest");
    delete_focused(&mut vcx);
    assert!(!own_themes(&home).join("forest.json").exists());
    assert_eq!(focused(&mut vcx, &view).as_deref(), Some("lightroot"));

    // The last card: the previous one.
    vcx.update(|_, cx| {
        kimbo_next::settings::update(cx, |s| s.prefs.theme_picker_mode = ThemePickerMode::Light)
    });
    settle(&mut vcx);
    assert_eq!(focused(&mut vcx, &view).as_deref(), Some("lightroot"));
    let previous = name_of(&mut vcx, "kimbo-classic-light");
    delete_focused(&mut vcx);
    assert!(!own_themes(&home).join("lightroot.json").exists());
    assert_eq!(focused(&mut vcx, &view), Some(previous));

    // The only card: the search field.
    vcx.update(|_, cx| {
        kimbo_next::settings::update(cx, |s| s.prefs.theme_picker_mode = ThemePickerMode::All);
        ThemeLibrary::install_bytes(
            cx,
            "moss",
            br##"{"name":"Moss","base":"dark","tokens":{"bg":"#203020"}}"##,
        )
        .expect("moss installs");
    });
    search(&mut vcx, "moss");
    assert_eq!(
        cards_drawn(&mut vcx),
        Vec::<&str>::new(),
        "ALL lists no moss"
    );
    tab_to(&mut vcx, &view, "Moss");
    delete_focused(&mut vcx);
    assert!(!own_themes(&home).join("moss.json").exists());
    assert_eq!(focused(&mut vcx, &view).as_deref(), Some("Search themes"));
}

// ---------------------------------------------------------------------------
// Community gallery, Import from file, Create theme
// ---------------------------------------------------------------------------

const INDEX: &str = include_str!("fixtures/themes/index.json");
const DRACULA: &[u8] = include_bytes!("fixtures/themes/dracula.json");
const FOREST_FILE: &[u8] = include_bytes!("fixtures/themes/forest.json");
const LATTE: &[u8] = include_bytes!("fixtures/themes/catppuccin-latte.json");
const GALLERY: [&str; 3] = ["dracula", "forest", "catppuccin-latte"];
const DOCS_URL: &str = "https://github.com/lucatescari/kimbo-terminal/blob/main/docs/themes.md";

/// Installs the fake catalog: the fixture index (or offline) and its three
/// files. Forest is installed already by [`install`].
fn fake_catalog(cx: &mut TestAppContext, online: bool) -> std::sync::Arc<FakeCatalog> {
    let mut files = std::collections::HashMap::new();
    files.insert("dracula".to_string(), DRACULA.to_vec());
    files.insert("forest".to_string(), FOREST_FILE.to_vec());
    files.insert("catppuccin-latte".to_string(), LATTE.to_vec());
    let fake = FakeCatalog {
        index: online.then(|| serde_json::from_str(INDEX).expect("fixture index parses")),
        files,
        ..Default::default()
    };
    let fake = std::sync::Arc::new(fake);
    let source: std::sync::Arc<dyn catalog::ThemeCatalog> = fake.clone();
    cx.update(|cx| catalog::init(cx, source));
    fake
}

/// A left click delivered to the window without running the executors,
/// so a download the click starts has not run yet.
fn click_now(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    vcx.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: at,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: at,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
    });
}

/// One frame drawn without running the executors.
fn draw_now(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| {
        let clear = window.draw(cx);
        clear.clear(cx);
    });
}

/// The gallery cards drawn.
fn gallery_drawn(vcx: &mut VisualTestContext) -> Vec<&'static str> {
    draw(vcx);
    GALLERY
        .into_iter()
        .filter(|slug| {
            vcx.debug_bounds(selector(format!("gallery-card-{slug}")))
                .is_some()
        })
        .collect()
}

fn status(vcx: &mut VisualTestContext, view: &Entity<SettingsView>) -> Option<String> {
    value_shown(vcx, view, "gallery-status")
}

fn toasts(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<kimbo_next::toast::ToastInfo> {
    handle
        .update(vcx, |root, _, _| root.toasts())
        .expect("window open")
}

#[gpui::test]
async fn gallery_shows_not_installed_themes(cx: &mut TestAppContext) {
    install(cx);
    fake_catalog(cx, true);
    let (a, mut vcx) = open(cx).await;
    let view = open_appearance(&mut vcx, a);
    settle(&mut vcx);
    assert_eq!(gallery_drawn(&mut vcx), ["dracula", "catppuccin-latte"]);
    reveal(&mut vcx, "gallery-install-dracula");
    assert_eq!(
        value_shown(&mut vcx, &view, "gallery-install-dracula").as_deref(),
        Some("Install")
    );
    // After the installed grid.
    let grid = bounds(&mut vcx, "appearance-themes");
    let card = bounds(&mut vcx, "gallery-card-dracula");
    assert!(card.top() > grid.bottom(), "the gallery follows the grid");
    // The search and the filter apply to the gallery too.
    search(&mut vcx, "latte");
    assert_eq!(gallery_drawn(&mut vcx), ["catppuccin-latte"]);
    search(&mut vcx, "purple");
    assert_eq!(gallery_drawn(&mut vcx), ["dracula"], "its accent is purple");
    search(&mut vcx, "zzz");
    assert!(gallery_drawn(&mut vcx).is_empty());
    assert_eq!(
        status(&mut vcx, &view).as_deref(),
        Some("No themes match your search.")
    );
    search(&mut vcx, "");
    vcx.update(|_, cx| {
        kimbo_next::settings::update(cx, |s| s.prefs.theme_picker_mode = ThemePickerMode::Light)
    });
    settle(&mut vcx);
    assert_eq!(gallery_drawn(&mut vcx), ["catppuccin-latte"]);
    // The author link opens the GitHub profile; the card is no link.
    click_on(&mut vcx, "gallery-author-catppuccin-latte");
    assert_eq!(
        vcx.opened_url().as_deref(),
        Some("https://github.com/lucatescari")
    );
}

#[gpui::test]
async fn gallery_status_lines(cx: &mut TestAppContext) {
    // Offline.
    install(cx);
    fake_catalog(cx, false);
    let (a, mut vcx) = open(cx).await;
    board_size(&mut vcx);
    a.update(&mut vcx, |root, window, cx| {
        root.open_settings(Some(SettingsPage::Appearance), window, cx)
    })
    .unwrap();
    // Drawn once before the fetch ran.
    draw_now(&mut vcx);
    let view = settings(&mut vcx, a).expect("Settings is open");
    assert_eq!(
        status(&mut vcx, &view).as_deref(),
        Some("Loading community themes…")
    );
    settle(&mut vcx);
    reveal(&mut vcx, "gallery-status");
    assert_eq!(
        status(&mut vcx, &view).as_deref(),
        Some("Community themes unavailable (offline?)")
    );
    assert!(gallery_drawn(&mut vcx).is_empty());

    // Online, every theme installed.
    let home = vcx.update(|_, cx| cx.global::<TempHome>().0.clone());
    std::fs::write(own_themes(&home).join("dracula.json"), DRACULA).unwrap();
    std::fs::write(own_themes(&home).join("catppuccin-latte.json"), LATTE).unwrap();
    vcx.update(|_, cx| ThemeLibrary::reload(cx));
    fake_catalog(cx, true);
    vcx.update(|_, cx| catalog::refresh(cx, true));
    settle(&mut vcx);
    assert!(gallery_drawn(&mut vcx).is_empty());
    assert_eq!(
        status(&mut vcx, &view).as_deref(),
        Some(
            "All 3 community themes are installed. Uninstall any theme above (hover → ×) to see it in the gallery again."
        )
    );
    reveal(&mut vcx, "gallery-status");
}

#[gpui::test]
async fn install_pill_installs_and_applies(cx: &mut TestAppContext) {
    let home = install(cx);
    let fake = fake_catalog(cx, true);
    let (a, mut vcx) = open(cx).await;
    let view = open_appearance(&mut vcx, a);
    settle(&mut vcx);
    let pill = reveal(&mut vcx, "gallery-install-dracula");
    click_now(&mut vcx, pill.center());
    // Running: the pill says so (the fake download has not run yet), and
    // a second click does nothing.
    draw_now(&mut vcx);
    assert_eq!(
        value_shown(&mut vcx, &view, "gallery-install-dracula").as_deref(),
        Some("Installing…")
    );
    click_now(&mut vcx, pill.center());
    settle(&mut vcx);
    assert_eq!(
        fake.downloads.load(Ordering::SeqCst),
        1,
        "a double click downloads once"
    );
    let file = own_themes(&home).join("dracula.json");
    assert_eq!(std::fs::read(&file).unwrap(), DRACULA);
    assert_eq!(theme_slug(&mut vcx), "dracula");
    let all = toasts(&mut vcx, a);
    let toast = all
        .iter()
        .find(|t| t.message == "Theme installed")
        .unwrap_or_else(|| panic!("no install toast: {all:?}"));
    assert_eq!(toast.detail.as_deref(), Some("Dracula"));
    assert_eq!(toast.kind, kimbo_next::toast::ToastKind::Success);
    assert!(!gallery_drawn(&mut vcx).contains(&"dracula"));
    assert!(drawn(&mut vcx, "theme-card-dracula").is_some());
}

#[gpui::test]
async fn install_in_one_window_updates_the_other(cx: &mut TestAppContext) {
    install(cx);
    let _fake = fake_catalog(cx, true);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    open_appearance(&mut vcx_a, a);
    open_appearance(&mut vcx_b, b);
    settle(&mut vcx_a);
    settle(&mut vcx_b);
    assert!(gallery_drawn(&mut vcx_b).contains(&"dracula"));
    assert!(drawn(&mut vcx_b, "theme-card-dracula").is_none());
    click_on(&mut vcx_a, "gallery-install-dracula");
    settle(&mut vcx_a);
    settle(&mut vcx_b);
    assert!(
        drawn(&mut vcx_b, "theme-card-dracula").is_some(),
        "B's grid lists Dracula"
    );
    assert!(
        !gallery_drawn(&mut vcx_b).contains(&"dracula"),
        "B's gallery drops Dracula"
    );
    assert!(toasts(&mut vcx_b, b)
        .iter()
        .all(|t| t.message != "Theme installed"));
}

/// Clicks `theme-import` and answers the open panel with `path`; returns
/// the prompt's options.
fn import(vcx: &mut VisualTestContext, path: std::path::PathBuf) -> gpui::PathPromptOptions {
    click_on(vcx, "theme-import");
    assert!(vcx.did_prompt_for_paths(), "an open panel is shown");
    let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
    let keep = seen.clone();
    vcx.simulate_path_prompt_response(move |options| {
        *keep.borrow_mut() = Some(options.clone());
        Some(vec![path])
    });
    settle(vcx);
    let options = seen.borrow_mut().take().expect("the prompt was answered");
    options
}

#[gpui::test]
async fn import_errors_toast(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    open_appearance(&mut vcx, a);
    let bad = home.join("bad.json");
    std::fs::write(&bad, "{ not json").unwrap();
    let before: Vec<_> = std::fs::read_dir(own_themes(&home))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    let options = import(&mut vcx, bad);
    assert!(options.files && !options.directories && !options.multiple);
    assert_eq!(options.prompt.as_deref(), Some("Import Kimbo theme"));
    let all = toasts(&mut vcx, a);
    let toast = all
        .iter()
        .find(|t| t.message == "Couldn't import theme")
        .unwrap_or_else(|| panic!("no import error toast: {all:?}"));
    assert_eq!(toast.kind, kimbo_next::toast::ToastKind::Error);
    let detail = toast.detail.clone().unwrap_or_default();
    assert!(
        detail.starts_with("This file is not a Kimbo theme:"),
        "the detail names the parse error: {detail:?}"
    );
    let after: Vec<_> = std::fs::read_dir(own_themes(&home))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(before, after, "nothing written");
    assert_eq!(theme_slug(&mut vcx), "kimbo-dark");
}

#[gpui::test]
async fn import_success_applies(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    open_appearance(&mut vcx, a);
    let mut paper = kimbo_config::JsonTheme::builtin("kimbo-light").expect("builtin theme");
    paper.name = "Paper".into();
    paper.theme_type = "light".into();
    let src = home.join("paper.json");
    std::fs::write(&src, serde_json::to_vec_pretty(&paper).unwrap()).unwrap();
    import(&mut vcx, src.clone());
    assert_eq!(theme_slug(&mut vcx), "paper");
    assert_eq!(
        std::fs::read(own_themes(&home).join("paper.json")).unwrap(),
        std::fs::read(&src).unwrap()
    );
    let all = toasts(&mut vcx, a);
    let toast = all
        .iter()
        .find(|t| t.message == "Theme imported")
        .unwrap_or_else(|| panic!("no import toast: {all:?}"));
    assert_eq!(toast.detail.as_deref(), Some("Paper"));
    assert!(drawn(&mut vcx, "theme-card-paper").is_some());
}

#[gpui::test]
async fn create_theme_opens_the_doc(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    open_appearance(&mut vcx, a);
    click_on(&mut vcx, "theme-create");
    assert_eq!(vcx.opened_url().as_deref(), Some(DOCS_URL));
}
