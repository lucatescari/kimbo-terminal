//! The blur probe (`KIMBO_NEXT_BLUR_PROBE`), on a real `NSWindow`.
//!
//! The probe is an `NSVisualEffectView` that blurs gpui's own content
//! (blending within the window) and sits above gpui's Metal view, with a
//! clear hole where a dialog would be. These tests open the main window
//! through a real gpui `Application`, attach the probe, and ask AppKit:
//! where the view sits, what it blends, which view a click at a point lands
//! on, and whether a key still reaches the shell in the pane. Keys are
//! `NSEvent`s handed to `-[NSApplication sendEvent:]` in this process,
//! never posted to the OS (`support::ime`). Nothing is stubbed.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. The tests run one after another inside one app; a watchdog
//! ends the process with a failure after [`TIMEOUT`]. Pass a substring to
//! run only matching tests (`support::runner`).

mod support;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{point, px, size, AsyncApp, Bounds, Pixels, Rgba, Window, WindowHandle};
use kimbo_next::look::TokenKey;
use kimbo_next::platform::scrim_probe;
use kimbo_next::{open_main_window, KimboWindow};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSView, NSVisualEffectBlendingMode, NSVisualEffectView};
use objc2_foundation::NSPoint;

use support::appkit::{effect_views, gpui_view, ns_window, vibrancy};
use support::ime;

/// Hard limit for the whole run.
const TIMEOUT: Duration = Duration::from_secs(60);
/// Limit for one condition to come true.
const WAIT: Duration = Duration::from_secs(10);

const TESTS: [&str; 5] = [
    "no_probe_without_the_env_switch",
    "env_switch_attaches_a_probe_tinted_with_the_scrim",
    "probe_sits_above_gpui_and_passes_hits_through",
    "keys_still_reach_the_terminal_with_probe_on",
    "detach_restores_the_view_tree",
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

/// Opens the main window, makes it active and waits for a drawn frame.
async fn open(cx: &mut AsyncApp) -> Result<WindowHandle<KimboWindow>, String> {
    let window = cx
        .update(open_main_window)
        .await
        .map_err(|e| format!("main window did not open: {e:#}"))?;
    // Closing the previous test's window can leave the app inactive, and a
    // window of an inactive app never becomes key.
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
    wait(cx, 200).await;
    Ok(window)
}

fn close(window: WindowHandle<KimboWindow>, cx: &mut AsyncApp) {
    let _ = window.update(cx, |_, window, _| window.remove_window());
}

/// The 400 x 240 hole in the centre of the window's content.
fn centre_hole(window: &Window) -> Bounds<Pixels> {
    let viewport = window.viewport_size();
    let hole = size(px(400.0), px(240.0));
    Bounds::new(
        point(
            (viewport.width - hole.width) / 2.0,
            (viewport.height - hole.height) / 2.0,
        ),
        hole,
    )
}

fn scrim(cx: &mut AsyncApp) -> Rgba {
    cx.update(|cx| kimbo_next::look::current(cx).rgba(TokenKey::Scrim))
}

/// Attaches the probe with the centre hole and the theme's scrim; returns
/// the hole.
fn attach(window: WindowHandle<KimboWindow>, cx: &mut AsyncApp) -> Result<Bounds<Pixels>, String> {
    let tint = scrim(cx);
    window
        .update(cx, |_, window, _| {
            let hole = centre_hole(window);
            scrim_probe::attach(window, hole, tint)
                .map(|()| hole)
                .map_err(|e| format!("attach failed: {e:#}"))
        })
        .map_err(closed)?
}

/// The window's content view (gpui's view's superview) and its subviews,
/// back to front, with the index of gpui's view in them.
struct Tree {
    content: Retained<NSView>,
    gpui: Retained<NSView>,
    subviews: Vec<Retained<NSView>>,
    gpui_index: usize,
}

fn tree(window: &Window) -> Result<Tree, String> {
    let gpui = gpui_view(window)?;
    let content = ns_window(window)?
        .contentView()
        .ok_or("NSWindow has no content view")?;
    let subviews = content.subviews().to_vec();
    let gpui_index = subviews
        .iter()
        .position(|v| Retained::as_ptr(v) == Retained::as_ptr(&gpui))
        .ok_or("gpui's view is not a direct subview of the content view")?;
    Ok(Tree {
        content,
        gpui,
        subviews,
        gpui_index,
    })
}

/// Effect views that are direct subviews of the content view, ordered
/// above gpui's view.
fn effects_above(t: &Tree) -> Vec<Retained<NSVisualEffectView>> {
    t.subviews[t.gpui_index + 1..]
        .iter()
        .filter_map(|v| v.clone().downcast::<NSVisualEffectView>().ok())
        .collect()
}

/// The view a click at `at` (window logical coordinates, top left origin)
/// lands on: the content view's `hitTest:`, which takes a point in its
/// superview's coordinates.
fn hit(t: &Tree, at: gpui::Point<Pixels>) -> Result<Option<Retained<NSView>>, String> {
    let bounds = t.content.bounds();
    let x = f64::from(f32::from(at.x));
    let y = f64::from(f32::from(at.y));
    let local = if t.content.isFlipped() {
        NSPoint::new(x, y)
    } else {
        NSPoint::new(x, bounds.size.height - y)
    };
    // SAFETY: AppKit view, main thread.
    let superview = unsafe { t.content.superview() };
    let in_super = t.content.convertPoint_toView(local, superview.as_deref());
    Ok(t.content.hitTest(in_super))
}

fn describe(view: &Option<Retained<NSView>>) -> String {
    match view {
        Some(v) => format!("{} at {:p}", v.class().name().to_string_lossy(), &**v),
        None => "nil".into(),
    }
}

/// Attached: an effect view, a direct subview of the content view ordered
/// above gpui's view, blending within the window; a click inside the hole
/// and one outside it both land on gpui's view.
async fn probe_sits_above_gpui_and_passes_hits_through(cx: &mut AsyncApp) -> TestResult {
    let window = open(cx).await?;
    let hole = attach(window, cx)?;
    let result = window
        .update(cx, |_, window, _| {
            let t = tree(window)?;
            let above = effects_above(&t);
            let Some(probe) = above.first() else {
                return Err(format!(
                    "no NSVisualEffectView above gpui's view in the content view's subviews \
                     (gpui at {} of {})",
                    t.gpui_index,
                    t.subviews.len()
                ));
            };
            if above.len() != 1 {
                return Err(format!("{} effect views above gpui's view", above.len()));
            }
            if probe.blendingMode() != NSVisualEffectBlendingMode::WithinWindow {
                return Err(format!(
                    "probe blending {:?}, expected WithinWindow",
                    probe.blendingMode()
                ));
            }
            let inside = hole.center();
            let outside = point(px(20.0), px(150.0));
            if hole.contains(&outside) {
                return Err("the outside point is inside the hole".into());
            }
            for (what, at) in [("inside the hole", inside), ("outside the hole", outside)] {
                let got = hit(&t, at)?;
                let is_gpui = got
                    .as_ref()
                    .is_some_and(|v| Retained::as_ptr(v) == Retained::as_ptr(&t.gpui));
                if !is_gpui {
                    return Err(format!(
                        "a click {what} at {at:?} lands on {}, expected gpui's view",
                        describe(&got)
                    ));
                }
            }
            Ok(())
        })
        .map_err(closed)?;
    // Probe notes, not assertions: AppKit builds the backdrop layer on a
    // later display pass; then the private radius is set and read back.
    wait(cx, 500).await;
    let radius = window
        .update(cx, |_, window, _| {
            let before = scrim_probe::blur_radius(window);
            let set = scrim_probe::set_blur_radius(window, scrim_probe::RADIUS);
            (before, set, scrim_probe::blur_radius(window))
        })
        .map_err(closed)?;
    eprintln!(
        "note: backdrop blur radius {:?}, set on {} layer(s), now {:?}",
        radius.0, radius.1, radius.2
    );
    close(window, cx);
    result
}

/// The prompt row: the last non-empty row, once it ends with the shell's
/// `$` (or `#`).
fn prompt_row(shown: &[String]) -> Option<String> {
    let last = shown.iter().rev().find(|r| !r.trim().is_empty())?;
    let t = last.trim_end();
    (t.ends_with('$') || t.ends_with('#')).then(|| t.to_owned())
}

/// With the probe on, `e` then Return through `sendEvent:` reach the shell:
/// the pane shows the prompt followed by the typed `e`, and the shell then
/// prints a new prompt below it.
async fn keys_still_reach_the_terminal_with_probe_on(cx: &mut AsyncApp) -> TestResult {
    let window = open(cx).await?;
    let view = window
        .update(cx, |root, _, _| root.terminal().cloned())
        .map_err(closed)?
        .ok_or("the window has no terminal")?;
    let shown = |cx: &mut AsyncApp| view.read_with(cx, |v, _| v.visible_text());
    wait_for(cx, "the shell prompt", |cx| {
        prompt_row(&shown(cx)).is_some()
    })
    .await?;
    let prompt = prompt_row(&shown(cx)).ok_or("the prompt went away")?;
    attach(window, cx)?;
    let ns = window
        .update(cx, |_, window, _| ns_window(window))
        .map_err(closed)??;
    ime::press_key(&ns, ime::KEY_E, "e", 0);
    ime::press_key(&ns, ime::KEY_RETURN, "\r", 0);
    let typed = format!("{prompt} e");
    let result = wait_for(
        cx,
        "the typed e after the prompt, then a new prompt",
        |cx| {
            let rows = shown(cx);
            let at = rows.iter().position(|r| r.trim_end() == typed);
            at.is_some_and(|at| prompt_row(&rows[at + 1..]).is_some())
        },
    )
    .await
    .map_err(|e| format!("{e}; shown:\n{}", shown(cx).join("\n")));
    close(window, cx);
    result
}

/// Detached: no effect view is left above gpui's view, and the behind
/// window vibrancy view under it is the same view, still installed.
async fn detach_restores_the_view_tree(cx: &mut AsyncApp) -> TestResult {
    let window = open(cx).await?;
    let before = window
        .update(cx, |_, window, _| vibrancy(window))
        .map_err(closed)??;
    attach(window, cx)?;
    let result = window
        .update(cx, |_, window, _| {
            if effects_above(&tree(window)?).is_empty() {
                return Err("attach put no effect view above gpui's view".into());
            }
            scrim_probe::detach(window);
            let t = tree(window)?;
            let left = effects_above(&t);
            if !left.is_empty() {
                return Err(format!(
                    "{} effect views still above gpui's view",
                    left.len()
                ));
            }
            let all = effect_views(&t.content).len();
            if all != 1 {
                return Err(format!(
                    "{all} effect views under the content view, expected the vibrancy view only"
                ));
            }
            let after = vibrancy(window)?;
            if !after.same_effect_view(&before) {
                return Err("the behind-window vibrancy view was replaced".into());
            }
            if after.blending != NSVisualEffectBlendingMode::BehindWindow {
                return Err(format!(
                    "vibrancy blending {:?}, expected BehindWindow",
                    after.blending
                ));
            }
            match (after.effect_index, after.gpui_index) {
                (Some(e), Some(g)) if e < g => Ok(()),
                _ => Err("the vibrancy view is no longer behind gpui's view".into()),
            }
        })
        .map_err(closed)?;
    close(window, cx);
    result
}

/// The environment switch the window reads when it opens.
const PROBE_ENV: &str = "KIMBO_NEXT_BLUR_PROBE";

/// A `CGColorRef`, typed so objc2 checks it against Core Animation's
/// `fillColor`.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct CgColor(*mut std::ffi::c_void);

// SAFETY: a pointer to the opaque `CGColor` struct, as Core Animation
// declares it.
unsafe impl objc2::encode::Encode for CgColor {
    const ENCODING: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColor", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorGetNumberOfComponents(color: *mut std::ffi::c_void) -> usize;
    fn CGColorGetComponents(color: *mut std::ffi::c_void) -> *const f64;
}

/// The colour the probe's tint layer fills with: the `fillColor` of the
/// `CAShapeLayer` of a subview of the probe, as straight sRGB components.
fn tint_of(probe: &NSVisualEffectView) -> Result<Rgba, String> {
    for sub in probe.subviews().to_vec() {
        // SAFETY: NSView's `layer` and CAShapeLayer's `fillColor` (a
        // CGColorRef the layer owns, used before the layer can change);
        // Core Graphics getters with their documented signatures. Main
        // thread.
        unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![&*sub, layer];
            let Some(layer) = layer else { continue };
            let shape = objc2::runtime::AnyClass::get(c"CAShapeLayer").ok_or("no CAShapeLayer")?;
            let is_shape: bool = msg_send![&*layer, isKindOfClass: shape];
            if !is_shape {
                continue;
            }
            let color: CgColor = msg_send![&*layer, fillColor];
            if color.0.is_null() {
                return Err("the tint layer has no fill colour".into());
            }
            let n = CGColorGetNumberOfComponents(color.0);
            if n != 4 {
                return Err(format!("the tint colour has {n} components, expected RGBA"));
            }
            let c = std::slice::from_raw_parts(CGColorGetComponents(color.0), 4);
            return Ok(Rgba {
                r: c[0] as f32,
                g: c[1] as f32,
                b: c[2] as f32,
                a: c[3] as f32,
            });
        }
    }
    Err("the probe has no subview backed by a CAShapeLayer (the tint)".into())
}

/// Opened the normal way with the switch unset: nothing above gpui's view
/// and exactly one effect view (the behind-window vibrancy).
async fn no_probe_without_the_env_switch(cx: &mut AsyncApp) -> TestResult {
    std::env::remove_var(PROBE_ENV);
    let window = open(cx).await?;
    let result = window
        .update(cx, |_, window, _| {
            let t = tree(window)?;
            let above = effects_above(&t);
            if !above.is_empty() {
                return Err(format!(
                    "{} effect views above gpui's view without {PROBE_ENV}",
                    above.len()
                ));
            }
            let all = effect_views(&t.content).len();
            if all != 1 {
                return Err(format!(
                    "{all} effect views under the content view, expected exactly 1"
                ));
            }
            Ok(())
        })
        .map_err(closed)?;
    close(window, cx);
    result
}

/// With `KIMBO_NEXT_BLUR_PROBE=1` when the window opens (Kimbo Light, so
/// a dark default would show), the window itself attaches a probe above
/// gpui's view whose tint is the theme's `scrim`, within rounding.
async fn env_switch_attaches_a_probe_tinted_with_the_scrim(cx: &mut AsyncApp) -> TestResult {
    let light = kimbo_config::look::builtin("kimbo-light").ok_or("no kimbo-light")?;
    let dark = cx.update(|cx| kimbo_next::look::current(cx).theme.clone());
    cx.update(|cx| kimbo_next::look::set_theme(cx, light));
    std::env::set_var(PROBE_ENV, "1");
    let opened = open(cx).await;
    std::env::remove_var(PROBE_ENV);
    let expected = scrim(cx);
    let result = match opened {
        Err(e) => Err(e),
        Ok(window) => {
            let r = window
                .update(cx, |_, window, _| {
                    let t = tree(window)?;
                    let above = effects_above(&t);
                    let [probe] = above.as_slice() else {
                        return Err(format!(
                            "{} effect views above gpui's view, expected the probe only",
                            above.len()
                        ));
                    };
                    let got = tint_of(probe)?;
                    let close_enough = [
                        (got.r, expected.r),
                        (got.g, expected.g),
                        (got.b, expected.b),
                        (got.a, expected.a),
                    ]
                    .iter()
                    .all(|(g, e)| (g - e).abs() <= 0.5 / 255.0);
                    if close_enough {
                        Ok(())
                    } else {
                        Err(format!(
                            "tint is {got:?}, expected the theme's scrim {expected:?}"
                        ))
                    }
                })
                .map_err(closed)?;
            close(window, cx);
            r
        }
    };
    cx.update(|cx| kimbo_next::look::set_theme(cx, dark));
    result
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "probe_sits_above_gpui_and_passes_hits_through" => {
            probe_sits_above_gpui_and_passes_hits_through(cx).await
        }
        "keys_still_reach_the_terminal_with_probe_on" => {
            keys_still_reach_the_terminal_with_probe_on(cx).await
        }
        "detach_restores_the_view_tree" => detach_restores_the_view_tree(cx).await,
        "no_probe_without_the_env_switch" => no_probe_without_the_env_switch(cx).await,
        "env_switch_attaches_a_probe_tinted_with_the_scrim" => {
            env_switch_attaches_a_probe_tinted_with_the_scrim(cx).await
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
        eprintln!("blur_probe tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "blur_probe");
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
