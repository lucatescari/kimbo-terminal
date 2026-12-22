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
use kimbo::data::DataPaths;
use kimbo::look::badge::badge_origin;
use kimbo::look::metrics::{BADGE_HEIGHT, BADGE_WIDTH};
use kimbo::mascot::{Mood, OverlayKind, Picture};
use kimbo::settings_ui::SettingsPage;
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};
use kimbo_config::look::Corner;

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// No echo, then each line as a format.
const SCRIPT: &str = "stty -echo; while IFS= read -r l; do printf \"$l\"; done";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn install(cx: &mut TestAppContext) -> std::path::PathBuf {
    install_with(cx, vec!["/bin/sh".into(), "-c".into(), SCRIPT.into()])
}

fn install_with(cx: &mut TestAppContext, command: Vec<String>) -> std::path::PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-mascot-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let home = home.canonicalize().expect("temp HOME resolves");
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TempHome(home.clone()));
        kimbo::settings_apply::install(cx, Some(DataPaths::for_home(&home)));
        let mut launch = TerminalLaunch::isolated_sh(home.clone());
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        launch.pane.command = Some(command);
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

/// The mood the badge drew in the last frame; `None` when no badge was
/// drawn. The picture drawn is checked to be that mood's
/// (`kimbo_normal`, `kimbo_happy` or `kimbo_surprised`).
fn face(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<Mood> {
    draw(vcx);
    let drawn = vcx.debug_bounds("mascot-badge").is_some();
    let picture_drawn = vcx.debug_bounds("mascot-picture").is_some();
    let (mood, picture) = handle
        .update(vcx, |root, _, cx| {
            let m = root.mascot().read(cx);
            (m.mood_shown(), m.shown_image())
        })
        .expect("window open");
    assert_eq!(drawn, mood.is_some(), "the badge and its mood agree");
    assert_eq!(drawn, picture_drawn, "the badge draws its picture");
    assert_eq!(picture, mood.map(Picture::for_mood), "the mood's picture");
    mood
}

fn overlays(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<OverlayKind> {
    draw(vcx);
    handle
        .update(vcx, |root, _, cx| {
            root.mascot().read(cx).overlays_shown().to_vec()
        })
        .expect("window open")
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
    assert_eq!(face(&mut vcx, handle), Some(Mood::Wave), "it waves");
    assert!(bubble(&mut vcx, handle).is_some(), "with a greeting");
    advance(&mut vcx, Duration::from_millis(1900));
    assert_eq!(face(&mut vcx, handle), Some(Mood::Idle));
    // Every window runs its own Kimbo, which greets when it opens:
    // the second window waves too.
    let (b, mut vcx_b) = open(cx).await;
    assert_eq!(
        face(&mut vcx_b, b),
        Some(Mood::Wave),
        "the second window waves"
    );
    assert!(bubble(&mut vcx_b, b).is_some(), "with its own greeting");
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
    assert_eq!(face(&mut vcx, handle), Some(Mood::Happy));
    // A stray end with no start since the last end is no command (the
    // precmd mark before a prompt): nothing changes.
    print_and_wait(&mut vcx, &view, "\\033]133;D;1\\007STRAY\n", "STRAY");
    assert_eq!(face(&mut vcx, handle), Some(Mood::Happy));
    // A failure is sad.
    print_and_wait(
        &mut vcx,
        &view,
        "\\033]133;C\\007\\033]133;D;1\\007OK_TWO\n",
        "OK_TWO",
    );
    assert_eq!(face(&mut vcx, handle), Some(Mood::Sad));
    // A start alone holds focused until an end comes, however late.
    advance(&mut vcx, Duration::from_millis(2000));
    print_and_wait(&mut vcx, &view, "\\033]133;C\\007OK_THREE\n", "OK_THREE");
    assert_eq!(face(&mut vcx, handle), Some(Mood::Focused));
    advance(&mut vcx, Duration::from_secs(30));
    assert_eq!(face(&mut vcx, handle), Some(Mood::Focused));
}

/// Each shell marks a successful end before its first prompt (precmd's
/// `133;D;0` with no command before it). Opening ten tabs is no run of
/// commands: no "let's go!", no "you're on fire!".
#[gpui::test]
async fn opening_tabs_is_no_command_streak(cx: &mut TestAppContext) {
    let script = format!("printf '\\033]133;D;0\\007READY\\n'; {SCRIPT}");
    install_with(cx, vec!["/bin/sh".into(), "-c".into(), script]);
    cx.update(|cx| kimbo::settings::update(cx, |s| s.config.kimbo.shell_integration = true));
    let (handle, mut vcx) = open(cx).await;
    let command_bubbles = ["let's go!", "you're on fire!"];
    for n in 0..=10 {
        if n > 0 {
            handle
                .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
                .unwrap();
        }
        let view = front_view(&mut vcx, handle);
        let deadline = Instant::now() + OUTPUT_WAIT;
        while !vcx.update(|_, cx| {
            view.read(cx)
                .visible_text()
                .iter()
                .any(|r| r.contains("READY"))
        }) {
            assert!(Instant::now() < deadline, "tab {n} never printed READY");
            std::thread::sleep(Duration::from_millis(20));
            draw(&mut vcx);
        }
        let shown = bubble(&mut vcx, handle);
        assert!(
            shown
                .as_deref()
                .is_none_or(|b| !command_bubbles.contains(&b)),
            "tab {n}: {shown:?}"
        );
    }
    assert_eq!(
        handle
            .update(&mut vcx, |root, _, _| root.tabs().len())
            .unwrap(),
        11
    );
}

#[gpui::test]
async fn idle_two_minutes_is_sleepy_typing_wakes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    advance(&mut vcx, Duration::from_secs(120));
    assert_eq!(face(&mut vcx, handle), Some(Mood::Sleepy));
    vcx.simulate_keystrokes("a");
    assert_eq!(bubble(&mut vcx, handle).as_deref(), Some("welcome back!"));
    // Waking up is happy for 1.2 s, then idle; the bubble
    // stays its 2.5 s.
    assert_eq!(face(&mut vcx, handle), Some(Mood::Happy));
    advance(&mut vcx, Duration::from_millis(1300));
    assert_eq!(face(&mut vcx, handle), Some(Mood::Idle));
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
    // B greets when it opens, as every window does.
    past_greeting(&mut vcx_b);
    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();
    vcx_b.simulate_keystrokes("cmd-t");
    assert_eq!(
        b.update(&mut vcx_b, |root, _, _| root.tabs().len())
            .unwrap(),
        2,
        "⌘T opened a tab in B"
    );
    assert_eq!(face(&mut vcx_b, b), Some(Mood::Excited));
    assert_eq!(face(&mut vcx_a, a), Some(Mood::Idle));
    assert_eq!(bubble(&mut vcx_a, a), None);
    // Typing in B does not reach A either.
    advance(&mut vcx_b, Duration::from_secs(120));
    assert_eq!(face(&mut vcx_a, a), Some(Mood::Sleepy));
    assert_eq!(face(&mut vcx_b, b), Some(Mood::Sleepy));
    vcx_b.simulate_keystrokes("a");
    assert_eq!(face(&mut vcx_b, b), Some(Mood::Happy));
    assert_eq!(face(&mut vcx_a, a), Some(Mood::Sleepy));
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
        face(&mut vcx, handle),
        Some(Mood::Idle),
        "no click reaction (love) after the drag"
    );
    vcx.update(|_, cx| kimbo::settings::store::flush_blocking(cx));
    let text = std::fs::read_to_string(home.join("Library/Application Support/kimbo/config.toml"))
        .expect("own config.toml");
    let config: kimbo_config::AppConfig = toml::from_str(&text).expect("parses");
    assert_eq!(config.kimbo.corner, "top_left", "{text}");
    // A plain click (no drag) is a click: love.
    let b = badge(&mut vcx);
    vcx.simulate_click(b.center(), Modifiers::none());
    assert_eq!(face(&mut vcx, handle), Some(Mood::Love));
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
        vcx.update(|_, cx| kimbo::settings::current(cx).config.kimbo.enabled),
        "the setting is untouched"
    );
    assert!(
        face(&mut vcx_other, other).is_some(),
        "the other window keeps its badge"
    );
}

/// A confirm dialog (here a link's question) closes the open menu, so it
/// never paints over the dialog's scrim.
#[gpui::test]
async fn a_dialog_closes_the_menu(cx: &mut TestAppContext) {
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    let b = badge(&mut vcx);
    right_click(&mut vcx, b.center());
    assert!(vcx.debug_bounds("mascot-menu").is_some(), "the menu opened");
    let url = format!(
        "{}://open?path={}",
        kimbo::os::URL_SCHEME,
        home.to_str().unwrap().replace('/', "%2F")
    );
    vcx.update(|_, cx| kimbo::os::handle_open_urls(vec![url], cx));
    draw(&mut vcx);
    assert!(
        handle
            .update(&mut vcx, |root, _, _| root.confirm().is_some())
            .unwrap(),
        "the question is up"
    );
    assert!(
        vcx.debug_bounds("mascot-menu").is_none(),
        "the menu closed under the dialog"
    );
    assert!(!handle
        .update(&mut vcx, |root, _, cx| root.mascot().read(cx).menu_open())
        .unwrap());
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

/// The idle breathing redraws only while the window is
/// active and visible; otherwise the badge rests and no frames are asked.
#[gpui::test]
async fn breathes_only_while_active_and_visible(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    assert_eq!(face(&mut vcx, handle), Some(Mood::Idle));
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
    assert_eq!(face(&mut vcx, handle), Some(Mood::Idle), "still shown");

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

/// Asleep, the badge lies still and asks for no frames once its zzz is
/// gone; a key wakes it.
#[gpui::test]
async fn asleep_it_draws_no_motion_frames(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    advance(&mut vcx, Duration::from_secs(120));
    assert_eq!(face(&mut vcx, handle), Some(Mood::Sleepy));
    advance(&mut vcx, Duration::from_millis(1700));
    assert!(overlays(&mut vcx, handle).is_empty(), "the zzz is gone");
    assert_eq!(frames_over_half_a_second(&mut vcx, handle), 0, "asleep");

    vcx.simulate_keystrokes("a");
    advance(&mut vcx, Duration::from_secs(3));
    assert_eq!(face(&mut vcx, handle), Some(Mood::Idle));
    assert!(
        frames_over_half_a_second(&mut vcx, handle) >= 3,
        "a key wakes it"
    );
}

/// With "Rest when idle" off, both windows' badges sway in their sleep;
/// switched on again, both lie still at once.
#[gpui::test]
async fn rest_when_idle_applies_to_sleeping_badges_in_every_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    past_greeting(&mut vcx_a);
    let (b, mut vcx_b) = open(cx).await;
    past_greeting(&mut vcx_b);
    let rests = |vcx: &mut VisualTestContext, on: bool| {
        vcx.update(|_, cx| kimbo::settings::update(cx, |s| s.prefs.kimbo_rests = on));
        vcx.run_until_parked();
    };
    rests(&mut vcx_a, false);
    advance(&mut vcx_b, Duration::from_secs(122));
    for (vcx, handle) in [(&mut vcx_a, a), (&mut vcx_b, b)] {
        vcx.update(|window, _| window.activate_window());
        assert_eq!(face(vcx, handle), Some(Mood::Sleepy));
        assert!(frames_over_half_a_second(vcx, handle) >= 3, "it sways");
    }
    rests(&mut vcx_a, true);
    for (vcx, handle) in [(&mut vcx_a, a), (&mut vcx_b, b)] {
        vcx.update(|window, _| window.activate_window());
        assert_eq!(frames_over_half_a_second(vcx, handle), 0, "it lies still");
    }
}

/// A program that turns on `setup` modes, prints `ready`, then shows every
/// byte it receives as hex.
fn hex_command(setup: &str) -> Vec<String> {
    let script = format!(
        "stty raw -echo; printf '{setup}'; printf 'ready\\r\\n'; \
         while :; do b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
         printf '%s' \"$b\"; done"
    );
    vec!["/bin/sh".into(), "-c".into(), script]
}

fn rows(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| view.read(cx).visible_text())
}

/// Every byte the hex dump program received, as hex.
fn received(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> String {
    rows(vcx, view)[1..].concat().trim().to_string()
}

/// With any-motion tracking on (1003, SGR 1006), the
/// pointer moving over the badge and its bubble sends the program
/// nothing. A move over the terminal itself is reported, so the mode was on.
#[gpui::test]
async fn pointer_over_the_mascot_never_reaches_the_terminal(cx: &mut TestAppContext) {
    install_with(cx, hex_command("\\033[?1003h\\033[?1006h"));
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while rows(&mut vcx, &view).first().map(String::as_str) != Some("ready") {
        assert!(Instant::now() < deadline, "the program never got ready");
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let bubble = vcx
        .debug_bounds("mascot-bubble")
        .expect("the greeting bubble is up");
    let b = badge(&mut vcx);
    vcx.simulate_mouse_move(bubble.center(), None, Modifiers::none());
    vcx.simulate_mouse_move(b.center(), None, Modifiers::none());
    vcx.simulate_mouse_move(
        b.center() + point(px(3.0), px(2.0)),
        None,
        Modifiers::none(),
    );
    let stop = Instant::now() + Duration::from_millis(400);
    while Instant::now() < stop {
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        received(&mut vcx, &view),
        "",
        "moves over the mascot reached the terminal"
    );

    vcx.simulate_mouse_move(point(px(200.0), px(200.0)), None, Modifiers::none());
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !received(&mut vcx, &view).starts_with("1b5b3c3335") {
        assert!(
            Instant::now() < deadline,
            "no motion report over the terminal: {}",
            received(&mut vcx, &view)
        );
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn selection(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Option<String> {
    vcx.update(|_, cx| view.read(cx).selection_text())
}

/// A left drag across `word`'s cells in the terminal; returns what it
/// selected.
fn select_word(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    word: &str,
) -> Option<String> {
    vcx.update(|_, cx| view.update(cx, |v, cx| v.clear_selection(cx)));
    draw(vcx);
    let row = rows(vcx, view)
        .iter()
        .position(|r| r.trim_end() == word)
        .expect("the word is on screen") as u16;
    let cell = |vcx: &mut VisualTestContext, col: u16| {
        vcx.update(|_, cx| view.read(cx).cell_bounds(col, row))
            .expect("a frame was drawn")
    };
    let first = cell(vcx, 0);
    let last = cell(vcx, word.len() as u16 - 1);
    let from = point(first.origin.x + first.size.width * 0.25, first.center().y);
    let to = point(last.origin.x + last.size.width * 0.75, last.center().y);
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    draw(vcx);
    selection(vcx, view)
}

/// A press and release on the badge with no frame between,
/// or a press whose release happens outside the window, leaves no press
/// behind: a selection drag in the terminal afterwards still selects, and
/// the badge does not move or snap.
#[gpui::test]
async fn presses_on_the_mascot_leave_no_stale_press(cx: &mut TestAppContext) {
    let home = install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    let view = front_view(&mut vcx, handle);
    print_and_wait(&mut vcx, &view, "\\nSELECT_ME\\n\n", "SELECT_ME");
    let b = badge(&mut vcx);

    // Press and release in one go: no frame in between.
    let at = b.center();
    vcx.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count: 1,
            }),
            cx,
        );
    });
    draw(&mut vcx);
    assert_eq!(
        select_word(&mut vcx, &view, "SELECT_ME").as_deref(),
        Some("SELECT_ME"),
        "a terminal selection after a quick press"
    );
    assert_eq!(badge(&mut vcx).origin, b.origin, "the badge stayed");

    // A press, and the release happens outside the window: the next move
    // comes with no button held.
    vcx.simulate_mouse_down(b.center(), MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    vcx.simulate_mouse_move(point(px(300.0), px(300.0)), None, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        select_word(&mut vcx, &view, "SELECT_ME").as_deref(),
        Some("SELECT_ME"),
        "a terminal selection after a release outside the window"
    );
    assert_eq!(badge(&mut vcx).origin, b.origin, "the badge stayed");
    vcx.update(|_, cx| kimbo::settings::store::flush_blocking(cx));
    let config = home.join("Library/Application Support/kimbo/config.toml");
    let corner = std::fs::read_to_string(&config)
        .ok()
        .and_then(|t| toml::from_str::<kimbo_config::AppConfig>(&t).ok())
        .map(|c| c.kimbo.corner);
    assert!(
        corner.is_none() || corner.as_deref() == Some("bottom_right"),
        "no snap saved: {corner:?}"
    );
}

/// Keystrokes that change nothing the mascot shows do not
/// redraw it; it still gets sleepy two minutes after the last one.
#[gpui::test]
async fn typing_does_not_redraw_the_mascot(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    assert_eq!(face(&mut vcx, handle), Some(Mood::Idle));
    let mascot = handle
        .update(&mut vcx, |root, _, _| root.mascot().clone())
        .expect("window open");
    // The motion's own frames notify the mascot too; without motion only
    // the mascot's state does.
    vcx.update(|_, cx| cx.set_reduce_motion(true));
    advance(&mut vcx, Duration::from_secs(60));
    let notified = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let counter = notified.clone();
    let _watch =
        vcx.update(|_, cx| cx.observe(&mascot, move |_, _| counter.set(counter.get() + 1)));
    for _ in 0..30 {
        vcx.simulate_keystrokes("a");
    }
    vcx.run_until_parked();
    assert_eq!(notified.get(), 0, "typing redrew the mascot");
    advance(&mut vcx, Duration::from_secs(110));
    assert_eq!(
        face(&mut vcx, handle),
        Some(Mood::Idle),
        "the keys restarted the sleepy timer"
    );
    advance(&mut vcx, Duration::from_secs(11));
    assert_eq!(face(&mut vcx, handle), Some(Mood::Sleepy));
}

/// A window asks for the app's greeting once, not on every
/// frame.
#[gpui::test]
async fn a_window_asks_for_the_greeting_once(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx) = open(cx).await;
    for _ in 0..10 {
        draw(&mut vcx);
    }
    let (_b, mut vcx_b) = open(cx).await;
    for _ in 0..10 {
        draw(&mut vcx_b);
    }
    assert_eq!(
        vcx.update(|_, cx| kimbo::mascot::view::app_start_asks(cx)),
        2,
        "one ask per window"
    );
}

fn dragging(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> bool {
    draw(vcx);
    handle
        .update(vcx, |root, _, cx| root.mascot().read(cx).dragging_shown())
        .expect("window open")
}

/// `mousedown` adds `dragging` (the deeper shadow) at once; a press that
/// moves 4 px or less is still a click (love), and the picture goes back
/// to its corner. A move follows the pointer centred on it.
#[gpui::test]
async fn a_small_move_is_a_click_and_the_press_shows_the_drag_shadow(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    let start = badge(&mut vcx);
    assert!(!dragging(&mut vcx, handle));
    vcx.simulate_mouse_down(start.center(), MouseButton::Left, Modifiers::none());
    assert!(
        dragging(&mut vcx, handle),
        "the press shows the drag shadow"
    );
    let nudge = start.center() + point(px(3.0), px(2.0));
    vcx.simulate_mouse_move(nudge, MouseButton::Left, Modifiers::none());
    assert_eq!(badge(&mut vcx).center(), nudge, "centred on the pointer");
    vcx.simulate_mouse_up(nudge, MouseButton::Left, Modifiers::none());
    assert!(!dragging(&mut vcx, handle), "the release ends it");
    assert_eq!(face(&mut vcx, handle), Some(Mood::Love), "a click: love");
    assert_eq!(badge(&mut vcx).origin, start.origin, "back in its corner");
}

/// The corner is the window quarter the pointer is released in,
/// for each of the four.
#[gpui::test]
async fn a_drag_snaps_to_the_quarter_it_ends_in(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    let viewport = vcx.update(|w, _| w.viewport_size());
    let (w, h) = (f32::from(viewport.width), f32::from(viewport.height));
    for (to, corner) in [
        (point(px(w * 0.3), px(h * 0.3)), Corner::TopLeft),
        (point(px(w * 0.7), px(h * 0.3)), Corner::TopRight),
        (point(px(w * 0.3), px(h * 0.7)), Corner::BottomLeft),
        (point(px(w * 0.7), px(h * 0.7)), Corner::BottomRight),
    ] {
        let from = badge(&mut vcx).center();
        vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        draw(&mut vcx);
        assert_eq!(
            badge(&mut vcx).origin,
            badge_origin(corner, viewport),
            "released at {to:?}"
        );
    }
}

/// The subscriber runs on the sleepy timer too: falling asleep shows
/// the zzz overlay (sleepy has no bubbles). Overlays go after 1.6 s.
#[gpui::test]
async fn falling_asleep_shows_zzz(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    advance(&mut vcx, Duration::from_secs(120));
    assert_eq!(face(&mut vcx, handle), Some(Mood::Sleepy));
    assert_eq!(overlays(&mut vcx, handle), vec![OverlayKind::Zzz]);
    assert!(
        vcx.debug_bounds("mascot-overlay").is_some(),
        "the glyph is drawn"
    );
    advance(&mut vcx, Duration::from_millis(1700));
    assert!(overlays(&mut vcx, handle).is_empty(), "gone after 1.6 s");
}

/// A bare `133;D` reads as exit 0: happy.
#[gpui::test]
async fn a_bare_command_end_is_a_success(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    let view = front_view(&mut vcx, handle);
    vcx.update(|_, cx| view.update(cx, |v, _| v.set_shell_integration(true)));
    print_and_wait(
        &mut vcx,
        &view,
        "\\033]133;C\\007\\033]133;D\\007BARE_END\n",
        "BARE_END",
    );
    assert_eq!(face(&mut vcx, handle), Some(Mood::Happy));
}

/// The body moves while the window is active: two frames 300 ms apart
/// draw different poses of the keyframes (idle's breathe rises and
/// grows).
#[gpui::test]
async fn the_body_follows_the_keyframes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    past_greeting(&mut vcx);
    assert_eq!(face(&mut vcx, handle), Some(Mood::Idle));
    let pose = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, cx| root.mascot().read(cx).last_pose())
            .expect("window open")
    };
    // Halfway through a breath (1.5 s of 3 s) it is up 1.5 px and 5 %
    // larger, within the slow loop's 15 fps steps.
    let mut seen = Vec::new();
    for _ in 0..30 {
        vcx.executor().advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
        seen.push(pose(&mut vcx));
    }
    let top = seen.iter().map(|p| p.ty).fold(f32::INFINITY, f32::min);
    let big = seen.iter().map(|p| p.sx).fold(0.0, f32::max);
    assert!((-1.5..-1.4).contains(&top), "breathe rises 1.5 px: {top}");
    assert!(big > 1.045 && big <= 1.05 + 1e-6, "and grows 5 %: {big}");
}
