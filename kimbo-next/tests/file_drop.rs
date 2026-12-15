//! Files dragged from the Finder onto a window, on the gpui test platform:
//! the drag's events go in through `Window::dispatch_event` with
//! `FileDropEvent`s (what AppKit's drag callbacks send), never System
//! Events. The assertions read what the user sees: the bytes a pane's
//! program received, the focused pane, the hint shown while dragging, and
//! a real shell's output for hostile names.
//!
//! Every pane runs a real `/bin/sh` with an empty `ENV` and a temporary
//! `HOME`. Recording panes put the tty in raw mode and copy every byte
//! they get to `<home>/in-p` (the first pane) or `<home>/in-q` (the pane
//! the split made). The split is a key press (⌘D), so those tests also
//! cover a drop after typing, when gpui considers nothing hovered.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, Bounds, Entity, ExternalPaths, FileDropEvent, Focusable as _, InputEvent as _,
    Pixels, Point, TestAppContext, VisualTestContext, WindowHandle,
};
use kimbo_next::palette::model::PaletteMode;
use kimbo_next::panes::PaneId;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// Raw tty, prints `$0` (a format), then records every byte it gets in
/// `$HOME/<name>`.
fn record(name: &str) -> String {
    format!("stty raw -echo; printf \"$0\"; exec cat > \"$HOME/{name}\"")
}

/// Pane opened from now on record into `$HOME/<name>`.
fn record_into(cx: &mut TestAppContext, name: &str) {
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.command.as_mut().expect("a command")[2] = record(name);
        cx.set_global(launch);
    });
}

struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Windows run `command` (`None`: an interactive `/bin/sh`). Returns the
/// temporary home.
fn install(cx: &mut TestAppContext, command: Option<(&str, &str)>) -> PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-drop-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    if let Some((script, arg)) = command {
        launch.pane.command = Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            script.into(),
            arg.into(),
        ]);
    }
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home.clone()));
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

fn ids(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<PaneId> {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(0).ids())
        .expect("window open")
}

fn active(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> PaneId {
    handle
        .update(vcx, |root, _, _| root.tabs().panes(0).active())
        .expect("window open")
}

fn view(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    id: PaneId,
) -> Entity<TerminalView> {
    handle
        .update(vcx, |root, _, _| {
            root.tabs().panes(0).view(id).expect("pane exists").clone()
        })
        .expect("window open")
}

fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

fn pane_bounds(vcx: &mut VisualTestContext, id: PaneId) -> Bounds<Pixels> {
    draw(vcx);
    vcx.debug_bounds(selector(format!("pane-{}", id.0)))
        .unwrap_or_else(|| panic!("pane-{} was not laid out", id.0))
}

/// Waits until the recorder file of `v` exists (its `cat` runs).
fn wait_recording(path: &std::path::Path) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "{path:?} never appeared; the home holds {:?}",
            std::fs::read_dir(path.parent().unwrap())
                .map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>())
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits until `path` holds `want`; then checks it holds nothing more.
fn wait_bytes(path: &std::path::Path, want: &[u8]) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        let got = std::fs::read(path).unwrap_or_default();
        if got.len() >= want.len() {
            assert_eq!(
                String::from_utf8_lossy(&got),
                String::from_utf8_lossy(want),
                "{path:?}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{path:?} holds only {:?}",
            String::from_utf8_lossy(&got)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn paths(list: &[&str]) -> ExternalPaths {
    ExternalPaths(list.iter().map(PathBuf::from).collect())
}

fn send(vcx: &mut VisualTestContext, event: FileDropEvent) {
    vcx.update(|window, cx| {
        window.dispatch_event(event.to_platform_input(), cx);
    });
    vcx.run_until_parked();
    draw(vcx);
}

fn enter(vcx: &mut VisualTestContext, at: Point<Pixels>, list: &[&str]) {
    send(
        vcx,
        FileDropEvent::Entered {
            position: at,
            paths: paths(list),
        },
    );
}

fn submit(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    send(vcx, FileDropEvent::Submit { position: at });
}

fn target(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Option<(PaneId, usize)> {
    handle
        .update(vcx, |root, _, _| root.drop_target())
        .expect("window open")
}

fn hint(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<String> {
    draw(vcx);
    let shown = handle
        .update(vcx, |root, _, _| root.drop_hint_shown().map(str::to_owned))
        .expect("window open");
    let laid_out = vcx.debug_bounds("drop-hint").is_some();
    assert_eq!(
        shown.is_some(),
        laid_out,
        "the hint text {shown:?} and the drop-hint element agree"
    );
    shown
}

/// Opens a window with the recording script (`arg` as `$0`), splits it
/// right: `[P | Q]`, Q focused. Returns both panes and their recorders.
async fn two_recording_panes(
    cx: &mut TestAppContext,
    arg: &str,
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    [(PaneId, PathBuf); 2],
) {
    let home = install(cx, Some((&record("in-p"), arg)));
    let (handle, mut vcx) = open(cx).await;
    record_into(cx, "in-q");
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let all = ids(&mut vcx, handle);
    assert_eq!(all.len(), 2, "the split made two panes");
    let mut out = Vec::new();
    for (id, name) in all.into_iter().zip(["in-p", "in-q"]) {
        let file = home.join(name);
        wait_recording(&file);
        out.push((id, file));
    }
    let [p, q]: [(PaneId, PathBuf); 2] = out.try_into().expect("two panes");
    (handle, vcx, [p, q])
}

// ---------------------------------------------------------------------------

#[gpui::test]
async fn drop_pastes_into_the_pane_under_the_pointer(cx: &mut TestAppContext) {
    let (handle, mut vcx, [(p, p_in), (q, q_in)]) = two_recording_panes(cx, "").await;
    // P takes focus first, so the drop has to move it.
    handle
        .update(&mut vcx, |root, window, cx| root.focus_pane(p, window, cx))
        .expect("window open");
    assert_eq!(active(&mut vcx, handle), p);
    let at = pane_bounds(&mut vcx, q).center();
    enter(&mut vcx, at, &["/tmp/a b", "/tmp/c"]);
    submit(&mut vcx, at);
    wait_bytes(&q_in, b"'/tmp/a b' '/tmp/c'");
    assert_eq!(
        active(&mut vcx, handle),
        q,
        "the pane dropped on takes focus"
    );
    std::thread::sleep(Duration::from_millis(200));
    let p_got = std::fs::read(&p_in).unwrap_or_default();
    assert!(p_got.is_empty(), "P got nothing: {p_got:?}");
    assert_eq!(target(&mut vcx, handle), None, "the drop ends the hover");
}

#[gpui::test]
async fn drop_in_bracketed_paste_program_is_wrapped(cx: &mut TestAppContext) {
    let (_handle, mut vcx, [_, (q, q_in)]) = two_recording_panes(cx, "\\033[?2004h").await;
    let at = pane_bounds(&mut vcx, q).center();
    // The program's mode request has to reach the engine first.
    std::thread::sleep(Duration::from_millis(200));
    draw(&mut vcx);
    enter(&mut vcx, at, &["/tmp/a b"]);
    submit(&mut vcx, at);
    wait_bytes(&q_in, b"\x1b[200~'/tmp/a b'\x1b[201~");
}

#[gpui::test]
async fn hover_shows_hint_and_exit_clears(cx: &mut TestAppContext) {
    let (handle, mut vcx, [(p, _), (q, _)]) = two_recording_panes(cx, "").await;
    assert_eq!(hint(&mut vcx, handle), None);
    let at_p = pane_bounds(&mut vcx, p).center();
    let at_q = pane_bounds(&mut vcx, q).center();
    enter(&mut vcx, at_p, &["/tmp/a", "/tmp/b"]);
    assert_eq!(target(&mut vcx, handle), Some((p, 2)));
    assert_eq!(
        hint(&mut vcx, handle).as_deref(),
        Some("Drop to paste 2 paths")
    );
    let hint_box = vcx.debug_bounds("drop-hint").expect("hint laid out");
    assert!(
        pane_bounds(&mut vcx, p).contains(&hint_box.center()),
        "the hint is on P"
    );

    send(&mut vcx, FileDropEvent::Pending { position: at_q });
    assert_eq!(target(&mut vcx, handle), Some((q, 2)));
    let hint_box = vcx.debug_bounds("drop-hint").expect("hint laid out");
    assert!(
        pane_bounds(&mut vcx, q).contains(&hint_box.center()),
        "the hint moved to Q"
    );

    send(&mut vcx, FileDropEvent::Exited);
    assert_eq!(target(&mut vcx, handle), None);
    assert_eq!(hint(&mut vcx, handle), None);
}

#[gpui::test]
async fn drop_outside_panes_goes_to_the_focused_pane(cx: &mut TestAppContext) {
    let (handle, mut vcx, [(p, p_in), (q, q_in)]) = two_recording_panes(cx, "").await;
    assert_eq!(active(&mut vcx, handle), q);
    // The tab row, right of the tabs: under no pane.
    let area_top = pane_bounds(&mut vcx, p).origin.y;
    let at = point(px(600.0), area_top - px(22.0));
    assert!(!pane_bounds(&mut vcx, p).contains(&at) && !pane_bounds(&mut vcx, q).contains(&at));
    enter(&mut vcx, at, &["/tmp/x"]);
    assert_eq!(
        target(&mut vcx, handle),
        None,
        "no pane is under the pointer"
    );
    submit(&mut vcx, at);
    wait_bytes(&q_in, b"'/tmp/x'");
    std::thread::sleep(Duration::from_millis(200));
    let p_got = std::fs::read(&p_in).unwrap_or_default();
    assert!(p_got.is_empty(), "P got nothing: {p_got:?}");
}

#[gpui::test]
async fn drop_quotes_hostile_names(cx: &mut TestAppContext) {
    let home = install(cx, None);
    let (handle, mut vcx) = open(cx).await;
    let id = active(&mut vcx, handle);
    let v = view(&mut vcx, handle, id);
    let names = [
        "/tmp/it's here",
        "/tmp/$(touch ~/pwned1)",
        "/tmp/`touch ~/pwned2`",
        // Breaks out of single quotes in fish, where `\'` escapes the
        // quote, alone and split over two names.
        "/tmp/a\\' ; touch ~/pwned3 ; '",
        "/tmp/x\\",
        "; touch ~/pwned4 #",
    ];
    let ok = vcx.update(|_, cx| v.read(cx).pane().write(b"printf '%s\\n' "));
    assert!(ok, "the shell took the input");
    let at = pane_bounds(&mut vcx, id).center();
    enter(&mut vcx, at, &names);
    submit(&mut vcx, at);
    let ok = vcx.update(|_, cx| v.read(cx).pane().write(b"; echo d''one\n"));
    assert!(ok, "the shell took the input");

    let deadline = Instant::now() + OUTPUT_WAIT;
    let rows = loop {
        draw(&mut vcx);
        let rows = vcx.update(|_, cx| v.read(cx).visible_text());
        if rows.iter().any(|r| r.trim_end() == "done") {
            break rows;
        }
        assert!(
            Instant::now() < deadline,
            "the shell never printed done: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    for name in names {
        assert!(
            rows.iter().any(|r| r.trim_end() == name),
            "{name:?} came back verbatim on a row of its own: {rows:#?}"
        );
    }
    for side_effect in ["pwned1", "pwned2", "pwned3", "pwned4"] {
        assert!(
            !home.join(side_effect).exists(),
            "{side_effect} exists: a dropped name ran"
        );
    }
}

// ---------------------------------------------------------------------------
// Drops under a dialog: Settings, the welcome popup and the palette hold
// the keys; a Finder drop must not reach a terminal under them.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Dialog {
    Settings,
    Welcome,
    Palette,
}

fn open_dialog(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, dialog: Dialog) {
    handle
        .update(vcx, |root, window, cx| match dialog {
            Dialog::Settings => root.open_settings(None, window, cx),
            Dialog::Welcome => root.show_welcome(window, cx),
            Dialog::Palette => root.open_palette(PaletteMode::Commands, window, cx),
        })
        .expect("window open");
    draw(vcx);
}

/// The dialog is still open and holds the keys.
fn dialog_has_keys(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    dialog: Dialog,
) -> bool {
    handle
        .update(vcx, |root, window, cx| {
            let focus = match dialog {
                Dialog::Settings => root.settings_view().map(|v| v.focus_handle(cx)),
                Dialog::Welcome => root.welcome().map(|v| v.focus_handle(cx)),
                Dialog::Palette => root.palette().map(|v| v.focus_handle(cx)),
            };
            focus.is_some_and(|f| f.contains_focused(window, cx))
        })
        .expect("window open")
}

/// Two recording panes, P focused, `dialog` open: a drag over Q shows no
/// hint and the drop pastes nowhere and moves no focus.
async fn drop_under(cx: &mut TestAppContext, dialog: Dialog) {
    let (handle, mut vcx, [(p, p_in), (q, q_in)]) = two_recording_panes(cx, "").await;
    handle
        .update(&mut vcx, |root, window, cx| root.focus_pane(p, window, cx))
        .expect("window open");
    let at = pane_bounds(&mut vcx, q).center();
    open_dialog(&mut vcx, handle, dialog);
    assert!(
        dialog_has_keys(&mut vcx, handle, dialog),
        "{dialog:?} opened"
    );

    enter(&mut vcx, at, &["/tmp/a"]);
    send(&mut vcx, FileDropEvent::Pending { position: at });
    assert_eq!(
        target(&mut vcx, handle),
        None,
        "no drop target under {dialog:?}"
    );
    assert_eq!(
        hint(&mut vcx, handle),
        None,
        "no drop hint under {dialog:?}"
    );
    submit(&mut vcx, at);
    std::thread::sleep(Duration::from_millis(300));
    draw(&mut vcx);
    for (name, file) in [("P", &p_in), ("Q", &q_in)] {
        let got = std::fs::read(file).unwrap_or_default();
        assert!(
            got.is_empty(),
            "{name} got {:?} under {dialog:?}",
            String::from_utf8_lossy(&got)
        );
    }
    assert_eq!(active(&mut vcx, handle), p, "the focused pane stays P");
    assert!(
        dialog_has_keys(&mut vcx, handle, dialog),
        "{dialog:?} is still open with the keys"
    );
}

#[gpui::test]
async fn drop_under_settings_reaches_no_terminal(cx: &mut TestAppContext) {
    drop_under(cx, Dialog::Settings).await;
}

#[gpui::test]
async fn drop_under_welcome_reaches_no_terminal(cx: &mut TestAppContext) {
    drop_under(cx, Dialog::Welcome).await;
}

#[gpui::test]
async fn drop_under_palette_reaches_no_terminal(cx: &mut TestAppContext) {
    drop_under(cx, Dialog::Palette).await;
}
