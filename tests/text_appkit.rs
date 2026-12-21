//! Selection, copy and find through AppKit, on a real window.
//!
//! Each key is a key down `NSEvent` built by `keyEventWithType:` for the
//! real window and handed to `-[NSApplication sendEvent:]` in this process
//! (`support::ime::press_key`): it takes the route a typed key takes, past
//! the menu bar's key equivalents and gpui's keymap. The Edit menu is read
//! from the real `NSApp.mainMenu` after `-[NSMenu update]`, as opening it
//! validates its items. Nothing is posted to the OS: no `CGEventPost`, no
//! System Events.
//!
//! No test writes the general pasteboard (it is the user's clipboard):
//! the ⌘C test only reads its `changeCount`.
//!
//! Every pane prints what its setup prints, then runs `stty raw -echo;
//! cat > out-<pid>` (`<pid>` is the pane's shell), so each file holds every
//! byte that reached that pane's program through its PTY.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. The tests run one after another inside one app, windows
//! are removed between tests, and a watchdog ends the process with a
//! failure after [`TIMEOUT`]. Pass a substring to run only matching tests.

mod support;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, Entity, WindowHandle};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_app_kit::NSWindow;
use objc2_foundation::NSString;

use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};
use kimbo_core::text::select::SelectionMode;
use kimbo_core::text::GridPoint;
use support::ime;

/// Hard limit for the whole run.
const TIMEOUT: Duration = Duration::from_secs(120);
/// Limit for one wait (a window opening, a program starting).
const WAIT: Duration = Duration::from_secs(10);
/// How long a key gets to act (and a second dispatch to show) before the
/// state is read.
const SETTLE_MS: u64 = 300;

/// `NSEventModifierFlagCommand`.
const CMD: usize = 1 << 20;

/// macOS virtual key codes (`kVK_*`).
const KEY_A: u16 = 0;
const KEY_C: u16 = 8;
const KEY_F: u16 = 3;
const KEY_ESCAPE: u16 = 53;

const TESTS: [&str; 4] = [
    "copy_menu_follows_the_selection",
    "cmd_c_without_selection_writes_nothing",
    "cmd_f_and_escape_through_appkit",
    "cmd_a_through_appkit_selects_all",
];

type TestResult = Result<(), String>;

fn closed(e: impl std::fmt::Display) -> String {
    format!("window closed: {e}")
}

async fn wait(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

/// Polls `check` every 20 ms until it holds, for at most [`WAIT`].
async fn wait_for(
    cx: &mut AsyncApp,
    what: &str,
    mut check: impl FnMut(&mut AsyncApp) -> bool,
) -> TestResult {
    let deadline = Instant::now() + WAIT;
    loop {
        if check(cx) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("timed out after {WAIT:?} waiting for {what}"));
        }
        wait(cx, 20).await;
    }
}

fn expect_eq<T: PartialEq + std::fmt::Debug>(got: T, want: T, what: &str) -> TestResult {
    if got == want {
        Ok(())
    } else {
        Err(format!("{what}: got {got:?}, expected {want:?}"))
    }
}

/// The folder every pane of one test records into: `ready-<pid>` once
/// its tty is raw, `out-<pid>` every byte its program read.
struct Probe {
    dir: PathBuf,
}

impl Probe {
    fn new(name: &str) -> Self {
        let dir = support::test_home("text-appkit-probes").join(name);
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).expect("probe directory");
        Probe { dir }
    }

    /// The pane's program: prints `setup` (cooked tty), then records.
    fn script(&self, setup: &str) -> String {
        format!(
            "cd '{}' || exit 1; {setup} stty raw -echo; : > ready-$PPID; exec cat > out-$PPID",
            self.dir.display()
        )
    }

    fn ready(&self, pid: u32) -> bool {
        self.dir.join(format!("ready-{pid}")).exists()
    }

    /// What the program of the pane whose shell is `pid` has read.
    fn read(&self, pid: u32) -> Vec<u8> {
        std::fs::read(self.dir.join(format!("out-{pid}"))).unwrap_or_default()
    }

    /// Every `out-*` file that is not empty, with its bytes.
    fn non_empty(&self) -> Vec<(String, Vec<u8>)> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("out-") {
                continue;
            }
            let bytes = std::fs::read(entry.path()).unwrap_or_default();
            if !bytes.is_empty() {
                found.push((name, bytes));
            }
        }
        found
    }

    /// Fails unless no program has read anything, after [`SETTLE_MS`].
    async fn expect_all_empty(&self, cx: &mut AsyncApp, after: &str) -> TestResult {
        wait(cx, SETTLE_MS).await;
        let got = self.non_empty();
        if got.is_empty() {
            return Ok(());
        }
        let list: Vec<String> = got
            .iter()
            .map(|(name, bytes)| {
                format!(
                    "{name}: {} ({bytes:02x?})",
                    String::from_utf8_lossy(bytes).escape_debug()
                )
            })
            .collect();
        Err(format!(
            "after {after} the programs received bytes, expected none: {}",
            list.join("; ")
        ))
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

/// One real window whose pane runs `probe`'s recorder.
struct Win {
    window: WindowHandle<KimboWindow>,
    ns_window: Retained<NSWindow>,
    probe: Probe,
}

impl Win {
    /// Opens a window whose program first prints what `setup` prints.
    async fn open_with(cx: &mut AsyncApp, name: &str, setup: &str) -> Result<Win, String> {
        let probe = Probe::new(name);
        let script = probe.script(setup);
        let home = support::test_home(name);
        cx.update(|cx| {
            let mut launch = TerminalLaunch::isolated_sh(home);
            launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script]);
            cx.set_global(launch);
        });
        let window = cx
            .update(open_main_window)
            .await
            .map_err(|e| format!("main window did not open: {e:#}"))?;
        make_key(cx, window).await?;
        let ns_window = window
            .update(cx, |_, window, _| support::appkit::ns_window(window))
            .map_err(closed)??;
        let win = Win {
            window,
            ns_window,
            probe,
        };
        let pid = win.pid(cx)?;
        let probe = &win.probe;
        wait_for(cx, &format!("the program of {pid} to start"), |_| {
            probe.ready(pid)
        })
        .await?;
        Ok(win)
    }

    async fn make_key(&self, cx: &mut AsyncApp) -> TestResult {
        make_key(cx, self.window).await
    }

    fn press(&self, code: u16, chars: &str, modifiers: usize) {
        ime::press_key(&self.ns_window, code, chars, modifiers);
    }

    fn terminal(&self, cx: &mut AsyncApp) -> Result<Entity<TerminalView>, String> {
        self.window
            .update(cx, |root, _, _| root.terminal().cloned())
            .map_err(closed)?
            .ok_or_else(|| "the window has no terminal".to_string())
    }

    /// The shell pid of the front pane.
    fn pid(&self, cx: &mut AsyncApp) -> Result<u32, String> {
        self.window
            .update(cx, |root, _, _| {
                let tabs = root.tabs();
                let ix = tabs.active();
                let id = tabs.panes(ix).active();
                tabs.pane_info_for(ix, id).map(|i| i.pid)
            })
            .map_err(closed)?
            .ok_or_else(|| "the front pane has no shell".to_string())
    }

    /// Whether the front pane holds the keys.
    fn pane_has_keys(&self, cx: &mut AsyncApp) -> Result<bool, String> {
        self.window
            .update(cx, |root, window, cx| {
                root.terminal()
                    .is_some_and(|v| v.read(cx).focus_handle().is_focused(window))
            })
            .map_err(closed)
    }

    /// The find bar is open, and whether its field holds the keys.
    fn find_state(&self, cx: &mut AsyncApp) -> Result<(bool, bool), String> {
        self.window
            .update(cx, |root, window, cx| {
                let field_focused = root.find_bar().is_some_and(|bar| {
                    gpui::Focusable::focus_handle(bar.read(cx), cx).is_focused(window)
                });
                (root.find_open(), field_focused)
            })
            .map_err(closed)
    }

    /// The rows the front pane drew last.
    fn shown(&self, cx: &mut AsyncApp) -> Result<Vec<String>, String> {
        let view = self.terminal(cx)?;
        Ok(view.read_with(cx, |v, _| v.visible_text()))
    }
}

/// Activates `window` and waits until it is active (key).
async fn make_key(cx: &mut AsyncApp, window: WindowHandle<KimboWindow>) -> TestResult {
    // Closing the previous test's window can leave the app inactive, and
    // a window of an inactive app never becomes key.
    cx.update(|cx| cx.activate(true));
    window
        .update(cx, |_, window, _| window.activate_window())
        .map_err(closed)?;
    wait_for(cx, "the window to become active", |cx| {
        window
            .update(cx, |_, window, _| window.is_window_active())
            .unwrap_or(false)
    })
    .await
}

// AppKit objects read with plain messages (main thread only).

fn ns_app() -> Retained<AnyObject> {
    let class = AnyClass::get(c"NSApplication").expect("NSApplication class");
    // SAFETY: AppKit class method; main thread.
    unsafe { msg_send![class, sharedApplication] }
}

/// Whether the Edit menu's item `title` is enabled after the menu
/// validated its items (`-[NSMenu update]` runs `validateMenuItem:`, as
/// opening the menu does).
fn edit_item_enabled(title: &str) -> Result<bool, String> {
    let app = ns_app();
    // SAFETY: AppKit getters on objects AppKit owns; main thread.
    unsafe {
        let main: Option<Retained<AnyObject>> = msg_send![&*app, mainMenu];
        let main = main.ok_or("NSApp has no mainMenu")?;
        let edit = NSString::from_str("Edit");
        let item: Option<Retained<AnyObject>> = msg_send![&*main, itemWithTitle: &*edit];
        let item = item.ok_or("no top-level menu Edit")?;
        let menu: Option<Retained<AnyObject>> = msg_send![&*item, submenu];
        let menu = menu.ok_or("Edit has no submenu")?;
        let _: () = msg_send![&*menu, update];
        let wanted = NSString::from_str(title);
        let item: Option<Retained<AnyObject>> = msg_send![&*menu, itemWithTitle: &*wanted];
        let item = item.ok_or_else(|| format!("Edit has no item {title:?}"))?;
        let enabled: Bool = msg_send![&*item, isEnabled];
        Ok(enabled.as_bool())
    }
}

/// `NSPasteboard.generalPasteboard.changeCount`: read only, it never
/// writes the pasteboard.
fn pasteboard_change_count() -> isize {
    let class = AnyClass::get(c"NSPasteboard").expect("NSPasteboard class");
    // SAFETY: AppKit class method and getter; main thread.
    unsafe {
        let board: Retained<AnyObject> = msg_send![class, generalPasteboard];
        msg_send![&*board, changeCount]
    }
}

/// The real Edit menu: Copy is disabled with nothing selected and enabled
/// once a word is selected; Select All is enabled either way. Clearing the
/// selection disables Copy again.
async fn copy_menu_follows_the_selection(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open_with(cx, "copy_menu_follows_the_selection", "echo hello;").await?;
    wait_for(cx, "the pane to show hello", |cx| {
        win.shown(cx)
            .map(|rows| rows.iter().any(|r| r == "hello"))
            .unwrap_or(false)
    })
    .await?;
    win.make_key(cx).await?;
    expect_eq(win.pane_has_keys(cx)?, true, "setup: the pane has the keys")?;
    expect_eq(
        edit_item_enabled("Copy")?,
        false,
        "Edit > Copy with no selection",
    )?;
    expect_eq(
        edit_item_enabled("Select All")?,
        true,
        "Edit > Select All with no selection",
    )?;

    let view = win.terminal(cx)?;
    let row = view.read_with(cx, |v, _| {
        v.visible_text().iter().position(|r| r == "hello")
    });
    let row = row.ok_or("hello is not on screen")? as isize;
    view.update(cx, |v, cx| {
        v.select(
            GridPoint { y: row, col: 0 },
            GridPoint { y: row, col: 4 },
            SelectionMode::Cell,
            cx,
        )
    });
    wait(cx, 100).await;
    expect_eq(
        view.read_with(cx, |v, _| v.selection_text()),
        Some("hello".to_string()),
        "setup: the selected text",
    )?;
    expect_eq(
        edit_item_enabled("Copy")?,
        true,
        "Edit > Copy with hello selected",
    )?;
    expect_eq(
        edit_item_enabled("Select All")?,
        true,
        "Edit > Select All with hello selected",
    )?;

    view.update(cx, |v, cx| v.clear_selection(cx));
    wait(cx, 100).await;
    expect_eq(
        edit_item_enabled("Copy")?,
        false,
        "Edit > Copy after the selection was cleared",
    )?;
    win.probe
        .expect_all_empty(cx, "reading the Edit menu")
        .await
}

/// ⌘C with nothing selected leaves the general pasteboard's change count
/// as it was (read only), and sends nothing to the program.
async fn cmd_c_without_selection_writes_nothing(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open_with(cx, "cmd_c_without_selection_writes_nothing", "echo hello;").await?;
    win.make_key(cx).await?;
    let view = win.terminal(cx)?;
    expect_eq(
        view.read_with(cx, |v, _| v.has_selection()),
        false,
        "setup: nothing selected",
    )?;
    let before = pasteboard_change_count();
    win.press(KEY_C, "c", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(
        pasteboard_change_count(),
        before,
        "the general pasteboard's change count after ⌘C",
    )?;
    expect_eq(win.pane_has_keys(cx)?, true, "the pane has the keys")?;
    win.probe.expect_all_empty(cx, "⌘C").await
}

/// ⌘F opens the find bar with the keys in its field; Escape closes it and
/// gives the keys back to the pane, sending nothing; a second Escape then
/// reaches the program as one ESC byte.
async fn cmd_f_and_escape_through_appkit(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open_with(cx, "cmd_f_and_escape_through_appkit", "").await?;
    let pid = win.pid(cx)?;
    win.make_key(cx).await?;
    expect_eq(win.find_state(cx)?, (false, false), "setup: find bar")?;

    win.press(KEY_F, "f", CMD);
    wait_for(cx, "the find bar to open after ⌘F", |cx| {
        win.find_state(cx).map(|s| s.0).unwrap_or(false)
    })
    .await?;
    wait(cx, 100).await;
    expect_eq(
        win.find_state(cx)?,
        (true, true),
        "find bar open, its field holding the keys, after ⌘F",
    )?;
    expect_eq(win.pane_has_keys(cx)?, false, "the pane's keys after ⌘F")?;
    win.probe.expect_all_empty(cx, "⌘F").await?;

    win.press(KEY_ESCAPE, "\u{1b}", 0);
    wait_for(cx, "the find bar to close after Escape", |cx| {
        win.find_state(cx).map(|s| !s.0).unwrap_or(false)
    })
    .await?;
    wait(cx, 100).await;
    expect_eq(win.find_state(cx)?, (false, false), "find bar after Escape")?;
    expect_eq(win.pane_has_keys(cx)?, true, "the pane's keys after Escape")?;
    win.probe
        .expect_all_empty(cx, "Escape in the find bar")
        .await?;

    win.press(KEY_ESCAPE, "\u{1b}", 0);
    let probe = &win.probe;
    wait_for(cx, "the program to read ESC", |_| {
        !probe.read(pid).is_empty()
    })
    .await?;
    wait(cx, SETTLE_MS).await;
    expect_eq(
        win.probe.read(pid),
        b"\x1b".to_vec(),
        "what the program read after the second Escape",
    )?;
    expect_eq(
        win.find_state(cx)?.0,
        false,
        "find bar after the second Escape",
    )
}

/// ⌘A in a pane with history selects everything: the oldest history row's
/// first cell to the bottom row's last, and the selected text runs from the
/// first printed line to the last. Nothing reaches the program.
async fn cmd_a_through_appkit_selects_all(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open_with(cx, "cmd_a_through_appkit_selects_all", "seq 1 100;").await?;
    wait_for(cx, "the pane to show line 100", |cx| {
        win.shown(cx)
            .map(|rows| rows.iter().any(|r| r == "100"))
            .unwrap_or(false)
    })
    .await?;
    win.make_key(cx).await?;
    let view = win.terminal(cx)?;
    expect_eq(
        view.read_with(cx, |v, _| v.has_selection()),
        false,
        "setup: nothing selected",
    )?;

    win.press(KEY_A, "a", CMD);
    wait(cx, SETTLE_MS).await;
    let (history, rows, span, text) = view.read_with(cx, |v, _| {
        let engine = v.pane().engine();
        let history = engine.history_len();
        let rows = engine.size().1;
        let span = v.selection().and_then(|s| s.span(&**engine));
        drop(engine);
        (history, rows, span, v.selection_text())
    });
    if history == 0 {
        return Err("setup: the pane has no history".into());
    }
    let span = span.ok_or("nothing is selected after ⌘A")?;
    expect_eq(
        span.start,
        GridPoint {
            y: -(history as isize),
            col: 0,
        },
        "selection start after ⌘A",
    )?;
    expect_eq(span.end.y, rows as isize - 1, "selection end row after ⌘A")?;
    let text = text.ok_or("no selected text after ⌘A")?;
    let numbers: String = (1..=100).map(|n| format!("{n}\n")).collect();
    if !text.starts_with(&numbers) {
        return Err(format!(
            "the selected text does not start with 1 to 100: {:?}",
            &text[..text.len().min(400)]
        ));
    }
    expect_eq(win.pane_has_keys(cx)?, true, "the pane has the keys")?;
    win.probe.expect_all_empty(cx, "⌘A").await
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "copy_menu_follows_the_selection" => copy_menu_follows_the_selection(cx).await,
        "cmd_c_without_selection_writes_nothing" => {
            cmd_c_without_selection_writes_nothing(cx).await
        }
        "cmd_f_and_escape_through_appkit" => cmd_f_and_escape_through_appkit(cx).await,
        "cmd_a_through_appkit_selects_all" => cmd_a_through_appkit_selects_all(cx).await,
        other => Err(format!("unknown test {other}")),
    }
}

fn main() -> ExitCode {
    let selected = support::runner::Selection::from_args().select(&TESTS);
    if selected.is_empty() {
        return ExitCode::SUCCESS;
    }

    std::thread::spawn(|| {
        std::thread::sleep(TIMEOUT);
        eprintln!("text_appkit tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo::init(cx);
        support::isolate_shell(cx, "text_appkit");
        cx.activate(true);
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut failed = false;
            for name in selected {
                match run(name, cx).await {
                    Ok(()) => println!("test {name} ... ok"),
                    Err(message) => {
                        println!("test {name} ... FAILED\n  {message}");
                        failed = true;
                    }
                }
                // Let a failed test's windows go before the next opens.
                let windows = cx.update(|cx| cx.windows());
                for window in windows {
                    window
                        .update(cx, |_, window, _| window.remove_window())
                        .ok();
                }
                wait(cx, 200).await;
            }
            support::exit(if failed { 101 } else { 0 });
        })
        .detach();
    });
    unreachable!("gpui Application::run returned");
}
