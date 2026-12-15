//! Settings through AppKit, on a real window: ⌘, through the menu's key
//! equivalent and the keymap, Escape for the listbox and the dialog, the
//! shortcut capture against the real menu bar, and typing into Settings.
//!
//! Each key is a key down `NSEvent` built for the real window and handed
//! to `-[NSApplication sendEvent:]` in this process
//! (`support::ime::press_key`), the route a typed key takes past the menu
//! bar's key equivalents and gpui's keymap. Nothing is posted to the OS.
//!
//! Every pane runs `stty raw -echo; cat > out-<pid>`, so each file holds
//! every byte that reached that pane's program through its PTY.
//!
//! `harness = false`: a real gpui `Application` must run on the main
//! thread. The tests run one after another in one app, as `keys_appkit`:
//! windows are removed and the keymap reset between tests, and a watchdog
//! ends the process after [`TIMEOUT`]. Pass a substring to run only
//! matching tests.

mod support;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, AppContext as _, AsyncApp, WindowHandle};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_app_kit::NSWindow;
use objc2_foundation::NSString;

use kimbo_next::keys::keymap;
use kimbo_next::look::widgets::probe;
use kimbo_next::settings_ui::SettingsPage;
use kimbo_next::{open_main_window, KimboWindow, QuitRequests, TerminalLaunch};
use support::ime;

/// Hard limit for the whole run.
const TIMEOUT: Duration = Duration::from_secs(180);
/// Limit for one wait.
const WAIT: Duration = Duration::from_secs(10);
/// How long a key gets to act before the state is read.
const SETTLE_MS: u64 = 300;

/// `NSEventModifierFlagCommand`, `...Option`.
const CMD: usize = 1 << 20;
const ALT: usize = 1 << 19;
/// What a real arrow key carries: the function and numeric pad flags.
const ARROW: usize = (1 << 23) | (1 << 21);

/// macOS virtual key codes (`kVK_*`).
const KEY_COMMA: u16 = 43;
const KEY_T: u16 = 17;
const KEY_W: u16 = 13;
const KEY_Q: u16 = 12;
const KEY_N: u16 = 45;
const KEY_A: u16 = 0;
const KEY_S: u16 = 1;
const KEY_D: u16 = 2;
const KEY_ESCAPE: u16 = 53;
const KEY_DOWN: u16 = 125;
const KEY_RETURN: u16 = 36;
const KEY_TAB: u16 = 48;

const OPEN_ON_LAUNCH: &str = "Open on launch";

const TESTS: [&str; 5] = [
    "cmd_comma_opens_and_closes_settings",
    "escape_closes_listbox_then_settings",
    "capture_through_appkit_runs_nothing",
    "capture_rebinds_the_real_menu_item",
    "typing_in_settings_reaches_no_shell",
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

/// The folder every pane of one test records into: `ready-<pid>` once its
/// tty is raw, `out-<pid>` every byte its program read.
struct Probe {
    dir: PathBuf,
}

impl Probe {
    fn new(name: &str) -> Self {
        let dir = support::test_home("settings-appkit-probes").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("probe directory");
        Probe { dir }
    }

    fn script(&self) -> String {
        format!(
            "cd '{}' || exit 1; stty raw -echo; : > ready-$PPID; exec cat > out-$PPID",
            self.dir.display()
        )
    }

    fn ready(&self, pid: u32) -> bool {
        self.dir.join(format!("ready-{pid}")).exists()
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
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One real window whose panes run `probe`'s recorder.
struct Win {
    window: WindowHandle<KimboWindow>,
    ns_window: Retained<NSWindow>,
    probe: Probe,
}

impl Win {
    async fn open(cx: &mut AsyncApp, name: &str) -> Result<Win, String> {
        let probe = Probe::new(name);
        let script = probe.script();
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
        win.wait_all_ready(cx).await?;
        Ok(win)
    }

    fn press(&self, code: u16, chars: &str, modifiers: usize) {
        ime::press_key(&self.ns_window, code, chars, modifiers);
    }

    fn tab_count(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        self.window
            .update(cx, |root, _, _| root.tabs().len())
            .map_err(closed)
    }

    fn pane_count(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        self.window
            .update(cx, |root, _, _| {
                let tabs = root.tabs();
                tabs.panes(tabs.active()).len()
            })
            .map_err(closed)
    }

    fn settings_open(&self, cx: &mut AsyncApp) -> Result<bool, String> {
        self.window
            .update(cx, |root, _, _| root.settings_view().is_some())
            .map_err(closed)
    }

    fn toasts(&self, cx: &mut AsyncApp) -> Result<Vec<String>, String> {
        self.window
            .update(cx, |root, _, _| {
                root.toasts().into_iter().map(|t| t.message).collect()
            })
            .map_err(closed)
    }

    /// Whether the focused pane of the tab in front holds the keys.
    fn pane_has_keys(&self, cx: &mut AsyncApp) -> Result<bool, String> {
        self.window
            .update(cx, |root, window, cx| {
                root.terminal()
                    .is_some_and(|v| v.read(cx).focus_handle().is_focused(window))
            })
            .map_err(closed)
    }

    /// The label of the Settings control that has the keys.
    fn focused_control(&self, cx: &mut AsyncApp) -> Result<Option<String>, String> {
        self.window
            .update(cx, |root, window, cx| {
                root.settings_view()
                    .and_then(|v| v.read(cx).focused_control(window, cx))
                    .map(|l| l.to_string())
            })
            .map_err(closed)
    }

    /// What the Keybinds row of `id` shows at the right (caps or the prompt).
    fn keybind_shown(&self, cx: &mut AsyncApp, id: &str) -> Result<String, String> {
        self.window
            .update(cx, |root, window, cx| {
                window.refresh();
                let view = root.settings_view().ok_or("Settings closed")?;
                view.read(cx)
                    .value_shown(&format!("keybind-{id}"), cx)
                    .ok_or_else(|| format!("row {id} not drawn"))
            })
            .map_err(closed)?
    }

    /// Whether the probed element `name` was laid out in a frame drawn now.
    fn drawn(&self, cx: &mut AsyncApp, name: &str) -> Result<bool, String> {
        probe::clear();
        let any: AnyWindowHandle = self.window.into();
        cx.update_window(any, |_, window, cx| {
            window.draw(cx).clear(cx);
            // A listbox is placed from the frame before: draw twice.
            window.draw(cx).clear(cx);
        })
        .map_err(closed)?;
        Ok(probe::bounds(self.window.window_id(), name).is_some())
    }

    /// Opens Settings at `page` (the dialog's own seam: the page, not the
    /// key, is what is under test here).
    fn open_settings(&self, cx: &mut AsyncApp, page: SettingsPage) -> TestResult {
        self.window
            .update(cx, |root, window, cx| {
                root.open_settings(Some(page), window, cx)
            })
            .map_err(closed)
    }

    /// Tabs until the control labelled `label` has the keys.
    async fn tab_to(&self, cx: &mut AsyncApp, label: &str) -> TestResult {
        for _ in 0..40 {
            if self.focused_control(cx)?.as_deref() == Some(label) {
                return Ok(());
            }
            self.press(KEY_TAB, "\t", 0);
            wait(cx, 60).await;
        }
        Err(format!(
            "Tab never reached {label}; focused: {:?}",
            self.focused_control(cx)?
        ))
    }

    /// Tabs to the Keybinds row labelled `label` and starts a capture on
    /// it with Return.
    async fn capture(&self, cx: &mut AsyncApp, label: &str, id: &str) -> TestResult {
        self.tab_to(cx, label).await?;
        self.press(KEY_RETURN, "\r", 0);
        wait(cx, SETTLE_MS).await;
        expect_eq(
            self.keybind_shown(cx, id)?,
            "Press keys…".to_string(),
            &format!("{id} captures after Return"),
        )
    }

    fn pids(&self, cx: &mut AsyncApp) -> Result<Vec<u32>, String> {
        self.window
            .update(cx, |root, _, _| {
                let tabs = root.tabs();
                (0..tabs.len())
                    .flat_map(|ix| {
                        tabs.panes(ix)
                            .ids()
                            .into_iter()
                            .filter_map(move |id| tabs.pane_info_for(ix, id).map(|i| i.pid))
                    })
                    .collect()
            })
            .map_err(closed)
    }

    async fn wait_all_ready(&self, cx: &mut AsyncApp) -> TestResult {
        let pids = self.pids(cx)?;
        let probe = &self.probe;
        wait_for(cx, &format!("the programs of {pids:?} to start"), |_| {
            pids.iter().all(|pid| probe.ready(*pid))
        })
        .await
    }

    async fn wait_settings(&self, cx: &mut AsyncApp, open: bool, after: &str) -> TestResult {
        let state = if open { "open" } else { "closed" };
        wait_for(cx, &format!("Settings {state} after {after}"), |cx| {
            self.settings_open(cx).ok() == Some(open)
        })
        .await?;
        // A second dispatch of the same key would flip it back.
        wait(cx, SETTLE_MS).await;
        expect_eq(
            self.settings_open(cx)?,
            open,
            &format!("Settings after {after}"),
        )
    }
}

/// Activates `window` and waits until it is active (key).
async fn make_key(cx: &mut AsyncApp, window: WindowHandle<KimboWindow>) -> TestResult {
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

fn kimbo_windows(cx: &mut AsyncApp) -> usize {
    cx.update(|cx| {
        cx.windows()
            .into_iter()
            .filter(|w| w.downcast::<KimboWindow>().is_some())
            .count()
    })
}

fn quit_requests(cx: &mut AsyncApp) -> usize {
    cx.update(|cx| cx.global::<QuitRequests>().0)
}

/// File > `title`'s key equivalent and modifier mask, read from the real
/// `NSApp.mainMenu`.
fn file_menu_item(title: &str) -> Result<(String, usize), String> {
    let class = AnyClass::get(c"NSApplication").ok_or("NSApplication class")?;
    // SAFETY: AppKit getters on objects AppKit owns; main thread.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class, sharedApplication];
        let main: Option<Retained<AnyObject>> = msg_send![&*app, mainMenu];
        let main = main.ok_or("NSApp has no mainMenu")?;
        let file = NSString::from_str("File");
        let item: Option<Retained<AnyObject>> = msg_send![&*main, itemWithTitle: &*file];
        let item = item.ok_or("no File menu")?;
        let menu: Option<Retained<AnyObject>> = msg_send![&*item, submenu];
        let menu = menu.ok_or("File has no submenu")?;
        let _: () = msg_send![&*menu, update];
        let wanted = NSString::from_str(title);
        let item: Option<Retained<AnyObject>> = msg_send![&*menu, itemWithTitle: &*wanted];
        let item = item.ok_or_else(|| format!("File has no item {title:?}"))?;
        let key: Option<Retained<NSString>> = msg_send![&*item, keyEquivalent];
        let mask: usize = msg_send![&*item, keyEquivalentModifierMask];
        Ok((
            key.map(|k| k.to_string()).unwrap_or_default(),
            mask & (CMD | ALT | (1 << 17) | (1 << 18)),
        ))
    }
}

/// ⌘, opens Settings (through the menu's key equivalent or the keymap,
/// exactly once: a second dispatch would close it again) and ⌘, again
/// closes it, giving the keys back to the pane. No program reads a byte.
async fn cmd_comma_opens_and_closes_settings(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_comma_opens_and_closes_settings").await?;
    win.press(KEY_COMMA, ",", CMD);
    win.wait_settings(cx, true, "⌘,").await?;
    expect_eq(win.pane_has_keys(cx)?, false, "Settings has the keys")?;
    win.press(KEY_COMMA, ",", CMD);
    win.wait_settings(cx, false, "⌘, again").await?;
    expect_eq(win.pane_has_keys(cx)?, true, "the pane has the keys")?;
    expect_eq(win.tab_count(cx)?, 1, "tabs after ⌘, ⌘,")?;
    expect_eq(kimbo_windows(cx), 1, "windows after ⌘, ⌘,")?;
    win.probe.expect_all_empty(cx, "⌘, ⌘,").await
}

/// On General, Tab to Open on launch and Return: its listbox opens.
/// Escape closes the listbox only; Escape again closes Settings.
async fn escape_closes_listbox_then_settings(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "escape_closes_listbox_then_settings").await?;
    let listbox = format!("listbox:{OPEN_ON_LAUNCH}");
    win.press(KEY_COMMA, ",", CMD);
    win.wait_settings(cx, true, "⌘,").await?;
    win.open_settings(cx, SettingsPage::General)?;
    wait(cx, SETTLE_MS).await;
    win.tab_to(cx, OPEN_ON_LAUNCH).await?;
    expect_eq(win.drawn(cx, &listbox)?, false, "setup: no listbox")?;
    win.press(KEY_RETURN, "\r", 0);
    wait(cx, SETTLE_MS).await;
    expect_eq(win.drawn(cx, &listbox)?, true, "the listbox after Return")?;
    win.press(KEY_ESCAPE, "\u{1b}", 0);
    wait(cx, SETTLE_MS).await;
    expect_eq(win.drawn(cx, &listbox)?, false, "the listbox after Escape")?;
    expect_eq(win.settings_open(cx)?, true, "Settings after one Escape")?;
    win.press(KEY_ESCAPE, "\u{1b}", 0);
    win.wait_settings(cx, false, "the second Escape").await?;
    expect_eq(win.pane_has_keys(cx)?, true, "the pane has the keys")?;
    win.probe
        .expect_all_empty(cx, "Return, Escape, Escape")
        .await
}

/// Review Focus 3: while a capture runs on Close pane, ⌘T, ⌘W and ⌘Q act
/// through neither the keymap nor the menu bar's key equivalents: no tab
/// opens, no pane closes, the window stays, no quit is asked for and no
/// program reads a byte. Every ⌘ chord ends a capture (Task 13), so each
/// key gets a capture of its own; ⌘T and ⌘Q are refused with a toast, ⌘W
/// is Close pane's own chord and changes nothing. Escape ends a capture;
/// then ⌘T opens a tab again (the menu and the keymap are back).
async fn capture_through_appkit_runs_nothing(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "capture_through_appkit_runs_nothing").await?;
    cx.update(|cx| cx.set_global(QuitRequests::default()));
    win.open_settings(cx, SettingsPage::Keybinds)?;
    wait(cx, SETTLE_MS).await;
    for (code, chars, name, toast) in [
        (KEY_T, "t", "⌘T", Some("⌘T is already bound to New tab")),
        (KEY_W, "w", "⌘W", None),
        (KEY_Q, "q", "⌘Q", Some("⌘Q is already bound to Quit")),
    ] {
        win.capture(cx, "Close pane", "close_pane").await?;
        let toasts_before = win.toasts(cx)?;
        win.press(code, chars, CMD);
        wait(cx, SETTLE_MS).await;
        expect_eq(win.tab_count(cx)?, 1, &format!("tabs after {name}"))?;
        expect_eq(win.pane_count(cx)?, 1, &format!("panes after {name}"))?;
        expect_eq(kimbo_windows(cx), 1, &format!("windows after {name}"))?;
        expect_eq(quit_requests(cx), 0, &format!("quits after {name}"))?;
        expect_eq(
            win.settings_open(cx)?,
            true,
            &format!("Settings after {name}"),
        )?;
        expect_eq(
            win.keybind_shown(cx, "close_pane")?,
            "⌘ W".to_string(),
            &format!("Close pane after {name}"),
        )?;
        let toasts = win.toasts(cx)?;
        match toast {
            Some(text) => expect_eq(
                toasts.last().map(String::as_str),
                Some(text),
                &format!("the toast after {name}"),
            )?,
            None => expect_eq(toasts, toasts_before, &format!("toasts after {name}"))?,
        }
        win.probe.expect_all_empty(cx, name).await?;
    }

    win.capture(cx, "Close pane", "close_pane").await?;
    win.press(KEY_ESCAPE, "\u{1b}", 0);
    wait(cx, SETTLE_MS).await;
    expect_eq(
        win.keybind_shown(cx, "close_pane")?,
        "⌘ W".to_string(),
        "Escape ends the capture",
    )?;
    expect_eq(win.settings_open(cx)?, true, "Settings after Escape")?;
    win.press(KEY_T, "t", CMD);
    wait_for(cx, "⌘T to open a tab once the capture ended", |cx| {
        win.tab_count(cx).ok() == Some(2)
    })
    .await?;
    win.wait_all_ready(cx).await?;
    win.probe
        .expect_all_empty(cx, "⌘T, ⌘W, ⌘Q, Escape, ⌘T")
        .await
}

/// A capture on New tab takes ⌘⌥N: the real File > New Tab item shows "n"
/// with Command and Option, and ⌘⌥N then opens a tab.
async fn capture_rebinds_the_real_menu_item(cx: &mut AsyncApp) -> TestResult {
    expect_eq(
        file_menu_item("New Tab")?,
        ("t".to_string(), CMD),
        "setup: File > New Tab",
    )?;
    let win = Win::open(cx, "capture_rebinds_the_real_menu_item").await?;
    win.open_settings(cx, SettingsPage::Keybinds)?;
    wait(cx, SETTLE_MS).await;
    win.capture(cx, "New tab", "new_tab").await?;
    win.press(KEY_N, "n", CMD | ALT);
    wait(cx, SETTLE_MS).await;
    expect_eq(
        win.keybind_shown(cx, "new_tab")?,
        "⌘ ⌥ N".to_string(),
        "New tab after ⌘⌥N",
    )?;
    expect_eq(
        file_menu_item("New Tab")?,
        ("n".to_string(), CMD | ALT),
        "File > New Tab after the capture",
    )?;
    expect_eq(win.tab_count(cx)?, 1, "the capture opened no tab")?;
    expect_eq(kimbo_windows(cx), 1, "the capture opened no window")?;
    win.press(KEY_ESCAPE, "\u{1b}", 0);
    win.wait_settings(cx, false, "Escape").await?;
    win.press(KEY_N, "n", CMD | ALT);
    wait_for(cx, "⌘⌥N to open a tab", |cx| {
        win.tab_count(cx).ok() == Some(2)
    })
    .await?;
    wait(cx, SETTLE_MS).await;
    expect_eq(win.tab_count(cx)?, 2, "tabs after one ⌘⌥N")?;
    expect_eq(kimbo_windows(cx), 1, "windows after ⌘⌥N")?;
    win.wait_all_ready(cx).await?;
    win.probe.expect_all_empty(cx, "the capture and ⌘⌥N").await
}

/// Letters, arrows and Return typed while Settings is open reach no shell.
async fn typing_in_settings_reaches_no_shell(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "typing_in_settings_reaches_no_shell").await?;
    win.press(KEY_COMMA, ",", CMD);
    win.wait_settings(cx, true, "⌘,").await?;
    for (code, chars, modifiers) in [
        (KEY_A, "a", 0),
        (KEY_S, "s", 0),
        (KEY_D, "d", 0),
        (KEY_DOWN, "\u{F701}", ARROW),
        (KEY_RETURN, "\r", 0),
    ] {
        win.press(code, chars, modifiers);
        wait(cx, 60).await;
    }
    win.probe
        .expect_all_empty(cx, "a, s, d, Down, Return in Settings")
        .await?;
    expect_eq(win.tab_count(cx)?, 1, "tabs after typing in Settings")?;
    expect_eq(win.pane_count(cx)?, 1, "panes after typing in Settings")
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "cmd_comma_opens_and_closes_settings" => cmd_comma_opens_and_closes_settings(cx).await,
        "escape_closes_listbox_then_settings" => escape_closes_listbox_then_settings(cx).await,
        "capture_through_appkit_runs_nothing" => capture_through_appkit_runs_nothing(cx).await,
        "capture_rebinds_the_real_menu_item" => capture_rebinds_the_real_menu_item(cx).await,
        "typing_in_settings_reaches_no_shell" => typing_in_settings_reaches_no_shell(cx).await,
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
        eprintln!("settings_appkit tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "settings_appkit");
        cx.set_global(QuitRequests::default());
        probe::enable();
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
                cx.update(keymap::reset);
                let windows = cx.update(|cx| cx.windows());
                for window in windows {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
                wait(cx, 200).await;
            }
            support::exit(if failed { 101 } else { 0 });
        })
        .detach();
    });
    unreachable!("gpui Application::run returned");
}
