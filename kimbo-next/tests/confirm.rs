//! The close and quit confirm dialog and the busy check (plan 6 Task 13).
//!
//! Every test opens two real windows on the gpui test platform and asks in
//! one of them, checking the other is untouched. The panes run a real
//! `/bin/sh` with a temporary `HOME`. The dialog tests' panes turn on mouse
//! reporting with echo and echoctl, so any key or click that reached the
//! terminal behind the dialog would show on its screen (a click as `^[[M`).
//! Keys go in through `simulate_keystrokes`, clicks through
//! `simulate_click` (no System Events).

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{point, px, Entity, Modifiers, TestAppContext, VisualTestContext, WindowHandle};
use kimbo_next::confirm::{busy_panes, copy_for, BusyPane, ConfirmEvent, ConfirmKind};
use kimbo_next::engine::conformance::row_text;
use kimbo_next::panes::{PaneId, SplitDirection};
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

const WAIT: Duration = Duration::from_secs(10);

/// Mouse reporting on, every byte the program gets echoed (ESC as `^[`).
const MOUSE_SCRIPT: &str =
    "stty -icanon echo echoctl; printf '\\033[?1000hready\\n'; exec cat >/dev/null";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Panes run `script` (`None`: an interactive `/bin/sh`).
fn install(cx: &mut TestAppContext, script: Option<&str>) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-confirm-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 80;
    launch.pane.rows = 24;
    if let Some(script) = script {
        launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    }
    launch.fit_to_window = false;
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home));
    });
}

async fn open(cx: &mut TestAppContext) -> WindowHandle<KimboWindow> {
    cx.update(open_main_window)
        .await
        .expect("main window opens")
}

fn visual(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> VisualTestContext {
    VisualTestContext::from_window(handle.into(), cx)
}

fn activate(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) {
    let mut vcx = visual(cx, handle);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn front_view(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> Entity<TerminalView> {
    handle
        .update(cx, |root, _, _| {
            root.tabs().active_view().expect("a pane").clone()
        })
        .expect("window open")
}

/// The engine's screen rows of `view`.
fn screen(cx: &mut TestAppContext, view: &Entity<TerminalView>) -> Vec<String> {
    cx.update(|cx| {
        let engine = view.read(cx).pane().engine();
        let rows = engine.size().1;
        (0..rows as isize)
            .map(|y| row_text(&**engine, y).unwrap_or_default())
            .collect()
    })
}

/// Waits until `view` shows `ready` (the script turned mouse reporting on).
fn wait_ready(cx: &mut TestAppContext, view: &Entity<TerminalView>) {
    let deadline = Instant::now() + WAIT;
    loop {
        cx.run_until_parked();
        let rows = screen(cx, view);
        if rows.iter().any(|r| r.contains("ready")) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the pane never got ready: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What reached the terminal of `view` after `ready`: nothing, if keys and
/// clicks never got past the dialog. Waits a moment first so an echo that
/// is on its way arrives.
fn reached_terminal(cx: &mut TestAppContext, view: &Entity<TerminalView>) -> String {
    std::thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    let rows = screen(cx, view);
    rows.iter()
        .map(|r| r.trim_end())
        .filter(|r| !r.is_empty() && *r != "ready")
        .collect::<Vec<_>>()
        .join("\n")
}

type Decisions = Rc<RefCell<Vec<ConfirmEvent>>>;

/// Asks the close pane question in `handle`; its answers go to the list.
fn ask(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> Decisions {
    let decisions: Decisions = Rc::default();
    let record = decisions.clone();
    let asked = handle
        .update(cx, |root, window, cx| {
            let copy = copy_for(ConfirmKind::ClosePane, &[]);
            root.confirm_close(
                copy,
                move |event, _, _, _| record.borrow_mut().push(event),
                window,
                cx,
            )
        })
        .expect("window open");
    assert!(asked, "the dialog did not open");
    let mut vcx = visual(cx, handle);
    draw(&mut vcx);
    decisions
}

fn dialog_up(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> bool {
    handle
        .update(cx, |root, _, _| root.confirm().is_some())
        .expect("window open")
}

fn focused(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> Option<String> {
    handle
        .update(cx, |root, window, cx| {
            root.confirm()
                .and_then(|c| c.read(cx).focused_control(window))
                .map(|s| s.to_string())
        })
        .expect("window open")
}

fn decided(confirmed: bool, dont_ask_again: bool) -> ConfirmEvent {
    ConfirmEvent::Decided {
        confirmed,
        dont_ask_again,
    }
}

/// Two windows, both ready: A behind, B in front.
async fn two_windows(
    cx: &mut TestAppContext,
) -> (
    (WindowHandle<KimboWindow>, Entity<TerminalView>),
    (WindowHandle<KimboWindow>, Entity<TerminalView>),
) {
    install(cx, Some(MOUSE_SCRIPT));
    let a = open(cx).await;
    let b = open(cx).await;
    activate(cx, b);
    let (va, vb) = (front_view(cx, a), front_view(cx, b));
    wait_ready(cx, &va);
    wait_ready(cx, &vb);
    ((a, va), (b, vb))
}

/// Focus starts on Cancel, so a reflexive Enter cancels. Typing while it
/// shows never reaches the terminal behind; the other window never sees a
/// dialog.
#[gpui::test]
async fn focus_starts_on_cancel_and_enter_cancels(cx: &mut TestAppContext) {
    let ((a, va), (b, vb)) = two_windows(cx).await;
    let decisions = ask(cx, b);
    assert_eq!(focused(cx, b).as_deref(), Some("Cancel"));
    assert!(!dialog_up(cx, a), "the other window shows a dialog");

    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("x y z");
    assert!(dialog_up(cx, b), "typing answered the dialog");
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    assert_eq!(*decisions.borrow(), vec![decided(false, false)]);
    assert!(!dialog_up(cx, b), "the dialog stayed up");
    assert_eq!(reached_terminal(cx, &vb), "", "keys reached the terminal");
    assert_eq!(
        reached_terminal(cx, &va),
        "",
        "keys reached the other window"
    );

    // The control: with the dialog gone, the same key reaches the shell.
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("q");
    assert_eq!(
        reached_terminal(cx, &vb),
        "q",
        "the harness never sees keys"
    );
}

/// Tab moves from Cancel to the confirm button; Enter there confirms.
/// Shift-Tab from Cancel reaches the checkbox, Space ticks it, Tab, Tab
/// and Enter confirm with it ticked.
#[gpui::test]
async fn tab_to_confirm_then_enter(cx: &mut TestAppContext) {
    let ((a, va), (b, vb)) = two_windows(cx).await;
    let decisions = ask(cx, b);
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("tab");
    assert_eq!(focused(cx, b).as_deref(), Some("Close"));
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(*decisions.borrow(), vec![decided(true, false)]);
    assert!(!dialog_up(cx, b));

    let decisions = ask(cx, b);
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("shift-tab");
    assert_eq!(focused(cx, b).as_deref(), Some("Don't ask again"));
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("space");
    let ticked = b
        .update(cx, |root, _, cx| {
            root.confirm().map(|c| c.read(cx).dont_ask_again())
        })
        .expect("window open");
    assert_eq!(ticked, Some(true), "space did not tick the box");
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("tab");
    assert_eq!(focused(cx, b).as_deref(), Some("Cancel"));
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("tab enter");
    vcx.run_until_parked();
    assert_eq!(*decisions.borrow(), vec![decided(true, true)]);
    assert!(!dialog_up(cx, a));
    assert_eq!(reached_terminal(cx, &vb), "", "keys reached the terminal");
    assert_eq!(
        reached_terminal(cx, &va),
        "",
        "keys reached the other window"
    );
}

/// Escape cancels. A click on the scrim (over the terminal) cancels and
/// the terminal gets no mouse report; a click on the card does not answer.
#[gpui::test]
async fn escape_and_scrim_cancel(cx: &mut TestAppContext) {
    let ((a, va), (b, vb)) = two_windows(cx).await;
    let decisions = ask(cx, b);
    let mut vcx = visual(cx, b);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(*decisions.borrow(), vec![decided(false, false)]);
    assert!(!dialog_up(cx, b));

    let decisions = ask(cx, b);
    let mut vcx = visual(cx, b);
    let card = vcx.debug_bounds("confirm").expect("the card was drawn");
    // The card's own padding: no control there.
    vcx.simulate_click(
        point(card.origin.x + px(6.0), card.origin.y + px(6.0)),
        Modifiers::none(),
    );
    vcx.run_until_parked();
    assert!(
        decisions.borrow().is_empty(),
        "a click on the card answered"
    );
    assert!(dialog_up(cx, b));

    // Over the terminal, outside the card.
    let mut vcx = visual(cx, b);
    vcx.simulate_click(point(px(40.0), card.origin.y + px(4.0)), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(*decisions.borrow(), vec![decided(false, false)]);
    assert!(!dialog_up(cx, b));
    assert!(!dialog_up(cx, a));
    assert_eq!(
        reached_terminal(cx, &vb),
        "",
        "the click reached the terminal"
    );
    assert_eq!(
        reached_terminal(cx, &va),
        "",
        "the other window saw something"
    );

    // The control: with the dialog gone, the same click is reported.
    let mut vcx = visual(cx, b);
    vcx.simulate_click(point(px(40.0), card.origin.y + px(4.0)), Modifiers::none());
    vcx.run_until_parked();
    assert!(
        reached_terminal(cx, &vb).contains("^[[M"),
        "the harness never sees clicks"
    );
}

/// Waits until the shell's foreground job in `view` is `sleep`, by asking
/// the busy check itself (its answer is what the test is about).
fn busy_now(
    cx: &mut TestAppContext,
    handle: WindowHandle<KimboWindow>,
    tab_label: &str,
) -> Vec<BusyPane> {
    let label = tab_label.to_string();
    let task = handle
        .update(cx, |root, _, cx| {
            let panes = root.tabs().panes(root.tabs().active());
            let views: Vec<(PaneId, Entity<TerminalView>)> = panes
                .ids()
                .into_iter()
                .map(|id| (id, panes.view(id).expect("pane").clone()))
                .collect();
            let list: Vec<_> = views
                .iter()
                .map(|(id, view)| (*id, label.clone(), view.read(cx).pane()))
                .collect();
            busy_panes(list.into_iter(), cx)
        })
        .expect("window open");
    cx.run_until_parked();
    cx.foreground_executor().block_test(task)
}

/// Pane 1 runs `sleep 30`, pane 2 sits at its prompt: only pane 1 is busy.
/// The other window's idle pane is not.
#[gpui::test]
async fn busy_counts_real_foreground_jobs(cx: &mut TestAppContext) {
    install(cx, None);
    let a = open(cx).await;
    let b = open(cx).await;
    activate(cx, b);
    let first = b
        .update(cx, |root, _, _| root.tabs().panes(0).active())
        .expect("window open");
    b.update(cx, |root, window, cx| {
        root.split(SplitDirection::Right, window, cx)
    })
    .expect("window open");
    cx.run_until_parked();
    let ids = b
        .update(cx, |root, _, _| root.tabs().panes(0).ids())
        .expect("window open");
    assert_eq!(ids.len(), 2);

    // Shells at their prompt are idle.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(busy_now(cx, b, "t"), vec![]);

    let view = b
        .update(cx, |root, _, _| {
            root.tabs().panes(0).view(first).unwrap().clone()
        })
        .expect("window open");
    cx.update(|cx| view.read(cx).pane().write(b"sleep 30\n"));

    let deadline = Instant::now() + WAIT;
    let busy = loop {
        let busy = busy_now(cx, b, "t");
        if !busy.is_empty() || Instant::now() > deadline {
            break busy;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(
        busy,
        vec![BusyPane {
            pane: first,
            tab_label: "t".into()
        }]
    );
    assert_eq!(busy_now(cx, a, "other"), vec![], "the other window is busy");
}
