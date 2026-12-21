//! Toasts on the gpui test platform: how long they stay, how they stack,
//! what a click does, and that they belong to one window. Panes run a real
//! `/bin/sh` with a temporary `HOME`. The terminal behind a toast runs a
//! hex dump program with button tracking on (1000, SGR 1006), so a mouse
//! event that reached it would show as bytes it received.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    px, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, WindowHandle,
};
use kimbo::look::metrics::{LINE, TAB_ROW_LINE_Y};
use kimbo::toast::{self, Toast, ToastId, ToastKind, ToastPosition};
use kimbo::{open_main_window, KimboWindow, QuitRequests, TerminalLaunch, TerminalView};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn install(cx: &mut TestAppContext) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-toasts-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let home = home.canonicalize().expect("temp HOME resolves");
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TempHome(home.clone()));
        cx.set_global(QuitRequests::default());
        let script = "stty raw -echo; printf '\\033[?1000h\\033[?1006h'; printf 'ready\\r\\n'; \
             while :; do b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
             printf '%s' \"$b\"; done";
        let mut launch = TerminalLaunch::isolated_sh(home);
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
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

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    draw(vcx);
}

fn show(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, toast: Toast) -> ToastId {
    let id = handle
        .update(vcx, |root, _, cx| root.show_toast(toast, cx))
        .expect("window open");
    draw(vcx);
    id
}

fn toasts(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<(ToastKind, String, Option<String>)> {
    handle
        .update(vcx, |root, _, _| {
            root.toasts()
                .into_iter()
                .map(|t| (t.kind, t.message, t.detail))
                .collect()
        })
        .expect("window open")
}

fn selector(id: ToastId) -> &'static str {
    Box::leak(format!("toast-{}", id.0).into_boxed_str())
}

fn bounds(vcx: &mut VisualTestContext, id: ToastId) -> Option<Bounds<Pixels>> {
    draw(vcx);
    vcx.debug_bounds(selector(id))
}

fn must(vcx: &mut VisualTestContext, id: ToastId) -> Bounds<Pixels> {
    bounds(vcx, id).unwrap_or_else(|| panic!("toast {id:?} was not drawn"))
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

fn wait_ready(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    while shown(vcx, view).first().map(String::as_str) != Some("ready") {
        assert!(Instant::now() < deadline, "the terminal never got ready");
        draw(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What the hex dump program received so far, as hex.
fn received(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> String {
    shown(vcx, view)[1..].concat().trim().to_string()
}

fn idle_for(vcx: &mut VisualTestContext, ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        draw(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
async fn toast_shows_then_leaves_after_its_time(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let id = show(&mut vcx, handle, Toast::info("Hello").detail("world"));
    assert_eq!(
        toasts(&mut vcx, handle),
        [(ToastKind::Info, "Hello".into(), Some("world".into()))]
    );
    assert!(bounds(&mut vcx, id).is_some());
    advance(&mut vcx, Duration::from_millis(2400));
    assert_eq!(toasts(&mut vcx, handle).len(), 1, "still there at 2.4 s");
    assert!(bounds(&mut vcx, id).is_some());
    advance(&mut vcx, Duration::from_millis(300));
    assert!(toasts(&mut vcx, handle).is_empty(), "gone after its exit");
    assert!(bounds(&mut vcx, id).is_none(), "and no longer drawn");
}

#[gpui::test]
async fn sticky_toast_stays_until_clicked(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let id = show(&mut vcx, handle, Toast::success("Saved").sticky());
    advance(&mut vcx, Duration::from_secs(60));
    assert_eq!(toasts(&mut vcx, handle).len(), 1, "a sticky toast stays");
    let at = must(&mut vcx, id).center();
    vcx.simulate_click(at, Modifiers::none());
    advance(&mut vcx, Duration::from_millis(300));
    assert!(toasts(&mut vcx, handle).is_empty());
    assert!(bounds(&mut vcx, id).is_none());
}

#[gpui::test]
async fn click_runs_the_action_once_and_dismisses(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    wait_ready(&mut vcx, &view);
    let count = Rc::new(Cell::new(0));
    let seen = count.clone();
    let id = show(
        &mut vcx,
        handle,
        Toast::info("Open it")
            .sticky()
            .on_click(move |_, _| seen.set(seen.get() + 1)),
    );
    let at = must(&mut vcx, id).center();
    vcx.simulate_click(at, Modifiers::none());
    // A second click during the exit must not run the action again.
    vcx.simulate_click(at, Modifiers::none());
    advance(&mut vcx, Duration::from_millis(300));
    assert_eq!(count.get(), 1, "the action ran once");
    assert!(toasts(&mut vcx, handle).is_empty(), "and the toast is gone");
    idle_for(&mut vcx, 400);
    assert_eq!(
        received(&mut vcx, &view),
        "",
        "the terminal behind received no mouse report"
    );
}

#[gpui::test]
async fn toasts_stack_oldest_nearest_the_edge(cx: &mut TestAppContext) {
    install(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let (handle, mut vcx) = open(cx).await;
    let ids: Vec<ToastId> = ["one", "two", "three"]
        .into_iter()
        .map(|m| show(&mut vcx, handle, Toast::info(m).sticky()))
        .collect();
    let window = vcx.update(|window, _| window.viewport_size());
    let b: Vec<_> = ids.iter().map(|id| must(&mut vcx, *id)).collect();
    assert_eq!(b[0].bottom(), window.height - px(32.0));
    for n in 1..3 {
        assert_eq!(b[n].bottom(), b[n - 1].top() - px(8.0), "toast {n}");
    }
    for (n, b) in b.iter().enumerate() {
        assert_eq!(b.center().x, window.width / 2.0, "toast {n} is centred");
        assert_eq!(b.size.width, px(300.0));
        assert_eq!(b.size.height, px(52.0));
    }

    handle
        .update(&mut vcx, |root, _, cx| {
            root.set_toast_position(ToastPosition::Top, cx)
        })
        .expect("window open");
    draw(&mut vcx);
    let b: Vec<_> = ids.iter().map(|id| must(&mut vcx, *id)).collect();
    assert_eq!(b[0].top(), px(TAB_ROW_LINE_Y + LINE + 8.0));
    for n in 1..3 {
        assert_eq!(b[n].top(), b[n - 1].bottom() + px(8.0), "toast {n}");
    }
}

#[gpui::test]
async fn fifth_toast_drops_the_oldest(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    for m in ["a", "b", "c", "d", "e"] {
        show(&mut vcx, handle, Toast::info(m).sticky());
    }
    let messages: Vec<String> = toasts(&mut vcx, handle).into_iter().map(|t| t.1).collect();
    assert_eq!(messages, ["b", "c", "d", "e"]);
}

#[gpui::test]
async fn a_toast_belongs_to_one_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();
    let id = cx
        .update(|cx| toast::show(cx, Toast::error("Failed").sticky()))
        .expect("a window takes it");
    draw(&mut vcx_b);
    draw(&mut vcx_a);
    assert_eq!(toasts(&mut vcx_b, b).len(), 1, "the active window has it");
    assert!(toasts(&mut vcx_a, a).is_empty(), "the other has none");
    assert!(bounds(&mut vcx_b, id).is_some());
    assert!(bounds(&mut vcx_a, id).is_none());
}

#[gpui::test]
async fn a_toast_raised_inside_a_window_update_is_shown(cx: &mut TestAppContext) {
    install(cx);
    let (a, _vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();
    // A settings page or the HUD raises a toast from its own listener,
    // while its window is being updated.
    b.update(&mut vcx_b, |_, _, cx| {
        toast::show(cx, Toast::info("Copied").sticky());
    })
    .expect("window open");
    draw(&mut vcx_b);
    let messages: Vec<String> = toasts(&mut vcx_b, b).into_iter().map(|t| t.1).collect();
    assert_eq!(messages, ["Copied"], "the window being updated shows it");
    a.update(&mut vcx_b, |root, _, _| {
        assert!(root.toasts().is_empty(), "the other window has none");
    })
    .expect("window open");
}

#[gpui::test]
async fn reduce_motion_skips_the_slide(cx: &mut TestAppContext) {
    install(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let (handle, mut vcx) = open(cx).await;
    let id = show(&mut vcx, handle, Toast::info("Still").sticky());
    let at_once = must(&mut vcx, id);
    advance(&mut vcx, Duration::from_millis(400));
    assert_eq!(must(&mut vcx, id), at_once, "no slide, final place at once");
}

#[gpui::test]
async fn the_slide_ends_in_the_final_place(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let id = show(&mut vcx, handle, Toast::info("Slides").sticky());
    let start = must(&mut vcx, id);
    advance(&mut vcx, Duration::from_millis(250));
    let end = must(&mut vcx, id);
    assert!(end.top() < start.top(), "it rises into place at the bottom");
    assert_eq!(
        end.bottom(),
        vcx.update(|w, _| w.viewport_size().height) - px(32.0)
    );
}

/// A toast sits above the welcome popup drawn over Settings (a deferred
/// layer): a click on it reaches the toast, not the welcome's scrim.
#[gpui::test]
async fn toast_is_clickable_over_the_welcome_over_settings(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_settings(None, window, cx);
            root.show_welcome(window, cx);
        })
        .expect("window open");
    draw(&mut vcx);
    let count = Rc::new(Cell::new(0));
    let seen = count.clone();
    let id = show(
        &mut vcx,
        handle,
        Toast::info("Open it")
            .sticky()
            .on_click(move |_, _| seen.set(seen.get() + 1)),
    );
    let at = must(&mut vcx, id).center();
    vcx.simulate_click(at, Modifiers::none());
    advance(&mut vcx, Duration::from_millis(300));
    assert_eq!(count.get(), 1, "the toast took the click");
    assert!(toasts(&mut vcx, handle).is_empty(), "and is gone");
    let still = handle
        .update(&mut vcx, |root, _, _| {
            (root.settings_view().is_some(), root.welcome().is_some())
        })
        .expect("window open");
    assert_eq!(still, (true, true), "Settings and the welcome stay");
}

/// A selection drag in the terminal that passes over a toast keeps
/// following the pointer: the toast lets moves through.
#[gpui::test]
async fn selection_drag_passes_over_a_toast(cx: &mut TestAppContext) {
    install(cx);
    // A plain program (no mouse tracking) filling the screen with rows.
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.command = Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "stty -echo; i=0; while [ $i -lt 23 ]; do printf 'row%02d\\n' $i; i=$((i+1)); done; \
             printf ready; exec cat >/dev/null"
                .into(),
        ]);
        cx.set_global(launch);
    });
    let (handle, mut vcx) = open(cx).await;
    let view = front_view(&mut vcx, handle);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !shown(&mut vcx, &view).iter().any(|r| r.contains("ready")) {
        assert!(Instant::now() < deadline, "the rows never showed");
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let id = show(&mut vcx, handle, Toast::info("Over the rows").sticky());
    let over = must(&mut vcx, id).center();
    // The row under the toast's centre.
    let row = (0..24u16)
        .find(|r| {
            vcx.update(|_, cx| view.read(cx).cell_bounds(0, *r))
                .is_some_and(|b| b.top() <= over.y && over.y < b.bottom())
        })
        .expect("the toast lies over a terminal row");
    assert!(row > 2, "setup: the toast is low in the grid ({row})");
    let start = vcx
        .update(|_, cx| view.read(cx).cell_bounds(0, 0))
        .expect("a frame")
        .center();
    vcx.simulate_mouse_down(start, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(over, gpui::MouseButton::Left, Modifiers::none());
    draw(&mut vcx);
    let text = vcx
        .update(|_, cx| view.read(cx).selection_text())
        .unwrap_or_default();
    let want = format!("row{:02}", row - 1);
    assert!(
        text.contains(&want),
        "the selection follows the pointer over the toast to row {row}: {text:?}"
    );
    vcx.simulate_mouse_up(start, gpui::MouseButton::Left, Modifiers::none());
}
