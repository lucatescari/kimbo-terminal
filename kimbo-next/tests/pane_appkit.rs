//! Pane keys through AppKit's own key handling, on a real window.
//!
//! Each key is a key down `NSEvent` built by `keyEventWithType:` for the
//! real window and handed to `-[NSApplication sendEvent:]` in this process
//! (`support::ime::press_key`): it takes the route a typed key takes, past
//! the menu bar's key equivalents (File > Close Pane ⌘W, Close Tab ⌘⇧W,
//! View > Split Right ⌘D, Split Down ⌘⇧D) and gpui's keymap. Nothing is
//! posted to the OS: no `CGEventPost`, no System Events. The tests prove
//! one press does one thing (a menu item and the keymap must not both
//! fire) and that ⌘ keys never reach the program.
//!
//! Every pane runs `stty raw -echo; cat > out-<pid>` (`<pid>` is the
//! pane's shell, the parent of the command it runs), so each file holds
//! every byte that reached that pane's program through its PTY.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. The tests run one after another inside one app, windows
//! are removed between tests, and a watchdog ends the process with a
//! failure after [`TIMEOUT`]. Pass a substring to run only matching tests.

mod support;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, WindowHandle};
use objc2::rc::Retained;
use objc2_app_kit::NSWindow;

use kimbo_next::panes::{Node, PaneId, SplitDirection};
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch};
use support::ime;

/// Hard limit for the whole run.
const TIMEOUT: Duration = Duration::from_secs(180);
/// Limit for one wait (a window opening, a program starting).
const WAIT: Duration = Duration::from_secs(10);
/// How long a key gets to act (and a second dispatch to show) before the
/// state is read.
const SETTLE_MS: u64 = 300;
/// The repeats a held key sends after its key down: macOS sends one
/// every 83 ms after a 500 ms delay by default, so a press held a little
/// over half a second sends one or two.
const REPEATS: usize = 2;

/// `NSEventModifierFlagCommand`, `NSEventModifierFlagShift`.
const CMD: usize = 1 << 20;
const SHIFT: usize = 1 << 17;
/// What a real arrow key carries: the function and numeric pad flags.
const ARROW: usize = (1 << 23) | (1 << 21);

/// macOS virtual key codes (`kVK_*`).
const KEY_W: u16 = 13;
const KEY_D: u16 = 2;
const KEY_X: u16 = 7;
const KEY_N: u16 = 45;
const KEY_T: u16 = 17;
const KEY_C: u16 = 8;
const KEY_A: u16 = 0;
const KEY_COMMA: u16 = 43;
const KEY_LEFT: u16 = 123;
const KEY_RIGHT: u16 = 124;
const KEY_DOWN: u16 = 125;
const KEY_UP: u16 = 126;

const TESTS: [&str; 8] = [
    "cmd_d_through_appkit_splits_once",
    "cmd_w_through_appkit_closes_one_pane",
    "cmd_w_held_after_cmd_d_closes_right_pane_only",
    "cmd_w_held_after_cmd_d_closes_left_pane_only",
    "cmd_arrows_through_appkit_move_focus",
    "cmd_shift_w_through_appkit_closes_tab",
    "cmd_n_through_appkit_opens_one_window",
    "unhandled_menu_keys_through_appkit_send_nothing",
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

/// The folder every pane of one test records into: `ready-<pid>` once
/// its tty is raw, `out-<pid>` every byte its program read.
struct Probe {
    dir: PathBuf,
}

impl Probe {
    fn new(name: &str) -> Self {
        let dir = support::test_home("pane-appkit-probes").join(name);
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

    fn received(&self, pid: u32) -> Vec<u8> {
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
    /// The folder goes when its test ends, failed or not.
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
        .await?;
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

    fn close(&self, cx: &mut AsyncApp) {
        let _ = self
            .window
            .update(cx, |_, window, _| window.remove_window());
    }

    fn press(&self, code: u16, chars: &str, modifiers: usize) {
        ime::press_key(&self.ns_window, code, chars, modifiers);
    }

    /// Holds a key down as a person does who keeps it pressed a moment:
    /// one key down, then [`REPEATS`] repeats (`isARepeat`), through this
    /// app's event queue, waiting [`SETTLE_MS`] after the lot.
    async fn hold(&self, cx: &mut AsyncApp, code: u16, chars: &str, modifiers: usize) {
        ime::post_key(&self.ns_window, code, chars, modifiers, false);
        wait(cx, 50).await;
        for _ in 0..REPEATS {
            ime::post_key(&self.ns_window, code, chars, modifiers, true);
            wait(cx, 50).await;
        }
        wait(cx, SETTLE_MS).await;
    }

    fn is_open(&self, cx: &mut AsyncApp) -> bool {
        let id = self.window.window_id();
        cx.update(|cx| cx.windows().iter().any(|w| w.window_id() == id))
    }

    fn tab_count(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        self.window
            .update(cx, |root, _, _| root.tabs().len())
            .map_err(closed)
    }

    /// The pane ids of the tab in front, in tree order.
    fn panes(&self, cx: &mut AsyncApp) -> Result<Vec<PaneId>, String> {
        self.window
            .update(cx, |root, _, _| {
                let tabs = root.tabs();
                tabs.panes(tabs.active()).ids()
            })
            .map_err(closed)
    }

    /// The tab in front and the pane ids of every tab, in tab order.
    fn tab_panes(&self, cx: &mut AsyncApp) -> Result<(usize, Vec<Vec<PaneId>>), String> {
        self.window
            .update(cx, |root, _, _| {
                let tabs = root.tabs();
                let ids = (0..tabs.len()).map(|ix| tabs.panes(ix).ids()).collect();
                (tabs.active(), ids)
            })
            .map_err(closed)
    }

    /// The focused pane of the tab in front, and whether its view holds
    /// the window's key focus.
    fn focused(&self, cx: &mut AsyncApp) -> Result<(PaneId, bool), String> {
        self.window
            .update(cx, |root, window, cx| {
                let tabs = root.tabs();
                let panes = tabs.panes(tabs.active());
                let keys = panes
                    .active_view()
                    .read(cx)
                    .focus_handle()
                    .is_focused(window);
                (panes.active(), keys)
            })
            .map_err(closed)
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

    fn pid_of(&self, cx: &mut AsyncApp, pane: PaneId) -> Result<u32, String> {
        self.window
            .update(cx, |root, _, _| {
                let tabs = root.tabs();
                tabs.pane_info_for(tabs.active(), pane).map(|i| i.pid)
            })
            .map_err(closed)?
            .ok_or_else(|| format!("{pane:?} has no info"))
    }

    /// Waits until every pane's program has its tty raw.
    async fn wait_all_ready(&self, cx: &mut AsyncApp) -> TestResult {
        let pids = self.pids(cx)?;
        let probe = &self.probe;
        wait_for(cx, &format!("the programs of {pids:?} to start"), |_| {
            pids.iter().all(|pid| probe.ready(*pid))
        })
        .await
    }

    /// Splits the focused pane without a key (what the title bar does).
    async fn split(&self, cx: &mut AsyncApp, direction: SplitDirection) -> TestResult {
        self.window
            .update(cx, |root, window, cx| root.split(direction, window, cx))
            .map_err(closed)?;
        self.wait_all_ready(cx).await
    }
}

/// The direction of the root split of the tab in front, if it is split.
fn root_direction(win: &Win, cx: &mut AsyncApp) -> Result<Option<SplitDirection>, String> {
    win.window
        .update(cx, |root, _, _| {
            let tabs = root.tabs();
            match tabs.panes(tabs.active()).tree().root() {
                Node::Split(split) => Some(split.direction),
                Node::Leaf(_) => None,
            }
        })
        .map_err(closed)
}

fn expect_eq<T: PartialEq + std::fmt::Debug>(got: T, want: T, what: &str) -> TestResult {
    if got == want {
        Ok(())
    } else {
        Err(format!("{what}: got {got:?}, expected {want:?}"))
    }
}

/// One ⌘D gives exactly two panes side by side, one ⌘⇧D then exactly
/// three (the new one below), and no program reads a byte.
async fn cmd_d_through_appkit_splits_once(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_d_through_appkit_splits_once").await?;
    win.press(KEY_D, "d", CMD);
    wait(cx, SETTLE_MS).await;
    expect_eq(win.panes(cx)?.len(), 2, "panes after one ⌘D")?;
    expect_eq(
        root_direction(&win, cx)?,
        Some(SplitDirection::Right),
        "the split after ⌘D",
    )?;
    win.wait_all_ready(cx).await?;
    win.probe.expect_all_empty(cx, "⌘D").await?;

    let second = win.panes(cx)?[1];
    win.press(KEY_D, "D", CMD | SHIFT);
    wait(cx, SETTLE_MS).await;
    let panes = win.panes(cx)?;
    expect_eq(panes.len(), 3, "panes after one ⌘⇧D")?;
    let (focused, _) = win.focused(cx)?;
    let split_down = win
        .window
        .update(cx, |root, _, _| {
            let tabs = root.tabs();
            let tree = tabs.panes(tabs.active()).tree();
            matches!(
                tree.root(),
                Node::Split(s) if matches!(
                    &*s.second,
                    Node::Split(inner) if inner.direction == SplitDirection::Down
                        && matches!(&*inner.first, Node::Leaf(id) if *id == second)
                        && matches!(&*inner.second, Node::Leaf(id) if *id == focused)
                )
            )
        })
        .map_err(closed)?;
    if !split_down {
        return Err(format!(
            "after ⌘⇧D the right pane {second:?} is not split down into it and the new \
             focused pane {focused:?}"
        ));
    }
    win.wait_all_ready(cx).await?;
    win.probe.expect_all_empty(cx, "⌘D then ⌘⇧D").await?;
    win.close(cx);
    Ok(())
}

/// Three panes, one ⌘W: exactly two panes in one tab, and no program
/// reads a byte.
async fn cmd_w_through_appkit_closes_one_pane(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_w_through_appkit_closes_one_pane").await?;
    win.split(cx, SplitDirection::Right).await?;
    win.split(cx, SplitDirection::Down).await?;
    let before = win.panes(cx)?;
    expect_eq(before.len(), 3, "panes before ⌘W")?;
    let (doomed, _) = win.focused(cx)?;
    win.press(KEY_W, "w", CMD);
    wait(cx, SETTLE_MS).await;
    if !win.is_open(cx) {
        return Err("one ⌘W closed the whole window".into());
    }
    let after = win.panes(cx)?;
    let want: Vec<PaneId> = before.into_iter().filter(|id| *id != doomed).collect();
    expect_eq(after, want, "panes after one ⌘W")?;
    expect_eq(win.tab_count(cx)?, 1, "tabs after one ⌘W")?;
    win.probe.expect_all_empty(cx, "⌘W").await?;
    win.close(cx);
    Ok(())
}

/// How many times each two pane ⌘W test splits and closes.
const ROUNDS: usize = 3;

/// Two tabs, the front one split by a real ⌘D into [left | right], the
/// focus moved to `close_left`'s pane, then ⌘W held down a moment (its
/// repeats with it), [`ROUNDS`] times: each time exactly the focused pane
/// goes, the other stays with the keys, both tabs stay and the window
/// stays open. A second tab makes a tab closed by mistake show without
/// closing the window. The repeats of a held ⌘W closed the pane left
/// too, and with it the tab, only when the press lasted long enough to
/// repeat: "sometimes" ⌘W closed the whole tab.
async fn cmd_w_held_after_cmd_d_closes_one_of_two(
    cx: &mut AsyncApp,
    name: &str,
    close_left: bool,
) -> TestResult {
    let win = Win::open(cx, name).await?;
    win.window
        .update(cx, |root, window, cx| root.new_tab(window, cx))
        .map_err(closed)?;
    win.wait_all_ready(cx).await?;
    for round in 1..=ROUNDS {
        let (_, tabs) = win.tab_panes(cx)?;
        expect_eq(tabs.len(), 2, &format!("round {round}: tabs before ⌘D"))?;
        let left = win.panes(cx)?;
        expect_eq(left.len(), 1, &format!("round {round}: panes before ⌘D"))?;
        let left = left[0];
        win.press(KEY_D, "d", CMD);
        wait_for(cx, "⌘D to split", |cx| {
            win.panes(cx).map(|p| p.len() == 2).unwrap_or(false)
        })
        .await?;
        win.wait_all_ready(cx).await?;
        let panes = win.panes(cx)?;
        expect_eq(
            panes[0],
            left,
            &format!("round {round}: left pane after ⌘D"),
        )?;
        let right = panes[1];
        expect_eq(
            win.focused(cx)?,
            (right, true),
            &format!("round {round}: focus after ⌘D"),
        )?;
        let (doomed, kept) = if close_left {
            win.press(KEY_LEFT, "\u{F702}", CMD | ARROW);
            wait(cx, SETTLE_MS).await;
            expect_eq(
                win.focused(cx)?,
                (left, true),
                &format!("round {round}: focus after ⌘←"),
            )?;
            (left, right)
        } else {
            (right, left)
        };
        win.hold(cx, KEY_W, "w", CMD).await;
        if !win.is_open(cx) {
            return Err(format!(
                "round {round}: one held ⌘W closed the whole window"
            ));
        }
        let (front, tabs) = win.tab_panes(cx)?;
        expect_eq(
            tabs.len(),
            2,
            &format!("round {round}: tabs after one held ⌘W"),
        )?;
        expect_eq(
            front,
            1,
            &format!("round {round}: the tab in front after ⌘W"),
        )?;
        expect_eq(
            &tabs[1],
            &vec![kept],
            &format!("round {round}: panes after ⌘W closed {doomed:?}"),
        )?;
        expect_eq(
            win.focused(cx)?,
            (kept, true),
            &format!("round {round}: focus after ⌘W"),
        )?;
    }
    win.probe.expect_all_empty(cx, "⌘D and ⌘W").await?;
    win.close(cx);
    Ok(())
}

/// [left | right] by ⌘D, right focused: a held ⌘W closes right alone.
async fn cmd_w_held_after_cmd_d_closes_right_pane_only(cx: &mut AsyncApp) -> TestResult {
    cmd_w_held_after_cmd_d_closes_one_of_two(
        cx,
        "cmd_w_held_after_cmd_d_closes_right_pane_only",
        false,
    )
    .await
}

/// [left | right] by ⌘D, then ⌘← to left: a held ⌘W closes left alone.
async fn cmd_w_held_after_cmd_d_closes_left_pane_only(cx: &mut AsyncApp) -> TestResult {
    cmd_w_held_after_cmd_d_closes_one_of_two(
        cx,
        "cmd_w_held_after_cmd_d_closes_left_pane_only",
        true,
    )
    .await
}

/// [A | B | C], C focused: ⌘← B, ⌘↑ A, ⌘↑ C (wraps back), ⌘→ A (wraps
/// forward), ⌘↓ B, ⌘→ C, with the keys following each time, and no
/// program reads a byte. Three panes make the previous and the next pane
/// differ, so each step proves its direction. Then X reaches C alone, so
/// the recorders work.
async fn cmd_arrows_through_appkit_move_focus(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_arrows_through_appkit_move_focus").await?;
    win.split(cx, SplitDirection::Right).await?;
    win.split(cx, SplitDirection::Right).await?;
    let panes = win.panes(cx)?;
    expect_eq(panes.len(), 3, "panes after two splits")?;
    let (a, b, c) = (panes[0], panes[1], panes[2]);
    expect_eq(win.focused(cx)?, (c, true), "focus after the splits")?;
    const LEFT: (u16, &str, &str) = (KEY_LEFT, "\u{F702}", "⌘←");
    const RIGHT: (u16, &str, &str) = (KEY_RIGHT, "\u{F703}", "⌘→");
    const UP: (u16, &str, &str) = (KEY_UP, "\u{F700}", "⌘↑");
    const DOWN: (u16, &str, &str) = (KEY_DOWN, "\u{F701}", "⌘↓");
    let steps = [
        (LEFT, b),
        (UP, a),
        (UP, c),
        (RIGHT, a),
        (DOWN, b),
        (RIGHT, c),
    ];
    for (i, ((code, chars, name), want)) in steps.into_iter().enumerate() {
        win.press(code, chars, CMD | ARROW);
        wait(cx, SETTLE_MS).await;
        expect_eq(
            win.focused(cx)?,
            (want, true),
            &format!("focused pane and its keys after step {} ({name})", i + 1),
        )?;
    }
    win.probe.expect_all_empty(cx, "the ⌘ arrows").await?;

    win.press(KEY_X, "x", 0);
    let pids = [win.pid_of(cx, a)?, win.pid_of(cx, b)?, win.pid_of(cx, c)?];
    let probe = &win.probe;
    wait_for(cx, "X to reach pane C", |_| {
        !probe.received(pids[2]).is_empty()
    })
    .await?;
    wait(cx, SETTLE_MS).await;
    expect_eq(probe.received(pids[2]), b"x".to_vec(), "pane C after X")?;
    expect_eq(probe.received(pids[0]), Vec::new(), "pane A after X")?;
    expect_eq(probe.received(pids[1]), Vec::new(), "pane B after X")?;
    win.close(cx);
    Ok(())
}

/// Two tabs, the front one split in two: one ⌘⇧W, held down a moment,
/// closes that whole tab (Close Pane would close one of its panes and
/// keep both tabs), the other tab is the one left and the window stays
/// open (a repeat closing the last tab would close it).
async fn cmd_shift_w_through_appkit_closes_tab(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_shift_w_through_appkit_closes_tab").await?;
    win.window
        .update(cx, |root, window, cx| root.new_tab(window, cx))
        .map_err(closed)?;
    win.wait_all_ready(cx).await?;
    win.split(cx, SplitDirection::Right).await?;
    let (front, before) = win.tab_panes(cx)?;
    expect_eq(before.len(), 2, "tabs before ⌘⇧W")?;
    expect_eq(front, 1, "the new tab is in front")?;
    expect_eq(before[1].len(), 2, "panes of the front tab before ⌘⇧W")?;
    let other = before[0].clone();
    win.hold(cx, KEY_W, "W", CMD | SHIFT).await;
    if !win.is_open(cx) {
        return Err("one held ⌘⇧W closed the whole window".into());
    }
    let (front, after) = win.tab_panes(cx)?;
    expect_eq(after.len(), 1, "tabs after one ⌘⇧W")?;
    expect_eq(front, 0, "the tab in front after ⌘⇧W")?;
    expect_eq(
        &after[0],
        &other,
        "the panes of the tab left (the other tab's)",
    )?;
    win.probe.expect_all_empty(cx, "⌘⇧W").await?;
    win.close(cx);
    Ok(())
}

/// Every Kimbo window open.
fn kimbo_windows(cx: &mut AsyncApp) -> Vec<WindowHandle<KimboWindow>> {
    cx.update(|cx| {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<KimboWindow>())
            .collect()
    })
}

/// One ⌘N (File > New Window): exactly one more window, with one tab, and
/// no program reads a byte.
async fn cmd_n_through_appkit_opens_one_window(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "cmd_n_through_appkit_opens_one_window").await?;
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
    win.probe.expect_all_empty(cx, "⌘N").await?;
    Ok(())
}

/// ⌘, (Settings…), ⌘⇧T (Reopen Closed Tab), ⌘C (Copy) and ⌘A (Select
/// All) sit on their menu items even with no handler yet: no program reads
/// a byte, and the window keeps its one tab and one pane.
async fn unhandled_menu_keys_through_appkit_send_nothing(cx: &mut AsyncApp) -> TestResult {
    let win = Win::open(cx, "unhandled_menu_keys_through_appkit_send_nothing").await?;
    for (code, chars, modifiers, name) in [
        (KEY_COMMA, ",", CMD, "⌘,"),
        (KEY_T, "T", CMD | SHIFT, "⌘⇧T"),
        (KEY_C, "c", CMD, "⌘C"),
        (KEY_A, "a", CMD, "⌘A"),
    ] {
        win.press(code, chars, modifiers);
        win.probe.expect_all_empty(cx, name).await?;
        expect_eq(win.tab_count(cx)?, 1, &format!("tabs after {name}"))?;
        expect_eq(win.panes(cx)?.len(), 1, &format!("panes after {name}"))?;
        expect_eq(kimbo_windows(cx).len(), 1, &format!("windows after {name}"))?;
    }
    win.close(cx);
    Ok(())
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "cmd_d_through_appkit_splits_once" => cmd_d_through_appkit_splits_once(cx).await,
        "cmd_w_through_appkit_closes_one_pane" => cmd_w_through_appkit_closes_one_pane(cx).await,
        "cmd_w_held_after_cmd_d_closes_right_pane_only" => {
            cmd_w_held_after_cmd_d_closes_right_pane_only(cx).await
        }
        "cmd_w_held_after_cmd_d_closes_left_pane_only" => {
            cmd_w_held_after_cmd_d_closes_left_pane_only(cx).await
        }
        "cmd_arrows_through_appkit_move_focus" => cmd_arrows_through_appkit_move_focus(cx).await,
        "cmd_shift_w_through_appkit_closes_tab" => cmd_shift_w_through_appkit_closes_tab(cx).await,
        "cmd_n_through_appkit_opens_one_window" => cmd_n_through_appkit_opens_one_window(cx).await,
        "unhandled_menu_keys_through_appkit_send_nothing" => {
            unhandled_menu_keys_through_appkit_send_nothing(cx).await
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
        eprintln!("pane_appkit tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "pane_appkit");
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
                // Let a failed test's window go before the next opens.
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
