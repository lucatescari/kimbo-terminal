//! The close and quit confirm dialog and the busy check.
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

use gpui::{
    point, px, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext, WindowHandle,
};
use kimbo::confirm::{busy_panes, copy_for, BusyPane, ConfirmEvent, ConfirmKind};
use kimbo::engine::conformance::row_text;
use kimbo::panes::{PaneId, SplitDirection};
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

const WAIT: Duration = Duration::from_secs(10);

/// Mouse reporting on, every byte the program gets echoed (ESC as `^[`).
const MOUSE_SCRIPT: &str =
    "stty -icanon echo echoctl; printf '\\033[?1000hready\\n'; exec cat >/dev/null";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// Panes run `script` (`None`: an interactive `/bin/sh`).
fn install(cx: &mut TestAppContext, script: Option<&str>) {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-confirm-{}-{}",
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
        kimbo::init(cx);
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

use kimbo::{ClosePane, CloseWindow, Quit, QuitRequests, WindowControl, WindowControls};

/// Interactive shells, a settings store in the temp `HOME` (so `Don't ask
/// again` lands in the own ui-prefs.json), the quit counter and the
/// recording window seam. Returns the temp `HOME`.
fn install_live(cx: &mut TestAppContext) -> PathBuf {
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-close-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let home = home.canonicalize().expect("temp HOME resolves");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 80;
    launch.pane.rows = 24;
    launch.fit_to_window = false;
    cx.update(|cx| {
        kimbo::init(cx);
        kimbo::settings_apply::install(cx, Some(kimbo::data::DataPaths::for_home(&home)));
        cx.set_global(launch);
        cx.set_global(QuitRequests::default());
        cx.set_global(WindowControls::recording());
        cx.set_global(TempHome(home.clone()));
    });
    home
}

fn dispatch(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>, action: impl gpui::Action) {
    let mut vcx = visual(cx, handle);
    vcx.update(|window, cx| window.dispatch_action(action.boxed_clone(), cx));
    vcx.run_until_parked();
    draw(&mut vcx);
}

fn keys(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>, keys: &str) {
    let mut vcx = visual(cx, handle);
    vcx.simulate_keystrokes(keys);
    vcx.run_until_parked();
    draw(&mut vcx);
}

fn pane_count(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(cx, |root, _, _| {
            (0..root.tabs().len())
                .map(|ix| root.tabs().panes(ix).len())
                .sum()
        })
        .expect("window open")
}

/// The dialog's title and body, while one is up.
fn dialog_copy(
    cx: &mut TestAppContext,
    handle: WindowHandle<KimboWindow>,
) -> Option<(String, String)> {
    handle
        .update(cx, |root, _, cx| {
            root.confirm().map(|c| {
                let spec = c.read(cx).spec();
                (spec.title.to_string(), spec.body.to_string())
            })
        })
        .expect("window open")
}

fn dialog_id(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> Option<gpui::EntityId> {
    handle
        .update(cx, |root, _, _| root.confirm().map(|c| c.entity_id()))
        .expect("window open")
}

fn quits(cx: &mut TestAppContext) -> usize {
    cx.read(|cx| cx.global::<QuitRequests>().0)
}

fn closes(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> usize {
    cx.read(|cx| {
        cx.global::<WindowControls>()
            .calls_for(handle.into())
            .into_iter()
            .filter(|c| *c == WindowControl::Close)
            .count()
    })
}

/// The process is running (exists and is not a zombie).
fn alive(pid: u32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps runs");
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_string();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// Waits up to `within` for `pid` to end.
fn gone_within(pid: u32, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if !alive(pid) {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Runs `sleep 30` in the foreground of the focused pane of `handle`'s
/// tab in front and waits until the busy check sees it. Returns its pid.
fn start_sleep(
    cx: &mut TestAppContext,
    handle: WindowHandle<KimboWindow>,
    home: &std::path::Path,
    name: &str,
) -> u32 {
    let view = front_view(cx, handle);
    let pid_file = home.join(format!("{name}.pid"));
    let line = format!("sh -c 'echo $$ > {}; exec sleep 30'\n", pid_file.display());
    // The shell must be at its prompt first, or the line goes nowhere.
    std::thread::sleep(Duration::from_millis(300));
    cx.update(|cx| view.read(cx).pane().write(line.as_bytes()));
    let deadline = Instant::now() + WAIT;
    let pid = loop {
        cx.run_until_parked();
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "{name}: sleep never started");
        std::thread::sleep(Duration::from_millis(20));
    };
    loop {
        let busy = busy_now(cx, handle, name);
        if !busy.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "{name}: never busy");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(alive(pid));
    pid
}

fn split(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) {
    handle
        .update(cx, |root, window, cx| {
            root.split(SplitDirection::Right, window, cx)
        })
        .expect("window open");
    cx.run_until_parked();
}

fn name_tab(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>, name: &str) {
    handle
        .update(cx, |root, _, cx| {
            let ix = root.tabs().active();
            root.set_tab_names(ix, Some(name.into()), None, cx)
        })
        .expect("window open");
}

async fn two_live(
    cx: &mut TestAppContext,
) -> (
    PathBuf,
    WindowHandle<KimboWindow>,
    WindowHandle<KimboWindow>,
) {
    let home = install_live(cx);
    let a = open(cx).await;
    let b = open(cx).await;
    activate(cx, b);
    (home, a, b)
}

/// ⌘W in a split of idle shells closes the pane at once; the other window
/// is untouched.
#[gpui::test]
async fn idle_panes_close_without_asking(cx: &mut TestAppContext) {
    let (_home, a, b) = two_live(cx).await;
    split(cx, b);
    std::thread::sleep(Duration::from_millis(300));
    dispatch(cx, b, ClosePane);
    assert!(!dialog_up(cx, b), "an idle close asked");
    assert_eq!(pane_count(cx, b), 1, "the pane did not close");
    assert!(!dialog_up(cx, a));
    assert_eq!(pane_count(cx, a), 1);
}

/// `sleep 30` in the focused pane of a split: ⌘W asks "Close pane?";
/// Escape keeps the pane and its process.
#[gpui::test]
async fn busy_pane_asks_and_cancel_keeps_it(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    split(cx, b);
    let pid = start_sleep(cx, b, &home, "b");
    dispatch(cx, b, ClosePane);
    assert_eq!(
        dialog_copy(cx, b),
        Some((
            "Close pane?".into(),
            "A process is still running in this pane. Close it and terminate the process?".into()
        ))
    );
    assert_eq!(pane_count(cx, b), 2, "closed before the answer");
    assert!(!dialog_up(cx, a), "the other window asks");
    keys(cx, b, "escape");
    assert!(!dialog_up(cx, b));
    assert_eq!(pane_count(cx, b), 2, "cancel closed the pane");
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(pid), "cancel ended the process");
    assert_eq!(pane_count(cx, a), 1);
}

/// A12: the palette's Close tab asks too, with the tab copy.
#[gpui::test]
async fn palette_close_tab_asks_too(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    split(cx, b);
    start_sleep(cx, b, &home, "b");
    keys(cx, b, "cmd-k");
    let mut vcx = visual(cx, b);
    vcx.simulate_input("close tab");
    vcx.run_until_parked();
    keys(cx, b, "enter");
    assert_eq!(
        dialog_copy(cx, b),
        Some((
            "Close tab?".into(),
            "A process is still running in this tab. Close it and terminate the process?".into()
        ))
    );
    assert!(!dialog_up(cx, a));
    // Confirm: Tab to Close, Enter. The tab is the window's only one, so
    // the window closes.
    keys(cx, b, "tab enter");
    assert!(!dialog_up(cx, b));
    assert_eq!(closes(cx, b), 1, "the window's last tab did not close");
    assert_eq!(closes(cx, a), 0);
}

/// Two windows with a busy pane each (tabs a and b): Quit asks once, in
/// the window it was chosen in, naming both tabs; confirming quits once
/// and ends both processes.
#[gpui::test]
async fn quit_lists_busy_tabs(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    name_tab(cx, a, "a");
    name_tab(cx, b, "b");
    let pa = start_sleep(cx, a, &home, "a");
    let pb = start_sleep(cx, b, &home, "b");
    dispatch(cx, b, Quit);
    assert_eq!(
        dialog_copy(cx, b),
        Some((
            "Quit Kimbo?".into(),
            "2 panes across 2 tabs (a, b) are still running. Quit and terminate them?".into()
        ))
    );
    assert!(!dialog_up(cx, a), "a second dialog");
    assert_eq!(quits(cx), 0, "quit before the answer");
    keys(cx, b, "tab enter");
    assert_eq!(quits(cx), 1);
    assert!(
        gone_within(pa, Duration::from_millis(300)),
        "a's sleep lives"
    );
    assert!(
        gone_within(pb, Duration::from_millis(300)),
        "b's sleep lives"
    );
}

/// `Don't ask again` ticked and confirmed: the own ui-prefs.json says
/// `"confirmQuit": false`, and the next busy close (other window) does
/// not ask.
#[gpui::test]
async fn dont_ask_again_turns_the_pref_off(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    split(cx, b);
    start_sleep(cx, b, &home, "b");
    dispatch(cx, b, ClosePane);
    assert!(dialog_up(cx, b));
    keys(cx, b, "shift-tab space tab tab enter");
    assert!(!dialog_up(cx, b));
    assert_eq!(pane_count(cx, b), 1, "the confirmed close did not run");
    cx.update(|cx| kimbo::settings::store::flush_blocking(cx));
    let prefs: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(home.join("Library/Application Support/kimbo/ui-prefs.json"))
            .expect("ui-prefs.json"),
    )
    .expect("parses");
    // A fresh file has the wrapped shape.
    assert_eq!(prefs["prefs"]["confirmQuit"], serde_json::json!(false));

    activate(cx, a);
    split(cx, a);
    let pid = start_sleep(cx, a, &home, "a");
    dispatch(cx, a, ClosePane);
    assert!(!dialog_up(cx, a), "asked after Don't ask again");
    assert_eq!(pane_count(cx, a), 1);
    assert!(gone_within(pid, Duration::from_secs(2)));
}

/// Two commands pasted into macOS' old bash, which knows no bracketed
/// paste, ask first. `Don't ask again` ticked and confirmed: they run, the
/// own ui-prefs.json says `"confirmPaste": false`, and the other window
/// pastes without asking.
#[gpui::test]
async fn paste_question_can_be_turned_off(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    let runs = |cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>| {
        let view = front_view(cx, handle);
        let deadline = Instant::now() + WAIT;
        loop {
            cx.run_until_parked();
            let rows = screen(cx, &view);
            let has = |want: &str| rows.iter().any(|r| r.trim_end() == want);
            if has("first") && has("second") {
                return;
            }
            assert!(Instant::now() < deadline, "did not run: {rows:#?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let text = "echo fir''st\necho sec''ond\n";
    cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.into())));
    keys(cx, b, "cmd-v");
    let (title, body) = dialog_copy(cx, b).expect("asked");
    assert_eq!(title, "Paste 2 lines?");
    assert!(body.ends_with("It starts with: echo fir''st"), "{body}");
    assert!(!dialog_up(cx, a), "the other window asks");
    keys(cx, b, "shift-tab space tab tab enter");
    assert!(!dialog_up(cx, b));
    runs(cx, b);
    cx.update(|cx| kimbo::settings::store::flush_blocking(cx));
    let prefs: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(home.join("Library/Application Support/kimbo/ui-prefs.json"))
            .expect("ui-prefs.json"),
    )
    .expect("parses");
    assert_eq!(prefs["prefs"]["confirmPaste"], serde_json::json!(false));

    activate(cx, a);
    keys(cx, a, "cmd-v");
    assert!(!dialog_up(cx, a), "asked after Don't ask again");
    runs(cx, a);
}

/// With the pref off nothing asks: a busy ⌘W closes, Quit quits.
#[gpui::test]
async fn pref_off_never_asks(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    cx.update(|cx| kimbo::settings::update(cx, |s| s.prefs.confirm_quit = false));
    split(cx, b);
    let pid = start_sleep(cx, b, &home, "b");
    dispatch(cx, b, ClosePane);
    assert!(!dialog_up(cx, b));
    assert_eq!(pane_count(cx, b), 1);
    assert!(gone_within(pid, Duration::from_secs(2)));
    start_sleep(cx, a, &home, "a");
    dispatch(cx, b, Quit);
    assert!(!dialog_up(cx, b) && !dialog_up(cx, a));
    assert_eq!(quits(cx), 1);
}

/// Review Focus 3: ⌘Q, ⌘Q, ⌘W, the red light (and the other window's red
/// light) while the dialog shows: still the one dialog. Cancel keeps
/// everything. Then the busy process ends while the dialog shows and the
/// user confirms: the app quits once, no panic.
#[gpui::test]
async fn one_dialog_for_racing_requests(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    let pid = start_sleep(cx, b, &home, "b");
    dispatch(cx, b, Quit);
    let first = dialog_id(cx, b).expect("Quit asked");
    dispatch(cx, b, Quit);
    dispatch(cx, b, Quit);
    dispatch(cx, b, ClosePane);
    dispatch(cx, b, CloseWindow);
    dispatch(cx, a, CloseWindow);
    assert_eq!(dialog_id(cx, b), Some(first), "the dialog changed");
    assert!(!dialog_up(cx, a), "a second dialog in the other window");
    let mut vcx = visual(cx, b);
    assert!(vcx.debug_bounds("confirm").is_some(), "the card is drawn");
    keys(cx, b, "escape");
    assert!(!dialog_up(cx, b));
    assert_eq!(quits(cx), 0);
    assert_eq!(closes(cx, a) + closes(cx, b), 0, "a window closed");
    assert_eq!(pane_count(cx, b), 1);
    assert!(alive(pid));

    dispatch(cx, b, Quit);
    assert!(dialog_up(cx, b), "Quit no longer asks after a cancel");
    std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .expect("kill runs");
    assert!(gone_within(pid, Duration::from_secs(2)));
    keys(cx, b, "tab enter");
    assert_eq!(quits(cx), 1, "quit not exactly once");
    // The quit is under way (gpui's test platform never ends the app): a
    // late ⌘Q, once the ended shells are gone, neither quits again nor
    // asks.
    std::thread::sleep(Duration::from_millis(500));
    cx.run_until_parked();
    dispatch(cx, b, Quit);
    cx.run_until_parked();
    assert_eq!(quits(cx), 1, "a Quit after the quit quit again");
    assert!(!dialog_up(cx, b), "a Quit after the quit asked");
}

/// The red light on a busy window asks "Close window?"; confirming closes
/// only that window, the other keeps its pane and process.
#[gpui::test]
async fn red_light_on_busy_window_asks(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    name_tab(cx, b, "b");
    let pa = start_sleep(cx, a, &home, "a");
    start_sleep(cx, b, &home, "b");
    dispatch(cx, b, CloseWindow);
    assert_eq!(
        dialog_copy(cx, b),
        Some((
            "Close window?".into(),
            "A process is still running in b. Close this window and terminate it?".into()
        ))
    );
    assert_eq!(closes(cx, b), 0, "closed before the answer");
    keys(cx, b, "tab enter");
    assert_eq!(closes(cx, b), 1);
    assert_eq!(closes(cx, a), 0);
    assert!(!dialog_up(cx, a));
    assert_eq!(pane_count(cx, a), 1);
    assert!(alive(pa), "the other window's process ended");
}

fn tab_count(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(cx, |root, _, _| root.tabs().len())
        .expect("window open")
}

/// The x on a busy tab asks "Close tab?" like ⌘⇧W; cancel
/// keeps the tab and its process. The other window is untouched.
#[gpui::test]
async fn tab_close_button_on_busy_tab_asks(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    keys(cx, b, "cmd-t");
    assert_eq!(tab_count(cx, b), 2);
    let pid = start_sleep(cx, b, &home, "b");
    let mut vcx = visual(cx, b);
    draw(&mut vcx);
    // The new tab has grown in.
    vcx.executor()
        .advance_clock(kimbo::chrome::tab_motion::TAB_SLIDE + Duration::from_millis(20));
    vcx.run_until_parked();
    draw(&mut vcx);
    let close = vcx
        .debug_bounds("tab-close-1")
        .expect("the close button of the tab in front is drawn");
    vcx.simulate_click(close.center(), Modifiers::none());
    vcx.run_until_parked();
    draw(&mut vcx);
    assert_eq!(
        dialog_copy(cx, b),
        Some((
            "Close tab?".into(),
            "A process is still running in this tab. Close it and terminate the process?".into()
        ))
    );
    assert_eq!(tab_count(cx, b), 2, "the x closed the tab before asking");
    assert!(!dialog_up(cx, a), "the other window asks");
    keys(cx, b, "escape");
    assert!(!dialog_up(cx, b));
    assert_eq!(tab_count(cx, b), 2, "cancel closed the tab");
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(pid), "cancel ended the process");
    assert_eq!(tab_count(cx, a), 1);
}

/// A close macOS starts on a busy window (the window's own
/// close request, not Kimbo's red light) is refused and asks "Close
/// window?"; while the question shows, a second request is refused too.
/// Confirming closes only that window.
#[gpui::test]
async fn os_close_on_busy_window_asks(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    name_tab(cx, b, "b");
    let pa = start_sleep(cx, a, &home, "a");
    start_sleep(cx, b, &home, "b");
    let mut vcx = visual(cx, b);
    let closed = vcx.simulate_close();
    vcx.run_until_parked();
    draw(&mut vcx);
    assert!(!closed, "macOS was let close a busy window");
    assert_eq!(
        dialog_copy(cx, b),
        Some((
            "Close window?".into(),
            "A process is still running in b. Close this window and terminate it?".into()
        ))
    );
    let first = dialog_id(cx, b);
    let mut vcx = visual(cx, b);
    assert!(!vcx.simulate_close(), "a second request closed the window");
    vcx.run_until_parked();
    assert_eq!(dialog_id(cx, b), first, "the dialog changed");
    assert_eq!(closes(cx, b), 0, "closed before the answer");
    keys(cx, b, "tab enter");
    assert_eq!(closes(cx, b), 1);
    assert_eq!(closes(cx, a), 0);
    assert!(!dialog_up(cx, a));
    assert!(alive(pa), "the other window's process ended");

    // The control: once its program ended, the other window lets macOS
    // close it at once, without a question.
    std::process::Command::new("kill")
        .args(["-9", &pa.to_string()])
        .status()
        .expect("kill runs");
    assert!(gone_within(pa, Duration::from_secs(2)));
    std::thread::sleep(Duration::from_millis(300));
    activate(cx, a);
    let mut vcx = visual(cx, a);
    assert!(vcx.simulate_close(), "an idle window did not close");
    vcx.run_until_parked();
    assert!(!dialog_up(cx, a), "an idle window asked");
}

/// A quit asked while Settings is open: the dialog stays up once
/// everything settled (Settings' focus leaving must not end it), and
/// confirming quits. Settings closed first, so the question owns the keys.
#[gpui::test]
async fn quit_over_settings_stays_and_confirms(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    start_sleep(cx, b, &home, "b");
    b.update(cx, |root, window, cx| root.open_settings(None, window, cx))
        .expect("window open");
    let mut vcx = visual(cx, b);
    draw(&mut vcx);
    keys(cx, b, "cmd-q");
    cx.run_until_parked();
    let mut vcx = visual(cx, b);
    draw(&mut vcx);
    assert_eq!(
        dialog_copy(cx, b).map(|(title, _)| title),
        Some("Quit Kimbo?".into()),
        "the question went away by itself"
    );
    assert_eq!(quits(cx), 0, "quit before the answer");
    assert!(!dialog_up(cx, a));
    keys(cx, b, "tab enter");
    assert_eq!(quits(cx), 1, "confirming did not quit");
}

/// ⌘W with the palette open on a busy pane of a split: the question
/// stays up once everything settled, and confirming closes the pane.
#[gpui::test]
async fn close_over_palette_stays_and_confirms(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    split(cx, b);
    start_sleep(cx, b, &home, "b");
    keys(cx, b, "cmd-k");
    let open = b
        .update(cx, |root, _, _| root.palette().is_some())
        .expect("window open");
    assert!(open, "the palette did not open");
    keys(cx, b, "cmd-w");
    cx.run_until_parked();
    let mut vcx = visual(cx, b);
    draw(&mut vcx);
    assert_eq!(
        dialog_copy(cx, b).map(|(title, _)| title),
        Some("Close pane?".into()),
        "the question went away by itself"
    );
    assert_eq!(pane_count(cx, b), 2, "closed before the answer");
    assert!(!dialog_up(cx, a));
    keys(cx, b, "tab enter");
    assert!(!dialog_up(cx, b));
    assert_eq!(pane_count(cx, b), 1, "confirming did not close the pane");
}

/// A click on a pane while the window was behind another app leaves its
/// dialogs up but takes their keys. Coming back to the front, the dialog
/// on top gets them back: the welcome over Settings, then Settings, then
/// a question over a welcome that opened under it. The other window's
/// keys stay in its pane.
#[gpui::test]
async fn the_dialog_on_top_takes_the_keys_back(cx: &mut TestAppContext) {
    let ((a, va), (b, vb)) = two_windows(cx).await;
    a.update(cx, |_, window, cx| {
        let pane = va.read(cx).focus_handle().clone();
        window.focus(&pane, cx);
    })
    .expect("window open");
    let away_and_back = |cx: &mut TestAppContext| {
        let mut vcx = visual(cx, b);
        vcx.deactivate_window();
        vcx.update(|window, cx| {
            let pane = vb.read(cx).focus_handle().clone();
            window.focus(&pane, cx);
        });
        draw(&mut vcx);
        assert!(vcx.update(|window, cx| vb.read(cx).focus_handle().is_focused(window)));
        activate(cx, b);
        draw(&mut visual(cx, b));
        b.update(cx, |root, window, cx| {
            let within = |f: gpui::FocusHandle| f.contains_focused(window, cx);
            [
                ("confirm", root.confirm().map(|v| v.focus_handle(cx))),
                ("welcome", root.welcome().map(|v| v.focus_handle(cx))),
                ("settings", root.settings_view().map(|v| v.focus_handle(cx))),
            ]
            .into_iter()
            .find_map(|(name, focus)| focus.is_some_and(within).then_some(name))
        })
        .expect("window open")
    };

    b.update(cx, |root, window, cx| {
        root.open_settings(None, window, cx);
        root.show_welcome(window, cx);
    })
    .expect("window open");
    draw(&mut visual(cx, b));
    assert_eq!(away_and_back(cx), Some("welcome"));

    b.update(cx, |root, window, cx| root.close_welcome(window, cx))
        .expect("window open");
    assert_eq!(away_and_back(cx), Some("settings"));

    b.update(cx, |root, window, cx| root.close_settings(window, cx))
        .expect("window open");
    ask(cx, b);
    visual(cx, b).deactivate_window();
    b.update(cx, |root, window, cx| root.show_welcome(window, cx))
        .expect("window open");
    assert_eq!(away_and_back(cx), Some("confirm"));
    assert!(dialog_up(cx, b), "the question stays up");

    let a_keeps = a.update(cx, |_, window, cx| {
        va.read(cx).focus_handle().is_focused(window)
    });
    assert!(a_keeps.expect("window open"), "the other window's pane");
}

/// A quit asked in window A, then A goes by a path that skips the
/// question (removed outright): the pending quit goes with it, so ⌘Q in
/// window B still works (B is idle: it quits).
#[gpui::test]
async fn quit_pending_ends_with_its_window(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    activate(cx, a);
    start_sleep(cx, a, &home, "a");
    dispatch(cx, a, Quit);
    assert!(dialog_up(cx, a), "Quit did not ask in A");
    a.update(cx, |_, window, _| window.remove_window())
        .expect("window open");
    cx.run_until_parked();
    assert!(a.update(cx, |_, _, _| ()).is_err(), "A is still open");
    activate(cx, b);
    dispatch(cx, b, Quit);
    assert!(
        quits(cx) == 1 || dialog_up(cx, b),
        "Quit in B was dropped: quits {}, no question",
        quits(cx)
    );
}

/// While a close question shows, the window's own shortcuts behind it do
/// nothing: ⌘D adds no split, ⌘T no tab, ⌘K opens no palette, and the
/// question stays. A tab menu that was open closes under it. The
/// dialog's own keys still work (Escape cancels).
#[gpui::test]
async fn window_shortcuts_wait_behind_the_question(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    split(cx, b);
    start_sleep(cx, b, &home, "b");
    let mut vcx = visual(cx, b);
    draw(&mut vcx);
    let tab = vcx
        .debug_bounds("tab-0")
        .expect("the tab is drawn")
        .center();
    vcx.simulate_event(gpui::MouseDownEvent {
        position: tab,
        modifiers: Modifiers::none(),
        button: gpui::MouseButton::Right,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_mouse_up(tab, gpui::MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    let menu = b
        .update(cx, |root, _, _| root.tab_menu().is_some())
        .expect("window open");
    assert!(menu, "the tab menu did not open");

    dispatch(cx, b, ClosePane);
    let first = dialog_id(cx, b).expect("the close asked");
    let menu = b
        .update(cx, |root, _, _| root.tab_menu().is_some())
        .expect("window open");
    assert!(!menu, "the tab menu stayed open over the question");
    let mut vcx = visual(cx, b);
    assert!(
        vcx.debug_bounds("tab-menu").is_none(),
        "the tab menu is drawn over the question"
    );

    keys(cx, b, "cmd-d");
    keys(cx, b, "cmd-t");
    keys(cx, b, "cmd-k");
    dispatch(cx, b, kimbo::CheckForUpdates);
    let settings = b
        .update(cx, |root, _, _| root.settings_view().is_some())
        .expect("window open");
    assert!(!settings, "Settings opened behind the question");
    assert_eq!(pane_count(cx, b), 2, "a split opened behind the question");
    assert_eq!(tab_count(cx, b), 1, "a tab opened behind the question");
    let palette = b
        .update(cx, |root, _, _| root.palette().is_some())
        .expect("window open");
    assert!(!palette, "the palette opened behind the question");
    assert_eq!(
        dialog_id(cx, b),
        Some(first),
        "the question changed or went"
    );
    assert!(!dialog_up(cx, a));
    assert_eq!(pane_count(cx, a), 1);

    keys(cx, b, "escape");
    assert!(!dialog_up(cx, b), "Escape no longer cancels");
    assert_eq!(pane_count(cx, b), 2);
    // The control: with the question gone, ⌘D splits.
    keys(cx, b, "cmd-d");
    assert_eq!(pane_count(cx, b), 3, "the harness never sends ⌘D");
}

/// Quit with no Kimbo window in front (the app-level handler) on a busy
/// pane: the question shows in a window, and that window comes to the
/// front, so the user sees it.
#[gpui::test]
async fn app_quit_brings_the_question_to_the_front(cx: &mut TestAppContext) {
    let (home, a, b) = two_live(cx).await;
    activate(cx, a);
    start_sleep(cx, a, &home, "a");
    activate(cx, b);
    let mut vcx = visual(cx, b);
    vcx.deactivate_window();
    assert_eq!(
        cx.update(|cx| cx.active_window()),
        None,
        "a window in front"
    );
    cx.update(|cx| cx.dispatch_action(&Quit));
    cx.run_until_parked();
    let asked = [a, b]
        .into_iter()
        .find(|w| dialog_up(cx, *w))
        .expect("the app-level Quit did not ask");
    assert_eq!(quits(cx), 0, "quit before the answer");
    assert_eq!(
        cx.update(|cx| cx.active_window()),
        Some(asked.into()),
        "the window with the question is not in front"
    );
}
