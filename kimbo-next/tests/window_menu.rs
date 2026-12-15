//! The Window menu on a real app: AppKit lists every open window in
//! `NSApp.windowsMenu` by its title, which is the window's active tab
//! label followed by ` · Kimbo Next`. Also ⌘⇧T (Reopen Closed Tab)
//! through AppKit, where the File menu's key equivalent and gpui's keymap
//! both see the key.
//!
//! Keys are key down `NSEvent`s handed to `-[NSApplication sendEvent:]` in
//! this process (`support::ime::press_key`), the route a typed key takes
//! past the menu bar's key equivalents and gpui's keymap. Menu items are
//! read from, and performed on, the real `NSMenu`. Nothing is posted to
//! the OS: no `CGEventPost`, no System Events.
//!
//! Every pane runs `/bin/sh` with an empty `ENV` and a temporary `HOME`
//! (`TerminalLaunch::isolated_sh`); the process's own `HOME` is a temporary
//! folder too, so nothing reads or writes the user's data.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. The tests run one after another inside one app, windows
//! are removed between tests, and a watchdog ends the process with a
//! failure after [`TIMEOUT`]. Pass a substring to run only matching tests.

mod support;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, WindowHandle};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_app_kit::NSWindow;
use objc2_foundation::NSString;

use kimbo_next::{open_main_window, KimboWindow, NewWindow};
use support::ime;

/// Hard limit for the whole run.
const TIMEOUT: Duration = Duration::from_secs(120);
/// Limit for one wait (a window opening, a title changing).
const WAIT: Duration = Duration::from_secs(10);

/// `NSEventModifierFlagCommand`, `...Shift`.
const CMD: usize = 1 << 20;
const SHIFT: usize = 1 << 17;
/// `kVK_ANSI_T`, `kVK_ANSI_W`.
const KEY_T: u16 = 17;
const KEY_W: u16 = 13;

const TESTS: [&str; 3] = [
    "window_menu_lists_every_window_by_its_tab",
    "picking_a_window_item_focuses_it",
    "cmd_shift_t_through_appkit_reopens",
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
    what: impl Fn() -> String,
    mut check: impl FnMut(&mut AsyncApp) -> bool,
) -> TestResult {
    let deadline = Instant::now() + WAIT;
    loop {
        if check(cx) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("timed out after {WAIT:?} waiting for {}", what()));
        }
        wait(cx, 20).await;
    }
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

/// Activates `window` and waits until it is active (key).
async fn make_key(cx: &mut AsyncApp, window: WindowHandle<KimboWindow>) -> TestResult {
    cx.update(|cx| cx.activate(true));
    window
        .update(cx, |_, window, _| window.activate_window())
        .map_err(closed)?;
    wait_for(
        cx,
        || "the window to become active".into(),
        |cx| {
            window
                .update(cx, |_, window, _| window.is_window_active())
                .unwrap_or(false)
        },
    )
    .await
}

fn ns_window_of(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
) -> Result<Retained<NSWindow>, String> {
    window
        .update(cx, |_, window, _| support::appkit::ns_window(window))
        .map_err(closed)?
}

/// A folder named `name` under this test's temporary root.
fn folder(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("test folder");
    dir
}

/// Moves the shell of `window`'s front pane to `dir` and has it report its
/// folder with OSC 7, as a shell's prompt hook does.
fn cd(cx: &mut AsyncApp, window: WindowHandle<KimboWindow>, dir: &Path) -> TestResult {
    let line = format!(
        "cd '{}' && printf '\\033]7;file://localhost%s\\007' \"$PWD\"\n",
        dir.display()
    );
    let ok = window
        .update(cx, |root, _, cx| {
            root.tabs()
                .active_view()
                .is_some_and(|v| v.read(cx).pane().write(line.as_bytes()))
        })
        .map_err(closed)?;
    if ok {
        Ok(())
    } else {
        Err("the front pane did not take the input".into())
    }
}

// AppKit objects read with plain messages (main thread only).

fn ns_app() -> Retained<AnyObject> {
    let class = AnyClass::get(c"NSApplication").expect("NSApplication class");
    // SAFETY: AppKit class method; main thread.
    unsafe { msg_send![class, sharedApplication] }
}

fn windows_menu() -> Result<Retained<AnyObject>, String> {
    let app = ns_app();
    // SAFETY: AppKit getter; main thread.
    let menu: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, windowsMenu] };
    menu.ok_or_else(|| "NSApp has no windowsMenu".into())
}

/// One item of the Window menu: its title, and the window it brings
/// forward (AppKit's window items target their window).
struct Item {
    index: isize,
    title: String,
    target: *const AnyObject,
}

fn menu_items() -> Result<Vec<Item>, String> {
    let menu = windows_menu()?;
    // SAFETY: AppKit getters on objects AppKit owns; main thread.
    unsafe {
        let count: isize = msg_send![&*menu, numberOfItems];
        let mut items = Vec::new();
        for index in 0..count {
            let item: Retained<AnyObject> = msg_send![&*menu, itemAtIndex: index];
            let title: Option<Retained<NSString>> = msg_send![&*item, title];
            let target: *const AnyObject = msg_send![&*item, target];
            items.push(Item {
                index,
                title: title.map(|s| s.to_string()).unwrap_or_default(),
                target,
            });
        }
        Ok(items)
    }
}

fn titles() -> Vec<String> {
    menu_items()
        .map(|items| items.into_iter().map(|i| i.title).collect())
        .unwrap_or_default()
}

/// The Window menu item that brings `window` forward, if any.
fn item_for(window: &NSWindow) -> Option<Item> {
    let ptr = window as *const NSWindow as *const AnyObject;
    menu_items().ok()?.into_iter().find(|i| i.target == ptr)
}

fn item_title(window: &NSWindow) -> Option<String> {
    item_for(window).map(|i| i.title)
}

async fn wait_item_title(cx: &mut AsyncApp, window: &NSWindow, want: &str) -> TestResult {
    wait_for(
        cx,
        || {
            format!(
                "the window's item to read {want:?}; it reads {:?}, the menu holds {:?}",
                item_title(window),
                titles()
            )
        },
        |_| item_title(window).as_deref() == Some(want),
    )
    .await
}

fn key_window() -> *const AnyObject {
    let app = ns_app();
    // SAFETY: AppKit getter; main thread.
    let key: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, keyWindow] };
    key.map_or(std::ptr::null(), |w| Retained::as_ptr(&w))
}

/// Opens the main window with its tab in `a` and a second window (File >
/// New Window) with its tab in `b`; waits until both items show their tab.
async fn two_windows(
    cx: &mut AsyncApp,
    root: &Path,
) -> Result<(WindowHandle<KimboWindow>, WindowHandle<KimboWindow>), String> {
    let main = cx
        .update(open_main_window)
        .await
        .map_err(|e| format!("main window did not open: {e:#}"))?;
    make_key(cx, main).await?;
    cx.update(|cx| cx.dispatch_action(&NewWindow));
    wait_for(
        cx,
        || "a second window".into(),
        |cx| kimbo_windows(cx).len() >= 2,
    )
    .await?;
    let second = kimbo_windows(cx)
        .into_iter()
        .find(|w| w.window_id() != main.window_id())
        .ok_or("no second window")?;
    let (a, b) = (folder(root, "a"), folder(root, "b"));
    cd(cx, main, &a)?;
    cd(cx, second, &b)?;
    let main_ns = ns_window_of(cx, main)?;
    let second_ns = ns_window_of(cx, second)?;
    wait_item_title(cx, &main_ns, "a · Kimbo Next").await?;
    wait_item_title(cx, &second_ns, "b · Kimbo Next").await?;
    Ok((main, second))
}

/// Two windows show their active tab's folder in the Window menu; a new
/// tab in the second (⌘T through AppKit) renames that window's item once
/// the tab reports its folder; closing the second window removes its
/// item. The menu also offers Bring All to Front.
async fn window_menu_lists_every_window_by_its_tab(cx: &mut AsyncApp, root: &Path) -> TestResult {
    let (main, second) = two_windows(cx, root).await?;
    let main_ns = ns_window_of(cx, main)?;
    let second_ns = ns_window_of(cx, second)?;
    let all = titles();
    for want in ["a · Kimbo Next", "b · Kimbo Next", "Bring All to Front"] {
        if !all.iter().any(|t| t == want) {
            return Err(format!("the Window menu has no {want:?}: {all:?}"));
        }
    }

    make_key(cx, second).await?;
    ime::press_key(&second_ns, KEY_T, "t", CMD);
    wait_for(
        cx,
        || "a second tab in the second window".into(),
        |cx| second.update(cx, |r, _, _| r.tabs().len()).unwrap_or(0) == 2,
    )
    .await?;
    cd(cx, second, &folder(root, "c"))?;
    wait_item_title(cx, &second_ns, "c · Kimbo Next").await?;
    // The window not touched keeps its title.
    if item_title(&main_ns).as_deref() != Some("a · Kimbo Next") {
        return Err(format!(
            "the main window's item changed: {:?}",
            item_title(&main_ns)
        ));
    }

    second
        .update(cx, |_, window, _| window.remove_window())
        .map_err(closed)?;
    wait_for(
        cx,
        || format!("the closed window's item to go: {:?}", titles()),
        |_| !titles().iter().any(|t| t == "c · Kimbo Next"),
    )
    .await?;
    let all = titles();
    if !all.iter().any(|t| t == "a · Kimbo Next") {
        return Err(format!("the main window's item went too: {all:?}"));
    }
    Ok(())
}

/// Performing the second window's item (as a click on it does) makes that
/// window key.
async fn picking_a_window_item_focuses_it(cx: &mut AsyncApp, root: &Path) -> TestResult {
    let (main, second) = two_windows(cx, root).await?;
    let second_ns = ns_window_of(cx, second)?;
    make_key(cx, main).await?;
    let main_ns = ns_window_of(cx, main)?;
    if key_window() != Retained::as_ptr(&main_ns) as *const AnyObject {
        return Err("setup: the main window is not key".into());
    }
    let item = item_for(&second_ns).ok_or_else(|| {
        format!(
            "the second window has no item in the Window menu: {:?}",
            titles()
        )
    })?;
    let menu = windows_menu()?;
    // SAFETY: AppKit method on its own menu, with an index it listed; main
    // thread.
    unsafe {
        let _: () = msg_send![&*menu, performActionForItemAtIndex: item.index];
    }
    let want = Retained::as_ptr(&second_ns) as *const AnyObject;
    wait_for(
        cx,
        || "the second window to become key".into(),
        |cx| {
            key_window() == want
                && second
                    .update(cx, |_, window, _| window.is_window_active())
                    .unwrap_or(false)
        },
    )
    .await
}

fn tab_count(cx: &mut AsyncApp, window: WindowHandle<KimboWindow>) -> Result<usize, String> {
    window
        .update(cx, |root, _, _| root.tabs().len())
        .map_err(closed)
}

/// Waits until `window` holds `want` closed tabs, all captured.
async fn wait_closed(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    want: usize,
) -> TestResult {
    wait_for(
        cx,
        || format!("{want} captured closed tabs"),
        |cx| {
            window
                .update(cx, |root, _, _| {
                    root.closed_tab_count() == want && !root.closed_captures_pending()
                })
                .unwrap_or(false)
        },
    )
    .await
}

/// Three tabs (⌘T twice), the last two closed with ⌘⇧W: one ⌘⇧T through
/// `-[NSApplication sendEvent:]` brings back one tab, and one closed tab
/// is left. Were the File menu's key equivalent and the keymap both to
/// act, both closed tabs would come back.
async fn cmd_shift_t_through_appkit_reopens(cx: &mut AsyncApp, _root: &Path) -> TestResult {
    let main = cx
        .update(open_main_window)
        .await
        .map_err(|e| format!("main window did not open: {e:#}"))?;
    make_key(cx, main).await?;
    let ns = ns_window_of(cx, main)?;
    for want in [2, 3] {
        ime::press_key(&ns, KEY_T, "t", CMD);
        wait_for(
            cx,
            || format!("{want} tabs after ⌘T"),
            |cx| tab_count(cx, main).ok() == Some(want),
        )
        .await?;
    }
    for (want, closed_want) in [(2, 1), (1, 2)] {
        make_key(cx, main).await?;
        ime::press_key(&ns, KEY_W, "W", CMD | SHIFT);
        wait_for(
            cx,
            || format!("{want} tabs after ⌘⇧W"),
            |cx| tab_count(cx, main).ok() == Some(want),
        )
        .await?;
        wait_closed(cx, main, closed_want).await?;
    }

    make_key(cx, main).await?;
    ime::press_key(&ns, KEY_T, "T", CMD | SHIFT);
    wait_for(
        cx,
        || "a tab back after ⌘⇧T".into(),
        |cx| tab_count(cx, main).is_ok_and(|n| n >= 2),
    )
    .await?;
    // Give a second dispatch time to show.
    wait(cx, 500).await;
    let tabs = tab_count(cx, main)?;
    let left = main
        .update(cx, |root, _, _| root.closed_tab_count())
        .map_err(closed)?;
    if (tabs, left) != (2, 1) {
        return Err(format!(
            "after one ⌘⇧T: {tabs} tabs and {left} closed tabs, expected 2 and 1"
        ));
    }
    Ok(())
}

async fn run(name: &str, cx: &mut AsyncApp, root: &Path) -> TestResult {
    match name {
        "window_menu_lists_every_window_by_its_tab" => {
            window_menu_lists_every_window_by_its_tab(cx, root).await
        }
        "picking_a_window_item_focuses_it" => picking_a_window_item_focuses_it(cx, root).await,
        "cmd_shift_t_through_appkit_reopens" => cmd_shift_t_through_appkit_reopens(cx, root).await,
        other => Err(format!("unknown test {other}")),
    }
}

fn main() -> ExitCode {
    let selected = support::runner::Selection::from_args().select(&TESTS);
    if selected.is_empty() {
        return ExitCode::SUCCESS;
    }

    // A temporary HOME for the whole process, before gpui starts, so no
    // code path can reach the user's own folders.
    let home = support::test_home("window_menu_home");
    std::fs::create_dir_all(&home).expect("temp HOME");
    std::env::set_var("HOME", &home);
    std::env::set_var("CFFIXED_USER_HOME", &home);

    std::thread::spawn(|| {
        std::thread::sleep(TIMEOUT);
        eprintln!("window_menu tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "window_menu");
        cx.activate(true);
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut failed = false;
            for name in selected {
                let root = support::test_home("window_menu_dirs").join(name);
                let _ = std::fs::remove_dir_all(&root);
                match run(name, cx, &root).await {
                    Ok(()) => println!("test {name} ... ok"),
                    Err(message) => {
                        println!("test {name} ... FAILED\n  {message}");
                        failed = true;
                    }
                }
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
