//! Shortcuts, menus and the palette's query field through AppKit, on a
//! real window.
//!
//! Each key is a key down `NSEvent` built by `keyEventWithType:` for the
//! real window and handed to `-[NSApplication sendEvent:]` in this process
//! (`support::ime::press_key`): it takes the route a typed key takes, past
//! the menu bar's key equivalents and gpui's keymap. The menus are read
//! from the real `NSApp.mainMenu` and the Dock menu from the app
//! delegate's `applicationDockMenu:`. Input method text goes through the
//! view's own `NSTextInputClient` methods. Nothing is posted to the OS: no
//! `CGEventPost`, no System Events.
//!
//! Every pane runs `stty raw -echo; cat > out-<pid>` (`<pid>` is the
//! pane's shell, the parent of the command it runs), so each file holds
//! every byte that reached that pane's program through its PTY.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. The tests run one after another inside one app, windows
//! are removed and the keymap reset between tests, and a watchdog ends the
//! process with a failure after [`TIMEOUT`]. Pass a substring to run only
//! matching tests.

mod support;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, Entity, WindowHandle};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_app_kit::{NSView, NSWindow};
use objc2_foundation::NSString;

use kimbo::keys::{keymap, Chord};
use kimbo::palette::model::PaletteMode;
use kimbo::palette::CommandPalette;
use kimbo::{open_main_window, About, KimboWindow, TerminalLaunch, APP_NAME};
use support::ime;

/// Hard limit for the whole run.
const TIMEOUT: Duration = Duration::from_secs(240);
/// Limit for one wait (a window opening, a program starting).
const WAIT: Duration = Duration::from_secs(10);
/// How long a key gets to act (and a second dispatch to show) before the
/// state is read.
const SETTLE_MS: u64 = 300;

/// `NSEventModifierFlagCommand`, `...Shift`, `...Option`.
const CMD: usize = 1 << 20;
const SHIFT: usize = 1 << 17;
const ALT: usize = 1 << 19;
/// What a real arrow key carries: the function and numeric pad flags.
const ARROW: usize = (1 << 23) | (1 << 21);

/// macOS virtual key codes (`kVK_*`).
const KEY_K: u16 = 40;
const KEY_O: u16 = 31;
const KEY_L: u16 = 37;
const KEY_N: u16 = 45;
const KEY_T: u16 = 17;
const KEY_A: u16 = 0;
const KEY_C: u16 = 8;
const KEY_V: u16 = 9;
const KEY_S: u16 = 1;
const KEY_P: u16 = 35;
const KEY_I: u16 = 34;
const KEY_RBRACKET: u16 = 30;
const KEY_LBRACKET: u16 = 33;
const KEY_COMMA: u16 = 43;
const KEY_RETURN: u16 = 36;
const KEY_ESCAPE: u16 = 53;
const KEY_UP: u16 = 126;
const KEY_DOWN: u16 = 125;
const KEY_TAB: u16 = 48;

const TESTS: [&str; 12] = [
    "cmd_k_toggles_and_typed_command_runs",
    "cmd_o_and_escape_through_appkit",
    "cmd_l_and_brackets_through_appkit",
    "cmd_n_opens_one_fresh_window",
    "hook_keys_reach_nothing_through_appkit",
    "rebind_updates_the_real_menu_and_key",
    "menu_items_enable_with_their_handlers",
    "dock_menu_offers_new_window",
    "about_opens_the_standard_panel",
    "ime_composition_fills_the_query",
    "cmd_v_dispatches_paste_once",
    "keybind_capture_takes_command_keys_through_appkit",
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
        let dir = support::test_home("keys-appkit-probes").join(name);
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

/// One real window whose panes run `probe`'s recorder.
struct Win {
    window: WindowHandle<KimboWindow>,
    ns_window: Retained<NSWindow>,
    ns_view: Retained<NSView>,
    probe: Probe,
}

impl Win {
    async fn open(cx: &mut AsyncApp, name: &str) -> Result<Win, String> {
        Self::open_with(cx, name, "").await
    }

    /// [`Win::open`] whose programs first print what `setup` prints.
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
        let (ns_window, ns_view) = window
            .update(cx, |_, window, _| {
                Ok::<_, String>((
                    support::appkit::ns_window(window)?,
                    support::appkit::gpui_view(window)?,
                ))
            })
            .map_err(closed)??;
        let win = Win {
            window,
            ns_window,
            ns_view,
            probe,
        };
        win.wait_all_ready(cx).await?;
        Ok(win)
    }

    /// Activates the window and waits until it is key, so the next key
    /// reaches it even when another process took the focus meanwhile.
    async fn make_key(&self, cx: &mut AsyncApp) -> TestResult {
        make_key(cx, self.window).await
    }

    fn press(&self, code: u16, chars: &str, modifiers: usize) {
        ime::press_key(&self.ns_window, code, chars, modifiers);
    }

    fn tab_count(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        self.window
            .update(cx, |root, _, _| root.tabs().len())
            .map_err(closed)
    }

    fn active_tab(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        self.window
            .update(cx, |root, _, _| root.tabs().active())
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

    fn palette(&self, cx: &mut AsyncApp) -> Result<Option<Entity<CommandPalette>>, String> {
        self.window
            .update(cx, |root, _, _| root.palette().cloned())
            .map_err(closed)
    }

    fn palette_mode(&self, cx: &mut AsyncApp) -> Result<Option<PaletteMode>, String> {
        Ok(self.palette(cx)?.map(|p| p.read_with(cx, |p, _| p.mode())))
    }

    fn query(&self, cx: &mut AsyncApp) -> Result<String, String> {
        let palette = self.palette(cx)?.ok_or("the palette is not open")?;
        Ok(palette.read_with(cx, |p, cx| p.query(cx)))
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

    /// The rows the front pane drew last.
    fn shown(&self, cx: &mut AsyncApp) -> Result<Vec<String>, String> {
        let view = self
            .window
            .update(cx, |root, _, _| root.terminal().cloned())
            .map_err(closed)?
            .ok_or("the window has no terminal")?;
        Ok(view.read_with(cx, |v, _| v.visible_text()))
    }

    /// The shell pid of every pane of every tab.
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

    /// Waits for the palette to be open in `mode` and drawn once, so its
    /// field has registered as the window's input handler.
    async fn wait_palette(&self, cx: &mut AsyncApp, mode: PaletteMode, after: &str) -> TestResult {
        wait_for(
            cx,
            &format!("the palette in {mode:?} after {after}"),
            |cx| self.palette_mode(cx).ok().flatten() == Some(mode),
        )
        .await?;
        wait(cx, 100).await;
        Ok(())
    }

    async fn wait_palette_closed(&self, cx: &mut AsyncApp, after: &str) -> TestResult {
        wait_for(cx, &format!("the palette to close after {after}"), |cx| {
            matches!(self.palette(cx), Ok(None))
        })
        .await?;
        wait(cx, SETTLE_MS).await;
        expect_eq(
            self.palette(cx)?.is_some(),
            false,
            &format!("palette after {after}"),
        )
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

fn kimbo_windows(cx: &mut AsyncApp) -> Vec<WindowHandle<KimboWindow>> {
    cx.update(|cx| {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<KimboWindow>())
            .collect()
    })
}

// AppKit objects read with plain messages (main thread only).

fn ns_app() -> Retained<AnyObject> {
    let class = AnyClass::get(c"NSApplication").expect("NSApplication class");
    // SAFETY: AppKit class method; main thread.
    unsafe { msg_send![class, sharedApplication] }
}

fn ns_string(object: Option<Retained<NSString>>) -> String {
    object.map(|s| s.to_string()).unwrap_or_default()
}

/// The submenu of the top-level `NSApp.mainMenu` item titled `title`
/// (index 0 is the app menu, whatever AppKit titles it).
fn top_menu(title: Option<&str>) -> Result<Retained<AnyObject>, String> {
    let app = ns_app();
    // SAFETY: AppKit getters on objects AppKit owns; main thread.
    unsafe {
        let main: Option<Retained<AnyObject>> = msg_send![&*app, mainMenu];
        let main = main.ok_or("NSApp has no mainMenu")?;
        let item: Option<Retained<AnyObject>> = match title {
            Some(title) => {
                let title = NSString::from_str(title);
                msg_send![&*main, itemWithTitle: &*title]
            }
            None => msg_send![&*main, itemAtIndex: 0isize],
        };
        let item = item.ok_or_else(|| format!("no top-level menu {title:?}"))?;
        let submenu: Option<Retained<AnyObject>> = msg_send![&*item, submenu];
        submenu.ok_or_else(|| format!("menu {title:?} has no submenu"))
    }
}

/// What a menu item shows: its key equivalent, modifier mask, and whether
/// it is enabled after the menu validated its items (`-[NSMenu update]`
/// runs `validateMenuItem:`, as opening the menu does).
#[derive(Debug, PartialEq)]
struct ShownItem {
    key: String,
    mask: usize,
    enabled: bool,
}

fn menu_item(top: Option<&str>, title: &str) -> Result<ShownItem, String> {
    let menu = top_menu(top)?;
    let wanted = NSString::from_str(title);
    // SAFETY: as above.
    unsafe {
        let _: () = msg_send![&*menu, update];
        let item: Option<Retained<AnyObject>> = msg_send![&*menu, itemWithTitle: &*wanted];
        let item = item.ok_or_else(|| format!("{top:?} has no item {title:?}"))?;
        let key: Option<Retained<NSString>> = msg_send![&*item, keyEquivalent];
        let mask: usize = msg_send![&*item, keyEquivalentModifierMask];
        let enabled: Bool = msg_send![&*item, isEnabled];
        Ok(ShownItem {
            key: ns_string(key),
            mask: mask & (CMD | SHIFT | ALT | (1 << 18)),
            enabled: enabled.as_bool(),
        })
    }
}

/// ⌘K opens the palette and ⌘K again closes it; ⌘K, then "split" typed
/// as plain keys reaches the query, Return runs Split Right once: 2 panes,
/// the palette closed and the new pane holding the keys. No program
/// reads a byte.
async fn cmd_k_toggles_and_typed_command_runs(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_k_toggles_and_typed_command_runs").await?;
    win.press(KEY_K, "k", CMD);
    win.wait_palette(cx, PaletteMode::Commands, "⌘K").await?;
    win.press(KEY_K, "k", CMD);
    win.wait_palette_closed(cx, "⌘K again").await?;
    expect_eq(
        win.pane_has_keys(cx)?,
        true,
        "the pane has the keys after ⌘K ⌘K",
    )?;

    win.press(KEY_K, "k", CMD);
    win.wait_palette(cx, PaletteMode::Commands, "⌘K").await?;
    for (code, ch) in [
        (KEY_S, "s"),
        (KEY_P, "p"),
        (KEY_L, "l"),
        (KEY_I, "i"),
        (KEY_T, "t"),
    ] {
        win.press(code, ch, 0);
    }
    wait(cx, SETTLE_MS).await;
    expect_eq(
        win.query(cx)?,
        "split".to_string(),
        "query after typing split",
    )?;
    win.press(KEY_RETURN, "\r", 0);
    win.wait_palette_closed(cx, "Return").await?;
    expect_eq(win.pane_count(cx)?, 2, "panes after split + Return")?;
    expect_eq(win.tab_count(cx)?, 1, "tabs after split + Return")?;
    expect_eq(kimbo_windows(cx).len(), 1, "windows after split + Return")?;
    expect_eq(win.pane_has_keys(cx)?, true, "the new pane has the keys")?;
    win.wait_all_ready(cx).await?;
    win.probe.expect_all_empty(cx, "⌘K, split, Return").await
}

/// ⌘O opens Projects; Escape goes back to Commands; Escape closes. No
/// program reads a byte.
async fn cmd_o_and_escape_through_appkit(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_o_and_escape_through_appkit").await?;
    win.press(KEY_O, "o", CMD);
    win.wait_palette(cx, PaletteMode::Projects, "⌘O").await?;
    win.press(KEY_ESCAPE, "\u{1b}", 0);
    win.wait_palette(cx, PaletteMode::Commands, "Escape in Projects")
        .await?;
    wait(cx, SETTLE_MS).await;
    expect_eq(
        win.palette_mode(cx)?,
        Some(PaletteMode::Commands),
        "one Escape goes back once",
    )?;
    win.press(KEY_ESCAPE, "\u{1b}", 0);
    win.wait_palette_closed(cx, "Escape in Commands").await?;
    expect_eq(win.pane_has_keys(cx)?, true, "the pane has the keys")?;
    win.probe.expect_all_empty(cx, "⌘O, Escape, Escape").await
}

/// A pane that printed 50 lines: ⌘L leaves no row drawn with text. With
/// two tabs, ⌘[ shows the first and ⌘] the second, once each (twice
/// would land back where it started). No program reads a byte.
async fn cmd_l_and_brackets_through_appkit(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open_with(cx, "cmd_l_and_brackets_through_appkit", "seq 1 50;").await?;
    wait_for(cx, "the pane to show line 50", |cx| {
        win.shown(cx)
            .map(|rows| rows.iter().any(|r| r == "50"))
            .unwrap_or(false)
    })
    .await?;
    win.make_key(cx).await?;
    win.press(KEY_L, "l", CMD);
    let cleared = wait_for(cx, "⌘L to clear every row", |cx| {
        win.shown(cx)
            .map(|rows| rows.iter().all(|r| r.is_empty()))
            .unwrap_or(false)
    })
    .await;
    cleared.map_err(|e| format!("{e}; shown: {:?}", win.shown(cx)))?;

    win.window
        .update(cx, |root, window, cx| root.new_tab(window, cx))
        .map_err(closed)?;
    win.wait_all_ready(cx).await?;
    expect_eq(win.active_tab(cx)?, 1, "the new tab is in front")?;
    win.make_key(cx).await?;
    win.press(KEY_LBRACKET, "[", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(win.active_tab(cx)?, 0, "tab in front after one ⌘[")?;
    win.make_key(cx).await?;
    win.press(KEY_RBRACKET, "]", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(win.active_tab(cx)?, 1, "tab in front after one ⌘]")?;
    expect_eq(win.tab_count(cx)?, 2, "tabs after ⌘[ ⌘]")?;
    win.probe.expect_all_empty(cx, "⌘L, ⌘[, ⌘]").await
}

/// One ⌘N: exactly 2 windows after 300 ms, the new one with 1 tab.
async fn cmd_n_opens_one_fresh_window(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_n_opens_one_fresh_window").await?;
    expect_eq(kimbo_windows(cx).len(), 1, "setup: one window")?;
    win.press(KEY_N, "n", CMD);
    wait_for(cx, "a second window", |cx| kimbo_windows(cx).len() >= 2).await?;
    wait(cx, SETTLE_MS).await;
    let windows = kimbo_windows(cx);
    expect_eq(windows.len(), 2, "windows after one ⌘N")?;
    let fresh = windows
        .into_iter()
        .find(|w| w.window_id() != win.window.window_id())
        .ok_or("no new window")?;
    let tabs = fresh
        .update(cx, |root, _, _| root.tabs().len())
        .map_err(closed)?;
    expect_eq(tabs, 1, "tabs of the new window")?;
    expect_eq(win.tab_count(cx)?, 1, "tabs of the first window")?;
    win.probe.expect_all_empty(cx, "⌘N").await
}

/// ⌘⇧T with no closed tab, the prompt jumps in a pane
/// with no prompts (⌘⇧↑, ⌘⇧↓) and the selection keys (⌘C with nothing
/// selected, then ⌘A) open nothing, keep the keys in the pane and send
/// nothing to the program. ⌘F opens the find bar (its route is
/// `text_appkit`'s `cmd_f_and_escape_through_appkit`). ⌘C comes before ⌘A
/// so it never runs with a selection: no test writes the real pasteboard.
/// ⌘, opens Settings: Settings takes the keys, nothing else
/// changes and nothing reaches the program; Escape closes it and gives the
/// keys back to the pane, again sending nothing.
async fn hook_keys_reach_nothing_through_appkit(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "hook_keys_reach_nothing_through_appkit").await?;
    for (code, chars, modifiers, name) in [
        (KEY_T, "T", CMD | SHIFT, "⌘⇧T"),
        (KEY_UP, "\u{F700}", CMD | SHIFT | ARROW, "⌘⇧↑"),
        (KEY_DOWN, "\u{F701}", CMD | SHIFT | ARROW, "⌘⇧↓"),
        (KEY_C, "c", CMD, "⌘C"),
        (KEY_A, "a", CMD, "⌘A"),
    ] {
        win.press(code, chars, modifiers);
        win.probe.expect_all_empty(cx, name).await?;
        expect_eq(win.tab_count(cx)?, 1, &format!("tabs after {name}"))?;
        expect_eq(win.pane_count(cx)?, 1, &format!("panes after {name}"))?;
        expect_eq(kimbo_windows(cx).len(), 1, &format!("windows after {name}"))?;
        expect_eq(
            win.palette(cx)?.is_some(),
            false,
            &format!("palette after {name}"),
        )?;
        expect_eq(win.pane_has_keys(cx)?, true, &format!("keys after {name}"))?;
    }

    win.press(KEY_COMMA, ",", CMD);
    wait_for(cx, "Settings after ⌘,", |cx| {
        win.window
            .update(cx, |root, _, _| root.settings_view().is_some())
            .unwrap_or(false)
    })
    .await?;
    win.probe.expect_all_empty(cx, "⌘,").await?;
    expect_eq(win.tab_count(cx)?, 1, "tabs after ⌘,")?;
    expect_eq(win.pane_count(cx)?, 1, "panes after ⌘,")?;
    expect_eq(kimbo_windows(cx).len(), 1, "windows after ⌘,")?;
    expect_eq(win.palette(cx)?.is_some(), false, "palette after ⌘,")?;
    expect_eq(
        win.pane_has_keys(cx)?,
        false,
        "keys after ⌘, (Settings has them)",
    )?;

    win.press(KEY_ESCAPE, "\u{1b}", 0);
    wait_for(cx, "Settings closed after Escape", |cx| {
        win.window
            .update(cx, |root, _, _| root.settings_view().is_none())
            .unwrap_or(false)
    })
    .await?;
    win.probe.expect_all_empty(cx, "⌘, then Escape").await?;
    expect_eq(
        win.pane_has_keys(cx)?,
        true,
        "keys after Escape closes Settings",
    )
}

/// Rebinding New Tab to ⌘⌥T moves the real File > New Tab key equivalent;
/// ⌘⌥T opens a tab and ⌘T no longer does (nor reaches the program). A
/// second window, opened after, gets the same binding (the keymap is
/// shared), and the first is untouched by it. Reset puts ⌘T back on the
/// menu item and on the key.
async fn rebind_updates_the_real_menu_and_key(cx: &mut AsyncApp) -> TestResult {
    let item = menu_item(Some("File"), "New Tab")?;
    expect_eq(
        (item.key.as_str(), item.mask),
        ("t", CMD),
        "setup: File > New Tab",
    )?;
    let a = Win::open(cx, "rebind_updates_the_real_menu_and_key-a").await?;
    let chord = Chord::parse("cmd-alt-t").ok_or("cmd-alt-t does not parse")?;
    cx.update(|cx| keymap::rebind(cx, "new_tab", &chord))
        .map_err(|e| format!("rebind refused: {e}"))?;
    let item = menu_item(Some("File"), "New Tab")?;
    expect_eq(
        (item.key.as_str(), item.mask),
        ("t", CMD | ALT),
        "File > New Tab after the rebind",
    )?;

    a.press(KEY_T, "t", CMD | ALT);
    wait(cx, SETTLE_MS).await;
    expect_eq(a.tab_count(cx)?, 2, "tabs after ⌘⌥T")?;
    a.wait_all_ready(cx).await?;
    a.press(KEY_T, "t", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(a.tab_count(cx)?, 2, "tabs after ⌘T (no longer New Tab)")?;
    a.probe.expect_all_empty(cx, "⌘⌥T, ⌘T").await?;

    let b = Win::open(cx, "rebind_updates_the_real_menu_and_key-b").await?;
    b.press(KEY_T, "t", CMD | ALT);
    wait(cx, SETTLE_MS).await;
    expect_eq(b.tab_count(cx)?, 2, "window B's tabs after ⌘⌥T")?;
    expect_eq(a.tab_count(cx)?, 2, "window A's tabs after ⌘⌥T in B")?;
    b.wait_all_ready(cx).await?;

    cx.update(keymap::reset);
    let item = menu_item(Some("File"), "New Tab")?;
    expect_eq(
        (item.key.as_str(), item.mask),
        ("t", CMD),
        "File > New Tab after reset",
    )?;
    b.press(KEY_T, "t", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(b.tab_count(cx)?, 3, "window B's tabs after ⌘T once reset")?;
    expect_eq(a.tab_count(cx)?, 2, "window A's tabs after ⌘T in B")?;
    b.wait_all_ready(cx).await?;
    b.probe.expect_all_empty(cx, "⌘⌥T, reset, ⌘T").await?;
    a.probe.expect_all_empty(cx, "window B's keys").await
}

/// The real menus, validated by AppKit: File > New Window, Kimbo >
/// Settings…, Hide Kimbo and Hide Others are enabled, File > Reopen
/// Closed Tab is disabled (no closed tab to reopen) but keeps its key.
async fn menu_items_enable_with_their_handlers(cx: &mut AsyncApp) -> TestResult {
    let _win = Win::open(cx, "menu_items_enable_with_their_handlers").await?;
    expect_eq(
        menu_item(Some("File"), "New Window")?,
        ShownItem {
            key: "n".into(),
            mask: CMD,
            enabled: true,
        },
        "File > New Window",
    )?;
    expect_eq(
        menu_item(None, "Settings…")?,
        ShownItem {
            key: ",".into(),
            mask: CMD,
            enabled: true,
        },
        "Kimbo > Settings…",
    )?;
    expect_eq(
        menu_item(None, &format!("Hide {APP_NAME}"))?,
        ShownItem {
            key: "h".into(),
            mask: CMD,
            enabled: true,
        },
        "Kimbo > Hide Kimbo",
    )?;
    expect_eq(
        menu_item(None, "Hide Others")?,
        ShownItem {
            key: "h".into(),
            mask: CMD | ALT,
            enabled: true,
        },
        "Kimbo > Hide Others",
    )?;
    expect_eq(
        menu_item(Some("File"), "Reopen Closed Tab")?,
        ShownItem {
            key: "t".into(),
            mask: CMD | SHIFT,
            enabled: false,
        },
        "File > Reopen Closed Tab",
    )?;
    expect_eq(
        menu_item(None, &format!("About {APP_NAME}"))?.enabled,
        true,
        "Kimbo > About",
    )
}

/// What the Dock asks the app delegate for: one item, "New Window".
async fn dock_menu_offers_new_window(cx: &mut AsyncApp) -> TestResult {
    let _win = Win::open(cx, "dock_menu_offers_new_window").await?;
    let app = ns_app();
    // SAFETY: AppKit getters and the delegate's own NSApplicationDelegate
    // method; main thread.
    let titles = unsafe {
        let delegate: Option<Retained<AnyObject>> = msg_send![&*app, delegate];
        let delegate = delegate.ok_or("NSApp has no delegate")?;
        let menu: Option<Retained<AnyObject>> = msg_send![&*delegate, applicationDockMenu: &*app];
        let menu = menu.ok_or("applicationDockMenu: returned nil")?;
        let count: isize = msg_send![&*menu, numberOfItems];
        let mut titles = Vec::new();
        for ix in 0..count {
            let item: Retained<AnyObject> = msg_send![&*menu, itemAtIndex: ix];
            let title: Option<Retained<NSString>> = msg_send![&*item, title];
            titles.push(ns_string(title));
        }
        titles
    };
    expect_eq(titles, vec!["New Window".to_string()], "the Dock menu")
}

fn app_windows() -> Vec<Retained<AnyObject>> {
    let app = ns_app();
    // SAFETY: AppKit getters; main thread.
    unsafe {
        let windows: Retained<AnyObject> = msg_send![&*app, windows];
        let count: usize = msg_send![&*windows, count];
        (0..count)
            .map(|ix| msg_send![&*windows, objectAtIndex: ix])
            .collect()
    }
}

/// A visible `NSPanel` that is not a gpui window (`GPUIWindow`,
/// `GPUIPanel`): AppKit's standard About panel.
fn about_panel(before: &[Retained<AnyObject>]) -> Option<Retained<AnyObject>> {
    let panel = AnyClass::get(c"NSPanel")?;
    let gpui_window = AnyClass::get(c"GPUIWindow");
    let gpui_panel = AnyClass::get(c"GPUIPanel");
    app_windows().into_iter().find(|w| {
        if before
            .iter()
            .any(|b| Retained::as_ptr(b) == Retained::as_ptr(w))
        {
            return false;
        }
        // SAFETY: NSObject and NSWindow getters; main thread.
        unsafe {
            let visible: Bool = msg_send![&**w, isVisible];
            let is_panel: Bool = msg_send![&**w, isKindOfClass: panel];
            let is_gpui = [gpui_window, gpui_panel].into_iter().flatten().any(|c| {
                let b: Bool = msg_send![&**w, isKindOfClass: c];
                b.as_bool()
            });
            visible.as_bool() && is_panel.as_bool() && !is_gpui
        }
    })
}

/// Kimbo > About: within 1 s a visible AppKit panel that is not a gpui
/// window joins `NSApp.windows`. The test closes it.
async fn about_opens_the_standard_panel(cx: &mut AsyncApp) -> TestResult {
    let _win = Win::open(cx, "about_opens_the_standard_panel").await?;
    let before = app_windows();
    if about_panel(&[]).is_some() {
        return Err("setup: an About panel is already open".into());
    }
    cx.update(|cx| cx.dispatch_action(&About));
    let deadline = Instant::now() + Duration::from_secs(1);
    let panel = loop {
        if let Some(panel) = about_panel(&before) {
            break panel;
        }
        if Instant::now() > deadline {
            return Err("no About panel within 1 s of About".into());
        }
        wait(cx, 20).await;
    };
    // SAFETY: NSWindow method; main thread.
    unsafe {
        let _: () = msg_send![&*panel, close];
    }
    wait(cx, 100).await;
    expect_eq(
        about_panel(&before).is_some(),
        false,
        "the About panel after close",
    )
}

/// Review Focus 5: an input method composing in the open palette fills the
/// query (marked text first, then committed), not the terminal; Escape
/// then closes the palette.
async fn ime_composition_fills_the_query(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "ime_composition_fills_the_query").await?;
    win.press(KEY_K, "k", CMD);
    win.wait_palette(cx, PaletteMode::Commands, "⌘K").await?;
    ime::set_marked_text(&win.ns_view, "にほん", 0..3);
    wait(cx, 100).await;
    expect_eq(
        win.query(cx)?,
        "にほん".to_string(),
        "query while composing",
    )?;
    expect_eq(
        ime::has_marked_text(&win.ns_view),
        true,
        "the view reports marked text",
    )?;
    ime::insert_text(&win.ns_view, "日本");
    wait(cx, 100).await;
    expect_eq(win.query(cx)?, "日本".to_string(), "query after commit")?;
    let palette = win.palette(cx)?.ok_or("the palette closed")?;
    let (labels, empty) = palette.read_with(cx, |p, _| (p.labels(), p.empty_text()));
    expect_eq(labels.len(), 0, "rows for 日本")?;
    expect_eq(empty, Some("No matching commands."), "empty text for 日本")?;
    expect_eq(
        ime::has_marked_text(&win.ns_view),
        false,
        "marked text after commit",
    )?;
    win.probe
        .expect_all_empty(cx, "composing in the query")
        .await?;
    win.press(KEY_ESCAPE, "\u{1b}", 0);
    win.wait_palette_closed(cx, "Escape").await?;
    win.probe.expect_all_empty(cx, "Escape").await
}

/// ⌘V through `-[NSApplication sendEvent:]` dispatches Paste exactly once
/// (the menu's Paste and the keymap must not both run): to the palette's
/// query field while it has focus, and nothing to the terminal behind;
/// then, with the palette closed, once to the terminal.
///
/// This proves only the key route. No test writes the real general
/// pasteboard (it is the user's clipboard), so the handlers' dispatch
/// counters are read instead of what was pasted. What a paste puts in the
/// query (line breaks and tabs flattened) is covered by `field.rs`'s
/// `paste_flattens_newlines`, on the test platform's fake clipboard, and
/// the terminal's paste by `term_input.rs` the same way.
async fn cmd_v_dispatches_paste_once(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_v_dispatches_paste_once").await?;
    let terminal = win
        .window
        .update(cx, |root, _, _| root.terminal().cloned())
        .map_err(closed)?
        .ok_or("the window has no terminal")?;
    let terminal_pastes = |cx: &mut AsyncApp| terminal.read_with(cx, |v, _| v.paste_dispatches());

    win.press(KEY_K, "k", CMD);
    win.wait_palette(cx, PaletteMode::Commands, "⌘K").await?;
    let field = win
        .palette(cx)?
        .ok_or("the palette is not open")?
        .read_with(cx, |p, _| p.field().clone());
    win.press(KEY_V, "v", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(
        field.read_with(cx, |f, _| f.paste_dispatches()),
        1,
        "Paste dispatches to the query field after one ⌘V",
    )?;
    expect_eq(
        terminal_pastes(cx),
        0,
        "Paste dispatches to the terminal while the palette is open",
    )?;
    expect_eq(
        win.palette_mode(cx)?,
        Some(PaletteMode::Commands),
        "palette after ⌘V",
    )?;
    expect_eq(win.pane_count(cx)?, 1, "panes after ⌘V")?;
    win.probe.expect_all_empty(cx, "⌘V in the query").await?;

    win.press(KEY_K, "k", CMD);
    win.wait_palette_closed(cx, "⌘K again").await?;
    expect_eq(win.pane_has_keys(cx)?, true, "the pane has the keys")?;
    win.press(KEY_V, "v", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(
        terminal_pastes(cx),
        1,
        "Paste dispatches to the terminal after one ⌘V",
    )?;
    expect_eq(
        field.read_with(cx, |f, _| f.paste_dispatches()),
        1,
        "Paste dispatches to the closed palette's field",
    )
}

/// What the Keybinds row of `id` shows at the right (caps or the prompt).
fn keybind_shown(win: &Win, cx: &mut AsyncApp, id: &str) -> Result<String, String> {
    win.window
        .update(cx, |root, window, cx| {
            window.refresh();
            let view = root.settings_view().ok_or("Settings closed")?;
            view.read(cx)
                .value_shown(&format!("keybind-{id}"), cx)
                .ok_or_else(|| format!("row {id} not drawn"))
        })
        .map_err(closed)?
}

/// A shortcut capture on the Keybinds page takes ⌘ keys through the real
/// AppKit route: ⌘T opens no tab (neither the keymap nor File > New Tab's
/// key equivalent fires) and reaches no program; ⌘⌥N rebinds New Window,
/// which the real File > New Window item then shows.
async fn keybind_capture_takes_command_keys_through_appkit(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "keybind_capture_takes_command_keys_through_appkit").await?;
    win.window
        .update(cx, |root, window, cx| {
            root.open_settings(Some(kimbo::settings_ui::SettingsPage::Keybinds), window, cx)
        })
        .map_err(closed)?;
    wait(cx, SETTLE_MS).await;
    // The first Tab lands on the first row (New window); Return captures.
    win.press(KEY_TAB, "\t", 0);
    wait(cx, SETTLE_MS).await;
    win.press(KEY_RETURN, "\r", 0);
    wait(cx, SETTLE_MS).await;
    expect_eq(
        keybind_shown(&win, cx, "new_window")?,
        "Press keys…".to_string(),
        "New window captures after Tab, Return",
    )?;
    win.press(KEY_T, "t", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(win.tab_count(cx)?, 1, "tabs after ⌘T while capturing")?;
    expect_eq(
        keybind_shown(&win, cx, "new_window")?,
        "⌘ N".to_string(),
        "⌘T was refused (taken by New tab)",
    )?;
    win.press(KEY_RETURN, "\r", 0);
    wait(cx, SETTLE_MS).await;
    win.press(KEY_N, "n", CMD | ALT);
    wait(cx, SETTLE_MS).await;
    expect_eq(
        keybind_shown(&win, cx, "new_window")?,
        "⌘ ⌥ N".to_string(),
        "New window after ⌘⌥N",
    )?;
    expect_eq(kimbo_windows(cx).len(), 1, "⌘⌥N opened no window")?;
    let item = menu_item(Some("File"), "New Window")?;
    expect_eq(
        (item.key.as_str(), item.mask),
        ("n", CMD | ALT),
        "File > New Window after the capture",
    )?;
    win.probe.expect_all_empty(cx, "Tab, Return, ⌘T, ⌘⌥N").await
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "cmd_k_toggles_and_typed_command_runs" => cmd_k_toggles_and_typed_command_runs(cx).await,
        "cmd_o_and_escape_through_appkit" => cmd_o_and_escape_through_appkit(cx).await,
        "cmd_l_and_brackets_through_appkit" => cmd_l_and_brackets_through_appkit(cx).await,
        "cmd_n_opens_one_fresh_window" => cmd_n_opens_one_fresh_window(cx).await,
        "hook_keys_reach_nothing_through_appkit" => {
            hook_keys_reach_nothing_through_appkit(cx).await
        }
        "rebind_updates_the_real_menu_and_key" => rebind_updates_the_real_menu_and_key(cx).await,
        "menu_items_enable_with_their_handlers" => menu_items_enable_with_their_handlers(cx).await,
        "dock_menu_offers_new_window" => dock_menu_offers_new_window(cx).await,
        "about_opens_the_standard_panel" => about_opens_the_standard_panel(cx).await,
        "ime_composition_fills_the_query" => ime_composition_fills_the_query(cx).await,
        "cmd_v_dispatches_paste_once" => cmd_v_dispatches_paste_once(cx).await,
        "keybind_capture_takes_command_keys_through_appkit" => {
            keybind_capture_takes_command_keys_through_appkit(cx).await
        }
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
        eprintln!("keys_appkit tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo::init(cx);
        support::isolate_shell(cx, "keys_appkit");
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
                // A failed rebind test must not leave its binding behind.
                cx.update(keymap::reset);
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
