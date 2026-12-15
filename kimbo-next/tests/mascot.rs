//! The living mascot on the gpui test platform: moods from real events,
//! the sleepy timer on the test clock, one window's events staying in that
//! window, the drag to a corner and the right click menu.
//!
//! Every pane runs a real `/bin/sh` with an empty `ENV` and a temporary
//! `HOME`; it prints each line the test writes as a `printf` format, so
//! an OSC 133 `D` mark reaches the engine as sent. Keys go in through
//! `simulate_keystrokes`, the pointer through `simulate_mouse_*` (no
//! System Events). Settings save to the temporary `HOME`'s own
//! `config.toml`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext,
    WindowHandle,
};
use kimbo_config::look::Corner;
use kimbo_next::chrome::mascot::badge_origin;
use kimbo_next::data::DataPaths;
use kimbo_next::look::metrics::{BADGE_HEIGHT, BADGE_WIDTH};
use kimbo_next::settings_ui::SettingsPage;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// No echo, then each line as a format.
const SCRIPT: &str = "stty -echo; while IFS= read -r l; do printf \"$l\"; done";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn install(cx: &mut TestAppContext) -> std::path::PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-mascot-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let home = home.canonicalize().expect("temp HOME resolves");
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(TempHome(home.clone()));
        kimbo_next::settings::store::install(cx, Some(DataPaths::from_home(&home)));
        let mut launch = TerminalLaunch::isolated_sh(home.clone());
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), SCRIPT.into()]);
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

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    draw(vcx);
}

/// The face the badge drew in the last frame; `None` when no badge was
/// drawn.
fn face(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<String> {
    draw(vcx);
    let drawn = vcx.debug_bounds("mascot-badge").is_some();
    let face = handle
        .update(vcx, |root, _, cx| root.mascot().read(cx).face_shown())
        .expect("window open");
    assert_eq!(drawn, face.is_some(), "the badge and its face agree");
    face.map(str::to_owned)
}

fn bubble(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<String> {
    draw(vcx);
    handle
        .update(vcx, |root, _, cx| {
            root.mascot().read(cx).bubble_shown().map(str::to_owned)
        })
        .expect("window open")
}

fn badge(vcx: &mut VisualTestContext) -> Bounds<Pixels> {
    draw(vcx);
    vcx.debug_bounds("mascot-badge")
        .expect("the badge is drawn")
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

fn send(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, line: &str) {
    let sent = vcx.update(|_, cx| view.update(cx, |v, cx| v.send_input(line.as_bytes(), cx)));
    assert!(sent, "the pane took the input");
}

/// Prints `marker` through the shell and waits for it on screen.
fn print_and_wait(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    line: &str,
    marker: &str,
) {
    send(vcx, view, line);
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        if vcx.update(|_, cx| {
            view.read(cx)
                .visible_text()
                .iter()
                .any(|r| r.contains(marker))
        }) {
            return;
        }
        assert!(Instant::now() < deadline, "never saw {marker}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Past the first window's greeting (wave, 1.8 s) and its bubble (2.5 s).
fn past_greeting(vcx: &mut VisualTestContext) {
    advance(vcx, Duration::from_millis(2600));
}

fn click_on(vcx: &mut VisualTestContext, selector: &'static str) {
    draw(vcx);
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    draw(vcx);
}

fn right_click(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    draw(vcx);
}

#[gpui::test]
async fn app_start_waves_then_idles(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    assert_eq!(face(&mut vcx, handle).as_deref(), Some("^_^/"), "it waves");
    assert!(bubble(&mut vcx, handle).is_some(), "with a greeting");
    advance(&mut vcx, Duration::from_millis(1900));
    assert_eq!(face(&mut vcx, handle).as_deref(), Some(">_<"));
    // The second window opened in this run does not wave.
    let (b, mut vcx_b) = open(cx).await;
    assert_eq!(face(&mut vcx_b, b).as_deref(), Some(">_<"));
}

#[gpui::test]
async fn command_end_happy_or_sad(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    let view = front_view(&mut vcx, handle);
    vcx.update(|_, cx| view.update(cx, |v, _| v.set_shell_integration(true)));
    // A start, then the end of a command that worked.
    print_and_wait(
        &mut vcx,
        &view,
        "\\033]133;C\\007\\033]133;D;0\\007OK_ONE\n",
        "OK_ONE",
    );
    assert_eq!(face(&mut vcx, handle).as_deref(), Some("^_^"));
    // A stray end with no start: a failure is sad all the same.
    print_and_wait(&mut vcx, &view, "\\033]133;D;1\\007OK_TWO\n", "OK_TWO");
    assert_eq!(face(&mut vcx, handle).as_deref(), Some(";_;"));
    // A start alone holds focused until an end comes, however late.
    advance(&mut vcx, Duration::from_millis(2000));
    print_and_wait(&mut vcx, &view, "\\033]133;C\\007OK_THREE\n", "OK_THREE");
    assert_eq!(face(&mut vcx, handle).as_deref(), Some("\u{2022}_\u{2022}"));
    advance(&mut vcx, Duration::from_secs(30));
    assert_eq!(face(&mut vcx, handle).as_deref(), Some("\u{2022}_\u{2022}"));
}

#[gpui::test]
async fn idle_two_minutes_is_sleepy_typing_wakes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    advance(&mut vcx, Duration::from_secs(120));
    assert_eq!(face(&mut vcx, handle).as_deref(), Some("-_-"));
    vcx.simulate_keystrokes("a");
    assert_eq!(bubble(&mut vcx, handle).as_deref(), Some("welcome back!"));
    // Waking up is happy (Task 16) for 1.2 s, then idle; the bubble
    // stays its 2.5 s.
    assert_eq!(face(&mut vcx, handle).as_deref(), Some("^_^"));
    advance(&mut vcx, Duration::from_millis(1300));
    assert_eq!(face(&mut vcx, handle).as_deref(), Some(">_<"));
    assert_eq!(bubble(&mut vcx, handle).as_deref(), Some("welcome back!"));
    advance(&mut vcx, Duration::from_millis(1300));
    assert_eq!(bubble(&mut vcx, handle), None, "the bubble went");
}

#[gpui::test]
async fn events_reach_only_the_active_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    past_greeting(&mut vcx_a);
    let (b, mut vcx_b) = open(cx).await;
    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();
    vcx_b.simulate_keystrokes("cmd-t");
    assert_eq!(
        b.update(&mut vcx_b, |root, _, _| root.tabs().len())
            .unwrap(),
        2,
        "⌘T opened a tab in B"
    );
    assert_eq!(face(&mut vcx_b, b).as_deref(), Some("^o^"));
    assert_eq!(face(&mut vcx_a, a).as_deref(), Some(">_<"));
    assert_eq!(bubble(&mut vcx_a, a), None);
    // Typing in B does not reach A either.
    advance(&mut vcx_b, Duration::from_secs(120));
    assert_eq!(face(&mut vcx_a, a).as_deref(), Some("-_-"));
    assert_eq!(face(&mut vcx_b, b).as_deref(), Some("-_-"));
    vcx_b.simulate_keystrokes("a");
    assert_eq!(face(&mut vcx_b, b).as_deref(), Some("^_^"));
    assert_eq!(face(&mut vcx_a, a).as_deref(), Some("-_-"));
}

#[gpui::test]
async fn drag_snaps_and_saves_the_corner(cx: &mut TestAppContext) {
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    let start = badge(&mut vcx);
    let viewport = vcx.update(|w, _| w.viewport_size());
    assert_eq!(start.origin, badge_origin(Corner::BottomRight, viewport));
    let grab = start.center();
    vcx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    let mid = point(px(400.0), px(300.0));
    vcx.simulate_mouse_move(mid, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    // The badge follows the pointer, held where it was grabbed.
    let held = badge(&mut vcx);
    assert_eq!(held.center(), mid, "the badge follows the pointer");
    let near_top_left = point(px(120.0), px(140.0));
    vcx.simulate_mouse_move(near_top_left, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(near_top_left, MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    let end = badge(&mut vcx);
    assert_eq!(end.origin, badge_origin(Corner::TopLeft, viewport));
    assert_eq!(end.size, gpui::size(px(BADGE_WIDTH), px(BADGE_HEIGHT)));
    assert_eq!(
        face(&mut vcx, handle).as_deref(),
        Some(">_<"),
        "no click reaction (love) after the drag"
    );
    vcx.update(|_, cx| kimbo_next::settings::store::flush_blocking(cx));
    let text =
        std::fs::read_to_string(home.join("Library/Application Support/kimbo-next/config.toml"))
            .expect("own config.toml");
    let config: kimbo_config::AppConfig = toml::from_str(&text).expect("parses");
    assert_eq!(config.kimbo.corner, "top_left", "{text}");
    // A plain click (no drag) is a click: love.
    let b = badge(&mut vcx);
    vcx.simulate_click(b.center(), Modifiers::none());
    assert_eq!(face(&mut vcx, handle).as_deref(), Some("^3^"));
    assert_eq!(badge(&mut vcx).origin, b.origin, "a click does not move it");
}

#[gpui::test]
async fn menu_hides_for_the_session(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let (other, mut vcx_other) = open(cx).await;
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    let b = badge(&mut vcx);
    right_click(&mut vcx, b.center());
    assert!(vcx.debug_bounds("mascot-menu").is_some(), "the menu opened");
    // Escape closes it, and so does a click outside.
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("mascot-menu").is_none(),
        "Escape closed it"
    );
    right_click(&mut vcx, b.center());
    vcx.simulate_click(point(px(300.0), px(300.0)), Modifiers::none());
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("mascot-menu").is_none(),
        "a click outside closed it"
    );
    right_click(&mut vcx, b.center());
    click_on(&mut vcx, "mascot-menu-item:Hide for this session");
    assert_eq!(face(&mut vcx, handle), None, "no badge");
    assert!(vcx.debug_bounds("mascot-menu").is_none());
    assert!(
        vcx.update(|_, cx| kimbo_next::settings::current(cx).config.kimbo.enabled),
        "the setting is untouched"
    );
    assert!(
        face(&mut vcx_other, other).is_some(),
        "the other window keeps its badge"
    );
}

#[gpui::test]
async fn menu_opens_kimbo_settings(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let b = badge(&mut vcx);
    right_click(&mut vcx, b.center());
    click_on(&mut vcx, "mascot-menu-item:Kimbo settings\u{2026}");
    let page = handle
        .update(&mut vcx, |root, _, cx| {
            root.settings_view().map(|v| v.read(cx).page())
        })
        .unwrap();
    assert_eq!(page, Some(SettingsPage::Kimbo));
    assert_eq!(
        face(&mut vcx, handle),
        None,
        "hidden while Settings is open"
    );
}

/// Frames the badge's motion drew in `vcx`'s window so far.
fn motion_frames(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> u64 {
    handle
        .update(vcx, |root, _, cx| root.mascot().read(cx).motion_frames())
        .expect("window open")
}

/// Lets 500 ms pass on the test clock without asking for a redraw; returns
/// how many frames the badge's motion drew meanwhile.
fn frames_over_half_a_second(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> u64 {
    vcx.run_until_parked();
    let before = motion_frames(vcx, handle);
    for _ in 0..10 {
        vcx.executor().advance_clock(Duration::from_millis(50));
        vcx.run_until_parked();
    }
    motion_frames(vcx, handle) - before
}

/// Ruling P6C-2: the idle breathing redraws only while the window is
/// active and visible; otherwise the badge rests and no frames are asked.
#[gpui::test]
async fn breathes_only_while_active_and_visible(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    assert_eq!(face(&mut vcx, handle).as_deref(), Some(">_<"));
    assert!(
        frames_over_half_a_second(&mut vcx, handle) >= 3,
        "an active window breathes"
    );

    vcx.deactivate_window();
    assert_eq!(
        frames_over_half_a_second(&mut vcx, handle),
        0,
        "an inactive window draws no motion frames"
    );
    assert_eq!(
        face(&mut vcx, handle).as_deref(),
        Some(">_<"),
        "still shown"
    );

    vcx.update(|window, _| window.activate_window());
    assert!(
        frames_over_half_a_second(&mut vcx, handle) >= 3,
        "breathing comes back with the focus"
    );

    vcx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    assert_eq!(
        frames_over_half_a_second(&mut vcx, handle),
        0,
        "a hidden window draws no motion frames"
    );
    vcx.simulate_visibility_change(gpui::WindowVisibility::Visible);
    assert!(
        frames_over_half_a_second(&mut vcx, handle) >= 3,
        "breathing comes back when the window shows again"
    );
}
