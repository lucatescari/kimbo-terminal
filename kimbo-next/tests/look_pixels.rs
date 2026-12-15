//! Tests of the bundled fonts and the terminal font on the real Metal
//! renderer. Nothing is stubbed: fonts are registered by `kimbo_next::init`
//! and the frames are drawn by gpui's `MetalHeadlessRenderer` with Apple's
//! text system.
//!
//! `harness = false`, same runner as `tests/term_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::sync::Arc;

use gpui::{
    px, Bounds, Entity, Font, FontFeatures, FontStyle, FontWeight, HeadlessAppContext, Pixels,
    SharedString, WindowHandle,
};
use image::RgbaImage;
use kimbo_config::look::TerminalFont;
use kimbo_next::look::fonts::{installed_families, JETBRAINS_NERD_FAMILY};
use kimbo_next::term_view::font::cell_font;
use kimbo_next::{KimboWindow, TerminalLaunch, TerminalView};

use support::{activate, capture, headless, open, scale_factor};

const SCRIPT: &str = "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

fn view(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> Entity<TerminalView> {
    cx.update(|cx| {
        window
            .read(cx)
            .expect("window open")
            .terminal()
            .cloned()
            .expect("the window has a terminal")
    })
}

/// Opens a window whose pane prints `format` on a fixed 20 x 4 grid, in the
/// launch's default font (`font: None`).
fn open_term(
    cx: &mut HeadlessAppContext,
    tag: &str,
    format: &str,
) -> (WindowHandle<KimboWindow>, Entity<TerminalView>) {
    open_term_in(cx, tag, format, None)
}

/// As [`open_term`], with the launch's font set to `font`.
fn open_term_in(
    cx: &mut HeadlessAppContext,
    tag: &str,
    format: &str,
    font: Option<TerminalFont>,
) -> (WindowHandle<KimboWindow>, Entity<TerminalView>) {
    let mut launch = TerminalLaunch::isolated_sh(support::test_home(tag));
    launch.pane.cols = 20;
    launch.pane.rows = 4;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        SCRIPT.into(),
        format.into(),
    ]);
    launch.fit_to_window = false;
    launch.font = font;
    cx.update(|cx| cx.set_global(launch));
    let window = open(cx);
    activate(cx, window);
    let view = view(cx, window);
    (window, view)
}

/// Draws frames until `pred` holds for the screen text, then captures.
fn wait_for_text(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) -> RgbaImage {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let image = capture(cx, window);
        let rows = cx.update(|cx| view.read(cx).visible_text());
        if pred(&rows) {
            return image;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the pane never showed {what}; screen: {rows:#?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn cell(cx: &mut HeadlessAppContext, view: &Entity<TerminalView>, col: u16) -> Bounds<Pixels> {
    cx.update(|cx| view.read(cx).cell_bounds(col, 0))
        .expect("a frame was drawn")
}

/// The device pixels wholly inside `bounds` at `scale`.
fn inner(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>) -> Vec<[u8; 4]> {
    let x0 = (f32::from(bounds.origin.x) * scale).ceil() as u32;
    let y0 = (f32::from(bounds.origin.y) * scale).ceil() as u32;
    let x1 = (f32::from(bounds.origin.x + bounds.size.width) * scale).floor() as u32;
    let y1 = (f32::from(bounds.origin.y + bounds.size.height) * scale).floor() as u32;
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            out.push(image.get_pixel(x, y).0);
        }
    }
    assert!(!out.is_empty(), "{bounds:?} holds no whole device pixel");
    out
}

fn distance(p: [u8; 4], bg: [u8; 4]) -> u32 {
    (0..3).map(|i| u32::from(p[i].abs_diff(bg[i]))).sum()
}

/// Sum of the distance from `bg` over the cell's pixels.
fn ink_mass(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>, bg: [u8; 4]) -> u64 {
    inner(image, scale, bounds)
        .into_iter()
        .map(|p| u64::from(distance(p, bg)))
        .sum()
}

/// Pixels whose single-channel difference from `bg` exceeds 40 levels.
fn strong_ink(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>, bg: [u8; 4]) -> usize {
    inner(image, scale, bounds)
        .into_iter()
        .filter(|p| (0..3).any(|i| p[i].abs_diff(bg[i]) > 40))
        .count()
}

fn text_font(family: &str, weight: FontWeight) -> Font {
    Font {
        family: SharedString::from(family.to_string()),
        features: FontFeatures::disable_ligatures(),
        fallbacks: None,
        weight,
        style: FontStyle::Normal,
    }
}

// ---------------------------------------------------------------------------

fn fonts_are_registered() {
    let mut cx = headless();
    let families = cx.update(|cx| installed_families(cx));
    for wanted in ["Geist", "Geist Mono", JETBRAINS_NERD_FAMILY] {
        assert!(
            families.iter().any(|f| f == wanted),
            "{wanted} is not installed; families: {families:?}"
        );
    }
    let again = cx.update(|cx| installed_families(cx));
    assert!(Arc::ptr_eq(&families, &again), "the list is read once");
    // A second registration does nothing: same cached list.
    cx.update(kimbo_next::look::fonts::register);
    let third = cx.update(|cx| installed_families(cx));
    assert!(Arc::ptr_eq(&families, &third), "register is idempotent");
}

fn terminal_cell_is_geist_mono_advance() {
    let mut cx = headless();
    let (_window, view) = open_term(&mut cx, "geist-advance", "x");
    let metrics = cx.update(|cx| view.read(cx).metrics().clone());
    assert_eq!(metrics.family.as_ref(), "Geist Mono");
    let text_system = cx.update(|cx| cx.text_system().clone());
    let id = text_system.resolve_font(&cell_font(&"Geist Mono".into(), false, false));
    let advance = text_system
        .advance(id, px(12.5), 'M')
        .expect("Geist Mono has M")
        .width;
    println!(
        "Geist Mono 12.5 px advance: {:?} (cell {:?} x {:?})",
        f32::from(advance),
        f32::from(metrics.cell_width),
        f32::from(metrics.cell_height)
    );
    assert!(
        (f32::from(advance) - 7.5).abs() < 0.01,
        "Geist Mono 12.5 px advances 7.5, got {advance:?}"
    );
    assert_eq!(metrics.cell_width, advance);
    assert_eq!(f32::from(metrics.cell_height), 20.0);
}

fn bold_cell_resolves_to_semibold_face() {
    let mut cx = headless();
    cx.update(|_| ());
    let text_system = cx.update(|cx| cx.text_system().clone());
    let bold = text_system.resolve_font(&cell_font(&"Geist Mono".into(), true, false));
    let semibold = text_system.resolve_font(&text_font("Geist Mono", FontWeight::SEMIBOLD));
    let regular = text_system.resolve_font(&text_font("Geist Mono", FontWeight::NORMAL));
    let menlo_bold = text_system.resolve_font(&cell_font(&"Menlo".into(), true, false));
    assert_eq!(bold, semibold);
    assert_ne!(bold, regular, "bold is not the regular face");
    assert_ne!(bold, menlo_bold);
}

fn bold_cell_draws_heavier_ink() {
    let mut cx = headless();
    let (window, view) = open_term(&mut cx, "bold-ink", "\\033[?25l\\033[1mMMMM\\033[0m MMMM");
    let image = wait_for_text(&mut cx, window, &view, "the M runs", |rows| {
        rows.first().is_some_and(|r| r.starts_with("MMMM MMMM"))
    });
    let scale = scale_factor(&mut cx, window);
    let bg = image
        .get_pixel(
            (f32::from(cell(&mut cx, &view, 15).center().x) * scale) as u32,
            (f32::from(cell(&mut cx, &view, 15).center().y) * scale) as u32,
        )
        .0;
    let mut bold = 0;
    let mut regular = 0;
    for col in 0..4 {
        let b = cell(&mut cx, &view, col);
        bold += ink_mass(&image, scale, b, bg);
        let r = cell(&mut cx, &view, col + 5);
        regular += ink_mass(&image, scale, r, bg);
    }
    println!("ink mass: bold {bold}, regular {regular}");
    assert!(regular > 0, "the regular run drew nothing");
    assert!(
        bold as f64 >= regular as f64 * 1.08,
        "bold ink {bold} is not at least 8 % above regular ink {regular}"
    );
}

/// Draws U+E0A0 (powerline branch) in `font` and checks it has ink in its
/// own cell and none in the next one.
fn assert_branch_glyph_stays_in_cell(tag: &str, font: Option<TerminalFont>) {
    let mut cx = headless();
    // As octal UTF-8 bytes: sh's printf has no \u.
    let (window, view) = open_term_in(&mut cx, tag, "\\033[?25l\\356\\202\\240", font);
    let image = wait_for_text(&mut cx, window, &view, "the branch glyph", |rows| {
        rows.first().is_some_and(|r| r.starts_with('\u{e0a0}'))
    });
    let scale = scale_factor(&mut cx, window);
    let bg_cell = cell(&mut cx, &view, 15);
    let bg = image
        .get_pixel(
            (f32::from(bg_cell.center().x) * scale) as u32,
            (f32::from(bg_cell.center().y) * scale) as u32,
        )
        .0;
    let own = strong_ink(&image, scale, cell(&mut cx, &view, 0), bg);
    let next = strong_ink(&image, scale, cell(&mut cx, &view, 1), bg);
    println!("{tag}: ink in its cell: {own}, in the next cell: {next}");
    assert!(own >= 20, "the glyph drew only {own} strong pixels");
    assert_eq!(next, 0, "the glyph spilled {next} pixels into column 1");
}

fn nerd_glyph_draws_inside_its_cell() {
    assert_branch_glyph_stays_in_cell("nerd", None);
}

/// The user's family is the Nerd Font itself: the glyph comes from the main
/// run, not a symbol run, and still sits in its cell.
fn nerd_glyph_in_jetbrains_nerd_family() {
    let font = TerminalFont {
        family: JETBRAINS_NERD_FAMILY.to_string(),
        size: 12.5,
        line_height: 1.6,
    };
    assert_branch_glyph_stays_in_cell("nerd-own-family", Some(font));
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 6] = [
        ("fonts_are_registered", fonts_are_registered),
        (
            "terminal_cell_is_geist_mono_advance",
            terminal_cell_is_geist_mono_advance,
        ),
        (
            "bold_cell_resolves_to_semibold_face",
            bold_cell_resolves_to_semibold_face,
        ),
        ("bold_cell_draws_heavier_ink", bold_cell_draws_heavier_ink),
        (
            "nerd_glyph_draws_inside_its_cell",
            nerd_glyph_draws_inside_its_cell,
        ),
        (
            "nerd_glyph_in_jetbrains_nerd_family",
            nerd_glyph_in_jetbrains_nerd_family,
        ),
    ];
    let names: Vec<&str> = tests.iter().map(|(name, _)| *name).collect();
    let selected = selection.select(&names);
    let mut failed = false;
    for (name, test) in tests {
        if !selected.contains(&name) {
            continue;
        }
        match panic::catch_unwind(AssertUnwindSafe(test)) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed = true;
            }
        }
    }
    support::remove_test_homes();
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
