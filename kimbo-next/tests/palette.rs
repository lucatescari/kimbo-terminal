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
    point, px, Bounds, Entity, Focusable, Modifiers, Pixels, TestAppContext, VisualTestContext,
    WindowHandle,
};
use kimbo_next::keys::{keymap, Chord};
use kimbo_next::palette::model::{commands, PaletteMode};
use kimbo_next::palette::CommandPalette;
use kimbo_next::panes::PaneId;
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
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(TempHome(home.clone()));
        cx.set_global(QuitRequests::default());
        let mut launch = TerminalLaunch::isolated_sh(home);
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        launch.pane.command = Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            PRINTF_SCRIPT.into(),
            "ready\\n".into(),
        ]);
        cx.set_global(launch);
    });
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
    for label in [
        "Open settings",
        "Change theme…",
        "Change font…",
        "Edit keybinds…",
        "Find in terminal",
        "Copy selection",
    ] {
        let row = row_of(&mut vcx, &p, label);
        let available = vcx.update(|window, cx| p.read(cx).is_available(row, window, cx));
        assert!(!available, "{label} has no handler yet");
    }
    for label in [
        "New tab",
        "Close pane",
        "Open project…",
        "Clear terminal buffer",
    ] {
        let row = row_of(&mut vcx, &p, label);
        let available = vcx.update(|window, cx| p.read(cx).is_available(row, window, cx));
        assert!(available, "{label} is available");
    }
    let settings = row_of(&mut vcx, &p, "Open settings");
    for _ in 0..settings {
        vcx.simulate_keystrokes("down");
    }
    assert_eq!(selected(&mut vcx, &p), settings);
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(palette(&mut vcx, handle).is_some(), "stays open");
    assert_eq!(tab_count(&mut vcx, handle), 1, "nothing ran");

    let count = Rc::new(Cell::new(0usize));
    let seen = count.clone();
    vcx.update(|_, cx| {
        cx.on_action(move |_: &kimbo_next::OpenSettings, _| seen.set(seen.get() + 1));
    });
    draw(&mut vcx);
    let available = vcx.update(|window, cx| p.read(cx).is_available(settings, window, cx));
    assert!(available, "a handler makes it available");
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert_eq!(count.get(), 1, "one OpenSettings");
    assert!(palette(&mut vcx, handle).is_none());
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
    assert_eq!(hint(&mut vcx_b, &pb, "Change theme…"), ["Settings"]);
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
