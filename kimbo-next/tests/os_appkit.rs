//! OS integration on a real `NSWindow` (plan 6, phase F).
//!
//! `view_accepts_first_mouse`: a click on a background Kimbo window must
//! reach Kimbo, not only bring the window forward (Task 20). AppKit asks
//! the view under the pointer `-acceptsFirstMouse:`; gpui's view answers
//! it. The test hit-tests the real window and asks the view it finds the
//! same question AppKit does, in-process.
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

const TIMEOUT: Duration = Duration::from_secs(60);

const TESTS: [&str; 1] = ["view_accepts_first_mouse"];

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

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "view_accepts_first_mouse" => view_accepts_first_mouse(cx).await,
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

    gpui_platform::application().run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "os_appkit");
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
