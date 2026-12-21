//! App lifecycle on a real gpui `Application` (real `MacPlatform`): the app
//! quits when its last window closes and when Quit is chosen, and stays up
//! while another window is open.
//!
//! Each test ends (or must not end) the process, so the runner starts this
//! same binary once per test with `--child NAME` and reads the child's exit
//! status and output. A child proves the quit happened by printing
//! [`QUIT_MARKER`] from an `App::on_app_quit` observer, which gpui runs from
//! AppKit's `applicationWillTerminate:`, so only a real `NSApp terminate:`
//! prints it. A watchdog fails a child that is still running after
//! [`CHILD_TIMEOUT`]. Nothing is stubbed and no keystrokes are sent; the
//! actions are dispatched the way the menu and keyboard dispatch them.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. Pass a substring to run only matching tests.

mod support;

use std::io::Write as _;
use std::process::{Command, ExitCode};
use std::time::Duration;

use gpui::{App, AsyncApp, Subscription, WindowHandle};
use kimbo::{open_main_window, CloseWindow, KimboWindow, Quit};

use support::runner::Selection;

const QUIT_MARKER: &str = "kimbo-lifecycle: app quit";
const STILL_RUNNING_MARKER: &str = "kimbo-lifecycle: still running";
/// A busy Quit's child prints this once the question showed, before it
/// answers: an app that quit without asking never prints it.
const ASKED_MARKER: &str = "kimbo-lifecycle: quit asked";
const CHILD_TIMEOUT: Duration = Duration::from_secs(20);

const TESTS: [&str; 5] = [
    "closing_last_window_quits_the_app",
    "quit_action_quits_the_app",
    "closing_one_of_two_windows_keeps_the_app",
    "busy_quit_asks_then_quits_on_confirm",
    "busy_quit_cancel_keeps_the_app",
];

/// The tests whose child must stay up.
const KEEPS_RUNNING: [&str; 2] = [
    "closing_one_of_two_windows_keeps_the_app",
    "busy_quit_cancel_keeps_the_app",
];

fn watch_quit(cx: &mut App) -> Subscription {
    cx.on_app_quit(|_| {
        println!("{QUIT_MARKER}");
        std::io::stdout().flush().ok();
        async {}
    })
}

/// Prints how far the child got, so a run that hits the watchdog shows
/// the step it hung in.
fn step(what: &str) {
    println!("kimbo-lifecycle: step: {what}");
    std::io::stdout().flush().ok();
}

async fn wait(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn open(cx: &mut AsyncApp) -> WindowHandle<KimboWindow> {
    let window = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    step("window opened");
    window
        .update(cx, |_, window, _| window.activate_window())
        .expect("window open");
    wait(cx, 500).await;
    step("window settled");
    window
}

fn close(window: WindowHandle<KimboWindow>, cx: &mut AsyncApp) {
    // Same route as the red light and Window > Close: the CloseWindow
    // action, handled by the window, through the real (native) seam. ⌘W
    // on the last tab ends in the same seam.
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(CloseWindow), cx)
        })
        .expect("window open");
    step("close dispatched");
}

/// Runs `sleep 30` in the window's pane, dispatches Quit as ⌘Q does and
/// checks the confirm dialog came up (exit 6 if not), then answers it.
async fn busy_quit(window: WindowHandle<KimboWindow>, confirmed: bool, cx: &mut AsyncApp) {
    window
        .update(cx, |root, _, cx| {
            let view = root.tabs().active_view().expect("a pane").clone();
            view.read(cx).pane().write(b"sleep 30\n");
        })
        .expect("window open");
    wait(cx, 1500).await;
    // Twice, as the menu and the window dispatch it: the second arrives
    // while the question shows and must be dropped, not quit.
    cx.update(|cx| cx.dispatch_action(&Quit));
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(Quit), cx)
        })
        .expect("window open");
    wait(cx, 500).await;
    let dialog = window
        .update(cx, |root, _, _| root.confirm().cloned())
        .expect("window open");
    let Some(dialog) = dialog else {
        println!("no confirm dialog for a busy Quit");
        std::io::stdout().flush().ok();
        support::exit(6);
    };
    println!("{ASKED_MARKER}");
    std::io::stdout().flush().ok();
    cx.update(|cx| dialog.update(cx, |d, cx| d.answer(confirmed, cx)));
}

/// Runs inside the child process. Never returns.
fn child(name: &str) -> ! {
    let name = name.to_string();
    std::thread::spawn(|| {
        std::thread::sleep(CHILD_TIMEOUT);
        println!("{STILL_RUNNING_MARKER} after {CHILD_TIMEOUT:?}");
        std::io::stdout().flush().ok();
        support::exit(3);
    });
    // The app's own builder, so the quit mode under test is the app's.
    kimbo::application().run(move |cx| {
        kimbo::init(cx);
        support::isolate_shell(cx, "lifecycle");
        watch_quit(cx).detach();
        cx.activate(true);
        cx.spawn(async move |cx: &mut AsyncApp| match name.as_str() {
            "closing_last_window_quits_the_app" => {
                let window = open(cx).await;
                close(window, cx);
            }
            "quit_action_quits_the_app" => {
                let _window = open(cx).await;
                // What Kimbo > Quit Kimbo and ⌘Q dispatch.
                cx.update(|cx| cx.dispatch_action(&Quit));
            }
            "closing_one_of_two_windows_keeps_the_app" => {
                let a = open(cx).await;
                let _b = open(cx).await;
                close(a, cx);
                wait(cx, 2000).await;
                step("waited after the close");
                let open_windows = cx.update(|cx| cx.windows().len());
                println!("{STILL_RUNNING_MARKER} with {open_windows} window(s)");
                std::io::stdout().flush().ok();
                support::exit(if open_windows == 1 { 0 } else { 4 });
            }
            "busy_quit_asks_then_quits_on_confirm" => {
                let window = open(cx).await;
                busy_quit(window, true, cx).await;
            }
            "busy_quit_cancel_keeps_the_app" => {
                let window = open(cx).await;
                busy_quit(window, false, cx).await;
                wait(cx, 2000).await;
                let open_windows = cx.update(|cx| cx.windows().len());
                println!("{STILL_RUNNING_MARKER} with {open_windows} window(s)");
                std::io::stdout().flush().ok();
                support::exit(if open_windows == 1 { 0 } else { 4 });
            }
            other => {
                println!("unknown test {other}");
                support::exit(2);
            }
        })
        .detach();
    });
    // AppKit's terminate: exits the process itself; reaching here means
    // `run` returned without it.
    println!("gpui Application::run returned");
    support::exit(5);
}

/// Runs `name` in a child process; returns an error message on failure.
fn run_child(name: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("no test binary path: {e}"))?;
    let output = Command::new(exe)
        .args(["--child", name])
        .output()
        .map_err(|e| format!("could not start the child: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let quit = stdout.contains(QUIT_MARKER);
    let still_running = stdout.contains(STILL_RUNNING_MARKER);
    let status = output.status;
    let detail = || {
        format!(
            "exit status {status}\n  child stdout:\n{stdout}\n  child stderr (tail):\n{}",
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .rev()
                .take(15)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
        )
    };
    let expect_quit = !KEEPS_RUNNING.contains(&name);
    if name.starts_with("busy_quit") && !stdout.contains(ASKED_MARKER) {
        return Err(format!("{name}: Quit did not ask first\n  {}", detail()));
    }
    match (expect_quit, quit, still_running, status.success()) {
        (true, true, false, true) => Ok(()),
        (true, _, _, _) => Err(format!(
            "the app did not quit (quit observer ran: {quit}, still running: {still_running})\n  {}",
            detail()
        )),
        (false, false, true, true) => Ok(()),
        (false, _, _, _) => Err(format!(
            "{name}: the app quit or lost a window (quit observer ran: {quit})\n  {}",
            detail()
        )),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--child") {
        child(args.get(i + 1).map(String::as_str).unwrap_or(""));
    }
    let selected = Selection::from_args().select(&TESTS);
    let mut failed = false;
    for name in selected {
        match run_child(name) {
            Ok(()) => println!("test {name} ... ok"),
            Err(message) => {
                println!("test {name} ... FAILED\n  {message}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
