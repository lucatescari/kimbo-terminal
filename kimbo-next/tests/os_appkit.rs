//! OS integration on a real `NSWindow` (plan 6, phase F).
//!
//! `view_accepts_first_mouse`: a click on a background Kimbo window must
//! reach Kimbo, not only bring the window forward (Task 20). AppKit asks
//! the view under the pointer `-acceptsFirstMouse:`; gpui's view answers
//! it. The test hit-tests the real window and asks the view it finds the
//! same question AppKit does, in-process.
//!
//! `app_delegate_open_urls_reaches_kimbo`: a folder from Finder, the Dock
//! or a `kimbo-next://` link reaches the app as AppKit's
//! `-[NSApplicationDelegate application:openURLs:]`. The test sends that
//! message to the real app delegate in-process, as LaunchServices would,
//! and checks a window opened with a tab whose shell runs in the folder.
//!
//! `info_plist_declares_scheme_and_folders`: the bundle's Info.plist, read
//! with `plutil`, declares the URL scheme and folders.
//!
//! `menu_keys_during_a_confirm_dialog_run_nothing`: ⌘T, ⌘W and ⌘Q typed
//! while a confirm dialog is up go through AppKit's real menu
//! (`support::ime::press_key`, `-[NSApplication sendEvent:]` in-process)
//! and do nothing: one dialog, the same tabs, the app still running.
//!
//! `dock_reopen_opens_a_window`: a Dock click with no window open reaches
//! the app delegate as `applicationShouldHandleReopen:hasVisibleWindows:`;
//! the test sends it in-process and checks one window opened, and that a
//! second click with that window open (minimized, as AppKit reports it)
//! opens none.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. A watchdog ends the process with a failure after
//! [`TIMEOUT`]. Pass a substring to run only matching tests.

mod support;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, WindowHandle};
use kimbo_next::{open_main_window, KimboWindow};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{msg_send, MainThreadMarker};
use objc2_app_kit::NSView;
use objc2_foundation::NSPoint;

use support::appkit::{gpui_view, ns_window};
use support::ime;

const TIMEOUT: Duration = Duration::from_secs(60);

const TESTS: [&str; 5] = [
    "view_accepts_first_mouse",
    "app_delegate_open_urls_reaches_kimbo",
    "info_plist_declares_scheme_and_folders",
    "menu_keys_during_a_confirm_dialog_run_nothing",
    "dock_reopen_opens_a_window",
];

/// `NSEventModifierFlagCommand`.
const CMD: usize = 1 << 20;
/// macOS virtual key codes (`kVK_ANSI_*`).
const KEY_T: u16 = 17;
const KEY_W: u16 = 13;
const KEY_Q: u16 = 12;

type TestResult = Result<(), String>;

fn closed(e: impl std::fmt::Display) -> String {
    format!("window closed: {e}")
}

async fn wait(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn open(cx: &mut AsyncApp) -> Result<WindowHandle<KimboWindow>, String> {
    let window = cx
        .update(open_main_window)
        .await
        .map_err(|e| format!("main window did not open: {e:#}"))?;
    cx.update(|cx| cx.activate(true));
    window
        .update(cx, |_, window, _| window.activate_window())
        .map_err(closed)?;
    let started = Instant::now();
    while !window
        .update(cx, |_, window, _| window.is_window_active())
        .map_err(closed)?
    {
        if started.elapsed() > Duration::from_secs(10) {
            return Err("the window never became active".into());
        }
        wait(cx, 50).await;
    }
    wait(cx, 200).await;
    Ok(window)
}

fn accepts_first_mouse(view: &AnyObject) -> bool {
    let event: *mut AnyObject = std::ptr::null_mut();
    // SAFETY: an NSView, on the main thread; nil is a valid event.
    let yes: Bool = unsafe { msg_send![view, acceptsFirstMouse: event] };
    yes.as_bool()
}

/// AppKit sends a press to the view its hit test finds and asks that view
/// `-acceptsFirstMouse:`. Across the window (a 5 x 5 grid of points from
/// the title bar to the status bar, edges included) that view is gpui's
/// and it answers YES. A plain NSView answers NO, so the question is real.
///
/// The content view itself is a plain container (gpui's view and the
/// vibrancy view are its subviews) and answers NO, but no press ever goes
/// to it: gpui's view fills it and is on top.
async fn view_accepts_first_mouse(cx: &mut AsyncApp) -> TestResult {
    let window = open(cx).await?;
    let result = window
        .update(cx, |_, window, _| -> TestResult {
            let ns_window = ns_window(window)?;
            let gpui = gpui_view(window)?;
            let content = ns_window
                .contentView()
                .ok_or("NSWindow has no content view")?;
            let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
            if accepts_first_mouse(&NSView::new(mtm)) {
                return Err("a plain NSView answered YES: the check cannot fail".into());
            }
            let frame = content.frame();
            for i in 0..5 {
                for j in 0..5 {
                    // Inset half a point so the edges are inside.
                    let at = NSPoint::new(
                        frame.origin.x + 0.5 + (frame.size.width - 1.0) * f64::from(i) / 4.0,
                        frame.origin.y + 0.5 + (frame.size.height - 1.0) * f64::from(j) / 4.0,
                    );
                    // SAFETY: AppKit view, main thread; the point is in the
                    // content view's superview's coordinates, as hitTest
                    // wants.
                    let hit: Option<Retained<NSView>> =
                        unsafe { msg_send![&*content, hitTest: at] };
                    let hit = hit.ok_or_else(|| format!("nothing under {at:?}"))?;
                    if Retained::as_ptr(&hit) != Retained::as_ptr(&gpui) {
                        return Err(format!(
                            "the press at {at:?} goes to {:?}, not gpui's view",
                            hit.class().name()
                        ));
                    }
                    if !accepts_first_mouse(&hit) {
                        return Err(format!("acceptsFirstMouse: NO for the press at {at:?}"));
                    }
                }
            }
            Ok(())
        })
        .map_err(closed)?;
    let _ = window.update(cx, |_, window, _| window.remove_window());
    result
}

/// Sends `application:openURLs:` with a file URL for `dir` to the app's
/// delegate, on the main thread.
fn send_open_urls(dir: &std::path::Path) -> TestResult {
    use objc2::runtime::AnyClass;
    use objc2_foundation::{NSArray, NSString};
    let ns_app = AnyClass::get(c"NSApplication").ok_or("no NSApplication")?;
    let url_class = AnyClass::get(c"NSURL").ok_or("no NSURL")?;
    let path = NSString::from_str(dir.to_str().ok_or("path is not UTF-8")?);
    // SAFETY: AppKit and Foundation on the main thread; the selectors exist
    // and return autoreleased or retained objects as declared.
    unsafe {
        let app: *mut AnyObject = msg_send![ns_app, sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        if delegate.is_null() {
            return Err("the app has no delegate".into());
        }
        let url: Option<Retained<AnyObject>> =
            msg_send![url_class, fileURLWithPath: &*path, isDirectory: Bool::YES];
        let url = url.ok_or("NSURL fileURLWithPath: returned nil")?;
        let urls = NSArray::from_retained_slice(&[url]);
        let _: () = msg_send![delegate, application: app, openURLs: &*urls];
    }
    Ok(())
}

async fn app_delegate_open_urls_reaches_kimbo(cx: &mut AsyncApp) -> TestResult {
    let dir = support::test_home("os_appkit").join("from finder");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let want = std::fs::canonicalize(&dir).map_err(|e| e.to_string())?;
    let before: Vec<_> = cx.update(|cx| cx.windows());
    send_open_urls(&dir)?;
    let started = Instant::now();
    loop {
        wait(cx, 50).await;
        let found = cx.update(|cx| {
            cx.windows()
                .into_iter()
                .filter(|w| !before.contains(w))
                .filter_map(|w| w.downcast::<KimboWindow>())
                .find_map(|w| {
                    w.update(cx, |root, _, cx| {
                        (0..root.tabs().len()).any(|ix| {
                            let panes = root.tabs().panes(ix);
                            panes
                                .view(panes.active())
                                .and_then(|v| v.read(cx).pane().cwd())
                                .is_some_and(|cwd| cwd == want)
                        })
                    })
                    .ok()
                    .filter(|found| *found)
                    .map(|_| w)
                })
        });
        if let Some(window) = found {
            let _ = window.update(cx, |_, window, _| window.remove_window());
            return Ok(());
        }
        if started.elapsed() > Duration::from_secs(10) {
            return Err(format!("no window with a tab at {} opened", want.display()));
        }
    }
}

/// `plutil -extract <key path> raw` on packaging/Info.plist.
fn plist(key: &str) -> Result<String, String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/packaging/Info.plist");
    let out = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-", path])
        .output()
        .map_err(|e| format!("plutil: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{key}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

async fn info_plist_declares_scheme_and_folders(_cx: &mut AsyncApp) -> TestResult {
    let checks = [
        ("CFBundleURLTypes.0.CFBundleURLSchemes.0", "kimbo-next"),
        (
            "CFBundleURLTypes.0.CFBundleURLName",
            "Kimbo Next folder link",
        ),
        (
            "CFBundleDocumentTypes.0.LSItemContentTypes.0",
            "public.folder",
        ),
        ("CFBundleDocumentTypes.0.CFBundleTypeRole", "Viewer"),
        ("CFBundleDocumentTypes.0.LSHandlerRank", "Alternate"),
    ];
    for (key, want) in checks {
        let got = plist(key)?;
        if got != want {
            return Err(format!("{key} is {got:?}, want {want:?}"));
        }
    }
    for (key, len) in [
        ("CFBundleURLTypes", "1"),
        ("CFBundleURLTypes.0.CFBundleURLSchemes", "1"),
        ("CFBundleDocumentTypes", "1"),
        ("CFBundleDocumentTypes.0.LSItemContentTypes", "1"),
    ] {
        let got = plist(key)?;
        if got != len {
            return Err(format!("{key} has {got} entries, want {len}"));
        }
    }
    Ok(())
}

fn kimbo_windows(cx: &mut AsyncApp) -> Vec<WindowHandle<KimboWindow>> {
    cx.update(|cx| {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<KimboWindow>())
            .collect()
    })
}

/// A close question over the window; ⌘T, ⌘W and ⌘Q pressed through
/// AppKit (the menu's key equivalents) while it is up. Afterwards the
/// same dialog is the only one, the window has the tabs it had, no window
/// opened or closed and the app still runs.
async fn menu_keys_during_a_confirm_dialog_run_nothing(cx: &mut AsyncApp) -> TestResult {
    let window = open(cx).await?;
    let ns = window
        .update(cx, |_, window, _| ns_window(window))
        .map_err(closed)??;
    let copy = kimbo_next::confirm::copy_for(kimbo_next::confirm::ConfirmKind::ClosePane, &[]);
    let asked = window
        .update(cx, |root, win, cx| {
            root.confirm_close(copy, |_, _, _, _| {}, win, cx)
        })
        .map_err(closed)?;
    if !asked {
        return Err("the dialog did not open".into());
    }
    let dialog_id = |cx: &mut AsyncApp| {
        window
            .update(cx, |root, _, _| root.confirm().map(|d| d.entity_id()))
            .map_err(closed)
    };
    let first = dialog_id(cx)?.ok_or("no dialog")?;
    let tabs = window
        .update(cx, |root, _, _| root.tabs().len())
        .map_err(closed)?;
    let windows = kimbo_windows(cx).len();
    cx.update(|cx| cx.set_global(kimbo_next::QuitRequests::default()));
    for (code, chars, name) in [(KEY_T, "t", "⌘T"), (KEY_W, "w", "⌘W"), (KEY_Q, "q", "⌘Q")] {
        ime::press_key(&ns, code, chars, CMD);
        wait(cx, 300).await;
        let now = dialog_id(cx)?;
        if now != Some(first) {
            return Err(format!("after {name} the dialog is {now:?}, was {first:?}"));
        }
        let now_tabs = window
            .update(cx, |root, _, _| root.tabs().len())
            .map_err(closed)?;
        if now_tabs != tabs {
            return Err(format!(
                "after {name} the window has {now_tabs} tabs, had {tabs}"
            ));
        }
        let now_windows = kimbo_windows(cx).len();
        if now_windows != windows {
            return Err(format!("after {name} {now_windows} windows, had {windows}"));
        }
        if cx.update(|cx| cx.global::<kimbo_next::QuitRequests>().0) != 0 {
            return Err(format!("{name} asked the app to quit"));
        }
    }
    let dialog = window
        .update(cx, |root, _, _| root.confirm().cloned())
        .map_err(closed)?
        .ok_or("no dialog")?;
    dialog.update(cx, |d, cx| d.answer(false, cx));
    wait(cx, 100).await;
    let _ = window.update(cx, |_, window, _| window.remove_window());
    Ok(())
}

/// Sends `applicationShouldHandleReopen:hasVisibleWindows:` to the app's
/// delegate, on the main thread, as the Dock does on a click.
fn send_reopen(visible: bool) -> TestResult {
    use objc2::runtime::AnyClass;
    let ns_app = AnyClass::get(c"NSApplication").ok_or("no NSApplication")?;
    // SAFETY: AppKit on the main thread; the delegate implements the
    // selector (gpui's app delegate) and returns BOOL.
    unsafe {
        let app: *mut AnyObject = msg_send![ns_app, sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        if delegate.is_null() {
            return Err("the app has no delegate".into());
        }
        let _: Bool = msg_send![
            delegate,
            applicationShouldHandleReopen: app,
            hasVisibleWindows: Bool::new(visible)
        ];
    }
    Ok(())
}

/// With every window closed, a Dock click opens exactly one window; a
/// second click, with that window open (but reported not visible, as
/// when it is minimized), opens none.
async fn dock_reopen_opens_a_window(cx: &mut AsyncApp) -> TestResult {
    for window in cx.update(|cx| cx.windows()) {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    let started = Instant::now();
    while !cx.update(|cx| cx.windows()).is_empty() {
        if started.elapsed() > Duration::from_secs(10) {
            return Err("the windows never closed".into());
        }
        wait(cx, 50).await;
    }
    send_reopen(false)?;
    let started = Instant::now();
    while kimbo_windows(cx).is_empty() {
        if started.elapsed() > Duration::from_secs(10) {
            return Err("no window opened on reopen".into());
        }
        wait(cx, 50).await;
    }
    wait(cx, 500).await;
    let n = kimbo_windows(cx).len();
    if n != 1 {
        return Err(format!("reopen opened {n} windows"));
    }
    // AppKit says "no visible windows" too when every window is
    // minimized (gpui forwards only that case): a window is open, so
    // Kimbo opens none.
    send_reopen(false)?;
    wait(cx, 500).await;
    let n = kimbo_windows(cx).len();
    if n != 1 {
        return Err(format!("a reopen with a window open left {n} windows"));
    }
    for window in cx.update(|cx| cx.windows()) {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    Ok(())
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "view_accepts_first_mouse" => view_accepts_first_mouse(cx).await,
        "app_delegate_open_urls_reaches_kimbo" => app_delegate_open_urls_reaches_kimbo(cx).await,
        "info_plist_declares_scheme_and_folders" => {
            info_plist_declares_scheme_and_folders(cx).await
        }
        "menu_keys_during_a_confirm_dialog_run_nothing" => {
            menu_keys_during_a_confirm_dialog_run_nothing(cx).await
        }
        "dock_reopen_opens_a_window" => dock_reopen_opens_a_window(cx).await,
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
        eprintln!("os_appkit tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    // The app's own URL handlers on the real gpui application, as `run`
    // registers them (without its quit-on-last-window mode: the tests
    // close their windows).
    let app = gpui_platform::application();
    let opens = kimbo_next::os::register(&app);
    app.run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "os_appkit");
        opens.start(cx);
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
            }
            support::exit(if failed { 101 } else { 0 });
        })
        .detach();
    });
    unreachable!("gpui Application::run returned");
}
