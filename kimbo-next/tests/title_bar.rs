//! Title bar behaviour under the gpui test platform.
//!
//! The test platform panics on `start_window_move`, `minimize` and `zoom`
//! and records nothing for `titlebar_double_click` (see
//! `docs/gpui-api-notes.md`). Kimbo therefore routes those calls through its
//! own `WindowControls` seam. Tests install the recording variant, which
//! stands in for the OS window manager only; every input event below still
//! goes through gpui's real hit testing, hover tracking and action dispatch.

use gpui::{
    point, px, size, AnyWindowHandle, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    OperatingSystem, OwnedMenuItem, Pixels, Point, Rgba, TestAppContext, VisualTestContext,
    WindowBackgroundAppearance, WindowHandle,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kimbo_config::look::{builtin, BUILTIN_SLUGS};
use kimbo_next::chrome::{
    bar_background, brighten, glyph_selector, light_bounds, light_color, TrafficLight, GLYPH_FADE,
    HOVER_BRIGHTNESS, LIGHT_HOVER_FADE,
};
use kimbo_next::look::metrics::{PANE_TOP, TAB_ROW_HEIGHT, TAB_ROW_TOP};
use kimbo_next::look::{self, Look};
use kimbo_next::{
    main_window_options, open_main_window, KimboWindow, WindowControl, WindowControls,
};

/// The look with built-in theme `name` at window opacity `opacity`.
fn theme(name: &str, opacity: f32) -> Look {
    Look {
        theme: builtin(name).expect("builtin theme"),
        opacity,
        ..Look::builtin_default()
    }
}

/// The colour `light_color` gives `light` in built-in theme `name`.
fn light_in(name: &str, light: TrafficLight, focused: bool, hovered_group: bool) -> Rgba {
    light_color(light, focused, hovered_group, &theme(name, 1.0))
}

fn centre(light: TrafficLight) -> Point<Pixels> {
    light_bounds(light).center()
}

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Installs the recording seam and Kimbo's key bindings once per app.
fn install(cx: &mut TestAppContext) {
    // Why: each window's pane reader thread wakes the view from outside
    // the test scheduler. Cost: gpui's non-determinism check is off for
    // this test.
    cx.executor().allow_parking();
    // Windows run /bin/sh with an empty ENV and a temp HOME, deleted when
    // the test ends.
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-title-bar-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    cx.update(|cx| {
        cx.set_global(WindowControls::recording());
        kimbo_next::init(cx);
        cx.set_global(kimbo_next::TerminalLaunch::isolated_sh(home.clone()));
        cx.set_global(TempHome(home));
    });
}

/// Opens a main window, makes it the active window and returns it with a
/// visual context for simulated input.
async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    (handle, vcx)
}

fn calls(vcx: &VisualTestContext, window: AnyWindowHandle) -> Vec<WindowControl> {
    vcx.read_global(|c: &WindowControls, _| c.calls_for(window))
}

fn click_count(vcx: &mut VisualTestContext, position: Point<Pixels>, count: usize) {
    vcx.simulate_event(MouseDownEvent {
        position,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: count,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        position,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: count,
    });
}

fn double_click(vcx: &mut VisualTestContext, position: Point<Pixels>) {
    click_count(vcx, position, 1);
    click_count(vcx, position, 2);
}

fn hover(vcx: &mut VisualTestContext, position: Point<Pixels>) {
    vcx.simulate_mouse_move(position, None, Modifiers::none());
}

/// Reads a value from the window's title bar.
fn bar<R>(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    f: impl FnOnce(&kimbo_next::chrome::TitleBar) -> R,
) -> R {
    handle
        .update(vcx, |root, _, cx| f(root.title_bar().read(cx)))
        .expect("window open")
}

#[gpui::test]
async fn clicking_close_light_dispatches_close(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_click(centre(TrafficLight::Close), Modifiers::none());
    assert_eq!(calls(&vcx, handle.into()), vec![WindowControl::Close]);
}

#[gpui::test]
async fn clicking_minimize_light_dispatches_minimize(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_click(centre(TrafficLight::Minimize), Modifiers::none());
    assert_eq!(calls(&vcx, handle.into()), vec![WindowControl::Minimize]);
}

#[gpui::test]
async fn clicking_zoom_light_dispatches_zoom(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_click(centre(TrafficLight::Zoom), Modifiers::none());
    assert_eq!(calls(&vcx, handle.into()), vec![WindowControl::Zoom]);
}

#[gpui::test]
async fn actions_reach_the_window_without_a_click(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.dispatch_action(kimbo_next::MinimizeWindow);
    vcx.dispatch_action(kimbo_next::ZoomWindow);
    vcx.dispatch_action(kimbo_next::CloseWindow);
    assert_eq!(
        calls(&vcx, handle.into()),
        vec![
            WindowControl::Minimize,
            WindowControl::Zoom,
            WindowControl::Close
        ]
    );
}

#[gpui::test]
async fn clicking_light_does_not_start_drag(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    // The gap between two lights belongs to the light group, as in the Tauri
    // app, so it must not start a drag either.
    let gap = point(px(32.0), px(22.0));
    vcx.simulate_click(gap, Modifiers::none());
    assert_eq!(calls(&vcx, handle.into()), vec![]);
    for light in TrafficLight::ALL {
        vcx.simulate_click(centre(light), Modifiers::none());
    }
    let recorded = calls(&vcx, handle.into());
    assert!(
        !recorded.contains(&WindowControl::StartMove),
        "a light click started a window move: {recorded:?}"
    );
    assert_eq!(recorded.len(), 3, "one call per light: {recorded:?}");
}

#[gpui::test]
async fn mouse_down_on_bar_starts_drag(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_mouse_down(
        point(px(200.0), px(18.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert_eq!(calls(&vcx, handle.into()), vec![WindowControl::StartMove]);
}

/// Below the title bar and the tab row is the terminal: a press there
/// does not move the window.
#[gpui::test]
async fn mouse_down_below_the_chrome_rows_does_not_start_drag(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_mouse_down(
        point(px(200.0), px(PANE_TOP + 1.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert_eq!(calls(&vcx, handle.into()), vec![]);
}

#[gpui::test]
async fn double_click_on_bar_calls_titlebar_double_click_once(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    double_click(&mut vcx, point(px(200.0), px(18.0)));
    // First press starts a move (AppKit returns from the drag loop at once
    // when the mouse does not move); the second press of the double-click
    // performs the double-click action and does not start another move.
    assert_eq!(
        calls(&vcx, handle.into()),
        vec![WindowControl::StartMove, WindowControl::TitlebarDoubleClick]
    );
}

#[gpui::test]
async fn double_click_on_light_does_not_zoom_twice(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    double_click(&mut vcx, centre(TrafficLight::Zoom));
    assert_eq!(calls(&vcx, handle.into()), vec![WindowControl::Zoom]);
}

#[gpui::test]
async fn hovering_group_shows_glyphs(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    hover(&mut vcx, point(px(400.0), px(18.0)));
    assert!(!bar(&mut vcx, handle, |b| b.glyphs_visible()));
    hover(&mut vcx, centre(TrafficLight::Minimize));
    assert!(bar(&mut vcx, handle, |b| b.glyphs_visible()));
    hover(&mut vcx, point(px(400.0), px(18.0)));
    assert!(!bar(&mut vcx, handle, |b| b.glyphs_visible()));
}

#[gpui::test]
async fn hovering_a_light_brightens_only_that_light(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    hover(&mut vcx, centre(TrafficLight::Close));
    let fills: Vec<Rgba> = TrafficLight::ALL
        .iter()
        .map(|l| bar(&mut vcx, handle, |b| b.light_fill(*l)))
        .collect();
    // The pointer is in the group, so every light has its macOS colour.
    assert_eq!(
        fills[0],
        brighten(
            light_in("kimbo-dark", TrafficLight::Close, true, true),
            HOVER_BRIGHTNESS
        )
    );
    assert_eq!(
        fills[1],
        light_in("kimbo-dark", TrafficLight::Minimize, true, true)
    );
    assert_eq!(
        fills[2],
        light_in("kimbo-dark", TrafficLight::Zoom, true, true)
    );
}

#[gpui::test]
async fn deactivation_switches_to_unfocused(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    hover(&mut vcx, centre(TrafficLight::Zoom));
    assert!(bar(&mut vcx, handle, |b| b.is_focused()));
    assert!(bar(&mut vcx, handle, |b| b.glyphs_visible()));
    assert_eq!(
        bar(&mut vcx, handle, |b| b.light_fill(TrafficLight::Close)),
        light_in("kimbo-dark", TrafficLight::Close, true, true)
    );

    vcx.deactivate_window();

    assert!(!bar(&mut vcx, handle, |b| b.is_focused()));
    assert!(
        !bar(&mut vcx, handle, |b| b.glyphs_visible()),
        "glyphs stay hidden while unfocused, even under the pointer"
    );
    assert_eq!(
        bar(&mut vcx, handle, |b| b.light_fill(TrafficLight::Close)),
        light_in("kimbo-dark", TrafficLight::Close, false, false)
    );
    assert_eq!(
        bar(&mut vcx, handle, |b| b.light_fill(TrafficLight::Minimize)),
        light_in("kimbo-dark", TrafficLight::Minimize, false, false)
    );

    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    assert!(bar(&mut vcx, handle, |b| b.is_focused()));
}

#[gpui::test]
async fn set_theme_recolours_without_restart(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let dark = theme("kimbo-dark", 1.0);
    let light = theme("kimbo-light", 0.8);
    assert_eq!(
        bar(&mut vcx, handle, |b| b.background()),
        bar_background(&dark)
    );

    handle
        .update(&mut vcx, |root, _, cx| {
            root.set_opacity(0.8, cx);
            look::set_theme(cx, light.theme.clone());
        })
        .unwrap();
    vcx.run_until_parked();

    assert_eq!(
        bar(&mut vcx, handle, |b| b.background()),
        bar_background(&light)
    );
    let name = vcx.update(|_, cx| look::current(cx).theme.name.clone());
    assert_eq!(name, light.theme.name);

    vcx.deactivate_window();
    assert_eq!(
        bar(&mut vcx, handle, |b| b.light_fill(TrafficLight::Zoom)),
        light_in("kimbo-light", TrafficLight::Zoom, false, false),
        "unfocused lights follow the new theme's foreground"
    );
}

#[gpui::test]
async fn cycle_theme_cycles_builtin_themes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let names = BUILTIN_SLUGS;
    let current = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, cx| {
                (
                    look::current(cx).theme.name.clone(),
                    root.title_bar().read(cx).background(),
                )
            })
            .unwrap()
    };
    let (first, _) = current(&mut vcx);
    let start = names
        .iter()
        .position(|n| theme(n, 1.0).theme.name == first)
        .expect("starts on a builtin theme");
    assert_eq!(names[start], "kimbo-dark");
    for step in 1..=names.len() {
        // No key: ⌘⇧T is Reopen Closed Tab now (tests/keys.rs).
        vcx.dispatch_action(kimbo_next::CycleTheme);
        let expected = theme(names[(start + step) % names.len()], 1.0);
        let (name, bg) = current(&mut vcx);
        assert_eq!(name, expected.theme.name);
        assert_eq!(bg, bar_background(&expected));
    }
}

#[gpui::test]
async fn two_windows_keep_separate_focus_and_share_the_theme(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;

    // b is active now, so a was deactivated by the platform.
    assert!(!bar(&mut vcx_a, a, |t| t.is_focused()));
    assert!(bar(&mut vcx_b, b, |t| t.is_focused()));

    vcx_b.simulate_click(centre(TrafficLight::Close), Modifiers::none());
    assert_eq!(calls(&vcx_b, b.into()), vec![WindowControl::Close]);
    assert_eq!(calls(&vcx_a, a.into()), vec![], "a recorded b's click");

    // The theme is shared (one `Look` for the app): a change made from
    // b's side reaches a, which nobody touched.
    b.update(&mut vcx_b, |_, _, cx| {
        look::set_theme(cx, builtin("kimbo-light").expect("builtin theme"))
    })
    .unwrap();
    vcx_b.run_until_parked();
    assert_eq!(
        bar(&mut vcx_a, a, |t| t.background()),
        bar_background(&theme("kimbo-light", 1.0)),
        "a theme change on b did not reach a"
    );
}

/// A point in the tab row's empty space: right of the new tab button,
/// left of the command pill, at the row's vertical centre.
fn empty_tab_row_space() -> Point<Pixels> {
    point(px(300.0), px(TAB_ROW_TOP + TAB_ROW_HEIGHT / 2.0))
}

#[gpui::test]
async fn mouse_down_on_empty_tab_row_starts_drag(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_mouse_down(empty_tab_row_space(), MouseButton::Left, Modifiers::none());
    assert_eq!(calls(&vcx, handle.into()), vec![WindowControl::StartMove]);
}

#[gpui::test]
async fn double_click_on_empty_tab_row_calls_titlebar_double_click_once(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    double_click(&mut vcx, empty_tab_row_space());
    assert_eq!(
        calls(&vcx, handle.into()),
        vec![WindowControl::StartMove, WindowControl::TitlebarDoubleClick]
    );
}

/// The Split pane and Settings buttons, the tab, the new tab button and
/// the command pill are controls: a press on them never moves the window.
/// The two title bar buttons do nothing yet (phase 2).
#[gpui::test]
async fn presses_on_chrome_controls_do_not_move_the_window(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let width = vcx.update(|window, _| window.viewport_size().width);
    let centre_y = px(TAB_ROW_TOP + TAB_ROW_HEIGHT / 2.0);
    let points = [
        // Settings, then Split pane: 32 px buttons, 12 px from the right.
        point(width - px(12.0 + 16.0), px(22.0)),
        point(width - px(12.0 + 32.0 + 2.0 + 16.0), px(22.0)),
        // The first tab, 4 px into its pill.
        point(px(8.0 + 4.0), centre_y),
        // The command pill, 4 px into it from the left.
        point(width - px(8.0 + 260.0 - 4.0), centre_y),
    ];
    for at in points {
        vcx.simulate_click(at, Modifiers::none());
    }
    assert_eq!(calls(&vcx, handle.into()), vec![]);
    let tabs = handle
        .update(&mut vcx, |root, _, _| root.tabs().len())
        .unwrap();
    assert_eq!(tabs, 1, "no control opened a tab");
}

#[gpui::test]
fn main_window_options_match_brief(cx: &mut TestAppContext) {
    let options = cx.update(|cx| main_window_options(cx));
    let titlebar = options.titlebar.expect("titled window");
    assert!(titlebar.appears_transparent);
    assert!(options.app_owns_titlebar_drag);
    assert_eq!(
        options.window_background,
        WindowBackgroundAppearance::Transparent
    );
    assert_eq!(options.window_min_size, Some(size(px(600.0), px(400.0))));
}

fn glyph_opacity(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> f32 {
    handle
        .update(vcx, |root, _, cx| {
            root.title_bar().read(cx).glyph_opacity(cx)
        })
        .unwrap()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[gpui::test]
async fn glyphs_fade_in_over_120ms_and_reverse_without_a_jump(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    assert!(near(glyph_opacity(&mut vcx, handle), 0.0));

    hover(&mut vcx, centre(TrafficLight::Close));
    assert!(
        near(glyph_opacity(&mut vcx, handle), 0.0),
        "fade starts at 0"
    );
    cx.executor().advance_clock(Duration::from_millis(60));
    let mid = glyph_opacity(&mut vcx, handle);
    assert!(near(mid, 0.5), "half way at 60 ms, got {mid}");

    // Leaving mid-fade fades out from where it was, not from 1.
    hover(&mut vcx, point(px(400.0), px(18.0)));
    assert!(near(glyph_opacity(&mut vcx, handle), 0.5));
    cx.executor().advance_clock(Duration::from_millis(60));
    assert!(near(glyph_opacity(&mut vcx, handle), 0.25));
    cx.executor().advance_clock(Duration::from_millis(200));
    assert!(near(glyph_opacity(&mut vcx, handle), 0.0));

    hover(&mut vcx, centre(TrafficLight::Close));
    cx.executor().advance_clock(GLYPH_FADE);
    assert!(
        near(glyph_opacity(&mut vcx, handle), 1.0),
        "fully shown at 120 ms"
    );
}

#[gpui::test]
async fn light_brightens_over_100ms(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let base = light_in("kimbo-dark", TrafficLight::Zoom, true, true);
    let lit = brighten(base, HOVER_BRIGHTNESS);
    let now = |vcx: &mut VisualTestContext| {
        handle
            .update(vcx, |root, _, cx| {
                root.title_bar()
                    .read(cx)
                    .light_fill_now(TrafficLight::Zoom, cx)
            })
            .unwrap()
    };
    hover(&mut vcx, centre(TrafficLight::Zoom));
    assert_eq!(now(&mut vcx), base);
    cx.executor().advance_clock(Duration::from_millis(50));
    let mid = now(&mut vcx);
    assert!(
        near(mid.r, (base.r + lit.r) / 2.0),
        "half way at 50 ms: {mid:?}"
    );
    cx.executor().advance_clock(LIGHT_HOVER_FADE);
    assert_eq!(now(&mut vcx), lit);
}

/// The glyph paths are placed from the glyph box origin (`glyph_path`), so
/// that box must coincide with the light, rim or no rim. The rim is only
/// drawn while focused, which is when glyphs show, so check focused at both
/// common scale factors (a 0.5 px border rounds to one device pixel).
#[gpui::test]
async fn glyph_box_matches_light_bounds_while_focused(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    for scale in [2.0, 1.0] {
        vcx.simulate_scale_factor_change(scale);
        hover(&mut vcx, centre(TrafficLight::Zoom));
        assert!(bar(&mut vcx, handle, |b| b.is_focused() && b.glyphs_visible()));
        for light in TrafficLight::ALL {
            let glyph_box = vcx
                .debug_bounds(glyph_selector(light))
                .expect("glyph box rendered");
            assert_eq!(
                glyph_box,
                light_bounds(light),
                "{light:?} glyph box offset at scale {scale}"
            );
        }
    }
}

/// The drag region follows the window width. After shrinking to 600 x 400 a
/// press near the new right edge starts a move, a press on any light does
/// not, and a press past the old 900 px width hits nothing. After growing to
/// 1200 x 800 a press near the new right edge starts a move too.
#[gpui::test]
async fn drag_region_follows_resize(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let window: AnyWindowHandle = handle.into();
    let press = |vcx: &mut VisualTestContext, at: Point<Pixels>| {
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        vcx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 1,
        });
    };

    vcx.simulate_resize(size(px(600.0), px(400.0)));
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|window, _| window.viewport_size()),
        size(px(600.0), px(400.0))
    );

    press(&mut vcx, point(px(590.0), px(18.0)));
    assert_eq!(
        calls(&vcx, window),
        vec![WindowControl::StartMove],
        "a press near the right edge of the 600 px window starts a move"
    );

    for light in TrafficLight::ALL {
        press(&mut vcx, centre(light));
    }
    let after_lights = calls(&vcx, window);
    assert_eq!(
        after_lights
            .iter()
            .filter(|c| **c == WindowControl::StartMove)
            .count(),
        1,
        "a press on a light started a move after the resize: {after_lights:?}"
    );

    let before = calls(&vcx, window).len();
    press(&mut vcx, point(px(700.0), px(18.0)));
    assert_eq!(
        calls(&vcx, window).len(),
        before,
        "a press past the old 900 px width did something"
    );

    vcx.simulate_resize(size(px(1200.0), px(800.0)));
    vcx.run_until_parked();
    let before = calls(&vcx, window).len();
    press(&mut vcx, point(px(1190.0), px(18.0)));
    assert_eq!(
        calls(&vcx, window)[before..],
        [WindowControl::StartMove],
        "a press near the right edge of the 1200 px window starts a move"
    );
}

/// ⌘M, ⌃⌘F and ⌘W, typed through gpui's keyboard input (keymap and key
/// dispatch, no System Events), reach the window manager for the window
/// they were typed in, and only that one. (⌘W is Close Tab; on a window's
/// only tab it closes the window.)
#[gpui::test]
async fn window_shortcuts_reach_the_window_controls(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;

    vcx_b.simulate_keystrokes("cmd-m");
    vcx_b.simulate_keystrokes("ctrl-cmd-f");
    vcx_b.simulate_keystrokes("cmd-w");
    assert_eq!(
        calls(&vcx_b, b.into()),
        vec![
            WindowControl::Minimize,
            WindowControl::ToggleFullscreen,
            WindowControl::Close
        ]
    );
    assert_eq!(calls(&vcx_a, a.into()), vec![], "a recorded b's shortcuts");

    vcx_a.simulate_keystrokes("cmd-w");
    assert_eq!(calls(&vcx_a, a.into()), vec![WindowControl::Close]);
}

/// One menu item as the menu bar shows it: its title and the shortcut gpui
/// puts on the `NSMenuItem` (the first key binding of its action).
#[derive(Debug, PartialEq)]
struct ShownItem {
    title: String,
    shortcut: Option<String>,
}

fn shown_menus(cx: &mut TestAppContext) -> Vec<(String, Vec<ShownItem>)> {
    cx.update(|cx| {
        let menus = cx
            .get_menus()
            .expect("the test platform keeps the menus it was given");
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        menus
            .into_iter()
            .map(|menu| {
                let items = menu
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        OwnedMenuItem::Action { name, action, .. } => Some(ShownItem {
                            title: name.clone(),
                            shortcut: keymap.bindings_for_action(action.as_ref()).next().map(
                                |binding| {
                                    binding
                                        .keystrokes()
                                        .iter()
                                        .map(|k| k.unparse(OperatingSystem::Mac))
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                },
                            ),
                        }),
                        _ => None,
                    })
                    .collect();
                (menu.name.to_string(), items)
            })
            .collect()
    })
}

fn item(title: &str, shortcut: Option<&str>) -> ShownItem {
    ShownItem {
        title: title.into(),
        shortcut: shortcut.map(Into::into),
    }
}

/// The menu bar has an app menu with Quit (⌘Q), a File menu with New Tab
/// (⌘T), Close Pane (⌘W) and Close Tab (⌘⇧W), a View menu with Split Right (⌘D) and Split
/// Down (⌘⇧D), and a menu named exactly "Window" (gpui makes
/// that one AppKit's Windows menu) with Minimize (⌘M), Zoom, Enter Full
/// Screen (⌃⌘F), Show Next Tab (⌘]), Show Previous Tab (⌘[) and Close
/// (the whole window, no key: ⌘W is Close Pane, which closes the tab with
/// its last pane and the window with its last tab). The shortcuts are what gpui writes onto the
/// `NSMenuItem`s, so each one stays a real menu accelerator instead of
/// falling through to a macOS default.
#[gpui::test]
fn menu_bar_has_app_and_window_menus(cx: &mut TestAppContext) {
    install(cx);
    assert_eq!(
        shown_menus(cx),
        vec![
            (
                "Kimbo Next".to_string(),
                vec![item("Quit Kimbo Next", Some("cmd-q"))]
            ),
            (
                "File".to_string(),
                vec![
                    item("New Tab", Some("cmd-t")),
                    item("Close Pane", Some("cmd-w")),
                    item("Close Tab", Some("cmd-shift-w")),
                ]
            ),
            (
                "View".to_string(),
                vec![
                    item("Split Right", Some("cmd-d")),
                    item("Split Down", Some("cmd-shift-d")),
                ]
            ),
            (
                "Window".to_string(),
                vec![
                    item("Minimize", Some("cmd-m")),
                    item("Zoom", None),
                    item("Enter Full Screen", Some("ctrl-cmd-f")),
                    item("Show Next Tab", Some("cmd-]")),
                    item("Show Previous Tab", Some("cmd-[")),
                    item("Close", None),
                ]
            ),
        ]
    );
}

/// The window reports "Kimbo Next" to the OS (Mission Control, Window menu).
#[gpui::test]
fn window_title_is_kimbo_next(cx: &mut TestAppContext) {
    install(cx);
    let options = cx.update(|cx| main_window_options(cx));
    assert_eq!(
        options.titlebar.unwrap().title.as_deref(),
        Some("Kimbo Next")
    );
}

/// Choosing each Window menu item does what its title says. gpui's menu
/// handler calls `App::dispatch_action` with the item's action, so the test
/// does the same; the test platform has no clickable menu bar. Each item is
/// also enabled (gpui validates menu items with `is_action_available`).
#[gpui::test]
async fn window_menu_items_reach_the_window_controls(cx: &mut TestAppContext) {
    install(cx);
    let (handle, vcx) = open(cx).await;
    let menus = cx.update(|cx| cx.get_menus()).expect("menus");
    let window_menu = menus
        .iter()
        .find(|m| m.name.as_ref() == "Window")
        .expect("a Window menu");
    for entry in &window_menu.items {
        if let OwnedMenuItem::Action { name, action, .. } = entry {
            // App-level calls, as the menu makes them: inside `vcx.update`
            // the window is already borrowed and `App` would skip it.
            let enabled = cx.update(|cx| cx.is_action_available(action.as_ref()));
            assert!(enabled, "Window > {name} is disabled with a window open");
            cx.update(|cx| cx.dispatch_action(action.as_ref()));
            vcx.run_until_parked();
        }
    }
    assert_eq!(
        calls(&vcx, handle.into()),
        vec![
            WindowControl::Minimize,
            WindowControl::Zoom,
            WindowControl::ToggleFullscreen,
            WindowControl::Close
        ]
    );
}

/// Minimizing hides the window without a mouse-leave event: the pointer is
/// still on the yellow light when the window resigns key. The title bar
/// must drop its hover state when it loses focus, so the light does not
/// come back brightened, and the hover fade has already run out by the
/// time the window is shown again.
///
/// The deactivation goes through `TitleBar::set_focused(false)`, the call
/// the window's activation observer makes, with no frame in between. A full
/// `deactivate_window` cannot show the bug on the test platform: its
/// `mouse_position()` is always (0, 0), so gpui re-hit-tests the pointer
/// off the lights on every activation change and clears hover by itself.
/// On macOS that position is the real pointer, still on the light.
#[gpui::test]
async fn losing_focus_clears_hover(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    hover(&mut vcx, centre(TrafficLight::Minimize));
    cx.executor().advance_clock(GLYPH_FADE);
    assert_eq!(
        bar(&mut vcx, handle, |b| b.hovered_light()),
        Some(TrafficLight::Minimize)
    );
    assert!(near(glyph_opacity(&mut vcx, handle), 1.0));

    let (hovered, glyphs, fill) = handle
        .update(&mut vcx, |root, _, cx| {
            root.title_bar().update(cx, |bar, cx| {
                bar.set_focused(false, cx);
                (
                    bar.hovered_light(),
                    bar.glyphs_visible(),
                    bar.light_fill(TrafficLight::Minimize),
                )
            })
        })
        .unwrap();
    assert_eq!(hovered, None, "hover survived losing focus");
    assert!(!glyphs);
    assert_eq!(
        fill,
        light_in("kimbo-dark", TrafficLight::Minimize, false, false),
        "the unfocused minimize light is still brightened"
    );

    // Shown again later: settled, nothing brightened, no glyphs.
    cx.executor().advance_clock(GLYPH_FADE);
    handle
        .update(&mut vcx, |root, _, cx| {
            root.title_bar()
                .update(cx, |bar, cx| bar.set_focused(true, cx))
        })
        .unwrap();
    vcx.run_until_parked();
    let drawn = handle
        .update(&mut vcx, |root, _, cx| {
            root.title_bar()
                .read(cx)
                .light_fill_now(TrafficLight::Minimize, cx)
        })
        .unwrap();
    // Focus came back with no pointer event: the group is not hovered,
    // so the light is the grey at rest, not brightened.
    assert_eq!(
        drawn,
        light_in("kimbo-dark", TrafficLight::Minimize, true, false),
        "the minimize light came back brightened or coloured"
    );
    assert!(
        near(glyph_opacity(&mut vcx, handle), 0.0),
        "glyphs came back"
    );
}

/// The same through the platform: deactivate and reactivate the window with
/// no pointer event. Afterwards nothing is brightened and no glyph shows.
#[gpui::test]
async fn hover_does_not_survive_deactivation(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    hover(&mut vcx, centre(TrafficLight::Close));
    cx.executor().advance_clock(GLYPH_FADE);
    assert_eq!(
        bar(&mut vcx, handle, |b| b.hovered_light()),
        Some(TrafficLight::Close)
    );

    vcx.deactivate_window();
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    cx.executor().advance_clock(GLYPH_FADE);

    assert!(bar(&mut vcx, handle, |b| b.is_focused()));
    assert_eq!(bar(&mut vcx, handle, |b| b.hovered_light()), None);
    assert!(!bar(&mut vcx, handle, |b| b.glyphs_visible()));
    let drawn = handle
        .update(&mut vcx, |root, _, cx| {
            root.title_bar()
                .read(cx)
                .light_fill_now(TrafficLight::Close, cx)
        })
        .unwrap();
    assert_eq!(
        drawn,
        light_in("kimbo-dark", TrafficLight::Close, true, false),
        "the close light came back brightened or coloured"
    );
    assert!(
        near(glyph_opacity(&mut vcx, handle), 0.0),
        "glyphs came back"
    );
}
