//! The Settings dialog (⌘,) on the gpui test platform: opening and
//! closing it (the key, the title bar button, the palette, Escape, the
//! scrim), its pages, the keys it keeps from the terminal, the badge it
//! hides, one dialog per window, and changes made in another window.
//!
//! Every test installs the settings store on a temporary `HOME` and runs
//! a real `/bin/sh` in the panes (`TerminalLaunch::isolated_sh`). Keys go
//! in through `simulate_keystrokes` and `simulate_input` (the keymap and
//! gpui's dispatch, no System Events). The assertions read what the user
//! sees: the rows a terminal drew, the bytes a program received, where the
//! dialog's rows are drawn and which control has the keys.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, App, Bounds, Entity, FocusHandle, Focusable, Modifiers, MouseButton, Pixels,
    TestAppContext, VisualTestContext, WindowHandle,
};
use kimbo::data::DataPaths;
use kimbo::palette::model::PaletteMode;
use kimbo::settings::model::Density;
use kimbo::settings_ui::{SettingsPage, SettingsView};
use kimbo::welcome::WelcomeView;
use kimbo::{
    open_main_window, KimboWindow, TerminalLaunch, TerminalView, WindowControl, WindowControls,
};

/// No echo, the first format (`$0`), then each line typed as a format.
const PRINTF_SCRIPT: &str =
    "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn install(cx: &mut TestAppContext) -> std::path::PathBuf {
    install_with(cx, |_| {})
}

/// As [`install`], with `prep` run on the `HOME` before the store loads
/// (to write Kimbo 1's files).
fn install_with(
    cx: &mut TestAppContext,
    prep: impl FnOnce(&std::path::Path),
) -> std::path::PathBuf {
    install_full(
        cx,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            PRINTF_SCRIPT.into(),
            "ready\\n".into(),
        ],
        prep,
    )
}

/// The look, keymap and settings store on a temporary `HOME`, panes
/// running `command`; returns the `HOME`.
fn install_command(cx: &mut TestAppContext, command: Vec<String>) -> std::path::PathBuf {
    install_full(cx, command, |_| {})
}

fn install_full(
    cx: &mut TestAppContext,
    command: Vec<String>,
    prep: impl FnOnce(&std::path::Path),
) -> std::path::PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-settings-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let home = home.canonicalize().expect("temp HOME resolves");
    prep(&home);
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TempHome(home.clone()));
        kimbo::settings_apply::install(cx, Some(DataPaths::for_home(&home)));
        let mut launch = TerminalLaunch::isolated_sh(home.clone());
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        launch.pane.command = Some(command);
        cx.set_global(launch);
        // The command line row looks in a temporary folder, never the
        // real /usr/local/bin.
        cx.set_global(kimbo::cli::CliPaths {
            link_dir: home.join("cli-bin"),
            launcher: home.join("no-launcher"),
            ask_admin: false,
        });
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

fn settings(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Option<Entity<SettingsView>> {
    handle
        .update(vcx, |root, _, _| root.settings_view().cloned())
        .expect("window open")
}

fn open_settings(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<SettingsView> {
    settings(vcx, handle).expect("Settings is open")
}

fn page(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> SettingsPage {
    let view = open_settings(vcx, handle);
    view.read_with(vcx, |v, _| v.page())
}

fn palette_open(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> bool {
    handle
        .update(vcx, |root, _, _| root.palette().is_some())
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

fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

fn bounds(vcx: &mut VisualTestContext, name: &str) -> Bounds<Pixels> {
    draw(vcx);
    vcx.debug_bounds(selector(name.to_string()))
        .unwrap_or_else(|| panic!("{name} was not drawn"))
}

fn shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| view.read(cx).visible_text())
}

fn wait_shown(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        let rows = shown(vcx, view);
        if pred(&rows) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the view never showed {what}; it shows: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn has(rows: &[String], text: &str) -> bool {
    rows.iter().any(|r| r.contains(text))
}

fn focused(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> bool {
    vcx.update(|window, cx| view.read(cx).focus_handle().is_focused(window))
}

/// Types `text` and Enter, and waits until the front terminal shows it.
fn typed_reaches_terminal(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    text: &str,
) {
    let view = front_view(vcx, handle);
    wait_shown(vcx, &view, "ready", |r| has(r, "ready"));
    vcx.simulate_input(text);
    vcx.simulate_keystrokes("enter");
    wait_shown(vcx, &view, text, |rows| has(rows, text));
}

/// The label of the page control that has the keys, if any.
fn focused_control(vcx: &mut VisualTestContext, view: &Entity<SettingsView>) -> Option<String> {
    vcx.update(|window, cx| {
        view.read(cx)
            .focused_control(window, cx)
            .map(|s| s.to_string())
    })
}

/// A point on the scrim: inside the window, left of the dialog.
fn scrim_point(vcx: &mut VisualTestContext) -> gpui::Point<Pixels> {
    let dialog = bounds(vcx, "settings-dialog");
    assert!(
        dialog.left() > px(8.0),
        "room left of the dialog: {dialog:?}"
    );
    point(dialog.left() / 2.0, dialog.center().y)
}

#[gpui::test]
async fn cmd_comma_toggles_settings(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| has(r, "ready"));
    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    assert!(settings(&mut vcx, handle).is_some(), "⌘, opens Settings");
    assert_eq!(page(&mut vcx, handle), SettingsPage::Appearance);
    assert!(!focused(&mut vcx, &view), "the terminal lost the keys");
    bounds(&mut vcx, "settings-dialog");

    vcx.simulate_keystrokes("cmd-,");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none(), "⌘, again closes it");
    assert!(focused(&mut vcx, &view), "the terminal has the keys again");
    assert!(vcx.debug_bounds("settings-dialog").is_none());
    typed_reaches_terminal(&mut vcx, handle, "x");
}

#[gpui::test]
async fn menu_button_and_palette_rows_open_settings(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let available = vcx.update(|window, cx| window.is_action_available(&kimbo::OpenSettings, cx));
    assert!(available, "OpenSettings has a handler");

    let button = bounds(&mut vcx, "settings");
    vcx.simulate_click(button.center(), Modifiers::none());
    settle(&mut vcx);
    assert!(
        settings(&mut vcx, handle).is_some(),
        "the title bar button opens Settings"
    );
    handle
        .update(&mut vcx, |root, window, cx| root.close_settings(window, cx))
        .unwrap();
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none());

    vcx.simulate_keystrokes("cmd-k");
    vcx.simulate_input("change font");
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(!palette_open(&mut vcx, handle), "the palette closed");
    assert_eq!(page(&mut vcx, handle), SettingsPage::Font);

    // With Settings open, the palette row switches the page (no toggle).
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_palette(kimbo::palette::model::PaletteMode::Commands, window, cx)
        })
        .unwrap();
    settle(&mut vcx);
    vcx.simulate_input("edit keybinds");
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(!palette_open(&mut vcx, handle));
    assert_eq!(page(&mut vcx, handle), SettingsPage::Keybinds);
}

#[gpui::test]
async fn nav_switches_pages_and_remembers_the_last(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-,");
    let item = bounds(&mut vcx, "settings-nav-general");
    vcx.simulate_click(item.center(), Modifiers::none());
    settle(&mut vcx);
    assert_eq!(page(&mut vcx, handle), SettingsPage::General);
    let view = open_settings(&mut vcx, handle);
    let heading = view.read_with(&vcx, |v, _| v.heading_shown());
    assert_eq!(heading, "General");
    bounds(&mut vcx, "settings-nav-claude-code");

    vcx.simulate_keystrokes("cmd-,");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none());
    vcx.simulate_keystrokes("cmd-,");
    settle(&mut vcx);
    assert_eq!(
        page(&mut vcx, handle),
        SettingsPage::General,
        "reopens at the page shown last"
    );
}

#[gpui::test]
async fn escape_and_scrim_close_inside_clicks_do_not(cx: &mut TestAppContext) {
    install(cx);
    cx.update(|cx| cx.set_global(WindowControls::recording()));
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none(), "escape closes");

    vcx.simulate_keystrokes("cmd-,");
    let scrim = scrim_point(&mut vcx);
    vcx.simulate_click(scrim, Modifiers::none());
    settle(&mut vcx);
    assert!(
        settings(&mut vcx, handle).is_none(),
        "a click on the scrim closes"
    );

    vcx.simulate_keystrokes("cmd-,");
    let dialog = bounds(&mut vcx, "settings-dialog");
    // The nav's blank area below the items, above the Close button.
    let close = bounds(&mut vcx, "settings-close");
    vcx.simulate_click(
        point(close.center().x, close.top() - px(20.0)),
        Modifiers::none(),
    );
    // The content's blank area, right of the heading.
    vcx.simulate_click(
        point(dialog.right() - px(30.0), dialog.top() + px(40.0)),
        Modifiers::none(),
    );
    settle(&mut vcx);
    assert!(
        settings(&mut vcx, handle).is_some(),
        "clicks inside keep it open"
    );

    // A drag that starts on the scrim moves the window; it does not close.
    let scrim = scrim_point(&mut vcx);
    vcx.simulate_mouse_down(scrim, MouseButton::Left, Modifiers::none());
    let moved = scrim + point(px(30.0), px(0.0));
    vcx.simulate_mouse_move(moved, Some(MouseButton::Left), Modifiers::none());
    vcx.simulate_mouse_up(moved, MouseButton::Left, Modifiers::none());
    settle(&mut vcx);
    assert!(
        settings(&mut vcx, handle).is_some(),
        "a drag on the scrim keeps it open"
    );
    let calls = vcx.read_global(|c: &WindowControls, _| c.calls_for(handle.into()));
    assert_eq!(
        calls,
        [WindowControl::StartMove],
        "the drag moved the window"
    );

    // The Close button closes.
    let close = bounds(&mut vcx, "settings-close");
    vcx.simulate_click(close.center(), Modifiers::none());
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none(), "Close closes");
}

#[gpui::test]
async fn keys_never_reach_the_terminal_while_open(cx: &mut TestAppContext) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "kimbo-test-settings-in-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("in");
    install_command(
        cx,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("stty raw -echo; cat > '{}'", file.display()),
        ],
    );
    let (handle, mut vcx) = open(cx).await;
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !file.exists() {
        assert!(Instant::now() < deadline, "cat never started");
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    assert!(settings(&mut vcx, handle).is_some());
    vcx.simulate_input("abc");
    vcx.simulate_keystrokes("enter");
    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let got = std::fs::read(&file).unwrap();
    assert!(got.is_empty(), "the terminal received {got:?}");

    // The probe works: closed, a key reaches the program.
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    vcx.simulate_input("x");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while std::fs::read(&file).unwrap().is_empty() {
        assert!(Instant::now() < deadline, "x never reached the program");
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"x");
    std::fs::remove_dir_all(&dir).ok();
}

#[gpui::test]
async fn mascot_hides_while_open(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx) = open(cx).await;
    bounds(&mut vcx, "mascot-badge");
    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("mascot-badge").is_none(),
        "no badge while Settings is open"
    );
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(vcx.debug_bounds("mascot-badge").is_some(), "back after");
}

/// The find bar's field, while the bar is open.
fn find_field(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Option<Entity<kimbo::ui::field::QueryField>> {
    handle
        .update(vcx, |root, _, cx| {
            root.find_open()
                .then(|| root.find_bar().map(|bar| bar.read(cx).field().clone()))
                .flatten()
        })
        .expect("window open")
}

fn find_field_state(
    vcx: &mut VisualTestContext,
    field: &Entity<kimbo::ui::field::QueryField>,
) -> (String, bool) {
    vcx.update(|window, cx| {
        let f = field.read(cx);
        (f.text().to_string(), f.focus_handle(cx).is_focused(window))
    })
}

/// Settings sits over an open find bar and takes the keys from its field;
/// closing Settings leaves the bar open. ⌘F in Settings goes to its own
/// search, not to the bar. The mascot stays hidden while either
/// is open.
#[gpui::test]
async fn settings_sits_over_the_find_bar(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    let field = find_field(&mut vcx, handle).expect("the find bar is open");
    vcx.simulate_input("abc");
    assert_eq!(find_field_state(&mut vcx, &field), ("abc".into(), true));

    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    assert!(settings(&mut vcx, handle).is_some(), "Settings opened");
    assert!(find_field(&mut vcx, handle).is_some(), "the bar stays open");
    vcx.simulate_input("x");
    draw(&mut vcx);
    assert_eq!(
        find_field_state(&mut vcx, &field),
        ("abc".into(), false),
        "the find field has neither the keys nor the typing"
    );
    let dialog = bounds(&mut vcx, "settings-dialog");
    let bar = bounds(&mut vcx, "find-bar");
    assert!(dialog.intersects(&bar), "setup: the dialog covers the bar");
    assert!(vcx.debug_bounds("mascot-badge").is_none(), "no badge");

    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none(), "Settings closed");
    assert!(
        find_field(&mut vcx, handle).is_some(),
        "the bar is still open"
    );
    assert!(
        vcx.debug_bounds("mascot-badge").is_none(),
        "no badge while the bar is open"
    );

    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    assert!(settings(&mut vcx, handle).is_some());
    vcx.simulate_keystrokes("cmd-f");
    settle(&mut vcx);
    let view = settings(&mut vcx, handle).expect("⌘F stays in Settings");
    let search = view.read_with(&vcx, |view, _| view.search_field().clone());
    vcx.simulate_input("d");
    assert_eq!(
        find_field_state(&mut vcx, &search),
        ("d".into(), true),
        "⌘F and typing go to the search in Settings"
    );
    let field = find_field(&mut vcx, handle).expect("the bar is still open");
    assert_eq!(find_field_state(&mut vcx, &field), ("abc".into(), false));
}

/// Settings opened over the find bar while its field had the keys gives
/// them back to the field on close, not to the terminal. When the
/// terminal had them, it gets them back.
#[gpui::test]
async fn closing_settings_gives_the_keys_back_to_the_find_field(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    let field = find_field(&mut vcx, handle).expect("the find bar is open");
    vcx.simulate_input("abc");
    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    assert!(settings(&mut vcx, handle).is_some(), "Settings opened");
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none(), "Settings closed");
    assert_eq!(
        find_field_state(&mut vcx, &field),
        ("abc".into(), true),
        "the find field has the keys again"
    );
    assert!(!focused(&mut vcx, &view), "the terminal does not");
    vcx.simulate_input("d");
    assert_eq!(
        find_field_state(&mut vcx, &field).0,
        "abcd",
        "typing reaches it"
    );

    // The terminal had the keys (the bar still open): it gets them back.
    vcx.update(|window, cx| {
        let focus = view.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
    });
    settle(&mut vcx);
    assert!(find_field(&mut vcx, handle).is_some(), "the bar stays open");
    vcx.simulate_keystrokes("cmd-,");
    draw(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(focused(&mut vcx, &view), "the terminal has the keys again");
    assert!(!find_field_state(&mut vcx, &field).1);
}

#[gpui::test]
async fn settings_belong_to_one_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    vcx_a.simulate_keystrokes("cmd-,");
    draw(&mut vcx_a);
    assert!(settings(&mut vcx_a, a).is_some(), "A has Settings open");
    assert!(settings(&mut vcx_b, b).is_none(), "B has none");

    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();
    typed_reaches_terminal(&mut vcx_b, b, "bee");
    assert!(
        settings(&mut vcx_a, a).is_some(),
        "A's Settings stay open while B is in front"
    );
}

#[gpui::test]
async fn open_settings_follow_changes_from_the_other_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    for (handle, vcx) in [(a, &mut vcx_a), (b, &mut vcx_b)] {
        handle
            .update(vcx, |root, window, cx| {
                root.open_settings(Some(SettingsPage::General), window, cx)
            })
            .unwrap();
        draw(vcx);
    }
    let before = bounds(&mut vcx_b, "settings-row-0");
    a.update(&mut vcx_a, |_, _, cx| {
        kimbo::settings::update(cx, |s| s.prefs.density = Density::Roomy)
    })
    .unwrap();
    draw(&mut vcx_a);
    let after = bounds(&mut vcx_b, "settings-row-0");
    assert_eq!(
        after.size.height - before.size.height,
        px(8.0),
        "B's row grew by twice the density step: {before:?} -> {after:?}"
    );
    let nav = bounds(&mut vcx_b, "settings-nav-general");
    assert_eq!(nav.size.height, px(40.0), "B's nav items are roomy too");
}

#[gpui::test]
async fn tab_moves_focus_through_controls(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::General), window, cx)
        })
        .unwrap();
    draw(&mut vcx);
    let view = open_settings(&mut vcx, handle);
    assert_eq!(focused_control(&mut vcx, &view), None);
    vcx.simulate_keystrokes("tab");
    draw(&mut vcx);
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("Open on launch")
    );
    vcx.simulate_keystrokes("tab");
    draw(&mut vcx);
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("Default shell")
    );
    vcx.simulate_keystrokes("shift-tab");
    draw(&mut vcx);
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("Open on launch")
    );
    // Shift-Tab from the first control wraps inside the dialog (to the
    // Close button), never out to the terminal or the title bar.
    vcx.simulate_keystrokes("shift-tab");
    draw(&mut vcx);
    assert!(settings(&mut vcx, handle).is_some(), "still open");
    let inside = vcx.update(|window, cx| view.focus_handle(cx).contains_focused(window, cx));
    assert!(inside, "the keys stay in the dialog");
    let on_close = vcx.update(|window, cx| view.read(cx).close_focused(window));
    assert!(on_close, "Shift-Tab from the first control lands on Close");
    let front = front_view(&mut vcx, handle);
    assert!(!focused(&mut vcx, &front));
}

/// A palette row's page action switches an open dialog (no toggle), and
/// ⌘K over Settings replaces it with the palette: the
/// palette's field has the keys, and typed letters reach it, not the
/// terminal.
#[gpui::test]
async fn page_action_switches_and_cmd_k_replaces_settings(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| has(r, "ready"));
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::Font), window, cx)
        })
        .unwrap();
    draw(&mut vcx);
    vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo::OpenSettingsKeybinds), cx));
    settle(&mut vcx);
    assert!(
        settings(&mut vcx, handle).is_some(),
        "still open (no toggle)"
    );
    assert_eq!(page(&mut vcx, handle), SettingsPage::Keybinds);

    vcx.simulate_keystrokes("cmd-k");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none(), "⌘K closed Settings");
    let palette = handle
        .update(&mut vcx, |root, _, _| root.palette().cloned())
        .unwrap()
        .expect("⌘K opened the palette");
    let field_focused =
        vcx.update(|window, cx| palette.read(cx).focus_handle(cx).is_focused(window));
    assert!(field_focused, "the palette's field has the keys");
    vcx.simulate_input("zq");
    settle(&mut vcx);
    let query = vcx.update(|_, cx| palette.read(cx).query(cx));
    assert_eq!(query, "zq", "the letters reached the palette");
    let rows = shown(&mut vcx, &view);
    assert!(!has(&rows, "zq"), "the terminal got nothing: {rows:#?}");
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

/// A point in the content of the About page below its heading: the page
/// does not overflow, so nothing there scrolls.
fn blank_page_point(vcx: &mut VisualTestContext) -> gpui::Point<Pixels> {
    let dialog = bounds(vcx, "settings-dialog");
    let content = bounds(vcx, "settings-content");
    point(content.center().x, dialog.bottom() - px(40.0))
}

/// The board's window size, so the scrim beside the dialog lies over
/// the terminal (in a 900 x 600 window it is a 16 px strip over the
/// pane's padding).
fn board_size(vcx: &mut VisualTestContext) {
    vcx.simulate_resize(gpui::size(px(1280.0), px(800.0)));
    settle(vcx);
}

fn assert_over_terminal(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    at: gpui::Point<Pixels>,
) {
    let view = front_view(vcx, handle);
    let first = vcx
        .update(|_, cx| view.read(cx).cell_bounds(0, 0))
        .expect("the terminal drew");
    assert!(
        at.x > first.left() && at.y > first.top(),
        "{at:?} is over the terminal (its first cell: {first:?})"
    );
}

/// Every byte the hex dump program received, as hex (the rows after
/// `ready`).
fn received(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> String {
    shown(vcx, view)[1..].concat().trim().to_string()
}

/// With any-motion tracking on (1003, SGR 1006), the wheel and the
/// pointer moving over the scrim and over a page with nothing to scroll
/// send the program nothing. Once Settings is closed, the wheel is
/// reported, so the mode was on.
#[gpui::test]
async fn wheel_and_motion_over_settings_never_reach_the_terminal(cx: &mut TestAppContext) {
    let script = "stty raw -echo; printf '\\033[?1003h\\033[?1006h'; printf 'ready\\r\\n'; \
         while :; do b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
         printf '%s' \"$b\"; done";
    install_command(cx, vec!["/bin/sh".into(), "-c".into(), script.into()]);
    let (handle, mut vcx) = open(cx).await;
    board_size(&mut vcx);
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| {
        r.first().map(String::as_str) == Some("ready")
    });
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::About), window, cx)
        })
        .unwrap();
    draw(&mut vcx);
    let scrim = scrim_point(&mut vcx);
    assert_over_terminal(&mut vcx, handle, scrim);
    let page = blank_page_point(&mut vcx);
    for at in [scrim, page] {
        wheel(&mut vcx, at, 3.0);
        wheel(&mut vcx, at, -3.0);
        vcx.simulate_mouse_move(at, None, Modifiers::none());
        vcx.simulate_mouse_move(at + point(px(3.0), px(5.0)), None, Modifiers::none());
    }
    let until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < until {
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(received(&mut vcx, &view), "", "the program received bytes");

    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none());
    wheel(&mut vcx, scrim, 1.0);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !received(&mut vcx, &view).starts_with("1b5b3c3634") {
        assert!(
            Instant::now() < deadline,
            "no wheel report after closing: {}",
            received(&mut vcx, &view)
        );
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// With history and no mouse mode, the wheel over the scrim and over a
/// page with nothing to scroll leaves the terminal at its bottom. Once
/// Settings is closed the same wheel scrolls it back.
#[gpui::test]
async fn wheel_over_settings_never_scrolls_the_terminal(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    board_size(&mut vcx);
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| has(r, "ready"));
    let text: String = (0..200).map(|i| format!("line {i}\\n\n")).collect();
    vcx.update(|_, cx| view.read(cx).pane().write(text.as_bytes()));
    wait_shown(&mut vcx, &view, "line 199", |r| has(r, "line 199"));
    let offset = |vcx: &mut VisualTestContext| vcx.update(|_, cx| view.read(cx).viewport_offset());
    assert_eq!(offset(&mut vcx), 0);
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::About), window, cx)
        })
        .unwrap();
    draw(&mut vcx);
    let scrim = scrim_point(&mut vcx);
    assert_over_terminal(&mut vcx, handle, scrim);
    let page = blank_page_point(&mut vcx);
    for at in [scrim, page] {
        wheel(&mut vcx, at, 5.0);
    }
    assert_eq!(offset(&mut vcx), 0, "the terminal did not scroll");

    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    wheel(&mut vcx, scrim, 5.0);
    assert!(offset(&mut vcx) > 0, "closed, the wheel scrolls back");
}

fn welcome(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Option<Entity<WelcomeView>> {
    handle
        .update(vcx, |root, _, _| root.welcome().cloned())
        .expect("window open")
}

fn show_welcome(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) {
    handle
        .update(vcx, |root, window, cx| root.show_welcome(window, cx))
        .unwrap();
    draw(vcx);
}

fn show_on_startup(vcx: &mut VisualTestContext) -> bool {
    vcx.update(|_, cx| kimbo::settings::current(cx).config.welcome.show_on_startup)
}

fn saves_run(vcx: &mut VisualTestContext) -> u64 {
    vcx.update(|_, cx| kimbo::settings::store::saves_run(cx))
}

fn focused_button(vcx: &mut VisualTestContext, view: &Entity<WelcomeView>) -> Option<String> {
    vcx.update(|window, cx| view.read(cx).focused_button(window).map(str::to_string))
}

/// Runs until no settings save is pending.
fn wait_saved(vcx: &mut VisualTestContext) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        vcx.run_until_parked();
        if !vcx.update(|_, cx| kimbo::settings::store::saves_pending(cx)) {
            return;
        }
        assert!(Instant::now() < deadline, "a settings save never finished");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The own config.toml as written.
fn own_config(home: &std::path::Path) -> kimbo_config::AppConfig {
    let path = home.join("Library/Application Support/kimbo/config.toml");
    let text = std::fs::read_to_string(path).expect("own config.toml");
    toml::from_str(&text).expect("own config.toml parses")
}

#[gpui::test]
async fn welcome_shows_live_shortcuts(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|_, cx| {
        let chord = kimbo::keys::chord::Chord::parse("cmd-alt-d").unwrap();
        kimbo::keys::keymap::rebind(cx, "split_vertical", &chord).expect("rebinds");
    });
    show_welcome(&mut vcx, handle);
    let view = welcome(&mut vcx, handle).expect("the welcome is shown");
    let first = view.entity_id();
    show_welcome(&mut vcx, handle);
    assert_eq!(
        welcome(&mut vcx, handle).unwrap().entity_id(),
        first,
        "no second one"
    );
    bounds(&mut vcx, "welcome");
    for n in 0..7 {
        bounds(&mut vcx, &format!("welcome-row-{n}"));
    }
    bounds(&mut vcx, "welcome-never");
    bounds(&mut vcx, "welcome-ok");
    let rows = view.read_with(&vcx, |v, _| v.rows_shown());
    let labels: Vec<&str> = rows.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Command palette",
            "New tab",
            "Split pane right",
            "Split pane down",
            "Close pane",
            "Settings",
            "Quit"
        ]
    );
    assert_eq!(rows[2].1, ["⌘", "⌥", "D"], "the rebound chord");
    assert_eq!(rows[1].1, ["⌘", "T"]);
    let cap = view.read_with(&vcx, |v, _| v.body_cap_shown());
    assert_eq!(cap.as_deref(), Some("⌘K"));
}

#[gpui::test]
async fn got_it_enter_and_escape_dismiss_without_saving(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let saves = saves_run(&mut vcx);
    for key in ["enter", "escape"] {
        show_welcome(&mut vcx, handle);
        assert!(welcome(&mut vcx, handle).is_some());
        vcx.simulate_keystrokes(key);
        settle(&mut vcx);
        assert!(welcome(&mut vcx, handle).is_none(), "{key} dismisses");
    }
    show_welcome(&mut vcx, handle);
    let ok = bounds(&mut vcx, "welcome-ok");
    vcx.simulate_click(ok.center(), Modifiers::none());
    settle(&mut vcx);
    assert!(welcome(&mut vcx, handle).is_none(), "Got it dismisses");
    assert!(show_on_startup(&mut vcx), "still shown at the next launch");
    assert_eq!(saves_run(&mut vcx), saves, "nothing was saved");
    // The keys are back in the terminal.
    typed_reaches_terminal(&mut vcx, handle, "after");
}

#[gpui::test]
async fn dont_show_again_saves_the_opt_out(cx: &mut TestAppContext) {
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    show_welcome(&mut vcx, handle);
    let never = bounds(&mut vcx, "welcome-never");
    vcx.simulate_click(never.center(), Modifiers::none());
    settle(&mut vcx);
    assert!(welcome(&mut vcx, handle).is_none());
    assert!(!show_on_startup(&mut vcx));
    wait_saved(&mut vcx);
    assert!(!own_config(&home).welcome.show_on_startup, "saved to disk");
}

#[gpui::test]
async fn launch_shows_it_in_the_first_window_only(cx: &mut TestAppContext) {
    install(cx);
    let handle = cx
        .update(kimbo::open_launch_window)
        .await
        .expect("the window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    settle(&mut vcx);
    assert!(welcome(&mut vcx, handle).is_some(), "shown at launch");
    vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo::NewWindow), cx));
    settle(&mut vcx);
    let others: Vec<WindowHandle<KimboWindow>> = vcx.update(|_, cx| {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<KimboWindow>())
            .filter(|w| w.window_id() != handle.window_id())
            .collect()
    });
    assert_eq!(others.len(), 1, "⌘N opened a window");
    let mut vcx_b = VisualTestContext::from_window(others[0].into(), cx);
    assert!(
        welcome(&mut vcx_b, others[0]).is_none(),
        "not in ⌘N windows"
    );

    cx.update(|cx| kimbo::settings::update(cx, |s| s.config.welcome.show_on_startup = false));
    let quiet = cx
        .update(kimbo::open_launch_window)
        .await
        .expect("the window opens");
    let mut vcx_c = VisualTestContext::from_window(quiet.into(), cx);
    settle(&mut vcx_c);
    assert!(welcome(&mut vcx_c, quiet).is_none(), "opted out");
}

#[gpui::test]
async fn tab_cycles_the_two_buttons(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    show_welcome(&mut vcx, handle);
    let view = welcome(&mut vcx, handle).unwrap();
    assert_eq!(focused_button(&mut vcx, &view).as_deref(), Some("Got it"));
    vcx.simulate_keystrokes("tab");
    draw(&mut vcx);
    assert_eq!(
        focused_button(&mut vcx, &view).as_deref(),
        Some("Don't show again")
    );
    vcx.simulate_keystrokes("tab");
    draw(&mut vcx);
    assert_eq!(focused_button(&mut vcx, &view).as_deref(), Some("Got it"));
    vcx.simulate_keystrokes("shift-tab");
    draw(&mut vcx);
    assert_eq!(
        focused_button(&mut vcx, &view).as_deref(),
        Some("Don't show again")
    );
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(welcome(&mut vcx, handle).is_none());
    assert!(
        !show_on_startup(&mut vcx),
        "Enter on Don't show again opts out"
    );
}

/// The welcome opens over Settings without closing it, keys
/// typed into it never reach the terminal, and Escape closes only the
/// welcome, leaving Settings with the keys.
#[gpui::test]
async fn welcome_over_settings_keeps_it_open(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let term = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &term, "ready", |r| has(r, "ready"));
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::General), window, cx)
        })
        .unwrap();
    draw(&mut vcx);
    show_welcome(&mut vcx, handle);
    settle(&mut vcx);
    assert!(welcome(&mut vcx, handle).is_some(), "the welcome is shown");
    assert!(settings(&mut vcx, handle).is_some(), "Settings stays open");
    bounds(&mut vcx, "welcome");
    let view = welcome(&mut vcx, handle).unwrap();
    assert_eq!(focused_button(&mut vcx, &view).as_deref(), Some("Got it"));

    // Tab stays in the welcome (Settings does not take it).
    vcx.simulate_keystrokes("tab");
    draw(&mut vcx);
    assert_eq!(
        focused_button(&mut vcx, &view).as_deref(),
        Some("Don't show again")
    );
    vcx.simulate_input("zzz");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_some());
    assert!(welcome(&mut vcx, handle).is_some());
    assert!(!focused(&mut vcx, &term));

    // A click on the welcome's card keeps both.
    let card = bounds(&mut vcx, "welcome");
    vcx.simulate_click(
        point(card.center().x, card.top() + px(10.0)),
        Modifiers::none(),
    );
    settle(&mut vcx);
    assert!(welcome(&mut vcx, handle).is_some());
    assert!(settings(&mut vcx, handle).is_some());

    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(
        welcome(&mut vcx, handle).is_none(),
        "escape closes the welcome"
    );
    assert!(settings(&mut vcx, handle).is_some(), "and only the welcome");
    let dialog = settings(&mut vcx, handle).unwrap();
    let inside = vcx.update(|window, cx| dialog.focus_handle(cx).contains_focused(window, cx));
    assert!(inside, "Settings has the keys again");
    assert!(show_on_startup(&mut vcx));

    // A click on the welcome's scrim closes the welcome only too.
    show_welcome(&mut vcx, handle);
    let card = bounds(&mut vcx, "welcome");
    vcx.simulate_click(
        point(card.left() - px(40.0), card.center().y),
        Modifiers::none(),
    );
    settle(&mut vcx);
    assert!(
        welcome(&mut vcx, handle).is_none(),
        "a scrim click closes it"
    );
    assert!(settings(&mut vcx, handle).is_some());

    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none());
    let rows = shown(&mut vcx, &term);
    assert!(!has(&rows, "zzz"), "the terminal got nothing: {rows:#?}");
    typed_reaches_terminal(&mut vcx, handle, "back");
}

const GENERAL_ROWS: [&str; 12] = [
    "Open on launch",
    "Default shell",
    "Confirm before quitting with active panes",
    "Show welcome on startup",
    "Preview welcome popup",
    "Flash on bell",
    "Play sound on bell",
    "Notifications from programs",
    "Let programs copy to the clipboard",
    "Option key sends Alt",
    "Ask before pasting several lines",
    "Read Markdown files in Kimbo",
];

/// Settings open at General in the board's window size.
fn open_general(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<SettingsView> {
    board_size(vcx);
    handle
        .update(vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::General), window, cx)
        })
        .unwrap();
    draw(vcx);
    open_settings(vcx, handle)
}

/// The rows the page drew: title and description.
fn rows_shown(vcx: &mut VisualTestContext, view: &Entity<SettingsView>) -> Vec<(String, String)> {
    vcx.update(|_, cx| {
        view.read(cx)
            .rows_shown()
            .iter()
            .map(|(t, d)| {
                (
                    t.to_string(),
                    d.clone().map(|d| d.to_string()).unwrap_or_default(),
                )
            })
            .collect()
    })
}

fn description_of(vcx: &mut VisualTestContext, view: &Entity<SettingsView>, title: &str) -> String {
    draw(vcx);
    rows_shown(vcx, view)
        .into_iter()
        .find(|(t, _)| t == title)
        .unwrap_or_else(|| panic!("no row {title}"))
        .1
}

/// The text the control labelled `label` shows.
fn value_shown(
    vcx: &mut VisualTestContext,
    view: &Entity<SettingsView>,
    label: &str,
) -> Option<String> {
    vcx.update(|_, cx| view.read(cx).value_shown(label, cx))
}

/// Scrolls the page until the element `name` lies inside the content's
/// visible area, and returns its bounds. The content clips its children
/// to the area inside its 32 px vertical padding, so that is the visible
/// area.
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

fn click_on(vcx: &mut VisualTestContext, name: &str) {
    let b = reveal(vcx, name);
    vcx.simulate_click(b.center(), Modifiers::none());
    settle(vcx);
}

/// The switch labelled `label` is drawn off: its knob sits 2 px from the
/// track's left edge (18 when on).
fn switch_off(vcx: &mut VisualTestContext, label: &str) -> bool {
    // The knob glides to its new place (the kit's switch motion, in an
    // active window): read where it lands, once the glide has played on
    // the test clock.
    vcx.executor()
        .advance_clock(kimbo::ui::tokens::DURATION_BASE + Duration::from_millis(20));
    vcx.run_until_parked();
    let track = bounds(vcx, &format!("switch:{label}"));
    let knob = bounds(vcx, &format!("switch-knob:{label}"));
    let inset = f32::from(knob.left() - track.left());
    match inset {
        x if (x - 2.0).abs() < 0.01 => true,
        x if (x - 18.0).abs() < 0.01 => false,
        x => panic!("{label}: the knob sits {x} px in"),
    }
}

/// The prefs in ui-prefs.json as written: the `prefs` object of the
/// wrapped shape a fresh file has, or the whole object of a flat file.
fn own_prefs(home: &std::path::Path) -> serde_json::Value {
    let path = home.join("Library/Application Support/kimbo/ui-prefs.json");
    let text = std::fs::read_to_string(path).expect("ui-prefs.json");
    let mut v: serde_json::Value = serde_json::from_str(&text).expect("ui-prefs.json parses");
    if v.get("version").is_some() && v.get("prefs").is_some() {
        v["prefs"].take()
    } else {
        v
    }
}

fn current_settings(vcx: &mut VisualTestContext) -> kimbo::settings::model::Settings {
    vcx.update(|_, cx| kimbo::settings::current(cx).clone())
}

#[gpui::test]
async fn general_page_lists_todays_rows(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|_, cx| {
        kimbo::settings::update(cx, |s| s.config.general.default_shell = "/bin/zsh".into())
    });
    let view = open_general(&mut vcx, handle);
    let titles: Vec<String> = rows_shown(&mut vcx, &view)
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert_eq!(titles, GENERAL_ROWS);
    assert_eq!(
        description_of(&mut vcx, &view, "Default shell"),
        "Detected at /bin/zsh"
    );
    for n in 0..GENERAL_ROWS.len() {
        bounds(&mut vcx, &format!("settings-row-{n}"));
    }
}

#[gpui::test]
async fn general_controls_save_and_apply(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let view = open_general(&mut vcx_a, a);

    // Open on launch: Home directory.
    click_on(&mut vcx_a, "select:Open on launch");
    vcx_a.simulate_keystrokes("down enter");
    settle(&mut vcx_a);
    assert_eq!(
        current_settings(&mut vcx_a).prefs.startup,
        kimbo::settings::model::OpenOnLaunch::Home
    );
    wait_saved(&mut vcx_a);
    assert_eq!(own_prefs(&home)["startup"], "home");

    // Default shell: bash.
    vcx_a.update(|_, cx| {
        kimbo::settings::update(cx, |s| s.config.general.default_shell = "/bin/zsh".into())
    });
    settle(&mut vcx_a);
    click_on(&mut vcx_a, "select:Default shell");
    vcx_a.simulate_keystrokes("down enter");
    settle(&mut vcx_a);
    assert_eq!(
        current_settings(&mut vcx_a).config.general.default_shell,
        "/bin/bash"
    );
    assert_eq!(
        description_of(&mut vcx_a, &view, "Default shell"),
        "Detected at /bin/bash"
    );

    // Show welcome on startup: off, saved.
    assert!(!switch_off(&mut vcx_a, "Show welcome on startup"));
    click_on(&mut vcx_a, "switch:Show welcome on startup");
    assert!(switch_off(&mut vcx_a, "Show welcome on startup"));
    wait_saved(&mut vcx_a);
    assert!(!own_config(&home).welcome.show_on_startup, "saved to disk");
}

#[gpui::test]
async fn transparent_black_switch_applies_live_in_every_window(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    open_appearance(&mut vcx_a, a);

    // Transparent black background: off, live in both windows.
    for (h, vcx) in [(a, &mut vcx_a), (b, &mut vcx_b)] {
        let term = front_view(vcx, h);
        assert!(vcx.update(|_, cx| term.read(cx).options().transparent_black));
    }
    click_on(&mut vcx_a, "switch:Transparent black background");
    assert!(switch_off(&mut vcx_a, "Transparent black background"));
    for (h, vcx) in [(a, &mut vcx_a), (b, &mut vcx_b)] {
        draw(vcx);
        let term = front_view(vcx, h);
        assert!(
            !vcx.update(|_, cx| term.read(cx).options().transparent_black),
            "the pane takes it"
        );
    }
    wait_saved(&mut vcx_a);
    assert_eq!(own_prefs(&home)["transparentBlackBg"], false);
}

#[gpui::test]
async fn opacity_slider_applies_while_dragging_and_saves_on_release(cx: &mut TestAppContext) {
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = open_appearance(&mut vcx, handle);
    let track = reveal(&mut vcx, "slider-track:Background opacity");
    let y = track.center().y;
    let saves = saves_run(&mut vcx);
    vcx.simulate_mouse_down(
        point(track.right(), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    let at = point(track.left() + track.size.width * 0.4, y);
    vcx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::none());
    draw(&mut vcx);
    let opacity = vcx.update(|_, cx| kimbo::look::current(cx).opacity);
    assert!(
        (opacity - 0.4).abs() < 1e-6,
        "live while dragging: {opacity}"
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "Background opacity").as_deref(),
        Some("40%")
    );
    std::thread::sleep(Duration::from_millis(50));
    vcx.run_until_parked();
    assert_eq!(saves_run(&mut vcx), saves, "nothing saved while dragging");
    assert_eq!(current_settings(&mut vcx).prefs.background_opacity, 100);

    vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    settle(&mut vcx);
    wait_saved(&mut vcx);
    assert_eq!(current_settings(&mut vcx).prefs.background_opacity, 40);
    assert_eq!(own_prefs(&home)["backgroundOpacity"], 40);
    assert_eq!(saves_run(&mut vcx), saves + 1, "one write");
    let opacity = vcx.update(|_, cx| kimbo::look::current(cx).opacity);
    assert!((opacity - 0.4).abs() < 1e-6);
}

/// No General row is "Coming soon" any more. "Confirm before quitting" is
/// live: it shows the saved value, has no tag, and a click turns it on
/// and saves. The bell rows show their values
/// without the tag.
#[gpui::test]
async fn general_rows_are_live_and_show_values(cx: &mut TestAppContext) {
    install_with(cx, |home| {
        let today = home.join("Library/Application Support/kimbo");
        std::fs::create_dir_all(&today).unwrap();
        std::fs::write(today.join("ui-prefs.json"), r#"{"confirmQuit": false}"#).unwrap();
    });
    let (handle, mut vcx) = open(cx).await;
    assert!(!current_settings(&mut vcx).prefs.confirm_quit);
    open_general(&mut vcx, handle);
    const CONFIRM: &str = "Confirm before quitting with active panes";
    assert!(switch_off(&mut vcx, CONFIRM), "shows today's value");
    bounds(&mut vcx, "settings-row-2");
    assert!(
        vcx.debug_bounds("coming-soon:Confirm before quitting with active panes")
            .is_none(),
        "the confirm row is live, no Coming soon tag"
    );
    // The bell rows show their
    // values (on and off by default) without the tag.
    assert!(!switch_off(&mut vcx, "Flash on bell"));
    assert!(switch_off(&mut vcx, "Play sound on bell"));
    assert!(vcx.debug_bounds("coming-soon:Flash on bell").is_none());
    assert!(vcx.debug_bounds("coming-soon:Play sound on bell").is_none());

    let saves = saves_run(&mut vcx);
    click_on(&mut vcx, &format!("switch:{CONFIRM}"));
    assert!(!switch_off(&mut vcx, CONFIRM), "the click turned it on");
    assert!(current_settings(&mut vcx).prefs.confirm_quit);
    assert_eq!(saves_run(&mut vcx), saves + 1, "one save");
}

/// The switch reaches the panes of both windows, a new tab too, and is
/// saved.
#[gpui::test]
async fn option_as_alt_reaches_every_pane(cx: &mut TestAppContext) {
    use kimbo::engine::OptionAsAlt;
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    let choices = |handle: WindowHandle<KimboWindow>, vcx: &mut VisualTestContext| {
        let mut out = Vec::new();
        handle
            .update(vcx, |root, _, cx| {
                root.tabs()
                    .for_each_view(cx, |view, _| out.push(view.option_as_alt()));
            })
            .unwrap();
        out
    };
    assert_eq!(choices(a, &mut vcx), [OptionAsAlt::None]);

    open_general(&mut vcx, a);
    assert!(switch_off(&mut vcx, "Option key sends Alt"), "the default");
    click_on(&mut vcx, "switch:Option key sends Alt");
    wait_saved(&mut vcx);
    assert_eq!(own_prefs(&home)["optionAsAlt"], true);
    a.update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    settle(&mut vcx);
    assert_eq!(choices(a, &mut vcx), [OptionAsAlt::Both; 2]);
    assert_eq!(choices(b, &mut vcx_b), [OptionAsAlt::Both]);
}

#[gpui::test]
async fn the_clipboard_switch_saves(cx: &mut TestAppContext) {
    const COPY: &str = "Let programs copy to the clipboard";
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    open_general(&mut vcx, handle);
    assert!(!switch_off(&mut vcx, COPY), "on by default");
    click_on(&mut vcx, &format!("switch:{COPY}"));
    wait_saved(&mut vcx);
    assert!(switch_off(&mut vcx, COPY));
    assert_eq!(own_prefs(&home)["programsCopy"], false);
}

#[gpui::test]
async fn bell_rows_save(cx: &mut TestAppContext) {
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    open_general(&mut vcx, handle);
    let saves = saves_run(&mut vcx);
    click_on(&mut vcx, "switch:Play sound on bell");
    wait_saved(&mut vcx);
    assert!(!switch_off(&mut vcx, "Play sound on bell"), "now on");
    assert!(current_settings(&mut vcx).prefs.bell_sound);
    assert_eq!(own_prefs(&home)["bellSound"], true);
    click_on(&mut vcx, "switch:Flash on bell");
    wait_saved(&mut vcx);
    assert!(switch_off(&mut vcx, "Flash on bell"), "now off");
    assert!(!current_settings(&mut vcx).prefs.bell_visual);
    assert_eq!(own_prefs(&home)["bellVisual"], false);
    assert!(saves_run(&mut vcx) > saves);
}

#[gpui::test]
async fn show_welcome_opens_the_popup_over_settings(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    open_general(&mut vcx, handle);
    click_on(&mut vcx, "button:Show welcome");
    assert!(welcome(&mut vcx, handle).is_some(), "the welcome is shown");
    assert!(settings(&mut vcx, handle).is_some(), "Settings stays open");
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(welcome(&mut vcx, handle).is_none());
    assert!(settings(&mut vcx, handle).is_some());
}

/// Starts an opacity drag on the Appearance page and moves it to 40 %
/// (previewed in the shared look, nothing saved).
fn drag_opacity_to_40(vcx: &mut VisualTestContext) {
    let track = reveal(vcx, "slider-track:Background opacity");
    let y = track.center().y;
    vcx.simulate_mouse_down(
        point(track.right(), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    let at = point(track.left() + track.size.width * 0.4, y);
    vcx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::none());
    draw(vcx);
    let opacity = vcx.update(|_, cx| kimbo::look::current(cx).opacity);
    assert!((opacity - 0.4).abs() < 1e-6, "previewed: {opacity}");
}

/// Closing Settings, or switching its page, in the middle
/// of an opacity drag puts the saved opacity back in every window, and
/// saves nothing.
#[gpui::test]
async fn leaving_mid_drag_restores_the_saved_opacity(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let bar_alpha = |vcx: &mut VisualTestContext| {
        b.update(vcx, |root, _, cx| root.title_bar().read(cx).background().a)
            .expect("window B")
    };
    let saves = saves_run(&mut vcx_a);

    // Closed with Escape, no release.
    open_appearance(&mut vcx_a, a);
    drag_opacity_to_40(&mut vcx_a);
    draw(&mut vcx_b);
    assert!((bar_alpha(&mut vcx_b) - 0.4).abs() < 1e-3, "B previews too");
    vcx_a.simulate_keystrokes("escape");
    settle(&mut vcx_a);
    assert!(settings(&mut vcx_a, a).is_none(), "escape closed Settings");
    let opacity = vcx_a.update(|_, cx| kimbo::look::current(cx).opacity);
    assert_eq!(opacity, 1.0, "the saved opacity is back");
    draw(&mut vcx_b);
    assert_eq!(bar_alpha(&mut vcx_b), 1.0, "B's title bar is opaque again");

    // A page switch, no release.
    let view = open_appearance(&mut vcx_a, a);
    drag_opacity_to_40(&mut vcx_a);
    vcx_a.update(|window, cx| view.update(cx, |v, cx| v.set_page(SettingsPage::About, window, cx)));
    settle(&mut vcx_a);
    let opacity = vcx_a.update(|_, cx| kimbo::look::current(cx).opacity);
    assert_eq!(opacity, 1.0, "the page switch put it back");
    vcx_a.simulate_mouse_up(
        point(px(0.0), px(0.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    settle(&mut vcx_a);
    assert_eq!(current_settings(&mut vcx_a).prefs.background_opacity, 100);
    assert_eq!(saves_run(&mut vcx_a), saves, "nothing saved");
}

/// Closing the whole window (the red light, Window >
/// Close) in the middle of an opacity drag puts the saved opacity back in
/// the other windows, and saves nothing.
#[gpui::test]
async fn closing_the_window_mid_drag_restores_the_saved_opacity(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let saves = saves_run(&mut vcx_a);

    open_appearance(&mut vcx_a, a);
    drag_opacity_to_40(&mut vcx_a);
    draw(&mut vcx_b);
    let bar_alpha = |vcx: &mut VisualTestContext| {
        b.update(vcx, |root, _, cx| root.title_bar().read(cx).background().a)
            .expect("window B")
    };
    assert!((bar_alpha(&mut vcx_b) - 0.4).abs() < 1e-3, "B previews too");

    // Same route as the red light and Window > Close.
    vcx_a.update(|window, cx| window.dispatch_action(Box::new(kimbo::CloseWindow), cx));
    vcx_b.run_until_parked();
    assert!(
        a.update(&mut vcx_b, |_, _, _| ()).is_err(),
        "window A closed"
    );
    let opacity = vcx_b.update(|_, cx| kimbo::look::current(cx).opacity);
    assert_eq!(opacity, 1.0, "the saved opacity is back");
    draw(&mut vcx_b);
    assert_eq!(bar_alpha(&mut vcx_b), 1.0, "B's title bar is opaque again");
    assert_eq!(current_settings(&mut vcx_b).prefs.background_opacity, 100);
    assert_eq!(saves_run(&mut vcx_b), saves, "nothing saved");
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
    open_settings(vcx, handle)
}

/// A Kimbo 1 format theme file `ocean.json` in the themes folder.
fn write_ocean(home: &std::path::Path) {
    let dir = home.join("Library/Application Support/kimbo/themes");
    std::fs::create_dir_all(&dir).unwrap();
    let mut t = kimbo_config::JsonTheme::builtin("kimbo-dark").expect("builtin theme");
    t.name = "Ocean".into();
    t.theme_type = "dark".into();
    t.colors
        .insert("titleBar.background".into(), "#103050".into());
    std::fs::write(
        dir.join("ocean.json"),
        serde_json::to_vec_pretty(&t).unwrap(),
    )
    .unwrap();
}

/// The card of `slug` is drawn with the `Active` pill inside it.
fn active_pill_in_card(vcx: &mut VisualTestContext, slug: &str) -> bool {
    draw(vcx);
    let Some(pill) = vcx.debug_bounds(selector(format!("theme-active:{slug}"))) else {
        return false;
    };
    let card = bounds(vcx, &format!("theme-card-{slug}"));
    assert!(card.contains(&pill.center()), "the pill sits in its card");
    true
}

#[gpui::test]
async fn appearance_shows_the_built_in_themes_and_the_active_one(cx: &mut TestAppContext) {
    install_with(cx, write_ocean);
    let (handle, mut vcx) = open(cx).await;
    let view = open_appearance(&mut vcx, handle);
    let titles: Vec<String> = rows_shown(&mut vcx, &view)
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert_eq!(
        titles,
        [
            "Density",
            "App icon",
            "Border around a single pane",
            "Fit tabs to their titles",
            "Background opacity",
            "Transparent black background",
            "Cursor style",
            "Cursor blink",
            "Notification position",
        ]
    );
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).sections_shown().to_vec()),
        [
            "Appearance",
            "Window",
            "Cursor",
            "Notifications",
            "Theme",
            "Community gallery"
        ]
        .map(gpui::SharedString::from)
        .to_vec()
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "Background opacity").as_deref(),
        Some("100%")
    );
    assert_eq!(
        description_of(&mut vcx, &view, "Density"),
        "Affects padding and row heights in Settings."
    );
    assert_eq!(
        description_of(&mut vcx, &view, "Notification position"),
        "Where notifications appear in the window."
    );
    let dark = bounds(&mut vcx, "theme-card-kimbo-dark");
    let light = bounds(&mut vcx, "theme-card-kimbo-light");
    assert_eq!(dark.top(), light.top(), "one row of cards");
    assert!(dark.right() < light.left(), "Kimbo Dark first");
    // This store has no theme library over the `HOME` (tests/themes.rs
    // covers the installed grid), so the grid lists the built-ins only.
    assert!(
        vcx.debug_bounds("theme-card-ocean").is_none(),
        "the library here lists the built-ins only"
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "Theme").as_deref(),
        Some("kimbo-dark"),
        "Kimbo Dark is the selected card"
    );
    assert!(active_pill_in_card(&mut vcx, "kimbo-dark"));
    assert!(!active_pill_in_card(&mut vcx, "kimbo-light"));

    // The active theme always has a card: after the four built-ins, the
    // first of the second row.
    vcx.update(|_, cx| kimbo::settings::update(cx, |s| s.config.theme.name = "ocean".into()));
    settle(&mut vcx);
    let ocean = bounds(&mut vcx, "theme-card-ocean");
    let dark = bounds(&mut vcx, "theme-card-kimbo-dark");
    let classic_light = bounds(&mut vcx, "theme-card-kimbo-classic-light");
    assert!(ocean.top() > dark.top(), "second row");
    assert_eq!(ocean.top(), classic_light.top());
    assert!(classic_light.right() < ocean.left(), "after the built-ins");
    assert_eq!(
        value_shown(&mut vcx, &view, "Theme").as_deref(),
        Some("ocean")
    );
    assert!(active_pill_in_card(&mut vcx, "ocean"));
    assert!(!active_pill_in_card(&mut vcx, "kimbo-dark"));
}

#[gpui::test]
async fn clicking_a_card_switches_every_window(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let view = open_appearance(&mut vcx_a, a);
    click_on(&mut vcx_a, "theme-card-kimbo-light");
    let slug = vcx_a.update(|_, cx| kimbo::look::current(cx).theme.slug.clone());
    assert_eq!(slug, "kimbo-light");
    draw(&mut vcx_b);
    let light = kimbo::look::Look {
        theme: kimbo_config::look::builtin("kimbo-light").unwrap(),
        ..kimbo::look::Look::builtin_default()
    };
    let bar = b
        .update(&mut vcx_b, |root, _, cx| {
            root.title_bar().read(cx).background()
        })
        .unwrap();
    assert_eq!(
        bar,
        light.rgba(kimbo::look::TokenKey::Chrome),
        "B's title bar is light"
    );
    wait_saved(&mut vcx_a);
    assert_eq!(own_config(&home).theme.name, "kimbo-light");
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Theme").as_deref(),
        Some("kimbo-light")
    );
    assert!(active_pill_in_card(&mut vcx_a, "kimbo-light"));

    // Keys: Tab to the Kimbo Dark card (around the dialog's stops), Space
    // picks it.
    for _ in 0..30 {
        if focused_control(&mut vcx_a, &view).as_deref() == Some("Kimbo Dark") {
            break;
        }
        vcx_a.simulate_keystrokes("tab");
        draw(&mut vcx_a);
    }
    assert_eq!(
        focused_control(&mut vcx_a, &view).as_deref(),
        Some("Kimbo Dark")
    );
    vcx_a.simulate_keystrokes("space");
    settle(&mut vcx_a);
    let slug = vcx_a.update(|_, cx| kimbo::look::current(cx).theme.slug.clone());
    assert_eq!(slug, "kimbo-dark", "Space picks the focused card");
    vcx_a.simulate_keystrokes("tab enter");
    settle(&mut vcx_a);
    let slug = vcx_a.update(|_, cx| kimbo::look::current(cx).theme.slug.clone());
    assert_eq!(slug, "kimbo-light", "Enter picks the focused card");
    assert!(settings(&mut vcx_a, a).is_some(), "Settings stays open");
}

#[gpui::test]
async fn density_changes_rows_live(cx: &mut TestAppContext) {
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    open_appearance(&mut vcx, handle);
    let comfortable = bounds(&mut vcx, "settings-row-0").size.height;
    assert_eq!(
        bounds(&mut vcx, "settings-nav-general").size.height,
        px(36.0)
    );
    click_on(&mut vcx, "chip:Roomy");
    assert_eq!(current_settings(&mut vcx).prefs.density, Density::Roomy);
    assert_eq!(
        bounds(&mut vcx, "settings-row-0").size.height,
        comfortable + px(8.0)
    );
    assert_eq!(
        bounds(&mut vcx, "settings-nav-general").size.height,
        px(40.0)
    );
    click_on(&mut vcx, "chip:Compact");
    assert_eq!(
        bounds(&mut vcx, "settings-row-0").size.height,
        comfortable - px(8.0)
    );
    assert_eq!(
        bounds(&mut vcx, "settings-nav-general").size.height,
        px(32.0)
    );
    wait_saved(&mut vcx);
    assert_eq!(own_prefs(&home)["density"], "compact");
}

#[gpui::test]
async fn notification_position_moves_visible_toasts(cx: &mut TestAppContext) {
    use kimbo::look::metrics::{LINE, TAB_ROW_LINE_Y};
    let home = install(cx);
    // The toasts' slide runs on the test clock: without motion they sit
    // where they rest.
    cx.update(|cx| cx.set_reduce_motion(true));
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    let id = b
        .update(&mut vcx_b, |root, _, cx| {
            root.show_toast(kimbo::toast::Toast::info("Hello").sticky(), cx)
        })
        .unwrap();
    draw(&mut vcx_b);
    let toast = format!("toast-{}", id.0);
    let before = bounds(&mut vcx_b, &toast);
    assert!(
        before.top() > px(TAB_ROW_LINE_Y + LINE + 8.0),
        "at the bottom"
    );
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let view = open_appearance(&mut vcx_a, a);
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Notification position").as_deref(),
        Some("Bottom")
    );
    click_on(&mut vcx_a, "select:Notification position");
    vcx_a.simulate_keystrokes("down enter");
    settle(&mut vcx_a);
    draw(&mut vcx_b);
    let top = px(TAB_ROW_LINE_Y + LINE + 8.0);
    let after = bounds(&mut vcx_b, &toast);
    assert_eq!(after.top(), top, "B's toast moved up");
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Notification position").as_deref(),
        Some("Top")
    );
    wait_saved(&mut vcx_a);
    assert_eq!(own_config(&home).toast.position, "top");
}

/// Settings open at Font in the board's window size.
fn open_font(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<SettingsView> {
    board_size(vcx);
    handle
        .update(vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::Font), window, cx)
        })
        .unwrap();
    draw(vcx);
    open_settings(vcx, handle)
}

/// Every pane's font in the window, hidden tabs included.
fn pane_fonts(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<kimbo_config::look::TerminalFont> {
    handle
        .update(vcx, |root, _, cx| {
            let mut out = Vec::new();
            root.tabs()
                .for_each_view(cx, |view, _| out.push(view.font().clone()));
            out
        })
        .expect("window open")
}

/// Clicks the number field `label`, replaces its text with `text` and
/// presses Enter.
fn type_number(vcx: &mut VisualTestContext, label: &str, text: &str) {
    click_on(vcx, &format!("number:{label}"));
    vcx.simulate_keystrokes("cmd-a");
    vcx.simulate_input(text);
    vcx.simulate_keystrokes("enter");
    settle(vcx);
}

#[gpui::test]
async fn font_controls_apply_to_every_pane(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    // A second tab in A: a hidden pane takes the font too.
    a.update(&mut vcx_a, |root, window, cx| {
        root.new_tab_in(None, window, cx)
    })
    .unwrap();
    settle(&mut vcx_a);
    let view = open_font(&mut vcx_a, a);
    assert_eq!(
        rows_shown(&mut vcx_a, &view),
        [
            ("Terminal font".to_string(), String::new()),
            (
                "Size".to_string(),
                "12–20px works well on retina displays.".to_string()
            ),
            ("Line height".to_string(), String::new()),
            (
                "Enable ligatures".to_string(),
                "Renders →, =>, ≠, etc. as glyphs.".to_string()
            ),
        ]
    );
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Size").as_deref(),
        Some("12.5")
    );
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Line height").as_deref(),
        Some("1.6")
    );

    type_number(&mut vcx_a, "Size", "16");
    type_number(&mut vcx_a, "Line height", "1.25");
    for (h, vcx) in [(a, &mut vcx_a), (b, &mut vcx_b)] {
        draw(vcx);
        let fonts = pane_fonts(vcx, h);
        assert!(!fonts.is_empty());
        for font in &fonts {
            assert_eq!(font.size, 16.0, "every pane takes the size");
            assert_eq!(font.line_height, 1.25, "every pane takes the line height");
        }
    }
    assert_eq!(pane_fonts(&mut vcx_a, a).len(), 2, "both tabs of A");
    wait_saved(&mut vcx_a);
    let saved = own_config(&home).font;
    assert_eq!(saved.size, 16.0);
    assert_eq!(saved.line_height, 1.25);

    // Family: JetBrains Mono, picked with the keys. (The gpui test
    // platform's text system lists only the bundled fonts, so Menlo is
    // not offered here; JetBrains Mono is bundled and always listed.)
    let choices = vcx_a.update(|_, cx| {
        let installed = kimbo::look::fonts::installed_families(cx);
        kimbo::settings_ui::pages::font_choices(&installed, "Geist Mono")
    });
    let jetbrains = choices
        .iter()
        .position(|f| f == "JetBrains Mono")
        .unwrap_or_else(|| panic!("JetBrains Mono listed: {choices:?}"));
    click_on(&mut vcx_a, "select:Terminal font");
    vcx_a.simulate_keystrokes(&vec!["down"; jetbrains].join(" "));
    vcx_a.simulate_keystrokes("enter");
    settle(&mut vcx_a);
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Terminal font").as_deref(),
        Some("JetBrains Mono")
    );
    for (h, vcx) in [(a, &mut vcx_a), (b, &mut vcx_b)] {
        draw(vcx);
        // The family each pane takes. (The drawn family is the
        // fallback here: the test platform measures with no system or
        // bundled faces; term_pixels checks real redraws.)
        for font in pane_fonts(vcx, h) {
            assert_eq!(font.family, "JetBrains Mono");
        }
    }
    wait_saved(&mut vcx_a);
    assert_eq!(own_config(&home).font.family, "JetBrains Mono");
}

#[gpui::test]
async fn preview_follows_the_settings(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    open_font(&mut vcx_a, a);
    let before = bounds(&mut vcx_a, "font-preview");
    type_number(&mut vcx_a, "Size", "20");
    let after = bounds(&mut vcx_a, "font-preview");
    assert!(
        after.size.height > before.size.height,
        "the preview grows: {:?} -> {:?}",
        before.size.height,
        after.size.height
    );

    assert!(vcx_a.update(|_, cx| cx.global::<kimbo::term_view::TerminalOptions>().ligatures));
    click_on(&mut vcx_a, "switch:Enable ligatures");
    assert!(switch_off(&mut vcx_a, "Enable ligatures"));
    assert!(!vcx_a.update(|_, cx| cx.global::<kimbo::term_view::TerminalOptions>().ligatures));
    draw(&mut vcx_b);
    let term = front_view(&mut vcx_b, b);
    assert!(
        !vcx_b.update(|_, cx| term.read(cx).options().ligatures),
        "B's pane takes it"
    );
}

/// ⌘+, ⌘= and ⌘- change the text in both windows, hidden tabs included,
/// and save nothing. ⌘0 brings the size of the settings back.
#[gpui::test]
async fn text_size_keys_zoom_every_pane_and_save_nothing(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    a.update(&mut vcx_a, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    let (b, mut vcx_b) = open(cx).await;
    settle(&mut vcx_a);
    wait_saved(&mut vcx_a);
    let saves = saves_run(&mut vcx_a);
    let mut shows = |vcx_a: &mut VisualTestContext, want: f32| {
        draw(vcx_a);
        draw(&mut vcx_b);
        let mut sizes: Vec<f32> = pane_fonts(vcx_a, a).iter().map(|f| f.size).collect();
        sizes.extend(pane_fonts(&mut vcx_b, b).iter().map(|f| f.size));
        assert_eq!(sizes, [want; 3], "two tabs of A and one of B");
    };
    shows(&mut vcx_a, 12.5);
    vcx_a.simulate_keystrokes("cmd-+");
    shows(&mut vcx_a, 13.5);
    vcx_a.simulate_keystrokes("cmd-=");
    shows(&mut vcx_a, 14.5);
    vcx_a.simulate_keystrokes("cmd--");
    shows(&mut vcx_a, 13.5);

    // The line height changes, the zoomed size stays.
    vcx_a.update(|_, cx| kimbo::settings::update(cx, |s| s.config.font.line_height = 1.5));
    settle(&mut vcx_a);
    shows(&mut vcx_a, 13.5);
    vcx_a.simulate_keystrokes("cmd-0");
    shows(&mut vcx_a, 12.5);

    // The limits are those of the settings: 8 and 40.
    for _ in 0..40 {
        vcx_a.simulate_keystrokes("cmd-+");
    }
    shows(&mut vcx_a, 40.0);
    for _ in 0..40 {
        vcx_a.simulate_keystrokes("cmd--");
    }
    shows(&mut vcx_a, 8.0);
    assert_eq!(current_settings(&mut vcx_a).config.font.size, 12.5);
    wait_saved(&mut vcx_a);
    assert_eq!(
        saves_run(&mut vcx_a),
        saves + 1,
        "only the line height was saved"
    );

    // A size chosen in Settings wins over the zoom.
    vcx_a.update(|_, cx| kimbo::settings::update(cx, |s| s.config.font.size = 16.0));
    settle(&mut vcx_a);
    shows(&mut vcx_a, 16.0);
}

#[gpui::test]
async fn bad_number_input_changes_nothing(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let view = open_font(&mut vcx_a, a);
    let saves = saves_run(&mut vcx_a);
    type_number(&mut vcx_a, "Size", "abc");
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Size").as_deref(),
        Some("12.5")
    );
    assert_eq!(current_settings(&mut vcx_a).config.font.size, 12.5);
    wait_saved(&mut vcx_a);
    assert_eq!(saves_run(&mut vcx_a), saves, "nothing saved");

    type_number(&mut vcx_a, "Size", "100");
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Size").as_deref(),
        Some("40")
    );
    assert_eq!(current_settings(&mut vcx_a).config.font.size, 40.0);
}

/// A switch is a tab stop the page knows. Tab after the
/// last number field lands on the ligatures switch, and Space flips it.
#[gpui::test]
async fn tab_reaches_a_switch_and_space_toggles_it(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_font(&mut vcx, a);
    for _ in 0..3 {
        vcx.simulate_keystrokes("tab");
        draw(&mut vcx);
    }
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("Line height")
    );
    vcx.simulate_keystrokes("tab");
    draw(&mut vcx);
    vcx.simulate_keystrokes("space");
    settle(&mut vcx);
    assert!(
        !current_settings(&mut vcx).config.font.ligatures,
        "Space on the switch turned ligatures off"
    );
    assert!(switch_off(&mut vcx, "Enable ligatures"));
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("Enable ligatures"),
        "the page knows its switch has the keys"
    );
}

const PROMPT: &str = "Press keys…";

/// Settings open at Keybinds in the board's window size.
fn open_keybinds(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<SettingsView> {
    board_size(vcx);
    handle
        .update(vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::Keybinds), window, cx)
        })
        .unwrap();
    draw(vcx);
    open_settings(vcx, handle)
}

/// What the row of `id` shows at the right: its caps, or the prompt.
fn caps(vcx: &mut VisualTestContext, view: &Entity<SettingsView>, id: &str) -> String {
    draw(vcx);
    value_shown(vcx, view, &format!("keybind-{id}"))
        .unwrap_or_else(|| panic!("row {id} was not drawn"))
}

fn tab_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().len())
        .expect("window open")
}

fn toast_messages(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<String> {
    handle
        .update(vcx, |root, _, _| {
            root.toasts()
                .into_iter()
                .map(|t| {
                    assert_eq!(t.kind, kimbo::toast::ToastKind::Info, "{}", t.message);
                    t.message
                })
                .collect()
        })
        .expect("window open")
}

fn last_toast(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<String> {
    toast_messages(vcx, handle).pop()
}

/// The shortcut the menu `menu` shows on its item `title`, as gpui builds
/// each menu item: the first binding of the item's action.
fn menu_shortcut(vcx: &mut VisualTestContext, menu: &str, title: &str) -> Option<String> {
    vcx.update(|_, cx| {
        let menus = cx.get_menus().expect("the test platform keeps the menus");
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let menu = menus
            .into_iter()
            .find(|m| m.name.as_ref() == menu)
            .unwrap_or_else(|| panic!("no {menu} menu"));
        menu.items.iter().find_map(|item| match item {
            gpui::OwnedMenuItem::Action { name, action, .. } if name == title => {
                keymap.bindings_for_action(action.as_ref()).next().map(|b| {
                    b.keystrokes()
                        .iter()
                        .map(|k| k.unparse(gpui::OperatingSystem::Mac))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
            }
            _ => None,
        })
    })
}

fn mac(chord: &'static str) -> String {
    gpui::Keystroke::parse(chord)
        .unwrap()
        .unparse(gpui::OperatingSystem::Mac)
}

/// Clicks the row of `id`, starting a capture on it.
fn capture(vcx: &mut VisualTestContext, view: &Entity<SettingsView>, id: &str) {
    click_on(vcx, &format!("keybind-{id}"));
    assert_eq!(caps(vcx, view, id), PROMPT, "{id} captures");
}

fn press(vcx: &mut VisualTestContext, keys: &str) {
    vcx.simulate_keystrokes(keys);
    settle(vcx);
}

#[gpui::test]
async fn keybinds_lists_every_action_with_its_chord(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_keybinds(&mut vcx, a);
    assert_eq!(view.read_with(&vcx, |v, _| v.heading_shown()), "Keybinds");
    let sections: Vec<String> = view.read_with(&vcx, |v, _| {
        v.sections_shown().iter().map(|s| s.to_string()).collect()
    });
    assert_eq!(
        sections,
        ["Application", "Tabs", "Panes", "Navigation", "Editing"]
    );
    let order = [
        "new_window",
        "quit",
        "new_tab",
        "reopen_tab",
        "close_tab",
        "next_tab",
        "prev_tab",
        "waiting_agent",
        "split_vertical",
        "split_horizontal",
        "close_pane",
        "focus_up",
        "focus_down",
        "focus_left",
        "focus_right",
        "command_palette",
        "projects",
        "settings",
        "jump_prev_prompt",
        "jump_next_prompt",
        "find",
        "clear",
    ];
    assert_eq!(order.len(), kimbo::keys::ACTIONS.len());
    let mut last_top = None;
    for id in order {
        let top = bounds(&mut vcx, &format!("keybind-{id}")).top();
        if let Some(prev) = last_top {
            assert!(top > prev, "{id} is drawn below the row before it");
        }
        last_top = Some(top);
    }
    assert_eq!(caps(&mut vcx, &view, "split_vertical"), "⌘ D");
    assert_eq!(caps(&mut vcx, &view, "clear"), "⌘ L");
    assert_eq!(caps(&mut vcx, &view, "jump_prev_prompt"), "⌘ ⇧ ↑");
    // One combined cap per shortcut.
    bounds(&mut vcx, "keybind-split_vertical-keys");
    bounds(&mut vcx, "button:Reset to defaults");
}

#[gpui::test]
async fn capture_rebinds_and_saves(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let view = open_keybinds(&mut vcx_a, a);
    capture(&mut vcx_a, &view, "new_tab");
    press(&mut vcx_a, "cmd-alt-n");
    assert_eq!(caps(&mut vcx_a, &view, "new_tab"), "⌘ ⌥ N");
    assert!(settings(&mut vcx_a, a).is_some(), "Settings stays open");
    assert_eq!(tab_count(&mut vcx_a, a), 1, "the chord opened nothing");
    wait_saved(&mut vcx_a);
    let saved = own_config(&home).keybindings.bindings;
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved.get("new_tab").map(String::as_str), Some("cmd-alt-n"));

    // B, untouched, has the new chord.
    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();
    assert_eq!(tab_count(&mut vcx_b, b), 1);
    press(&mut vcx_b, "cmd-alt-n");
    assert_eq!(tab_count(&mut vcx_b, b), 2, "⌘⌥N opens a tab in B");
    press(&mut vcx_b, "cmd-t");
    assert_eq!(tab_count(&mut vcx_b, b), 2, "⌘T no longer does");
    assert_eq!(
        menu_shortcut(&mut vcx_b, "File", "New Tab"),
        Some(mac("cmd-alt-n"))
    );
}

#[gpui::test]
async fn capture_refusals_show_todays_toasts(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_keybinds(&mut vcx, a);
    wait_saved(&mut vcx);
    let saves = saves_run(&mut vcx);

    capture(&mut vcx, &view, "new_tab");
    press(&mut vcx, "ctrl-x");
    assert_eq!(
        last_toast(&mut vcx, a).as_deref(),
        Some("Shortcuts must include ⌘")
    );
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ T", "unchanged");

    capture(&mut vcx, &view, "new_tab");
    press(&mut vcx, "cmd-d");
    assert_eq!(
        last_toast(&mut vcx, a).as_deref(),
        Some("⌘D is already bound to Split right")
    );
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ T");
    assert_eq!(caps(&mut vcx, &view, "split_vertical"), "⌘ D");

    capture(&mut vcx, &view, "new_tab");
    press(&mut vcx, "cmd-m");
    assert_eq!(
        last_toast(&mut vcx, a).as_deref(),
        Some("⌘M is already bound to Minimize")
    );
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ T");
    assert_eq!(tab_count(&mut vcx, a), 1);
    wait_saved(&mut vcx);
    assert_eq!(saves_run(&mut vcx), saves, "nothing saved");
}

#[gpui::test]
async fn capture_ignores_key_repeats(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_keybinds(&mut vcx, a);
    capture(&mut vcx, &view, "new_tab");
    // The repeat of a held Enter (as when the capture was started with
    // Enter held) is no chord: no toast, still capturing.
    vcx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    settle(&mut vcx);
    assert_eq!(caps(&mut vcx, &view, "new_tab"), PROMPT);
    assert!(toast_messages(&mut vcx, a).is_empty());
    press(&mut vcx, "cmd-alt-n");
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ ⌥ N");
}

#[gpui::test]
async fn escape_cancels_capture_not_settings(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_keybinds(&mut vcx, a);
    capture(&mut vcx, &view, "new_tab");
    press(&mut vcx, "escape");
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ T");
    assert!(settings(&mut vcx, a).is_some(), "Settings still open");
    assert!(toast_messages(&mut vcx, a).is_empty());
    // The row has the keys again: Space captures, Escape cancels.
    press(&mut vcx, "space");
    assert_eq!(caps(&mut vcx, &view, "new_tab"), PROMPT);
    press(&mut vcx, "escape");
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ T");
    press(&mut vcx, "escape");
    assert!(settings(&mut vcx, a).is_none(), "the next Escape closes");
}

#[gpui::test]
async fn capture_swallows_command_keys(cx: &mut TestAppContext) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "kimbo-test-settings-cap-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("in");
    install_command(
        cx,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("stty raw -echo; cat > '{}'", file.display()),
        ],
    );
    cx.update(|cx| cx.set_global(kimbo::QuitRequests::default()));
    let (a, mut vcx) = open(cx).await;
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !file.exists() {
        assert!(Instant::now() < deadline, "cat never started");
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    // Out of the way of the rows clicked while they show.
    vcx.update(|_, cx| kimbo::settings::update(cx, |s| s.config.toast.position = "top".into()));
    let view = open_keybinds(&mut vcx, a);

    capture(&mut vcx, &view, "close_pane");
    press(&mut vcx, "cmd-t");
    assert_eq!(tab_count(&mut vcx, a), 1, "⌘T opened no tab");
    assert_eq!(caps(&mut vcx, &view, "close_pane"), "⌘ W");
    assert_eq!(
        last_toast(&mut vcx, a).as_deref(),
        Some("⌘T is already bound to New tab")
    );

    capture(&mut vcx, &view, "close_pane");
    press(&mut vcx, "cmd-q");
    let quits = vcx.update(|_, cx| cx.global::<kimbo::QuitRequests>().0);
    assert_eq!(quits, 0, "⌘Q did not quit");
    assert_eq!(
        last_toast(&mut vcx, a).as_deref(),
        Some("⌘Q is already bound to Quit")
    );

    capture(&mut vcx, &view, "close_pane");
    press(&mut vcx, "cmd-,");
    assert!(settings(&mut vcx, a).is_some(), "⌘, did not close Settings");
    assert_eq!(
        last_toast(&mut vcx, a).as_deref(),
        Some("⌘, is already bound to Settings")
    );
    assert_eq!(caps(&mut vcx, &view, "close_pane"), "⌘ W");

    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let got = std::fs::read(&file).unwrap();
    assert!(got.is_empty(), "the terminal received {got:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[gpui::test]
async fn capture_ends_when_settings_close(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;

    // Settings closes (⌘, from the menu: the action, not the key).
    let view = open_keybinds(&mut vcx, a);
    capture(&mut vcx, &view, "new_tab");
    vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo::OpenSettings), cx));
    settle(&mut vcx);
    assert!(settings(&mut vcx, a).is_none(), "Settings closed");
    press(&mut vcx, "cmd-t");
    assert_eq!(tab_count(&mut vcx, a), 2, "⌘T opens a tab after a close");

    // The page changes.
    let view = open_keybinds(&mut vcx, a);
    capture(&mut vcx, &view, "new_tab");
    click_on(&mut vcx, "settings-nav-general");
    assert_eq!(page(&mut vcx, a), SettingsPage::General);
    press(&mut vcx, "cmd-t");
    assert_eq!(
        tab_count(&mut vcx, a),
        3,
        "⌘T opens a tab after a page change"
    );

    // The window stops being key.
    let view = open_keybinds(&mut vcx, a);
    capture(&mut vcx, &view, "new_tab");
    vcx.deactivate_window();
    settle(&mut vcx);
    vcx.update(|window, _| window.activate_window());
    settle(&mut vcx);
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ T", "the capture ended");
    press(&mut vcx, "cmd-t");
    assert_eq!(
        tab_count(&mut vcx, a),
        4,
        "⌘T opens a tab after reactivation"
    );
}

#[gpui::test]
async fn reset_restores_every_shortcut(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_keybinds(&mut vcx, a);
    capture(&mut vcx, &view, "new_tab");
    press(&mut vcx, "cmd-alt-n");
    capture(&mut vcx, &view, "clear");
    press(&mut vcx, "cmd-alt-l");
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ ⌥ N");
    assert_eq!(caps(&mut vcx, &view, "clear"), "⌘ ⌥ L");
    wait_saved(&mut vcx);
    assert_eq!(own_config(&home).keybindings.bindings.len(), 2);

    click_on(&mut vcx, "button:Reset to defaults");
    assert_eq!(caps(&mut vcx, &view, "new_tab"), "⌘ T");
    assert_eq!(caps(&mut vcx, &view, "clear"), "⌘ L");
    wait_saved(&mut vcx);
    let text = std::fs::read_to_string(home.join("Library/Application Support/kimbo/config.toml"))
        .unwrap();
    assert!(own_config(&home).keybindings.bindings.is_empty(), "{text}");
    press(&mut vcx, "cmd-t");
    assert_eq!(tab_count(&mut vcx, a), 2, "⌘T opens a tab again");
}

fn open_workspaces(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<SettingsView> {
    board_size(vcx);
    handle
        .update(vcx, |root, window, cx| {
            root.open_settings(Some(SettingsPage::Workspaces), window, cx)
        })
        .unwrap();
    draw(vcx);
    open_settings(vcx, handle)
}

fn set_scan_dirs(vcx: &mut VisualTestContext, dirs: &[&str]) {
    let dirs: Vec<String> = dirs.iter().map(|d| d.to_string()).collect();
    vcx.update(|_, cx| kimbo::settings::update(cx, move |s| s.config.workspace.scan_dirs = dirs));
    draw(vcx);
}

fn scan_dirs(vcx: &mut VisualTestContext) -> Vec<String> {
    current_settings(vcx).config.workspace.scan_dirs
}

/// What the page drew for each scan directory row: (title, path). Each
/// row's Remove button lies wholly inside its row.
fn scan_rows(vcx: &mut VisualTestContext, view: &Entity<SettingsView>) -> Vec<(String, String)> {
    draw(vcx);
    let mut out = Vec::new();
    for n in 0.. {
        let Some(title) = value_shown(vcx, view, &format!("scan-dir-{n}")) else {
            break;
        };
        // Each row is really drawn (scrolled into view to be measured).
        reveal(vcx, &format!("scan-dir-{n}"));
        let path = value_shown(vcx, view, &format!("scan-dir-{n}-path")).unwrap();
        let row = bounds(vcx, &format!("scan-dir-{n}"));
        let remove = bounds(vcx, &format!("scan-dir-{n}-remove"));
        assert!(
            remove.left() >= row.left() && remove.right() <= row.right(),
            "row {n}'s Remove {remove:?} is cut off by its row {row:?}"
        );
        out.push((title, path));
    }
    out
}

fn enabled(vcx: &mut VisualTestContext, view: &Entity<SettingsView>, name: &str) -> bool {
    match value_shown(vcx, view, name).as_deref() {
        Some("enabled") => true,
        Some("disabled") => false,
        other => panic!("{name}: {other:?}"),
    }
}

fn row2(title: &str, path: &str) -> (String, String) {
    (title.into(), path.into())
}

#[gpui::test]
async fn scan_dirs_list_move_change_remove(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    set_scan_dirs(&mut vcx, &["~/Projects", "/tmp/a", "/tmp/b"]);
    let view = open_workspaces(&mut vcx, a);
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).sections_shown().to_vec()),
        ["Auto-detection", "Scan directories"]
    );
    assert_eq!(
        rows_shown(&mut vcx, &view),
        [(
            "Auto-detect projects".to_string(),
            "Kimbo scans listed folders for Git repos and shows them under ⌘K → Open project…"
                .to_string()
        )]
    );
    assert_eq!(
        scan_rows(&mut vcx, &view),
        [
            row2("Projects", "~/Projects"),
            row2("a", "/tmp/a"),
            row2("b", "/tmp/b"),
        ]
    );
    assert!(!enabled(&mut vcx, &view, "scan-dir-0-up"));
    assert!(enabled(&mut vcx, &view, "scan-dir-0-down"));
    assert!(enabled(&mut vcx, &view, "scan-dir-1-up"));
    assert!(enabled(&mut vcx, &view, "scan-dir-1-down"));
    assert!(enabled(&mut vcx, &view, "scan-dir-2-up"));
    assert!(!enabled(&mut vcx, &view, "scan-dir-2-down"));
    bounds(&mut vcx, "scan-dir-add");

    // Disabled ends refuse the click.
    click_on(&mut vcx, "scan-dir-0-up");
    click_on(&mut vcx, "scan-dir-2-down");
    assert_eq!(scan_dirs(&mut vcx), ["~/Projects", "/tmp/a", "/tmp/b"]);

    click_on(&mut vcx, "scan-dir-1-up");
    assert_eq!(scan_dirs(&mut vcx), ["/tmp/a", "~/Projects", "/tmp/b"]);
    assert_eq!(
        scan_rows(&mut vcx, &view),
        [
            row2("a", "/tmp/a"),
            row2("Projects", "~/Projects"),
            row2("b", "/tmp/b"),
        ]
    );
    wait_saved(&mut vcx);
    assert_eq!(
        own_config(&home).workspace.scan_dirs,
        ["/tmp/a", "~/Projects", "/tmp/b"]
    );

    click_on(&mut vcx, "scan-dir-0-down");
    assert_eq!(scan_dirs(&mut vcx), ["~/Projects", "/tmp/a", "/tmp/b"]);
    click_on(&mut vcx, "scan-dir-0-down");
    assert_eq!(scan_dirs(&mut vcx), ["/tmp/a", "~/Projects", "/tmp/b"]);

    click_on(&mut vcx, "scan-dir-2-remove");
    assert_eq!(scan_dirs(&mut vcx), ["/tmp/a", "~/Projects"]);
    // The removed button had the keys: they stay in the dialog, on the
    // Remove button of the row now last.
    assert!(settings(&mut vcx, a).is_some(), "Settings stays open");
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("scan-dir-1-remove")
    );
    assert_eq!(scan_rows(&mut vcx, &view).len(), 2);
    assert!(!enabled(&mut vcx, &view, "scan-dir-1-down"), "new last row");
    wait_saved(&mut vcx);
    assert_eq!(
        own_config(&home).workspace.scan_dirs,
        ["/tmp/a", "~/Projects"]
    );

    click_on(&mut vcx, "scan-dir-0-remove");
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("scan-dir-0-remove"),
        "the next row's Remove takes the keys"
    );
    click_on(&mut vcx, "scan-dir-0-remove");
    assert!(settings(&mut vcx, a).is_some(), "Settings stays open");
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("Add directory"),
        "with no row left, Add directory takes the keys"
    );
    assert!(scan_dirs(&mut vcx).is_empty());
    assert!(scan_rows(&mut vcx, &view).is_empty());
    assert_eq!(
        value_shown(&mut vcx, &view, "scan-dir-empty").as_deref(),
        Some("No scan directories.")
    );
    reveal(&mut vcx, "scan-dir-empty");
    wait_saved(&mut vcx);
    assert!(own_config(&home).workspace.scan_dirs.is_empty());
}

/// Answers the pending folder picker, checking its prompt.
fn answer_picker(vcx: &mut VisualTestContext, prompt: &str, answer: Option<std::path::PathBuf>) {
    assert!(vcx.did_prompt_for_paths(), "the folder picker opened");
    let prompt = prompt.to_string();
    vcx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files && !options.multiple);
        assert_eq!(options.prompt.as_deref(), Some(prompt.as_str()));
        answer.map(|p| vec![p])
    });
    settle(vcx);
}

#[gpui::test]
async fn add_and_change_use_the_folder_picker(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_workspaces(&mut vcx, a);
    assert_eq!(scan_dirs(&mut vcx), ["~/Projects"], "the default");
    let new = home.join("new");
    let other = home.join("other");
    std::fs::create_dir_all(&new).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let new_s = new.display().to_string();
    let other_s = other.display().to_string();

    click_on(&mut vcx, "scan-dir-add");
    answer_picker(&mut vcx, "Add", Some(new.clone()));
    assert_eq!(scan_dirs(&mut vcx), ["~/Projects", new_s.as_str()]);
    assert_eq!(
        scan_rows(&mut vcx, &view)[1],
        row2("new", &new_s),
        "the row shows the folder name and full path"
    );
    wait_saved(&mut vcx);
    assert_eq!(
        own_config(&home).workspace.scan_dirs,
        ["~/Projects", new_s.as_str()]
    );

    click_on(&mut vcx, "scan-dir-add");
    answer_picker(&mut vcx, "Add", Some(new.clone()));
    assert_eq!(
        scan_dirs(&mut vcx),
        ["~/Projects", new_s.as_str()],
        "not added twice"
    );

    click_on(&mut vcx, "scan-dir-0-change");
    answer_picker(&mut vcx, "Choose", Some(other.clone()));
    assert_eq!(scan_dirs(&mut vcx), [other_s.as_str(), new_s.as_str()]);
    assert_eq!(scan_rows(&mut vcx, &view)[0].0, "other");
    wait_saved(&mut vcx);
    assert_eq!(
        own_config(&home).workspace.scan_dirs,
        [other_s.as_str(), new_s.as_str()]
    );

    let runs = saves_run(&mut vcx);
    click_on(&mut vcx, "scan-dir-1-change");
    answer_picker(&mut vcx, "Choose", None);
    click_on(&mut vcx, "scan-dir-add");
    answer_picker(&mut vcx, "Add", None);
    assert_eq!(
        scan_dirs(&mut vcx),
        [other_s.as_str(), new_s.as_str()],
        "a cancelled picker changes nothing"
    );
    wait_saved(&mut vcx);
    assert_eq!(saves_run(&mut vcx), runs, "nothing was saved");
    assert!(!vcx.did_prompt_for_paths(), "no picker left open");
}

#[gpui::test]
async fn palette_scans_the_new_list_at_once(cx: &mut TestAppContext) {
    let home = install(cx);
    std::fs::create_dir_all(home.join("code-b/gamma/.git")).unwrap();
    // The source's data folders are an empty decoy: had the palette read
    // the config from disk, it would scan the default ~/Projects only.
    let decoy = home.join("decoy");
    std::fs::create_dir_all(&decoy).unwrap();
    cx.update(|cx| {
        cx.set_global(kimbo::palette::projects::ProjectSource {
            home: home.clone(),
            paths: DataPaths::for_home(&decoy),
        })
    });
    let (a, mut vcx) = open(cx).await;
    set_scan_dirs(&mut vcx, &[]);
    open_workspaces(&mut vcx, a);
    click_on(&mut vcx, "scan-dir-add");
    answer_picker(&mut vcx, "Add", Some(home.join("code-b")));

    vcx.simulate_keystrokes("cmd-o");
    settle(&mut vcx);
    let palette = a
        .update(&mut vcx, |root, _, _| root.palette().cloned())
        .unwrap()
        .expect("⌘O opened the palette");
    let labels: Vec<String> = palette.read_with(&vcx, |p, _| {
        p.labels().iter().map(|l| l.to_string()).collect()
    });
    assert_eq!(labels, ["gamma"]);
}

#[gpui::test]
async fn auto_detect_toggle_saves(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    open_workspaces(&mut vcx, a);
    open_workspaces(&mut vcx_b, b);
    assert!(current_settings(&mut vcx).config.workspace.auto_detect);
    assert!(!switch_off(&mut vcx, "Auto-detect projects"));

    click_on(&mut vcx, "switch:Auto-detect projects");
    assert!(!current_settings(&mut vcx).config.workspace.auto_detect);
    assert!(switch_off(&mut vcx, "Auto-detect projects"));
    draw(&mut vcx_b);
    assert!(
        switch_off(&mut vcx_b, "Auto-detect projects"),
        "window B's page follows"
    );
    wait_saved(&mut vcx);
    let text = std::fs::read_to_string(home.join("Library/Application Support/kimbo/config.toml"))
        .unwrap();
    let table: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(
        table["workspace"]["auto_detect"].as_bool(),
        Some(false),
        "{text}"
    );
}

/// A focused control that vanishes (its row removed from
/// outside the page) leaves the focus on nothing. That is not the focus
/// leaving the dialog: Settings stays open and keeps the keys.
#[gpui::test]
async fn a_vanishing_focused_row_keeps_settings_open(cx: &mut TestAppContext) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "kimbo-test-settings-vanish-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("in");
    install_command(
        cx,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("stty raw -echo; cat > '{}'", file.display()),
        ],
    );
    let (a, mut vcx) = open(cx).await;
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !file.exists() {
        assert!(Instant::now() < deadline, "cat never started");
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    set_scan_dirs(&mut vcx, &["~/Projects", "/tmp/a", "/tmp/b"]);
    let view = open_workspaces(&mut vcx, a);
    for _ in 0..20 {
        if focused_control(&mut vcx, &view).as_deref() == Some("scan-dir-2-remove") {
            break;
        }
        vcx.simulate_keystrokes("tab");
        draw(&mut vcx);
    }
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("scan-dir-2-remove")
    );

    // Another window (or a hot reload) shortens the list.
    set_scan_dirs(&mut vcx, &["~/Projects"]);
    settle(&mut vcx);
    assert!(
        settings(&mut vcx, a).is_some(),
        "Settings stays open when its focused row vanishes"
    );
    let dialog_has_keys =
        vcx.update(|window, cx| view.read(cx).focus_handle(cx).contains_focused(window, cx));
    assert!(dialog_has_keys, "the dialog has the keys");
    vcx.simulate_input("abc");
    vcx.simulate_keystrokes("enter");
    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let got = std::fs::read(&file).unwrap();
    assert!(got.is_empty(), "the terminal received {got:?}");

    // Focus moving to another element outside the dialog still closes it.
    vcx.simulate_keystrokes("cmd-t");
    settle(&mut vcx);
    assert!(settings(&mut vcx, a).is_none(), "⌘T closes Settings");
    std::fs::remove_dir_all(&dir).ok();
}

fn open_page(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    page: SettingsPage,
) -> Entity<SettingsView> {
    board_size(vcx);
    handle
        .update(vcx, |root, window, cx| {
            root.open_settings(Some(page), window, cx)
        })
        .unwrap();
    draw(vcx);
    open_settings(vcx, handle)
}

fn badge_origin(vcx: &mut VisualTestContext) -> Option<gpui::Point<Pixels>> {
    draw(vcx);
    vcx.debug_bounds("mascot-badge").map(|b| b.origin)
}

#[gpui::test]
async fn kimbo_widget_controls_apply_live(cx: &mut TestAppContext) {
    use kimbo::look::badge;
    use kimbo_config::look::Corner;
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    board_size(&mut vcx_b);
    let view = open_page(&mut vcx_a, a, SettingsPage::Kimbo);
    assert_eq!(
        vcx_a.update(|_, cx| view.read(cx).sections_shown().to_vec()),
        ["Widget", "Choose your Kimbo", "Shell integration"]
    );
    assert_eq!(
        rows_shown(&mut vcx_a, &view),
        [
            (
                "Show Kimbo".to_string(),
                "Hides the mascot without disabling the Kimbo system (shell integration, events)."
                    .to_string()
            ),
            (
                "Rest when idle".to_string(),
                "After two minutes without typing, Kimbo falls asleep and lies still, which saves battery. Off: Kimbo keeps moving."
                    .to_string()
            ),
            (
                "Corner".to_string(),
                "Where Kimbo docks inside the focused pane.".to_string()
            ),
            ("Enable shell integration".to_string(), String::new()),
        ]
    );
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Corner").as_deref(),
        Some("bottom_right")
    );
    let size_b = vcx_b.update(|window, _| window.viewport_size());
    assert_eq!(
        badge_origin(&mut vcx_b),
        Some(badge::badge_origin(Corner::BottomRight, size_b))
    );

    // Corner: Top left (the fourth option), live in the other window.
    click_on(&mut vcx_a, "select:Corner");
    vcx_a.simulate_keystrokes("down down down enter");
    settle(&mut vcx_a);
    assert_eq!(current_settings(&mut vcx_a).config.kimbo.corner, "top_left");
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Corner").as_deref(),
        Some("top_left")
    );
    assert_eq!(
        badge_origin(&mut vcx_b),
        Some(badge::badge_origin(Corner::TopLeft, size_b)),
        "window B's badge moved to the top left"
    );

    // Rest when idle is on until it is switched off.
    assert!(!switch_off(&mut vcx_a, "Rest when idle"));
    click_on(&mut vcx_a, "switch:Rest when idle");
    assert!(switch_off(&mut vcx_a, "Rest when idle"));
    assert!(!vcx_a.update(|_, cx| kimbo::settings::current(cx).prefs.kimbo_rests));

    // Show Kimbo: off. B loses its badge at once, A once Settings closes.
    assert!(!switch_off(&mut vcx_a, "Show Kimbo"));
    click_on(&mut vcx_a, "switch:Show Kimbo");
    assert!(switch_off(&mut vcx_a, "Show Kimbo"));
    assert_eq!(badge_origin(&mut vcx_b), None, "window B's badge is gone");
    vcx_a.simulate_keystrokes("escape");
    settle(&mut vcx_a);
    assert!(settings(&mut vcx_a, a).is_none());
    assert_eq!(
        badge_origin(&mut vcx_a),
        None,
        "no badge after Settings closes"
    );

    wait_saved(&mut vcx_a);
    let saved = own_config(&home);
    assert!(!saved.kimbo.enabled);
    assert_eq!(saved.kimbo.corner, "top_left");
    let _ = b;
}

#[gpui::test]
async fn shell_integration_writes_scripts_and_copies_the_line(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    vcx.update(|_, cx| {
        kimbo::settings::update(cx, |s| s.config.general.default_shell = "/bin/zsh".into())
    });
    let view = open_page(&mut vcx, a, SettingsPage::Kimbo);
    assert_eq!(value_shown(&mut vcx, &view, "shell-source"), None);
    let own = home.join("Library/Application Support/kimbo");
    let script = own.join("shell/kimbo-init.zsh");
    assert!(!script.exists());

    click_on(&mut vcx, "switch:Enable shell integration");
    let line = format!("source '{}'", script.display());
    let deadline = Instant::now() + Duration::from_secs(2);
    while !(script.exists()
        && value_shown(&mut vcx, &view, "shell-source").as_deref() == Some(line.as_str()))
    {
        assert!(
            Instant::now() < deadline,
            "no code block: {:?}",
            value_shown(&mut vcx, &view, "shell-source")
        );
        settle(&mut vcx);
    }
    assert_eq!(
        value_shown(&mut vcx, &view, "shell-hint").as_deref(),
        Some("Add this line to your shell rc (detected: kimbo-init.zsh)")
    );
    reveal(&mut vcx, "shell-code");

    click_on(&mut vcx, "button:Copy");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(line.as_str())
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "shell-copy").as_deref(),
        Some("Copied")
    );
    bounds(&mut vcx, "button:Copied");
    vcx.executor().advance_clock(Duration::from_millis(1600));
    settle(&mut vcx);
    assert_eq!(
        value_shown(&mut vcx, &view, "shell-copy").as_deref(),
        Some("Copy")
    );

    wait_saved(&mut vcx);
    assert!(own_config(&home).kimbo.shell_integration);
}

#[gpui::test]
async fn about_shows_version_and_opens_links(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_page(&mut vcx, a, SettingsPage::About);
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).heading_shown().to_string()),
        "About"
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "about-name").as_deref(),
        Some("Kimbo")
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "about-version").as_deref(),
        Some("Version 0.0.0-dev")
    );
    bounds(&mut vcx, "about-logo");
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).sections_shown().to_vec()),
        ["Updates", "Links"]
    );

    click_on(&mut vcx, "button:Changelog");
    assert_eq!(
        vcx.opened_url().as_deref(),
        Some("https://github.com/lucatescari/kimbo-terminal/blob/main/CHANGELOG.md")
    );
    click_on(&mut vcx, "button:Font licenses (OFL)");
    assert_eq!(
        vcx.opened_url().as_deref(),
        Some("https://github.com/lucatescari/kimbo-terminal/blob/main/THIRD_PARTY_NOTICES.md")
    );
    click_on(&mut vcx, "button:GitHub repository");
    assert_eq!(
        vcx.opened_url().as_deref(),
        Some("https://github.com/lucatescari/kimbo-terminal")
    );

    // The updates rows are live (no "Coming soon" tag). With no
    // updater environment (tests) Check for updates reaches nothing.
    assert!(
        vcx.debug_bounds("coming-soon:Updates").is_none(),
        "no Coming soon tag"
    );
    assert_eq!(
        description_of(&mut vcx, &view, "Updates"),
        "Click 'Check for updates' to check."
    );
    click_on(&mut vcx, "button:Check for updates");
    // The channel chips are live and save, Unstable shows its note, the
    // release page follows the channel, and Reinstall latest stable is
    // offered.
    assert_eq!(description_of(&mut vcx, &view, "Update channel"), "");
    let saves = saves_run(&mut vcx);
    click_on(&mut vcx, "chip:Unstable");
    wait_saved(&mut vcx);
    assert_eq!(
        current_settings(&mut vcx).config.updates.channel,
        "unstable"
    );
    assert!(saves_run(&mut vcx) > saves, "the channel saved");
    assert_eq!(
        description_of(&mut vcx, &view, "Update channel"),
        "Unstable builds are preview releases and may be rough."
    );
    bounds(&mut vcx, "button:Reinstall latest stable");
    let release_page = "https://github.com/lucatescari/kimbo-terminal/releases/tag/unstable";

    // Auto-update saves.
    click_on(&mut vcx, "switch:Auto-update");
    wait_saved(&mut vcx);
    assert!(!current_settings(&mut vcx).config.updates.auto_check);
    click_on(&mut vcx, "button:Release page");
    assert_eq!(vcx.opened_url().as_deref(), Some(release_page));
}

/// The rows of the Claude Code page, in order.
fn claude_rows() -> Vec<(String, String)> {
    [
        (
            "Show Claude HUD when claude is running",
            "Per-pane status strip below the pane head.",
        ),
        (
            "Show extended fields",
            "Append permission mode and message / tool counts.",
        ),
        (
            "Show subscription plan",
            "Append the plan tier (e.g. \"max\") after the email.",
        ),
        (
            "Show Claude rate limits",
            "Replaces tokens/cost with 5h and weekly limit percentages. Installs a tiny shim into your Claude Code config.",
        ),
        (
            "Open branches and forks automatically",
            "When you run /branch, opens the original conversation beside it. When you run /fork, opens the background session it created.",
        ),
        (
            "Open it in",
            "A split beside the current pane, or a tab of its own.",
        ),
        (
            "Resume Claude sessions after a restart",
            "Ask shows a message to click. Automatically starts each session in its old pane when Kimbo opens, at most 8.",
        ),
        (
            "Notify on turn finished",
            "macOS notification when Claude finishes a turn.",
        ),
        (
            "Notify on permission needed",
            "macOS notification when Claude is waiting for your approval.",
        ),
        (
            "Play sound on macOS notification",
            "Plays the default macOS alert sound with each notification.",
        ),
        (
            "Hooks install state",
            "Kimbo hooks into Claude Code's Stop and Notification events.",
        ),
        ("Account info", "Re-runs claude auth status."),
    ]
    .iter()
    .map(|(t, d)| (t.to_string(), d.to_string()))
    .collect()
}

#[gpui::test]
async fn claude_page_has_todays_rows(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let view = open_page(&mut vcx, a, SettingsPage::ClaudeCode);
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).heading_shown().to_string()),
        "Claude Code"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).sections_shown().to_vec()),
        [
            "HUD",
            "Branches & forks",
            "Restart",
            "Notifications",
            "Account"
        ]
    );
    assert_eq!(rows_shown(&mut vcx, &view), claude_rows());
    assert!(
        vcx.debug_bounds("coming-soon:Claude Code integration")
            .is_none(),
        "no Coming soon tag"
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "Open it in").as_deref(),
        Some("vertical")
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "Account info").as_deref(),
        Some("Refresh")
    );
    // The live switches show the stored values.
    assert!(!switch_off(
        &mut vcx,
        "Show Claude HUD when claude is running"
    ));
    assert!(switch_off(&mut vcx, "Show extended fields"));
    assert!(!switch_off(
        &mut vcx,
        "Open branches and forks automatically"
    ));

    // Branches & forks: the switch and the select save.
    click_on(&mut vcx, "switch:Open branches and forks automatically");
    assert!(!current_settings(&mut vcx).prefs.claude_auto_split_branches);
    click_on(&mut vcx, "select:Open it in");
    vcx.simulate_keystrokes("down down enter");
    settle(&mut vcx);
    assert_eq!(
        current_settings(&mut vcx).prefs.claude_split_target,
        kimbo::settings::model::SplitTarget::Tab
    );
    assert_eq!(
        value_shown(&mut vcx, &view, "Open it in").as_deref(),
        Some("tab")
    );
}

#[gpui::test]
async fn the_resume_choice_saves(cx: &mut TestAppContext) {
    const RESUME: &str = "Resume Claude sessions after a restart";
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = open_page(&mut vcx, handle, SettingsPage::ClaudeCode);
    assert_eq!(value_shown(&mut vcx, &view, RESUME).as_deref(), Some("ask"));
    click_on(&mut vcx, &format!("select:{RESUME}"));
    vcx.simulate_keystrokes("down enter");
    wait_saved(&mut vcx);
    assert_eq!(own_prefs(&home)["claudeResume"], "automatic");
}

/// A Claude session in window B's pane, fixture transcript (3 messages,
/// 2 tools, acceptEdits), seen by the monitor from a fixture process
/// table. Returns `B`'s pane.
fn claude_in_pane(
    vcx: &mut VisualTestContext,
    home: &std::path::Path,
    handle: WindowHandle<KimboWindow>,
) -> kimbo::panes::PaneId {
    use kimbo::claude::monitor::ClaudeMonitor;
    use kimbo::claude::probe::ProcessTable;
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "tests/fixtures/claude/projects/-work-proj/6523937f-34ba-4eec-b5f8-615d4958802f.jsonl",
    );
    let dir = home.join(".claude/projects/-work-proj");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&fixture, dir.join(fixture.file_name().unwrap())).unwrap();
    let sessions = home.join(".claude/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(
        sessions.join("930001.json"),
        r#"{"pid":930001,"sessionId":"6523937f-34ba-4eec-b5f8-615d4958802f","cwd":"/work/proj","startedAt":1797000000000,"status":"idle"}"#,
    )
    .unwrap();
    let (pane, shell) = handle
        .update(vcx, |root, _, cx| {
            let g = root.tabs().panes(0);
            let id = g.ids()[0];
            (id, g.view(id).unwrap().read(cx).pane().pid())
        })
        .unwrap();
    vcx.update(|_, cx| {
        ClaudeMonitor::set_table_source(
            cx,
            Box::new(move || Some(ProcessTable(vec![(930001, shell, "claude".into())]))),
        );
    });
    pane
}

/// The fake `claude` in `<home>/bin`: `auth status` answers a@x, unless
/// `<home>/claude-fails` exists.
const AUTH_CLAUDE: &str = r#"#!/bin/sh
if [ -e "$HOME/claude-fails" ]; then exit 1; fi
echo '{"loggedIn":true,"email":"a@x","subscriptionType":"max"}'
"#;

fn install_claude_env(cx: &mut TestAppContext, home: &std::path::Path) {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, AUTH_CLAUDE).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    cx.update(|cx| {
        kimbo::claude::install(
            cx,
            kimbo::claude::ClaudeEnv {
                home: Some(kimbo::claude::ClaudeHome::new(home)),
                path: bin.into_os_string(),
                shell: "/bin/sh".into(),
            },
        );
        kimbo::claude::monitor::ClaudeMonitor::start(cx);
    });
}

fn hud_of(vcx: &mut VisualTestContext, pane: kimbo::panes::PaneId) -> Vec<String> {
    vcx.update(|_, cx| {
        kimbo::claude::monitor::ClaudeMonitor::global(cx)
            .pane(pane)
            .and_then(|p| p.segments.as_ref())
            .map(|s| s.iter().map(|s| s.text.clone()).collect())
            .unwrap_or_default()
    })
}

#[gpui::test]
async fn hud_switches_apply_live_in_two_windows(cx: &mut TestAppContext) {
    let home = install(cx);
    install_claude_env(cx, &home);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    let pane = claude_in_pane(&mut vcx_b, &home, b);
    let tick = |vcx: &mut VisualTestContext| {
        vcx.executor()
            .advance_clock(kimbo::claude::monitor::HUD_POLL);
        vcx.run_until_parked();
    };
    tick(&mut vcx_b);
    let before = hud_of(&mut vcx_b, pane);
    assert!(before.contains(&"6523937f".to_string()), "{before:?}");
    assert!(!before.contains(&"3 msgs".to_string()), "{before:?}");

    vcx_a.update(|window, _| window.activate_window());
    let view = open_page(&mut vcx_a, a, SettingsPage::ClaudeCode);
    click_on(&mut vcx_a, "switch:Show extended fields");
    assert!(!switch_off(&mut vcx_a, "Show extended fields"));
    tick(&mut vcx_b);
    let after = hud_of(&mut vcx_b, pane);
    assert!(after.contains(&"3 msgs".to_string()), "B's HUD: {after:?}");
    assert!(after.contains(&"2 tools".to_string()), "B's HUD: {after:?}");
    wait_saved(&mut vcx_a);
    assert_eq!(own_prefs(&home)["claudeHudExtended"], true);

    // Show Claude HUD off: B's strip goes at the next tick.
    click_on(&mut vcx_a, "switch:Show Claude HUD when claude is running");
    tick(&mut vcx_b);
    assert!(hud_of(&mut vcx_b, pane).is_empty(), "B kept its HUD");
    wait_saved(&mut vcx_a);
    assert_eq!(own_prefs(&home)["claudeHudEnabled"], false);
    let _ = view;
}

#[gpui::test]
async fn refresh_shows_states(cx: &mut TestAppContext) {
    let home = install(cx);
    install_claude_env(cx, &home);
    let (a, mut vcx) = open(cx).await;
    let view = open_page(&mut vcx, a, SettingsPage::ClaudeCode);
    let shown = |vcx: &mut VisualTestContext| value_shown(vcx, &view, "Account info");
    // Space on the focused button, through the key binding's action, with
    // no run of the executor before the state is read.
    let press = |vcx: &mut VisualTestContext| {
        reveal(vcx, "button:Refresh");
        let handle = vcx
            .update(|_, cx| view.read(cx).control_focus("Account info", cx))
            .expect("the Refresh button's focus");
        vcx.update(|window, cx| window.focus(&handle, cx));
        draw(vcx);
        vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo::ui::Press), cx));
    };
    press(&mut vcx);
    assert_eq!(shown(&mut vcx).as_deref(), Some("Refreshing\u{2026}"));
    let deadline = Instant::now() + OUTPUT_WAIT;
    while shown(&mut vcx).as_deref() == Some("Refreshing\u{2026}") {
        assert!(Instant::now() < deadline, "the refresh never ended");
        settle(&mut vcx);
    }
    assert_eq!(shown(&mut vcx).as_deref(), Some("Refreshed \u{2713}"));
    draw(&mut vcx);
    bounds(&mut vcx, "button:Refreshed \u{2713}");
    let email = vcx.update(|_, cx| {
        kimbo::claude::monitor::ClaudeMonitor::global(cx)
            .account()
            .and_then(|a| a.email.clone())
    });
    assert_eq!(email.as_deref(), Some("a@x"));
    vcx.executor().advance_clock(Duration::from_millis(1600));
    settle(&mut vcx);
    assert_eq!(shown(&mut vcx).as_deref(), Some("Refresh"));

    // A failing claude: Failed, then Refresh again.
    std::fs::write(home.join("claude-fails"), "").unwrap();
    press(&mut vcx);
    assert_eq!(shown(&mut vcx).as_deref(), Some("Refreshing\u{2026}"));
    let deadline = Instant::now() + OUTPUT_WAIT;
    while shown(&mut vcx).as_deref() == Some("Refreshing\u{2026}") {
        assert!(Instant::now() < deadline, "the refresh never ended");
        settle(&mut vcx);
    }
    assert_eq!(shown(&mut vcx).as_deref(), Some("Failed"));
    vcx.executor().advance_clock(Duration::from_millis(1600));
    settle(&mut vcx);
    assert_eq!(shown(&mut vcx).as_deref(), Some("Refresh"));
}

// Prompt jumps follow the Kimbo page's shell integration.

/// Five prompt marks (OSC 133;A) each followed by 40 lines, then `end`.
fn prompt_blocks_command() -> Vec<String> {
    let blocks: String = (0..5)
        .map(|i| format!("\\033]133;A\\007$ cmd{i}\\r\\n{}", "x\\r\\n".repeat(40)))
        .collect();
    let output = format!("{blocks}end");
    vec!["/bin/sh".into(), "-c".into(), PRINTF_SCRIPT.into(), output]
}

fn wait_blocks(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    wait_shown(vcx, view, "the end of the last block", |r| {
        r.last().is_some_and(|r| r == "end")
    });
}

fn top_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> String {
    draw(vcx);
    shown(vcx, view).remove(0)
}

fn all_toasts(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<kimbo::toast::ToastInfo> {
    handle
        .update(vcx, |root, _, _| root.toasts())
        .expect("window open")
}

/// With shell integration off, ⌘⇧↑ moves nothing and shows the hint;
/// a click on it opens Settings at the Kimbo page.
#[gpui::test]
async fn prompt_jump_without_integration_shows_the_hint(cx: &mut TestAppContext) {
    install_command(cx, prompt_blocks_command());
    let (a, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, a);
    wait_blocks(&mut vcx, &view);
    let before = shown(&mut vcx, &view);
    assert!(all_toasts(&mut vcx, a).is_empty(), "setup: no toast");
    vcx.simulate_keystrokes("cmd-shift-up");
    draw(&mut vcx);
    assert_eq!(shown(&mut vcx, &view), before, "the viewport did not move");
    let toasts = all_toasts(&mut vcx, a);
    assert_eq!(toasts.len(), 1, "one toast: {toasts:?}");
    let toast = &toasts[0];
    assert_eq!(toast.kind, kimbo::toast::ToastKind::Info);
    assert_eq!(toast.message, "Jump-to-prompt needs shell integration");
    assert_eq!(
        toast.detail.as_deref(),
        Some("Enable Kimbo shell integration in Settings to use prompt jumps.")
    );
    let shown_toast = bounds(&mut vcx, &format!("toast-{}", toast.id.0));
    assert!(settings(&mut vcx, a).is_none(), "setup: Settings closed");
    vcx.simulate_click(shown_toast.center(), Modifiers::none());
    settle(&mut vcx);
    assert_eq!(page(&mut vcx, a), SettingsPage::Kimbo, "Settings at Kimbo");
}

/// Turning shell integration on applies to every window at once: ⌘⇧↑ in
/// the other window jumps to the last prompt and shows no hint.
#[gpui::test]
async fn prompt_jump_follows_the_integration_setting(cx: &mut TestAppContext) {
    install_command(cx, prompt_blocks_command());
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    let view_a = front_view(&mut vcx_a, a);
    let view_b = front_view(&mut vcx_b, b);
    wait_blocks(&mut vcx_a, &view_a);
    wait_blocks(&mut vcx_b, &view_b);
    vcx_a.update(|_, cx| kimbo::settings::update(cx, |s| s.config.kimbo.shell_integration = true));
    draw(&mut vcx_a);
    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();
    vcx_b.simulate_keystrokes("cmd-shift-up");
    assert_eq!(top_row(&mut vcx_b, &view_b), "$ cmd4", "B jumped");
    vcx_b.simulate_keystrokes("cmd-shift-up");
    assert_eq!(top_row(&mut vcx_b, &view_b), "$ cmd3", "and again");
    assert!(all_toasts(&mut vcx_b, b).is_empty(), "no hint in B");
    assert!(all_toasts(&mut vcx_a, a).is_empty(), "no hint in A");

    // Off again: the next press only hints.
    vcx_a.update(|_, cx| kimbo::settings::update(cx, |s| s.config.kimbo.shell_integration = false));
    draw(&mut vcx_b);
    vcx_b.simulate_keystrokes("cmd-shift-down");
    assert_eq!(top_row(&mut vcx_b, &view_b), "$ cmd3", "no jump when off");
    assert_eq!(all_toasts(&mut vcx_b, b).len(), 1, "the hint in B");
}

// Advanced page.

fn open_advanced(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<SettingsView> {
    open_page(vcx, handle, SettingsPage::Advanced)
}

/// Every pane's options in the window, hidden tabs too.
fn pane_options(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<kimbo::term_view::TerminalOptions> {
    handle
        .update(vcx, |root, _, cx| {
            let mut out = Vec::new();
            root.tabs()
                .for_each_view(cx, |view, _| out.push(view.options().clone()));
            out
        })
        .expect("window open")
}

const CRASH: &str = "Send anonymous crash reports";

#[gpui::test]
async fn advanced_controls_apply_live(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    a.update(&mut vcx_a, |root, window, cx| {
        root.new_tab_in(None, window, cx)
    })
    .unwrap();
    settle(&mut vcx_a);
    let view = open_advanced(&mut vcx_a, a);
    assert_eq!(
        rows_shown(&mut vcx_a, &view),
        [
            (
                "Scrollback lines".to_string(),
                "How many lines Kimbo keeps in memory per pane.".to_string()
            ),
            (
                "Config file".to_string(),
                "~/Library/Application Support/kimbo/config.toml".to_string()
            ),
            (
                "Reset all settings".to_string(),
                "Clears your preferences and applies the defaults.".to_string()
            ),
            (
                "Command line tool".to_string(),
                // The description, then the status line.
                format!(
                    "Open folders in Kimbo from any terminal with {} <folder>.Not installed",
                    kimbo::cli::CLI_NAME
                )
            ),
            (
                "Let Claude show you files".to_string(),
                "With the command line tool installed, kimbo show <file.md> puts a Markdown file beside the terminal. Copy this instruction into your CLAUDE.md, and Claude does it when a plan or a report is ready.".to_string()
            ),
            (
                CRASH.to_string(),
                "Opt-in. Sends reports of internal app errors to Sentry. No command output, no terminal content, no machine name. Turning it on takes effect after a restart. Turning it off takes effect at once.".to_string()
            ),
        ]
    );
    assert_eq!(
        vcx_a.update(|_, cx| view.read(cx).sections_shown().to_vec()),
        ["Performance", "Config", "Command line", "Privacy"]
            .map(gpui::SharedString::from)
            .to_vec()
    );
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Scrollback lines").as_deref(),
        Some("10000")
    );
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Config file").as_deref(),
        Some("~/Library/Application Support/kimbo/config.toml")
    );

    type_number(&mut vcx_a, "Scrollback lines", "2000");
    for (h, vcx) in [(a, &mut vcx_a), (b, &mut vcx_b)] {
        draw(vcx);
        let all = pane_options(vcx, h);
        assert!(!all.is_empty());
        for o in &all {
            assert_eq!(o.scrollback_lines, 2000, "every pane takes the limit");
        }
    }
    assert_eq!(pane_options(&mut vcx_a, a).len(), 2, "both tabs of A");
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Scrollback lines").as_deref(),
        Some("2000"),
        "no decimals"
    );

    wait_saved(&mut vcx_a);
    let saved = own_config(&home);
    assert_eq!(saved.scrollback.lines, 2000);
}

/// Cursor style and blink (Appearance) apply live to every pane in every
/// window and save.
#[gpui::test]
async fn cursor_controls_apply_live(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    open_appearance(&mut vcx_a, a);

    click_on(&mut vcx_a, "chip:Bar");
    draw(&mut vcx_b);
    let view_b = front_view(&mut vcx_b, b);
    let shape = vcx_b.update(|_, cx| view_b.read(cx).pane().engine().cursor().shape);
    assert_eq!(shape, kimbo::engine::CursorShape::Bar, "B's cursor");

    assert!(!switch_off(&mut vcx_a, "Cursor blink"), "on by default");
    click_on(&mut vcx_a, "switch:Cursor blink");
    assert!(switch_off(&mut vcx_a, "Cursor blink"));
    for (h, vcx) in [(a, &mut vcx_a), (b, &mut vcx_b)] {
        draw(vcx);
        for o in pane_options(vcx, h) {
            assert!(!o.cursor_blink, "blink off in every pane");
            assert_eq!(o.cursor_shape, kimbo::engine::CursorShape::Bar);
        }
    }
    wait_saved(&mut vcx_a);
    let saved = own_config(&home);
    assert_eq!(saved.cursor.style, "bar");
    assert!(!saved.cursor.blink);
}

#[gpui::test]
async fn open_in_editor_materialises_the_own_file(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    vcx.update(|_, cx| kimbo::settings::update(cx, |s| s.config.font.size = 15.0));
    wait_saved(&mut vcx);
    let own = home.join("Library/Application Support/kimbo/config.toml");
    std::fs::remove_file(&own).expect("setup: the save wrote it");
    let runs = saves_run(&mut vcx);
    open_advanced(&mut vcx, a);
    click_on(&mut vcx, "button:Open in editor");
    settle(&mut vcx);
    assert!(own.exists(), "config.toml is written first");
    assert_eq!(
        saves_run(&mut vcx),
        runs + 1,
        "written as one of the store's ordered saves"
    );
    assert_eq!(
        own_config(&home).font.size,
        15.0,
        "from the current settings"
    );
    let parsed =
        kimbo::settings::model::parse_config(&std::fs::read(&own).unwrap()).expect("parses");
    assert_eq!(
        kimbo::settings::model::config_bytes(&parsed),
        kimbo::settings::model::config_bytes(&current_settings(&mut vcx).config),
        "the current settings"
    );
    assert_eq!(vcx.opened_path().as_deref(), Some(own.as_path()));
    assert!(all_toasts(&mut vcx, a).is_empty(), "no toast");
}

#[gpui::test]
async fn open_in_editor_reports_a_failed_write(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let home = install(cx);
    let own_dir = home.join("Library/Application Support/kimbo");
    std::fs::create_dir_all(&own_dir).unwrap();
    std::fs::remove_file(own_dir.join("config.toml")).ok();
    std::fs::set_permissions(&own_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let (a, mut vcx) = open(cx).await;
    open_advanced(&mut vcx, a);
    click_on(&mut vcx, "button:Open in editor");
    settle(&mut vcx);
    std::fs::set_permissions(&own_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let toasts = all_toasts(&mut vcx, a);
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert_eq!(toasts[0].kind, kimbo::toast::ToastKind::Error);
    assert_eq!(toasts[0].message, "Couldn't open config in editor");
    let own = own_dir.join("config.toml");
    let detail = toasts[0].detail.clone().unwrap_or_default();
    assert!(
        detail.starts_with(&format!("{}\n", own.display())),
        "the detail starts with the path: {detail:?}"
    );
    assert!(
        detail.len() > own.display().to_string().len() + 1,
        "and the error"
    );
    assert_eq!(vcx.opened_path(), None, "nothing opened");
}

#[gpui::test]
async fn reset_asks_first_and_applies_defaults(cx: &mut TestAppContext) {
    let home = install_with(cx, |home| {
        let today = home.join("Library/Application Support/kimbo");
        std::fs::create_dir_all(&today).unwrap();
        std::fs::write(today.join("config.toml"), "[scrollback]\nlines = 5000\n").unwrap();
        std::fs::write(today.join("ui-prefs.json"), r#"{"confirmQuit": false}"#).unwrap();
    });
    let (a, mut vcx) = open(cx).await;
    assert_eq!(current_settings(&mut vcx).config.scrollback.lines, 5000);
    vcx.update(|_, cx| {
        kimbo::settings::update(cx, |s| {
            s.config.theme.name = "kimbo-light".into();
            s.config.font.size = 18.0;
        });
        // As the Keybinds page's capture does: rebind, then save.
        let chord = kimbo::keys::chord::Chord::parse("cmd-alt-t").unwrap();
        kimbo::keys::keymap::rebind(cx, "new_tab", &chord).expect("rebinds");
        let bindings = kimbo::keys::keymap::overrides(cx).into_iter().collect();
        kimbo::settings::update(cx, move |s| s.config.keybindings.bindings = bindings);
    });
    wait_saved(&mut vcx);
    assert_eq!(
        own_config(&home)
            .keybindings
            .bindings
            .get("new_tab")
            .map(String::as_str),
        Some("cmd-alt-t"),
        "setup: the rebind is saved"
    );
    let changed = current_settings(&mut vcx);
    let view = open_advanced(&mut vcx, a);

    click_on(&mut vcx, "button:Reset…");
    assert_eq!(
        vcx.pending_prompt(),
        Some((
            "Reset all settings to defaults?".to_string(),
            "This cannot be undone.".to_string()
        ))
    );
    vcx.simulate_prompt_answer("Cancel");
    settle(&mut vcx);
    assert!(
        current_settings(&mut vcx) == changed,
        "Cancel changes nothing"
    );
    assert_eq!(
        vcx.update(|_, cx| kimbo::look::current(cx).theme.slug.clone()),
        "kimbo-light"
    );

    click_on(&mut vcx, "button:Reset…");
    vcx.simulate_prompt_answer("Reset");
    settle(&mut vcx);
    wait_saved(&mut vcx);
    let mut now = current_settings(&mut vcx);
    let defaults = kimbo::settings::model::Settings::defaults();
    now.config.general.default_shell = defaults.config.general.default_shell.clone();
    assert!(now == defaults, "the defaults: {now:?}");
    assert_eq!(
        vcx.update(|_, cx| kimbo::look::current(cx).theme.slug.clone()),
        "kimbo-dark"
    );
    let fonts = pane_fonts(&mut vcx, a);
    assert!(!fonts.is_empty());
    for font in fonts {
        assert_eq!(
            (font.family.to_string(), font.size),
            ("Geist Mono".to_string(), 12.5)
        );
    }
    assert!(settings(&mut vcx, a).is_some(), "Settings still open");
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).page()),
        SettingsPage::Advanced
    );
    // Both files hold the defaults.
    assert_eq!(own_config(&home).scrollback.lines, 10000);
    assert_eq!(
        own_prefs(&home)["confirmQuit"],
        true,
        "ui-prefs.json written"
    );

    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    let tabs = tab_count(&mut vcx, a);
    vcx.simulate_keystrokes("cmd-t");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, a), tabs + 1, "⌘T is New Tab again");
}

/// The Privacy row is live: a click saves `[telemetry] enabled` to
/// config.toml and says the change applies after a restart (info, 2.5 s).
#[gpui::test]
async fn privacy_toggle_saves_and_says_restart(cx: &mut TestAppContext) {
    let home = install(cx);
    let (a, mut vcx) = open(cx).await;
    assert!(
        !current_settings(&mut vcx).config.telemetry.enabled,
        "off by default"
    );
    open_advanced(&mut vcx, a);
    assert!(switch_off(&mut vcx, CRASH), "shows off");
    assert!(all_toasts(&mut vcx, a).is_empty(), "setup: no toast");
    click_on(&mut vcx, &format!("switch:{CRASH}"));
    wait_saved(&mut vcx);
    assert!(!switch_off(&mut vcx, CRASH), "now on");
    assert!(own_config(&home).telemetry.enabled, "saved to config.toml");
    let toasts = all_toasts(&mut vcx, a);
    assert_eq!(toasts.len(), 1, "one toast: {toasts:?}");
    assert_eq!(toasts[0].kind, kimbo::toast::ToastKind::Info);
    assert_eq!(toasts[0].message, "Takes effect after a restart.");
    assert_eq!(toasts[0].detail, None);
    let shown = a
        .update(&mut vcx, |root, _, _| root.toast_durations())
        .expect("window open");
    assert_eq!(shown, [Some(Duration::from_millis(2500))]);

    // Turning off applies at once: a live client (as `telemetry::init`
    // made at launch) stops sending, and no restart toast.
    let transport = sentry::test::TestTransport::new();
    let mut options = kimbo::telemetry::options(true);
    options.transport = Some(std::sync::Arc::new(transport.clone()));
    let client = std::sync::Arc::new(sentry::Client::from(options));
    sentry::Hub::main().bind_client(Some(client.clone()));
    assert!(client.is_enabled(), "setup: a live client");
    let toasts_before = all_toasts(&mut vcx, a).len();
    click_on(&mut vcx, &format!("switch:{CRASH}"));
    wait_saved(&mut vcx);
    assert!(switch_off(&mut vcx, CRASH), "off again");
    assert!(!own_config(&home).telemetry.enabled, "saved off");
    assert!(!client.is_enabled(), "the client was closed at once");
    client.capture_event(sentry::protocol::Event::new(), None);
    client.flush(None);
    assert!(
        transport.fetch_and_clear_envelopes().is_empty(),
        "nothing sent after turning off"
    );
    assert!(
        all_toasts(&mut vcx, a).len() <= toasts_before,
        "no restart toast for off: {:?}",
        all_toasts(&mut vcx, a)
    );
    sentry::Hub::main().bind_client(None);
}

/// The Command line row installs the tool as a link in the folder the
/// seam names (a temporary one here, never /usr/local/bin), uninstalls
/// only its own link, and hides the button when another program's file is
/// there.
#[gpui::test]
async fn advanced_row_installs(cx: &mut TestAppContext) {
    use kimbo::cli::{CliPaths, CLI_NAME};
    let home = install(cx);
    let link_dir = home.join("bin");
    let launcher = home.join("Kimbo.app/Contents/Resources/bin/kimbo");
    std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    std::fs::write(&launcher, "#!/bin/sh\n").unwrap();
    cx.update(|cx| {
        cx.set_global(CliPaths {
            link_dir: link_dir.clone(),
            launcher: launcher.clone(),
            ask_admin: false,
        })
    });
    let link = link_dir.join(CLI_NAME);
    let (a, mut vcx) = open(cx).await;
    let view = open_advanced(&mut vcx, a);
    const ROW: &str = "Command line tool";
    assert_eq!(
        value_shown(&mut vcx, &view, ROW).as_deref(),
        Some("Not installed")
    );
    click_on(&mut vcx, "button:Install");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while value_shown(&mut vcx, &view, ROW).as_deref() == Some("Not installed") {
        assert!(Instant::now() < deadline, "never installed");
        settle(&mut vcx);
    }
    assert_eq!(
        value_shown(&mut vcx, &view, ROW),
        Some(format!("Installed at {}", link.display()))
    );
    assert_eq!(std::fs::read_link(&link).unwrap(), launcher);

    click_on(&mut vcx, "button:Uninstall");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while value_shown(&mut vcx, &view, ROW).as_deref() != Some("Not installed") {
        assert!(Instant::now() < deadline, "never uninstalled");
        settle(&mut vcx);
    }
    assert!(
        std::fs::symlink_metadata(&link).is_err(),
        "our link is gone"
    );

    // Another program's file: named, untouched, and no button.
    std::fs::write(&link, "today's kimbo").unwrap();
    a.update(&mut vcx, |root, window, cx| root.close_settings(window, cx))
        .unwrap();
    let view = open_advanced(&mut vcx, a);
    assert_eq!(
        value_shown(&mut vcx, &view, ROW),
        Some(format!("Another program uses {}", link.display()))
    );
    draw(&mut vcx);
    assert!(vcx.debug_bounds("button:Install").is_none(), "no Install");
    assert!(
        vcx.debug_bounds("button:Uninstall").is_none(),
        "no Uninstall"
    );
    assert_eq!(std::fs::read_to_string(&link).unwrap(), "today's kimbo");
}

#[gpui::test]
async fn the_instruction_for_claude_is_copied(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    open_advanced(&mut vcx, a);
    click_on(&mut vcx, "button:Copy instruction");
    let copied = vcx.update(|_, cx| cx.read_from_clipboard());
    let text = copied.and_then(|item| item.text()).expect("copied");
    assert!(text.contains("run `kimbo show <file>`"), "{text}");
}

/// A window whose pane records every byte it gets (raw tty) in the
/// returned file, once its `cat` runs.
async fn recording_window(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    std::path::PathBuf,
) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "kimbo-test-settings-rec-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("in");
    install_command(
        cx,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("stty raw -echo; cat > '{}'", file.display()),
        ],
    );
    let (handle, mut vcx) = open(cx).await;
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !file.exists() {
        assert!(Instant::now() < deadline, "cat never started");
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    (handle, vcx, file)
}

/// Types `text` (raw tty: no Enter needed), runs a while, and returns
/// what the program got.
fn type_and_read(vcx: &mut VisualTestContext, file: &std::path::Path, text: &str) -> Vec<u8> {
    vcx.simulate_input(text);
    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        draw(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::read(file).unwrap()
}

/// The focus handle of one kind of dialog, while it is open.
type DialogFocus = fn(&KimboWindow, &App) -> Option<FocusHandle>;

/// The keys went to a pane while the window was not key (a click there
/// then does not close the dialog). When the window becomes key again
/// the open dialog takes the keys back: typing reaches no hidden shell.
#[gpui::test]
async fn activation_gives_the_keys_back_to_an_open_dialog(cx: &mut TestAppContext) {
    let (handle, mut vcx, file) = recording_window(cx).await;
    let view = front_view(&mut vcx, handle);
    let dialogs: [(&str, DialogFocus); 3] = [
        ("Settings", |root, cx| {
            root.settings_view().map(|v| v.focus_handle(cx))
        }),
        ("welcome", |root, cx| {
            root.welcome().map(|v| v.focus_handle(cx))
        }),
        ("palette", |root, cx| {
            root.palette().map(|v| v.focus_handle(cx))
        }),
    ];
    for (name, focus_of) in dialogs {
        handle
            .update(&mut vcx, |root, window, cx| match name {
                "Settings" => root.open_settings(None, window, cx),
                "welcome" => root.show_welcome(window, cx),
                _ => root.open_palette(PaletteMode::Commands, window, cx),
            })
            .unwrap();
        draw(&mut vcx);
        vcx.deactivate_window();
        settle(&mut vcx);
        // While the window is not key, the keys move to the pane.
        vcx.update(|window, cx| {
            let focus = view.read(cx).focus_handle().clone();
            window.focus(&focus, cx);
        });
        settle(&mut vcx);
        assert!(focused(&mut vcx, &view), "{name}: the pane took the keys");
        vcx.update(|window, _| window.activate_window());
        settle(&mut vcx);
        let dialog_keys = handle
            .update(&mut vcx, |root, window, cx| {
                focus_of(root, cx).is_some_and(|f| f.contains_focused(window, cx))
            })
            .unwrap();
        assert!(dialog_keys, "{name}: open again, with the keys");
        assert!(!focused(&mut vcx, &view), "{name}: the pane lost the keys");
        let got = type_and_read(&mut vcx, &file, "abc");
        assert!(got.is_empty(), "{name}: the terminal received {got:?}");
        handle
            .update(&mut vcx, |root, window, cx| {
                root.close_settings(window, cx);
                root.close_welcome(window, cx);
                root.close_palette(window, cx);
            })
            .unwrap();
        settle(&mut vcx);
    }
}

/// The welcome popup up without Settings: typing reaches nothing. Once
/// it is gone, a key reaches the program (the probe works).
#[gpui::test]
async fn keys_never_reach_the_terminal_under_the_welcome(cx: &mut TestAppContext) {
    let (handle, mut vcx, file) = recording_window(cx).await;
    show_welcome(&mut vcx, handle);
    assert!(welcome(&mut vcx, handle).is_some());
    assert!(settings(&mut vcx, handle).is_none());
    let got = type_and_read(&mut vcx, &file, "abc");
    assert!(got.is_empty(), "the terminal received {got:?}");
    assert!(welcome(&mut vcx, handle).is_some(), "typing kept it up");

    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(welcome(&mut vcx, handle).is_none());
    vcx.simulate_input("x");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while std::fs::read(&file).unwrap().is_empty() {
        assert!(Instant::now() < deadline, "x never reached the program");
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"x");
}

/// Every page, section and row follows Kimbo 1's Settings, the page list
/// too. The differences kept on purpose are only settings that Kimbo 1
/// does not have: Appearance's "App icon" row, the Kimbo page's "Choose
/// your Kimbo" section,
/// Advanced's "Command line" section and About's "Update channel" and
/// "Releases" rows. Kimbo 1's "Tab style" row
/// has no Kimbo 2 setting yet, so it is not drawn.
#[gpui::test]
async fn every_page_follows_todays_order(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let pages: Vec<&str> = SettingsPage::ALL.iter().map(|p| p.label()).collect();
    assert_eq!(
        pages,
        [
            "General",
            "Appearance",
            "Font",
            "Workspaces",
            "Keybinds",
            "Kimbo",
            "Claude Code",
            "Advanced",
            "About"
        ]
    );
    for page in SettingsPage::ALL {
        let view = open_page(&mut vcx, a, page);
        let sections: Vec<String> = view.read_with(&vcx, |v, _| {
            v.sections_shown().iter().map(|s| s.to_string()).collect()
        });
        let rows: Vec<String> = rows_shown(&mut vcx, &view)
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        let (want_sections, want_rows): (&[&str], &[&str]) = order_of(page);
        assert_eq!(sections, want_sections, "{}: sections", page.label());
        assert_eq!(rows, want_rows, "{}: rows", page.label());
    }
}

/// The sections and setting rows per page (Workspaces' directories,
/// Keybinds' actions and About's links are lists, not setting rows).
fn order_of(page: SettingsPage) -> (&'static [&'static str], &'static [&'static str]) {
    match page {
        SettingsPage::General => (
            &["Startup", "Bell and notifications", "Keyboard", "Files"],
            &[
                "Open on launch",
                "Default shell",
                "Confirm before quitting with active panes",
                "Show welcome on startup",
                "Preview welcome popup",
                "Flash on bell",
                "Play sound on bell",
                "Notifications from programs",
                "Let programs copy to the clipboard",
                "Option key sends Alt",
                "Ask before pasting several lines",
                "Read Markdown files in Kimbo",
            ],
        ),
        SettingsPage::Appearance => (
            &[
                "Appearance",
                "Window",
                "Cursor",
                "Notifications",
                "Theme",
                "Community gallery",
            ],
            &[
                "Density",
                "App icon",
                "Border around a single pane",
                "Fit tabs to their titles",
                "Background opacity",
                "Transparent black background",
                "Cursor style",
                "Cursor blink",
                "Notification position",
            ],
        ),
        SettingsPage::Font => (
            &["Family", "Rendering", "Preview"],
            &["Terminal font", "Size", "Line height", "Enable ligatures"],
        ),
        SettingsPage::Workspaces => (
            &["Auto-detection", "Scan directories"],
            &["Auto-detect projects"],
        ),
        SettingsPage::Keybinds => (
            &["Application", "Tabs", "Panes", "Navigation", "Editing"],
            &[],
        ),
        SettingsPage::Kimbo => (
            &["Widget", "Choose your Kimbo", "Shell integration"],
            &[
                "Show Kimbo",
                "Rest when idle",
                "Corner",
                "Enable shell integration",
            ],
        ),
        SettingsPage::ClaudeCode => (
            &[
                "HUD",
                "Branches & forks",
                "Restart",
                "Notifications",
                "Account",
            ],
            &[
                "Show Claude HUD when claude is running",
                "Show extended fields",
                "Show subscription plan",
                "Show Claude rate limits",
                "Open branches and forks automatically",
                "Open it in",
                "Resume Claude sessions after a restart",
                "Notify on turn finished",
                "Notify on permission needed",
                "Play sound on macOS notification",
                "Hooks install state",
                "Account info",
            ],
        ),
        SettingsPage::Advanced => (
            &["Performance", "Config", "Command line", "Privacy"],
            &[
                "Scrollback lines",
                "Config file",
                "Reset all settings",
                "Command line tool",
                "Let Claude show you files",
                "Send anonymous crash reports",
            ],
        ),
        SettingsPage::About => (
            &["Updates", "Links"],
            &["Update channel", "Updates", "Auto-update", "Releases"],
        ),
    }
}

/// Settings > Appearance > App icon: Dark saves `appIcon` in the own
/// ui-prefs.json and hands Dark to the platform icon seam (AppKit's
/// `applicationIconImage` in the app); Automatic hands the icon back.
#[gpui::test]
async fn app_icon_dark_sets_the_dock_icon(cx: &mut TestAppContext) {
    use kimbo::settings::model::AppIcon;
    use std::sync::{Arc, Mutex};
    let set: Arc<Mutex<Vec<AppIcon>>> = Arc::default();
    let seen = set.clone();
    cx.update(|cx| kimbo::app_icon::set_seam(cx, move |icon| seen.lock().unwrap().push(icon)));
    let home = install(cx);
    assert!(
        set.lock().unwrap().is_empty(),
        "Automatic at launch sets nothing"
    );
    let (handle, mut vcx) = open(cx).await;
    open_appearance(&mut vcx, handle);
    click_on(&mut vcx, "chip:Dark");
    wait_saved(&mut vcx);
    assert_eq!(current_settings(&mut vcx).prefs.app_icon, AppIcon::Dark);
    assert_eq!(own_prefs(&home)["appIcon"], "dark");
    assert_eq!(*set.lock().unwrap(), [AppIcon::Dark]);
    click_on(&mut vcx, "chip:Automatic");
    wait_saved(&mut vcx);
    assert_eq!(own_prefs(&home)["appIcon"], "automatic");
    assert_eq!(*set.lock().unwrap(), [AppIcon::Dark, AppIcon::Automatic]);
}

/// A saved Light is set once at launch, before any window opens.
#[gpui::test]
async fn app_icon_light_is_set_at_launch(cx: &mut TestAppContext) {
    use kimbo::settings::model::AppIcon;
    use std::sync::{Arc, Mutex};
    let set: Arc<Mutex<Vec<AppIcon>>> = Arc::default();
    let seen = set.clone();
    cx.update(|cx| kimbo::app_icon::set_seam(cx, move |icon| seen.lock().unwrap().push(icon)));
    install_with(cx, |home| {
        let own = home.join("Library/Application Support/kimbo");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("ui-prefs.json"), r#"{"appIcon": "light"}"#).unwrap();
    });
    assert_eq!(*set.lock().unwrap(), [AppIcon::Light]);
}

/// A second skin made of the bundled pictures, each expression showing
/// another one, so a switch shows in what the mascot draws.
static MIRROR: kimbo::mascot::Skin = kimbo::mascot::Skin {
    id: "test-mirror",
    name: "Mirror",
    pictures: [
        "mascot/kimbo_happy.png",
        "mascot/kimbo_surprised.png",
        "mascot/kimbo_normal.png",
    ],
};

/// What window `handle`'s mascot drew last: its picture's source and the
/// source `skin` has for that expression.
fn mascot_source(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    skin: &kimbo::mascot::Skin,
) -> (Option<&'static str>, Option<&'static str>) {
    draw(vcx);
    handle
        .update(vcx, |root, _, cx| {
            let m = root.mascot().read(cx);
            (m.shown_source(), m.shown_image().map(|p| skin.path(p)))
        })
        .unwrap()
}

#[gpui::test]
async fn choosing_a_skin_switches_the_mascot_in_both_windows(cx: &mut TestAppContext) {
    use kimbo::mascot::skin;
    skin::register(&MIRROR);
    let home = install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    board_size(&mut vcx_b);
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let classic = skin::skin("classic");
    let (drawn, want) = mascot_source(&mut vcx_b, b, classic);
    assert!(drawn.is_some(), "B draws its mascot");
    assert_eq!(drawn, want, "B starts in Classic");
    let view = open_page(&mut vcx_a, a, SettingsPage::Kimbo);
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Choose your Kimbo").as_deref(),
        Some("Classic"),
        "Classic is the one selected"
    );
    let saves = saves_run(&mut vcx_a);
    click_on(&mut vcx_a, "skin-card:test-mirror");
    wait_saved(&mut vcx_a);
    assert_eq!(current_settings(&mut vcx_a).prefs.kimbo_skin, "test-mirror");
    assert_eq!(own_prefs(&home)["kimboSkin"], "test-mirror");
    assert!(saves_run(&mut vcx_a) > saves);
    assert_eq!(
        value_shown(&mut vcx_a, &view, "Choose your Kimbo").as_deref(),
        Some("Mirror")
    );
    // A's badge is not drawn under Settings: close it to see A's too.
    vcx_a.simulate_keystrokes("escape");
    settle(&mut vcx_a);
    assert!(settings(&mut vcx_a, a).is_none(), "Settings closed");
    for (name, handle, vcx) in [("A", a, &mut vcx_a), ("B", b, &mut vcx_b)] {
        let (drawn, want) = mascot_source(vcx, handle, &MIRROR);
        assert!(drawn.is_some(), "{name} draws its mascot");
        assert_eq!(drawn, want, "{name}'s mascot switched to the new skin");
    }
}

/// On a page longer than the dialog (Keybinds), the description keeps its
/// gap below: the first section label and row start at least 36 px under
/// it. The scrolling column used to squeeze that gap to zero.
#[gpui::test]
async fn a_long_page_keeps_the_gap_under_its_description(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx) = open(cx).await;
    let _view = open_keybinds(&mut vcx, a);
    let description = bounds(&mut vcx, "settings-description");
    let first = bounds(&mut vcx, "keybind-new_window");
    let content = bounds(&mut vcx, "settings-content");
    assert!(
        first.bottom() > content.bottom()
            || bounds(&mut vcx, "keybind-clear").bottom() > content.bottom(),
        "the page is longer than the dialog"
    );
    let gap = f32::from(first.top() - description.bottom());
    assert!(
        gap >= 24.0 + 12.0,
        "the gap under the description and its section label is {gap} px"
    );
}

/// Types `query` into the search field, over what is in it.
fn search_for(
    vcx: &mut VisualTestContext,
    view: &Entity<SettingsView>,
    query: &str,
) -> Vec<(String, String)> {
    vcx.simulate_keystrokes("cmd-f");
    vcx.simulate_input(query);
    draw(vcx);
    results(vcx, view).expect("results are shown")
}

fn results(
    vcx: &mut VisualTestContext,
    view: &Entity<SettingsView>,
) -> Option<Vec<(String, String)>> {
    view.read_with(vcx, |view, _| {
        let found = view.results()?;
        Some(found.into_iter().map(|(t, p)| (t.to_string(), p)).collect())
    })
}

fn current_page(vcx: &mut VisualTestContext, view: &Entity<SettingsView>) -> SettingsPage {
    view.read_with(vcx, |view, _| view.page())
}

/// Goes to the result `title` on `page` with the keys and checks that its
/// place is marked, inside the page's visible part.
fn go_to_result(
    vcx: &mut VisualTestContext,
    view: &Entity<SettingsView>,
    page: SettingsPage,
    title: &str,
) {
    let found = search_for(vcx, view, title);
    assert!(
        vcx.debug_bounds("settings-results").is_some(),
        "{title}: Settings is still open"
    );
    let ix = found
        .iter()
        .position(|(t, path)| t == title && path.starts_with(page.label()))
        .unwrap_or_else(|| panic!("{title} of {} is not in {found:?}", page.label()));
    for _ in 0..ix {
        vcx.simulate_keystrokes("down");
    }
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(current_page(vcx, view), page, "{title}");
    let content = bounds(vcx, "settings-content");
    let mark = bounds(vcx, "settings-mark");
    assert!(
        mark.top() >= content.top() && mark.bottom() <= content.bottom(),
        "{title}: {mark:?} is in view in {content:?}"
    );
}

/// Whatever a page draws can be found by its name, and going there shows
/// it.
#[gpui::test]
async fn the_search_finds_everything_the_pages_draw(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    for page in SettingsPage::ALL {
        let view = open_page(&mut vcx, handle, page);
        let rows = rows_shown(&mut vcx, &view);
        let sections: Vec<String> = view.read_with(&vcx, |view, _| {
            view.sections_shown()
                .iter()
                .map(|s| s.to_string())
                .collect()
        });
        for section in sections {
            let found = search_for(&mut vcx, &view, &section);
            assert!(
                found.iter().any(|(_, path)| path.starts_with(page.label())),
                "{section} of {} leads there: {found:?}",
                page.label()
            );
        }
        for (title, _) in rows {
            go_to_result(&mut vcx, &view, page, &title);
        }
    }
    let view = open_settings(&mut vcx, handle);
    for def in kimbo::keys::registry::ACTIONS {
        go_to_result(&mut vcx, &view, SettingsPage::Keybinds, def.label);
    }
    for theme in ["Kimbo Dark", "Kimbo Light"] {
        go_to_result(&mut vcx, &view, SettingsPage::Appearance, theme);
    }
}

/// ⌘F, a word, Enter: the page with the setting shows and its control has
/// the keys. The mark goes away by itself.
#[gpui::test]
async fn a_result_leads_to_its_setting(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = open_page(&mut vcx, handle, SettingsPage::About);
    let found = search_for(&mut vcx, &view, "crash");
    assert_eq!(
        found[0],
        (
            "Send anonymous crash reports".to_string(),
            "Advanced › Privacy".to_string()
        )
    );
    assert!(
        vcx.debug_bounds("settings-nav-general").is_none(),
        "the results take the place of the page list"
    );
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    assert_eq!(current_page(&mut vcx, &view), SettingsPage::Advanced);
    assert_eq!(
        focused_control(&mut vcx, &view).as_deref(),
        Some("Send anonymous crash reports")
    );
    assert!(vcx.debug_bounds("settings-mark").is_some());
    vcx.executor().advance_clock(Duration::from_secs(3));
    draw(&mut vcx);
    assert!(vcx.debug_bounds("settings-mark").is_none(), "unmarked");
    assert!(results(&mut vcx, &view).is_some(), "the results stay");
}

/// Words a setting does not show find it too, and a click opens it.
#[gpui::test]
async fn other_words_find_a_setting(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = open_page(&mut vcx, handle, SettingsPage::General);
    for (query, title) in [
        ("dark mode", "Theme"),
        ("mute", "Play sound on bell"),
        ("telemetry", "Send anonymous crash reports"),
        ("transparency", "Background opacity"),
        ("mascot", "Show Kimbo"),
    ] {
        let found = search_for(&mut vcx, &view, query);
        assert!(found.iter().any(|(t, _)| t == title), "{query}: {found:?}");
    }
    search_for(&mut vcx, &view, "ligatures");
    click_on(&mut vcx, "settings-result-0");
    assert_eq!(current_page(&mut vcx, &view), SettingsPage::Font);
}

/// Escape empties the field and brings the page list back; the next one
/// closes Settings.
#[gpui::test]
async fn escape_clears_the_search_first(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = open_page(&mut vcx, handle, SettingsPage::General);
    assert_eq!(search_for(&mut vcx, &view, "qqqq"), []);
    assert!(vcx.debug_bounds("settings-no-results").is_some());
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert_eq!(results(&mut vcx, &view), None);
    assert!(vcx.debug_bounds("settings-nav-general").is_some());
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(settings(&mut vcx, handle).is_none(), "Settings closed");
}
