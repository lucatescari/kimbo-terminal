//! The command palette (⌘K) on the gpui test platform: opening and
//! closing, today's ranking, running a command through the same action as
//! its key, commands without a handler, the mouse, and the palette's
//! focus never stealing keys from the terminal once it is closed.
//!
//! Panes run a real `/bin/sh` with a temporary `HOME` and a script that
//! prints every line the test types as a `printf` format, with echo off,
//! so "k enter" shows `k` only when the keys reached the terminal. Keys go
//! in through `simulate_keystrokes` and `simulate_input` (the keymap and
//! gpui's dispatch, no System Events). The assertions read what the user
//! sees: the rows the palette lists, the rows a terminal drew, the tab and
//! pane counts and where panes are laid out.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, Bounds, Entity, Focusable, Keystroke, Modifiers, Pixels, TestAppContext,
    VisualTestContext, WindowHandle,
};
use kimbo_next::data::DataPaths;
use kimbo_next::keys::{keymap, Chord};
use kimbo_next::palette::model::{commands, PaletteMode};
use kimbo_next::palette::projects::ProjectSource;
use kimbo_next::palette::CommandPalette;
use kimbo_next::panes::PaneId;
use kimbo_next::themes::library::ThemeLibrary;
use kimbo_next::{open_main_window, KimboWindow, QuitRequests, TerminalLaunch, TerminalView};

/// No echo, the first format (`$0`), then each line typed as a format.
const PRINTF_SCRIPT: &str =
    "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn install(cx: &mut TestAppContext) {
    install_command(
        cx,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            PRINTF_SCRIPT.into(),
            "ready\\n".into(),
        ],
    );
}

/// [`install`] with panes running `command`; returns the temporary `HOME`.
fn install_command(cx: &mut TestAppContext, command: Vec<String>) -> std::path::PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-palette-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    // The shell's `pwd` prints the real path (/private/var/..., not the
    // /var symlink), so the tests compare against the canonical one.
    let home = home.canonicalize().expect("temp HOME resolves");
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(TempHome(home.clone()));
        cx.set_global(QuitRequests::default());
        let mut launch = TerminalLaunch::isolated_sh(home.clone());
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        launch.pane.command = Some(command);
        cx.set_global(launch);
    });
    home
}

/// The hex dump program of tests/term_input.rs: after printing `setup` (a
/// mouse mode) and `ready`, it shows every byte it reads from the tty as
/// two hex digits, from row 1 on.
fn hex_command(setup: &str) -> Vec<String> {
    let script = format!(
        "stty raw -echo; printf '{setup}'; printf 'ready\\r\\n'; \
         while :; do b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
         printf '%s' \"$b\"; done"
    );
    vec!["/bin/sh".into(), "-c".into(), script]
}

/// Every byte the hex dump program received, as hex.
fn received(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> String {
    shown(vcx, view)[1..].concat().trim().to_string()
}

/// Waits long enough for any stray byte to show, then checks that the
/// hex dump program received nothing.
fn expect_no_bytes(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, what: &str) {
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        draw(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        received(vcx, view),
        "",
        "{what}: the terminal received bytes"
    );
}

/// A point on the scrim: inside the window, left of the dialog.
fn scrim_point(vcx: &mut VisualTestContext) -> gpui::Point<Pixels> {
    let dialog = bounds(vcx, "command-palette".into());
    let at = point(dialog.left() / 2.0, dialog.center().y);
    let window = vcx.update(|window, _| window.viewport_size());
    assert!(
        dialog.left() > px(20.0),
        "room left of the dialog: {dialog:?}"
    );
    assert!(at.x > px(0.0) && at.y > px(0.0) && at.y < window.height);
    assert!(!dialog.contains(&at));
    at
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

fn palette(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Option<Entity<CommandPalette>> {
    handle
        .update(vcx, |root, _, _| root.palette().cloned())
        .expect("window open")
}

fn open_palette(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<CommandPalette> {
    palette(vcx, handle).expect("the palette is open")
}

fn labels(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>) -> Vec<String> {
    p.read_with(vcx, |p, _| {
        p.labels().iter().map(|l| l.to_string()).collect()
    })
}

fn selected(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>) -> usize {
    p.read_with(vcx, |p, _| p.selected())
}

fn count(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>) -> String {
    p.read_with(vcx, |p, _| p.count_text())
}

fn query(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>) -> String {
    p.read_with(vcx, |p, cx| p.query(cx))
}

fn row_of(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>, label: &str) -> usize {
    labels(vcx, p)
        .iter()
        .position(|l| l == label)
        .unwrap_or_else(|| panic!("no row {label}"))
}

fn all_labels() -> Vec<String> {
    commands().iter().map(|c| c.label.to_string()).collect()
}

fn tab_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().len())
        .expect("window open")
}

fn front_tab(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().active())
        .expect("window open")
}

fn pane_ids(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<PaneId> {
    handle
        .update(vcx, |root, _, _| {
            let tabs = root.tabs();
            tabs.panes(tabs.active()).ids()
        })
        .expect("window open")
}

fn active_pane(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> PaneId {
    handle
        .update(vcx, |root, _, _| {
            let tabs = root.tabs();
            tabs.panes(tabs.active()).active()
        })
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

fn bounds(vcx: &mut VisualTestContext, name: String) -> Bounds<Pixels> {
    draw(vcx);
    let what = name.clone();
    vcx.debug_bounds(selector(name))
        .unwrap_or_else(|| panic!("{what} was not drawn"))
}

fn pane_bounds(vcx: &mut VisualTestContext, id: PaneId) -> Bounds<Pixels> {
    bounds(vcx, format!("pane-{}", id.0))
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

/// Types `text` and Enter, and waits until the front terminal shows it:
/// the keys reached the terminal, not the palette.
fn typed_reaches_terminal(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    text: &str,
) {
    let view = front_view(vcx, handle);
    vcx.simulate_input(text);
    vcx.simulate_keystrokes("enter");
    wait_shown(vcx, &view, text, |rows| has(rows, text));
}

/// Opens the palette with ⌘K, types `label` and runs the first row with
/// Enter; the palette closes and the front pane has the keys again.
fn run_command(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, label: &str) {
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(vcx, handle);
    vcx.simulate_input(&label.to_lowercase());
    assert_eq!(
        labels(vcx, &p).first().map(String::as_str),
        Some(label),
        "the query finds {label} first"
    );
    vcx.simulate_keystrokes("enter");
    settle(vcx);
    assert!(palette(vcx, handle).is_none(), "{label} closed the palette");
    let front = front_view(vcx, handle);
    assert!(
        focused(vcx, &front),
        "after {label} the front pane has the keys (a solid cursor)"
    );
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[gpui::test]
async fn cmd_k_opens_with_all_commands_grouped(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    assert!(palette(&mut vcx, handle).is_none(), "closed at start");
    vcx.simulate_keystrokes("cmd-k");
    draw(&mut vcx);
    let p = open_palette(&mut vcx, handle);
    assert_eq!(p.read_with(&vcx, |p, _| p.mode()), PaletteMode::Commands);
    assert_eq!(labels(&mut vcx, &p), all_labels());
    assert_eq!(labels(&mut vcx, &p).len(), 16);
    assert_eq!(selected(&mut vcx, &p), 0);
    assert_eq!(count(&mut vcx, &p), "16 results");
    assert_eq!(p.read_with(&vcx, |p, _| p.empty_text()), None);
    for g in 0..3 {
        assert!(
            vcx.debug_bounds(selector(format!("palette-group-{g}")))
                .is_some(),
            "group label {g} is drawn"
        );
    }
    for row in [0, 15] {
        bounds(&mut vcx, format!("palette-row-{row}"));
    }
    let field_focused = vcx.update(|window, cx| p.focus_handle(cx).is_focused(window));
    assert!(field_focused, "the query field holds the focus");
    assert!(!focused(&mut vcx, &view), "the terminal does not");
}

#[gpui::test]
async fn cmd_k_again_closes_and_typing_reaches_the_terminal(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| has(r, "ready"));
    vcx.simulate_keystrokes("cmd-k cmd-k");
    draw(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none(), "⌘K again closes");
    assert!(focused(&mut vcx, &view), "the terminal has the keys again");
    typed_reaches_terminal(&mut vcx, handle, "k");
}

#[gpui::test]
async fn typing_filters_with_todays_ranking(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    vcx.simulate_input("tab");
    draw(&mut vcx);
    assert_eq!(
        labels(&mut vcx, &p),
        [
            "New tab",
            "Close tab",
            "Next tab",
            "Previous tab",
            "Clear terminal buffer"
        ]
    );
    assert_eq!(count(&mut vcx, &p), "5 results");
    for g in 0..3 {
        assert!(
            vcx.debug_bounds(selector(format!("palette-group-{g}")))
                .is_none(),
            "no group labels while filtering"
        );
    }
    vcx.simulate_input("zzzz");
    draw(&mut vcx);
    assert!(labels(&mut vcx, &p).is_empty());
    assert_eq!(
        p.read_with(&vcx, |p, _| p.empty_text()),
        Some("No matching commands.")
    );
    assert_eq!(count(&mut vcx, &p), "0 results");
}

#[gpui::test]
async fn arrows_clamp_and_enter_runs_the_selected_command(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    vcx.simulate_keystrokes("down down");
    assert_eq!(selected(&mut vcx, &p), 2);
    vcx.simulate_keystrokes("up up up up up");
    assert_eq!(selected(&mut vcx, &p), 0, "no wrap at the top");
    for _ in 0..20 {
        vcx.simulate_keystrokes("down");
    }
    assert_eq!(selected(&mut vcx, &p), 15, "no wrap at the bottom");

    let first = active_pane(&mut vcx, handle);
    vcx.simulate_input("split pane down");
    assert_eq!(
        selected(&mut vcx, &p),
        0,
        "a new query selects the first row"
    );
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none());
    let ids = pane_ids(&mut vcx, handle);
    assert_eq!(ids.len(), 2);
    let (a, b) = (pane_bounds(&mut vcx, first), pane_bounds(&mut vcx, ids[1]));
    assert!(b.top() > a.bottom(), "the new pane {b:?} is below {a:?}");
    let new = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &new, "ready", |r| has(r, "ready"));
    assert!(focused(&mut vcx, &new), "the new pane has the keys");
    typed_reaches_terminal(&mut vcx, handle, "x");
}

#[gpui::test]
async fn each_available_command_does_what_its_key_does(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;

    run_command(&mut vcx, handle, "New tab");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert_eq!(front_tab(&mut vcx, handle), 1);

    run_command(&mut vcx, handle, "Previous tab");
    assert_eq!(front_tab(&mut vcx, handle), 0);
    run_command(&mut vcx, handle, "Next tab");
    assert_eq!(front_tab(&mut vcx, handle), 1);

    let first = active_pane(&mut vcx, handle);
    run_command(&mut vcx, handle, "Split pane right");
    let ids = pane_ids(&mut vcx, handle);
    assert_eq!(ids.len(), 2);
    let (a, b) = (pane_bounds(&mut vcx, first), pane_bounds(&mut vcx, ids[1]));
    assert!(a.right() <= b.left(), "{a:?} is left of {b:?}");

    let before = active_pane(&mut vcx, handle);
    run_command(&mut vcx, handle, "Split pane down");
    let ids = pane_ids(&mut vcx, handle);
    assert_eq!(ids.len(), 3);
    let new = active_pane(&mut vcx, handle);
    let (a, b) = (pane_bounds(&mut vcx, before), pane_bounds(&mut vcx, new));
    assert!(b.top() > a.bottom(), "{b:?} is below {a:?}");

    run_command(&mut vcx, handle, "Close pane");
    assert_eq!(
        pane_ids(&mut vcx, handle).len(),
        2,
        "exactly one pane fewer"
    );

    run_command(&mut vcx, handle, "Close tab");
    assert_eq!(tab_count(&mut vcx, handle), 1);

    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| has(r, "ready"));
    vcx.simulate_input("one\\ntwo\\nthree\\n");
    vcx.simulate_keystrokes("enter");
    wait_shown(&mut vcx, &view, "three", |r| has(r, "three"));
    run_command(&mut vcx, handle, "Clear terminal buffer");
    let rows = shown(&mut vcx, &view);
    assert!(
        rows.iter().all(|r| r.trim().is_empty()),
        "the buffer is cleared: {rows:#?}"
    );

    run_command(&mut vcx, handle, &format!("Quit {}", kimbo_next::APP_NAME));
    assert_eq!(vcx.update(|_, cx| cx.global::<QuitRequests>().0), 1);
}

#[gpui::test]
async fn commands_without_a_handler_are_dimmed_and_stay_open(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    draw(&mut vcx);
    let p = open_palette(&mut vcx, handle);
    // Every command has a handler since plans 3 and 4; Copy's applies only
    // while text is selected, so with nothing selected it is the one
    // dimmed row.
    let copy = row_of(&mut vcx, &p, "Copy selection");
    let available = vcx.update(|window, cx| p.read(cx).is_available(copy, window, cx));
    assert!(
        !available,
        "Copy selection has no handler without a selection"
    );
    for label in [
        "New tab",
        "Close pane",
        "Open project…",
        "Clear terminal buffer",
        // Plan 3: these open Settings.
        "Open settings",
        "Change theme…",
        "Change font…",
        "Edit keybinds…",
        // The find bar (plan 4, Task 8).
        "Find in terminal",
    ] {
        let row = row_of(&mut vcx, &p, label);
        let available = vcx.update(|window, cx| p.read(cx).is_available(row, window, cx));
        assert!(available, "{label} is available");
    }
    for _ in 0..copy {
        vcx.simulate_keystrokes("down");
    }
    assert_eq!(selected(&mut vcx, &p), copy);
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_some(), "stays open");
    assert_eq!(tab_count(&mut vcx, handle), 1, "nothing ran");

    let count = Rc::new(Cell::new(0usize));
    let seen = count.clone();
    vcx.update(|_, cx| {
        cx.on_action(move |_: &kimbo_next::Copy, _| seen.set(seen.get() + 1));
    });
    draw(&mut vcx);
    let available = vcx.update(|window, cx| p.read(cx).is_available(copy, window, cx));
    assert!(available, "a handler makes it available");
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert_eq!(count.get(), 1, "one Copy");
    assert!(palette(&mut vcx, handle).is_none());
}

/// "Copy selection" follows the selection of the pane the palette was
/// opened from: dimmed without one, available with one (plan 4's Copy).
#[gpui::test]
async fn copy_selection_follows_the_selection(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    draw(&mut vcx);
    let p = open_palette(&mut vcx, handle);
    let row = row_of(&mut vcx, &p, "Copy selection");
    let available = vcx.update(|window, cx| p.read(cx).is_available(row, window, cx));
    assert!(!available, "Copy selection without a selection");
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none());

    vcx.simulate_keystrokes("cmd-a");
    draw(&mut vcx);
    vcx.simulate_keystrokes("cmd-k");
    draw(&mut vcx);
    let p = open_palette(&mut vcx, handle);
    let row = row_of(&mut vcx, &p, "Copy selection");
    let available = vcx.update(|window, cx| p.read(cx).is_available(row, window, cx));
    assert!(available, "Copy selection with a selection");
}

#[gpui::test]
async fn open_project_switches_mode_without_closing(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    vcx.simulate_input("open project");
    assert_eq!(
        labels(&mut vcx, &p).first().map(String::as_str),
        Some("Open project…")
    );
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    let p = palette(&mut vcx, handle).expect("still open");
    assert_eq!(p.read_with(&vcx, |p, _| p.mode()), PaletteMode::Projects);
    assert_eq!(query(&mut vcx, &p), "");
}

#[gpui::test]
async fn escape_closes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| has(r, "ready"));
    vcx.simulate_keystrokes("cmd-k escape");
    draw(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none());
    assert!(focused(&mut vcx, &view), "the pane has the keys again");
    typed_reaches_terminal(&mut vcx, handle, "e");
}

#[gpui::test]
async fn clicks_outside_close_clicks_inside_do_not(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    vcx.simulate_keystrokes("cmd-k");
    draw(&mut vcx);
    vcx.simulate_click(point(px(100.0), px(700.0)), Modifiers::none());
    settle(&mut vcx);
    assert!(
        palette(&mut vcx, handle).is_none(),
        "a click outside closes"
    );
    assert!(focused(&mut vcx, &view));

    vcx.simulate_keystrokes("cmd-k");
    let dialog = bounds(&mut vcx, "command-palette".into());
    vcx.simulate_click(
        point(dialog.left() + px(30.0), dialog.bottom() - px(20.0)),
        Modifiers::none(),
    );
    settle(&mut vcx);
    let p = palette(&mut vcx, handle).expect("a click inside keeps it open");
    let field_focused = vcx.update(|window, cx| p.focus_handle(cx).is_focused(window));
    assert!(field_focused, "the field keeps the keys");
}

#[gpui::test]
async fn hover_selects_only_after_a_real_mouse_move(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    let row3 = bounds(&mut vcx, "palette-row-3".into());
    vcx.simulate_mouse_move(row3.center(), None, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(selected(&mut vcx, &p), 3);
    vcx.simulate_keystrokes("down");
    assert_eq!(selected(&mut vcx, &p), 4);
    draw(&mut vcx);
    draw(&mut vcx);
    assert_eq!(selected(&mut vcx, &p), 4, "a still pointer selects nothing");
    // A move event at the same position (the pointer did not move) keeps
    // the selection the keys made.
    vcx.simulate_mouse_move(row3.center(), None, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(
        selected(&mut vcx, &p),
        4,
        "a move event without motion selects nothing"
    );

    let row1 = bounds(&mut vcx, "palette-row-1".into());
    assert_eq!(labels(&mut vcx, &p)[1], "Split pane right");
    vcx.simulate_click(row1.center(), Modifiers::none());
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none(), "a click runs the row");
    assert_eq!(pane_ids(&mut vcx, handle).len(), 2);
}

/// Review Focus 1: a command key pressed with the palette open runs once,
/// on the window behind, and the palette closes because the focus left it.
#[gpui::test]
async fn command_key_with_palette_open_runs_once_and_closes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;

    vcx.simulate_keystrokes("cmd-k");
    open_palette(&mut vcx, handle);
    vcx.simulate_keystrokes("cmd-t");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 2, "⌘T opened one tab");
    assert!(palette(&mut vcx, handle).is_none());
    let new = front_view(&mut vcx, handle);
    assert!(
        focused(&mut vcx, &new),
        "the new tab's terminal has the keys"
    );

    vcx.simulate_keystrokes("cmd-k");
    open_palette(&mut vcx, handle);
    vcx.simulate_keystrokes("cmd-d");
    settle(&mut vcx);
    assert_eq!(pane_ids(&mut vcx, handle).len(), 2, "⌘D split once");
    assert!(palette(&mut vcx, handle).is_none());

    vcx.simulate_keystrokes("cmd-k");
    open_palette(&mut vcx, handle);
    let before = front_tab(&mut vcx, handle);
    vcx.simulate_keystrokes("cmd-]");
    settle(&mut vcx);
    assert_eq!(
        front_tab(&mut vcx, handle),
        (before + 1) % 2,
        "⌘] moved once"
    );
    assert!(palette(&mut vcx, handle).is_none());

    vcx.simulate_keystrokes("cmd-]");
    settle(&mut vcx);
    assert_eq!(pane_ids(&mut vcx, handle).len(), 2, "back on the split tab");
    vcx.simulate_keystrokes("cmd-k");
    open_palette(&mut vcx, handle);
    vcx.simulate_keystrokes("cmd-w");
    settle(&mut vcx);
    assert_eq!(pane_ids(&mut vcx, handle).len(), 1, "⌘W closed one pane");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert!(palette(&mut vcx, handle).is_none());
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| has(r, "ready"));
    typed_reaches_terminal(&mut vcx, handle, "z");
}

#[gpui::test]
async fn cmd_arrows_in_the_query_move_the_caret_not_the_pane(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-d");
    settle(&mut vcx);
    let ids = pane_ids(&mut vcx, handle);
    assert_eq!(ids.len(), 2);
    let b = ids[1];
    assert_eq!(active_pane(&mut vcx, handle), b);
    let b_view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &b_view, "ready", |r| has(r, "ready"));

    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    vcx.simulate_input("ab");
    vcx.simulate_keystrokes("cmd-left");
    let caret = p.read_with(&vcx, |p, cx| p.field().read(cx).caret());
    assert_eq!(caret, 0, "⌘← moved the caret to the start");
    assert_eq!(
        active_pane(&mut vcx, handle),
        b,
        "the pane focus stayed on B"
    );
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(focused(&mut vcx, &b_view), "B has the keys again");
    typed_reaches_terminal(&mut vcx, handle, "q");
}

/// Two windows: each has its own palette.
#[gpui::test]
async fn the_palette_belongs_to_one_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    vcx_a.simulate_keystrokes("cmd-k");
    let pa = open_palette(&mut vcx_a, a);
    assert!(palette(&mut vcx_b, b).is_none(), "B has no palette");

    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();
    let view_b = front_view(&mut vcx_b, b);
    wait_shown(&mut vcx_b, &view_b, "ready", |r| has(r, "ready"));
    typed_reaches_terminal(&mut vcx_b, b, "bee");
    assert_eq!(query(&mut vcx_a, &pa), "", "A's query is unchanged");
    assert!(
        palette(&mut vcx_a, a).is_some(),
        "A's palette is still open"
    );

    // Back in A, the field has the keys again.
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    vcx_a.simulate_input("new");
    assert_eq!(query(&mut vcx_a, &pa), "new", "A's field has the keys");
    assert_eq!(
        labels(&mut vcx_a, &pa).first().map(String::as_str),
        Some("New tab")
    );
}

/// Hints read the shared keymap live: a rebind shows in a window it was
/// not made from.
#[gpui::test]
async fn hints_follow_the_live_bindings(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    for (handle, vcx) in [(a, &mut vcx_a), (b, &mut vcx_b)] {
        handle
            .update(vcx, |root, window, cx| {
                root.open_palette(PaletteMode::Commands, window, cx)
            })
            .unwrap();
        draw(vcx);
    }
    let pa = open_palette(&mut vcx_a, a);
    let pb = open_palette(&mut vcx_b, b);
    let hint = |vcx: &mut VisualTestContext, p: &Entity<CommandPalette>, label: &str| {
        let row = row_of(vcx, p, label);
        p.read_with(vcx, |p, cx| p.hint_parts(row, cx))
    };
    assert_eq!(hint(&mut vcx_a, &pa, "Split pane right"), ["⌘", "D"]);
    assert_eq!(hint(&mut vcx_b, &pb, "Split pane right"), ["⌘", "D"]);

    vcx_a.update(|_, cx| {
        keymap::rebind(cx, "split_vertical", &Chord::parse("cmd-alt-d").unwrap()).unwrap()
    });
    draw(&mut vcx_b);
    assert_eq!(hint(&mut vcx_b, &pb, "Split pane right"), ["⌘", "⌥", "D"]);
    let row = row_of(&mut vcx_b, &pb, "Split pane right");
    for k in 0..3 {
        assert!(
            vcx_b
                .debug_bounds(selector(format!("palette-row-{row}-key-{k}")))
                .is_some(),
            "B draws key cap {k} of ⌘⌥D"
        );
    }
    assert_eq!(hint(&mut vcx_b, &pb, "Open project…"), ["⌘", "O"]);
    assert_eq!(hint(&mut vcx_b, &pb, "Change font…"), ["Settings"]);
    assert_eq!(hint(&mut vcx_b, &pb, "Change theme…"), ["Themes"]);
}

#[gpui::test]
async fn run_pill_opens_the_palette(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let pill = bounds(&mut vcx, "run-command".into());
    vcx.simulate_click(pill.center(), Modifiers::none());
    settle(&mut vcx);
    assert!(
        palette(&mut vcx, handle).is_some(),
        "the pill opens the palette"
    );
}

/// T7 review: with any-motion tracking on (1003, SGR 1006), the pointer
/// moving over the open palette (the scrim and a row) sends the program
/// nothing. Once the palette is closed, motion is reported again, so the
/// mode was on.
#[gpui::test]
async fn pointer_motion_over_the_palette_never_reaches_the_terminal(cx: &mut TestAppContext) {
    install_command(cx, hex_command("\\033[?1003h\\033[?1006h"));
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| {
        r.first().map(String::as_str) == Some("ready")
    });
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    let scrim = scrim_point(&mut vcx);
    vcx.simulate_mouse_move(scrim, None, Modifiers::none());
    vcx.simulate_mouse_move(scrim + point(px(30.0), px(25.0)), None, Modifiers::none());
    let row2 = bounds(&mut vcx, "palette-row-2".into());
    vcx.simulate_mouse_move(row2.center(), None, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(selected(&mut vcx, &p), 2, "row hover still selects");
    expect_no_bytes(&mut vcx, &view, "moves over the palette");

    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none());
    vcx.simulate_mouse_move(scrim, None, Modifiers::none());
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !received(&mut vcx, &view).starts_with("1b5b3c3335") {
        assert!(
            Instant::now() < deadline,
            "no motion report after closing: {}",
            received(&mut vcx, &view)
        );
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// T7 review: a press on the scrim inside the window (outside the dialog)
/// closes the palette, and the terminal under it gets nothing: with
/// button tracking on (1000, SGR 1006) neither the press nor the release
/// is reported.
#[gpui::test]
async fn a_press_on_the_scrim_closes_and_reaches_nothing(cx: &mut TestAppContext) {
    install_command(cx, hex_command("\\033[?1000h\\033[?1006h"));
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    wait_shown(&mut vcx, &view, "ready", |r| {
        r.first().map(String::as_str) == Some("ready")
    });
    vcx.simulate_keystrokes("cmd-k");
    let scrim = scrim_point(&mut vcx);
    let id = active_pane(&mut vcx, handle);
    let pane = pane_bounds(&mut vcx, id);
    assert!(pane.contains(&scrim), "the press is over the terminal");
    vcx.simulate_click(scrim, Modifiers::none());
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none(), "the press closed it");
    assert!(focused(&mut vcx, &view), "the pane has the keys again");
    expect_no_bytes(&mut vcx, &view, "a press on the scrim");
}

// ---------------------------------------------------------------------------
// Projects and Tabs modes
// ---------------------------------------------------------------------------

/// Runs every line typed as a shell command (echo off), so `pwd` shows the
/// pane's folder and `printf` sets a title.
const EVAL_SCRIPT: &str = "stty -echo; printf \"$0\"; while IFS= read -r l; do eval \"$l\"; done";

/// Today's config (legacy folder) with `scan_dirs` and auto detect off.
fn write_legacy_config(home: &std::path::Path, scan_dirs: &str) {
    let legacy = home.join("Library/Application Support/kimbo");
    std::fs::create_dir_all(&legacy).expect("legacy folder");
    std::fs::write(
        legacy.join("config.toml"),
        format!("[workspace]\nscan_dirs = [{scan_dirs}]\nauto_detect = false\n"),
    )
    .expect("legacy config");
}

/// Panes run [`EVAL_SCRIPT`]; the projects come from a temporary home
/// with today's config `scan_dirs = ["~/code-a"]` and the projects
/// `~/code-a/alpha` and `~/code-a/beta`. Returns that home.
fn install_projects(cx: &mut TestAppContext) -> std::path::PathBuf {
    let home = install_command(
        cx,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            EVAL_SCRIPT.into(),
            "ready\\n".into(),
        ],
    );
    std::fs::create_dir_all(home.join("code-a/alpha/.git")).expect("alpha");
    std::fs::create_dir_all(home.join("code-a/beta")).expect("beta");
    std::fs::write(home.join("code-a/beta/Cargo.toml"), "[package]\n").expect("beta marker");
    write_legacy_config(&home, "\"~/code-a\"");
    cx.update(|cx| {
        cx.set_global(ProjectSource {
            home: home.clone(),
            paths: DataPaths::from_home(&home),
        })
    });
    home
}

/// Dispatches `keys` (space separated) without running the executors
/// afterwards, so the test sees the state before background work ends.
fn press(vcx: &mut VisualTestContext, keys: &'static str) {
    for key in keys.split(' ') {
        let keystroke = Keystroke::parse(key).unwrap_or_else(|_| panic!("bad keystroke {key}"));
        vcx.update(|window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        });
    }
}

fn mode(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>) -> PaletteMode {
    p.read_with(vcx, |p, _| p.mode())
}

fn loading(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>) -> bool {
    p.read_with(vcx, |p, _| p.is_loading())
}

fn empty_text(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>) -> Option<&'static str> {
    p.read_with(vcx, |p, _| p.empty_text())
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[gpui::test]
async fn cmd_o_scans_and_opens_a_project_in_a_new_tab(cx: &mut TestAppContext) {
    let home = install_projects(cx);
    let (handle, mut vcx) = open(cx).await;
    press(&mut vcx, "cmd-o");
    let p = open_palette(&mut vcx, handle);
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Projects);
    assert!(loading(&mut vcx, &p), "the scan runs in the background");
    assert_eq!(empty_text(&mut vcx, &p), Some("Scanning workspaces…"));
    assert_eq!(count(&mut vcx, &p), "0 projects");

    vcx.run_until_parked();
    assert!(!loading(&mut vcx, &p));
    assert_eq!(sorted(labels(&mut vcx, &p)), ["alpha", "beta"]);
    assert_eq!(count(&mut vcx, &p), "2 projects");
    let beta = row_of(&mut vcx, &p, "beta");
    assert_eq!(
        p.read_with(&vcx, |p, _| p.detail(beta)).as_deref(),
        Some("~/code-a/beta")
    );
    draw(&mut vcx);
    bounds(&mut vcx, format!("palette-row-{beta}-detail"));

    vcx.simulate_input("bet");
    assert_eq!(labels(&mut vcx, &p), ["beta"]);
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none(), "opening closes");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert_eq!(front_tab(&mut vcx, handle), 1, "the new tab is in front");
    let view = front_view(&mut vcx, handle);
    assert!(focused(&mut vcx, &view));
    wait_shown(&mut vcx, &view, "ready", |r| has(r, "ready"));
    vcx.simulate_input("pwd");
    vcx.simulate_keystrokes("enter");
    let want = home.join("code-a/beta").display().to_string();
    wait_shown(&mut vcx, &view, &want, |r| {
        r.iter().any(|l| l.trim() == want)
    });
}

#[gpui::test]
async fn cmd_o_toggles_and_switches_modes(cx: &mut TestAppContext) {
    install_projects(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k cmd-o");
    let p = open_palette(&mut vcx, handle);
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Projects);
    vcx.simulate_keystrokes("cmd-o");
    assert!(palette(&mut vcx, handle).is_none(), "⌘O in Projects closes");
    vcx.simulate_keystrokes("cmd-o");
    let p = open_palette(&mut vcx, handle);
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Projects);
    vcx.simulate_keystrokes("cmd-k");
    assert!(
        palette(&mut vcx, handle).is_none(),
        "⌘K closes from any mode"
    );
    let view = front_view(&mut vcx, handle);
    settle(&mut vcx);
    assert!(focused(&mut vcx, &view));
}

#[gpui::test]
async fn escape_steps_back_then_closes(cx: &mut TestAppContext) {
    install_projects(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-o");
    let p = open_palette(&mut vcx, handle);
    draw(&mut vcx);
    assert!(vcx.debug_bounds("command-palette").is_some());
    vcx.simulate_keystrokes("escape");
    let p2 = palette(&mut vcx, handle).expect("escape in Projects keeps it open");
    assert_eq!(p2.entity_id(), p.entity_id(), "the same palette");
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Commands);
    assert_eq!(labels(&mut vcx, &p), all_labels());
    vcx.simulate_keystrokes("escape");
    assert!(palette(&mut vcx, handle).is_none());
}

#[gpui::test]
async fn chips_and_tab_switch_modes(cx: &mut TestAppContext) {
    install_projects(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    vcx.simulate_input("x");
    let chip = bounds(&mut vcx, "palette-chip-tabs".into());
    vcx.simulate_click(chip.center(), Modifiers::none());
    draw(&mut vcx);
    assert!(
        palette(&mut vcx, handle).is_some(),
        "a chip click keeps it open"
    );
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Tabs);
    assert_eq!(query(&mut vcx, &p), "");
    for (key, want) in [
        ("tab", PaletteMode::Themes),
        ("shift-tab", PaletteMode::Tabs),
        ("shift-tab", PaletteMode::Projects),
    ] {
        vcx.simulate_input("x");
        assert_eq!(query(&mut vcx, &p), "x");
        vcx.simulate_keystrokes(key);
        assert_eq!(mode(&mut vcx, &p), want, "after {key}");
        assert_eq!(query(&mut vcx, &p), "", "{key} empties the query");
    }
}

/// Review Focus 4: a scan that ends after the palette left Projects mode
/// is kept but not shown; one that ends after the palette closed goes
/// nowhere.
#[gpui::test]
async fn late_project_scan_is_dropped(cx: &mut TestAppContext) {
    let home = install_projects(cx);
    let (handle, mut vcx) = open(cx).await;
    press(&mut vcx, "cmd-o escape");
    let p = open_palette(&mut vcx, handle);
    vcx.run_until_parked();
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Commands);
    assert_eq!(
        labels(&mut vcx, &p),
        all_labels(),
        "Commands keeps its rows"
    );
    assert_eq!(count(&mut vcx, &p), "16 results");

    press(&mut vcx, "cmd-o");
    assert!(!loading(&mut vcx, &p), "no second scan in the same palette");
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Projects);
    assert_eq!(sorted(labels(&mut vcx, &p)), ["alpha", "beta"], "at once");

    vcx.simulate_keystrokes("cmd-k");
    assert!(palette(&mut vcx, handle).is_none());
    press(&mut vcx, "cmd-o escape escape");
    vcx.run_until_parked();
    assert!(
        palette(&mut vcx, handle).is_none(),
        "the result went nowhere"
    );
    settle(&mut vcx);

    // A new palette scans again: no project anywhere.
    write_legacy_config(&home, "\"~/none\"");
    vcx.simulate_keystrokes("cmd-o");
    let p = open_palette(&mut vcx, handle);
    assert!(!loading(&mut vcx, &p));
    assert!(labels(&mut vcx, &p).is_empty());
    assert_eq!(
        empty_text(&mut vcx, &p),
        Some("No projects found. Add scan directories in Settings → Workspaces.")
    );
    assert_eq!(count(&mut vcx, &p), "0 projects");
}

/// Sets tab `ix`'s title with OSC 2 and waits for its label.
fn title_tab(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    ix: usize,
    title: &str,
) {
    let view = handle
        .update(vcx, |root, _, _| root.tabs().view(ix).clone())
        .expect("window open");
    // A hidden tab draws nothing, so its `ready` cannot be awaited; the
    // tty keeps the line until the shell reads it.
    let line = format!("printf '\\033]2;{title}\\007'\n");
    let ok = vcx.update(|_, cx| view.read(cx).pane().write(line.as_bytes()));
    assert!(ok, "the pane took the input");
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        settle(vcx);
        let label = handle
            .update(vcx, |root, _, _| root.tabs().label(ix))
            .expect("window open");
        if label == title {
            return;
        }
        assert!(Instant::now() < deadline, "tab {ix} label: {label}");
    }
}

#[gpui::test]
async fn tabs_mode_lists_and_activates_tabs(cx: &mut TestAppContext) {
    install_projects(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t cmd-t");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 3);
    for (ix, title) in ["one", "two", "three"].iter().enumerate() {
        title_tab(&mut vcx, handle, ix, title);
    }
    assert_eq!(front_tab(&mut vcx, handle), 2);
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    let chip = bounds(&mut vcx, "palette-chip-tabs".into());
    vcx.simulate_click(chip.center(), Modifiers::none());
    draw(&mut vcx);
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Tabs);
    assert_eq!(labels(&mut vcx, &p), ["one", "two", "three"]);
    assert_eq!(count(&mut vcx, &p), "3 tabs");
    assert_eq!(p.read_with(&vcx, |p, cx| p.hint_parts(1, cx)), ["⌘", "2"]);
    bounds(&mut vcx, "palette-row-1-key-1".into());

    vcx.simulate_input("two");
    assert_eq!(labels(&mut vcx, &p), ["two"]);
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none());
    assert_eq!(front_tab(&mut vcx, handle), 1);
    let view = front_view(&mut vcx, handle);
    assert!(focused(&mut vcx, &view), "the chosen tab has the keys");
}

/// A tab closing while Tabs mode is open (its shell ended while the
/// window was in the background) moves the tabs after it. Picking a tab
/// the palette listed still brings that same tab to the front, not the one
/// now at its old index; a closed tab's row only closes the palette.
#[gpui::test]
async fn tabs_mode_survives_a_tab_closing(cx: &mut TestAppContext) {
    install_projects(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-t cmd-t");
    settle(&mut vcx);
    for (ix, title) in ["one", "two", "three"].iter().enumerate() {
        title_tab(&mut vcx, handle, ix, title);
    }
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    let chip = bounds(&mut vcx, "palette-chip-tabs".into());
    vcx.simulate_click(chip.center(), Modifiers::none());
    draw(&mut vcx);
    assert_eq!(labels(&mut vcx, &p), ["one", "two", "three"]);

    // In the background the palette stays open (as today) while tab "one"
    // closes.
    vcx.deactivate_window();
    handle
        .update(&mut vcx, |root, window, cx| root.close_tab(0, window, cx))
        .expect("window open");
    vcx.update(|window, _| window.activate_window());
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 2);
    let p = palette(&mut vcx, handle).expect("the palette is still open");

    let row = bounds(&mut vcx, "palette-row-1".into());
    assert_eq!(labels(&mut vcx, &p)[1], "two");
    vcx.simulate_click(row.center(), Modifiers::none());
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none(), "a click runs the row");
    let front = handle
        .update(&mut vcx, |root, _, _| {
            root.tabs().label(root.tabs().active())
        })
        .expect("window open");
    assert_eq!(front, "two", "the tab picked is in front");
    assert_eq!(tab_count(&mut vcx, handle), 2);

    // The closed tab's row: the palette closes, the tab in front stays.
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    let chip = bounds(&mut vcx, "palette-chip-tabs".into());
    vcx.simulate_click(chip.center(), Modifiers::none());
    draw(&mut vcx);
    assert_eq!(labels(&mut vcx, &p), ["two", "three"]);
    vcx.deactivate_window();
    handle
        .update(&mut vcx, |root, window, cx| root.close_tab(1, window, cx))
        .expect("window open");
    vcx.update(|window, _| window.activate_window());
    settle(&mut vcx);
    let p = palette(&mut vcx, handle).expect("the palette is still open");
    assert_eq!(labels(&mut vcx, &p)[1], "three");
    let row = bounds(&mut vcx, "palette-row-1".into());
    vcx.simulate_click(row.center(), Modifiers::none());
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_none(), "a click closes it");
    assert_eq!(tab_count(&mut vcx, handle), 1);
    assert_eq!(front_tab(&mut vcx, handle), 0);
}

// ---------------------------------------------------------------------------
// Themes mode
// ---------------------------------------------------------------------------

/// [`install`] plus the settings store and the theme library over the
/// temporary `HOME` (the built-in themes only).
fn install_themes(cx: &mut TestAppContext) {
    let home = install_command(
        cx,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            PRINTF_SCRIPT.into(),
            "ready\\n".into(),
        ],
    );
    cx.update(|cx| {
        let data = DataPaths::from_home(&home);
        kimbo_next::settings::store::install(cx, Some(data.clone()));
        ThemeLibrary::init(cx, data);
    });
}

/// The theme the settings name and the theme the look draws.
fn themes_in_use(vcx: &mut VisualTestContext) -> (String, String) {
    vcx.update(|_, cx| {
        (
            kimbo_next::settings::current(cx).config.theme.name.clone(),
            kimbo_next::look::current(cx).theme.slug.clone(),
        )
    })
}

fn installed_names(vcx: &mut VisualTestContext) -> Vec<String> {
    vcx.update(|_, cx| {
        ThemeLibrary::installed(cx)
            .iter()
            .map(|t| t.name.clone())
            .collect()
    })
}

fn placeholder(vcx: &mut VisualTestContext, p: &Entity<CommandPalette>) -> String {
    p.read_with(vcx, |p, cx| p.placeholder(cx).to_string())
}

fn terminal_bg(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> gpui::Rgba {
    let view = front_view(vcx, handle);
    draw(vcx);
    vcx.update(|_, cx| view.read(cx).background())
}

/// ⌘K, then a click on the Themes chip.
fn open_themes(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Entity<CommandPalette> {
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(vcx, handle);
    let chip = bounds(vcx, "palette-chip-themes".into());
    vcx.simulate_click(chip.center(), Modifiers::none());
    draw(vcx);
    assert_eq!(mode(vcx, &p), PaletteMode::Themes);
    p
}

#[gpui::test]
async fn themes_chip_lists_installed_themes(cx: &mut TestAppContext) {
    install_themes(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|_, cx| {
        kimbo_next::settings::update(cx, |s| s.config.theme.name = "kimbo-classic-dark".into())
    });
    settle(&mut vcx);
    let p = open_themes(&mut vcx, handle);
    let names = installed_names(&mut vcx);
    assert_eq!(names.len(), 4, "the four built-ins");
    assert_eq!(labels(&mut vcx, &p), names);
    let active = vcx.update(|_, cx| {
        ThemeLibrary::installed(cx)
            .iter()
            .position(|t| t.slug == "kimbo-classic-dark")
            .expect("listed")
    });
    assert_eq!(
        selected(&mut vcx, &p),
        active,
        "the active theme is selected"
    );
    assert_eq!(placeholder(&mut vcx, &p), "Switch theme…");
    assert_eq!(count(&mut vcx, &p), "4 themes");
    for row in 0..names.len() {
        bounds(&mut vcx, format!("palette-row-{row}"));
        bounds(&mut vcx, format!("palette-row-{row}-swatch"));
    }
    bounds(&mut vcx, "theme-active:kimbo-classic-dark".into());
    assert_eq!(
        p.read_with(&vcx, |p, cx| p.hint_parts(active, cx)),
        ["Dark"]
    );
    let light = row_of(&mut vcx, &p, &names[1]);
    assert_eq!(
        p.read_with(&vcx, |p, cx| p.hint_parts(light, cx)),
        ["Light"]
    );

    // A query ranks by name; clearing it selects the active theme again.
    vcx.simulate_input("light");
    let ranked = labels(&mut vcx, &p);
    assert_eq!(ranked.len(), 2, "{ranked:?}");
    assert!(ranked.iter().all(|l| l.to_lowercase().contains("light")));
    vcx.simulate_keystrokes("backspace backspace backspace backspace backspace");
    assert_eq!(labels(&mut vcx, &p), names);
    assert_eq!(selected(&mut vcx, &p), active);
}

#[gpui::test]
async fn enter_applies_the_theme_in_every_window(cx: &mut TestAppContext) {
    install_themes(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let view_a = front_view(&mut vcx_a, a);
    wait_shown(&mut vcx_a, &view_a, "ready", |r| has(r, "ready"));
    let dark_bg = terminal_bg(&mut vcx_b, b);

    let p = open_themes(&mut vcx_a, a);
    // Moving the selection previews nothing (decision 5), in either window.
    vcx_a.simulate_keystrokes("down down");
    draw(&mut vcx_a);
    assert_eq!(
        themes_in_use(&mut vcx_a),
        ("kimbo-dark".into(), "kimbo-dark".into())
    );
    assert_eq!(terminal_bg(&mut vcx_b, b), dark_bg);

    vcx_a.simulate_input("classic l");
    let classic_light = vcx_a.update(|_, cx| {
        ThemeLibrary::installed(cx)
            .iter()
            .find(|t| t.slug == "kimbo-classic-light")
            .map(|t| t.name.clone())
            .expect("listed")
    });
    assert_eq!(labels(&mut vcx_a, &p), [classic_light]);
    vcx_a.simulate_keystrokes("enter");
    settle(&mut vcx_a);
    assert!(palette(&mut vcx_a, a).is_none(), "Enter closes the palette");
    assert_eq!(
        themes_in_use(&mut vcx_a),
        ("kimbo-classic-light".into(), "kimbo-classic-light".into())
    );
    settle(&mut vcx_b);
    assert_eq!(themes_in_use(&mut vcx_b).1, "kimbo-classic-light");
    let light_bg = terminal_bg(&mut vcx_b, b);
    assert_ne!(light_bg, dark_bg, "B's terminal repaints in the new theme");
    assert_eq!(terminal_bg(&mut vcx_a, a), light_bg);

    // Nothing typed into the palette reached A's terminal, and the keys
    // are back on it now.
    assert!(focused(&mut vcx_a, &view_a));
    typed_reaches_terminal(&mut vcx_a, a, "after");
    let rows = shown(&mut vcx_a, &view_a);
    assert!(
        !has(&rows, "classic"),
        "palette keys reached the terminal: {rows:#?}"
    );
}

#[gpui::test]
async fn escape_leaves_the_theme(cx: &mut TestAppContext) {
    install_themes(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    let view_a = front_view(&mut vcx_a, a);
    wait_shown(&mut vcx_a, &view_a, "ready", |r| has(r, "ready"));
    let bg_b = terminal_bg(&mut vcx_b, b);

    let p = open_themes(&mut vcx_a, a);
    vcx_a.simulate_keystrokes("down down");
    assert_eq!(selected(&mut vcx_a, &p), 2);
    vcx_a.simulate_keystrokes("escape");
    settle(&mut vcx_a);
    assert_eq!(
        themes_in_use(&mut vcx_a),
        ("kimbo-dark".into(), "kimbo-dark".into())
    );
    // As in the other modes, Escape goes back to Commands first.
    assert_eq!(mode(&mut vcx_a, &p), PaletteMode::Commands);
    vcx_a.simulate_keystrokes("escape");
    settle(&mut vcx_a);
    assert!(palette(&mut vcx_a, a).is_none());
    assert_eq!(
        themes_in_use(&mut vcx_a),
        ("kimbo-dark".into(), "kimbo-dark".into())
    );
    settle(&mut vcx_b);
    assert_eq!(terminal_bg(&mut vcx_b, b), bg_b, "B keeps its theme");
    assert!(focused(&mut vcx_a, &view_a));
    typed_reaches_terminal(&mut vcx_a, a, "e");
}

#[gpui::test]
async fn commands_placeholder_mentions_themes(cx: &mut TestAppContext) {
    install_themes(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    assert_eq!(
        placeholder(&mut vcx, &p),
        "Run a command, open a project, switch theme…"
    );
    // Change theme… switches to Themes mode and stays open.
    let row = row_of(&mut vcx, &p, "Change theme…");
    assert_eq!(p.read_with(&vcx, |p, cx| p.hint_parts(row, cx)), ["Themes"]);
    vcx.simulate_input("change theme");
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    let p2 = palette(&mut vcx, handle).expect("still open");
    assert_eq!(p2.entity_id(), p.entity_id());
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Themes);
    assert_eq!(placeholder(&mut vcx, &p), "Switch theme…");
    let settings_open = handle
        .update(&mut vcx, |root, _, _| root.settings_view().is_some())
        .expect("window open");
    assert!(!settings_open, "Settings did not open");
}

#[gpui::test]
async fn tab_cycles_four_modes(cx: &mut TestAppContext) {
    install_themes(cx);
    let (handle, mut vcx) = open(cx).await;
    vcx.simulate_keystrokes("cmd-k");
    let p = open_palette(&mut vcx, handle);
    for want in [
        PaletteMode::Projects,
        PaletteMode::Tabs,
        PaletteMode::Themes,
        PaletteMode::Commands,
    ] {
        vcx.simulate_keystrokes("tab");
        assert_eq!(mode(&mut vcx, &p), want);
    }
    vcx.simulate_keystrokes("shift-tab");
    assert_eq!(mode(&mut vcx, &p), PaletteMode::Themes);
    assert_eq!(
        PaletteMode::ALL
            .iter()
            .map(|m| m.chip_label())
            .collect::<Vec<_>>(),
        ["Commands", "Projects", "Tabs", "Themes"]
    );
    for chip in ["commands", "projects", "tabs", "themes"] {
        bounds(&mut vcx, format!("palette-chip-{chip}"));
    }
}
