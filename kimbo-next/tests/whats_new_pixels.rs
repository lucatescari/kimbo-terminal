//! The What's new bubble on the real Metal renderer: the card next to the
//! badge in each corner with its tail pointing at the badge, and, with the
//! badge off, the card in the badge's place with no tail. Each check
//! compares a frame with the bubble against the same window's frame
//! before it showed, so only what the bubble draws can change a pixel.
//!
//! `KIMBO_SHOTS=<dir>` saves every frame with the bubble (and the full
//! dialog) as PNGs there.
//!
//! `harness = false`, same runner as `tests/theme_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::sync::Arc;

use gpui::{px, HeadlessAppContext, Pixels, Point, Size, WindowHandle};
use image::RgbaImage;
use kimbo_config::look::settings::Corner;
use kimbo_next::data::DataPaths;
use kimbo_next::look::widgets::probe;
use kimbo_next::settings;
use kimbo_next::ui::callout::TAIL_H;
use kimbo_next::whats_new::notes::parse;
use kimbo_next::whats_new::placement::placement;
use kimbo_next::whats_new::view::ImageLoader;
use kimbo_next::{KimboWindow, TerminalLaunch};

use support::{activate, assert_within, capture, headless, open, pixel, scale_factor};

const SIZE: Size<Pixels> = Size {
    width: px(900.0),
    height: px(600.0),
};
/// Kimbo Dark's `surface`, the card's fill.
const SURFACE: [u8; 4] = [0x1A, 0x1A, 0x1A, 255];
const NOTES: &str = "## 2.0.0-unstable.7 · 2026-12-17\nKimbo: I got a new look!\n\nKimbo has a new look.\n\n- Kimbo and the app icon are neutral black and grey.\n- Themes colour the tabs and lines again.\n- The focused pane's outline is softer.\n\n## 2.0.0-unstable.6\nKimbo now tells you what changed after an update.\n";

fn app(tag: &str) -> HeadlessAppContext {
    let mut cx = headless();
    probe::enable();
    probe::clear();
    let home = support::test_home(tag);
    std::fs::create_dir_all(&home).expect("temp HOME");
    cx.update(|cx| settings::store::install(cx, Some(DataPaths::from_home(&home))));
    cx.run_until_parked();
    let mut launch = TerminalLaunch::isolated_sh(home);
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "stty -echo; printf '\\033[?25l'; exec cat >/dev/null".into(),
    ]);
    cx.update(|cx| {
        cx.set_global(launch);
        cx.set_reduce_motion(true);
    });
    cx
}

fn window(cx: &mut HeadlessAppContext) -> WindowHandle<KimboWindow> {
    let window = open(cx);
    activate(cx, window);
    support::resize(cx, window, SIZE);
    window
}

fn corner_name(corner: Corner) -> &'static str {
    kimbo_next::mascot::view::corner_name(corner)
}

fn set_badge(cx: &mut HeadlessAppContext, corner: Corner, enabled: bool) {
    cx.update(|cx| {
        settings::update(cx, |s| {
            s.config.kimbo.corner = corner_name(corner).into();
            s.config.kimbo.enabled = enabled;
        })
    });
    cx.run_until_parked();
}

fn show_bubble(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) {
    let images: ImageLoader = Arc::new(|_: &str| None);
    window
        .update(cx, |root, window, cx| {
            root.show_whats_new_bubble(parse(NOTES), images, None, window, cx)
        })
        .expect("window open");
    cx.run_until_parked();
}

fn close_bubble(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) {
    window
        .update(cx, |root, _, cx| root.dismiss_whats_new_bubble(cx))
        .expect("window open");
    cx.run_until_parked();
}

fn at(x: f32, y: f32) -> Point<Pixels> {
    gpui::point(px(x), px(y))
}

fn save(image: &RgbaImage, name: &str) {
    let Some(dir) = std::env::var_os("KIMBO_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    image
        .save(dir.join(format!("whats-new-{name}.png")))
        .expect("shot saved");
}

/// In every corner: the card where [`placement`] says, and a tail whose
/// inside is the card's fill while the window beside its tip is as it was.
fn bubble_points_at_the_badge_in_every_corner() {
    let mut cx = app("whats-new-corners");
    let window = window(&mut cx);
    let scale = scale_factor(&mut cx, window);
    for corner in [
        Corner::TopRight,
        Corner::TopLeft,
        Corner::BottomLeft,
        Corner::BottomRight,
    ] {
        set_badge(&mut cx, corner, true);
        let before = capture(&mut cx, window);
        show_bubble(&mut cx, window);
        let after = capture(&mut cx, window);
        save(&after, corner_name(corner));
        let speech = window
            .update(&mut cx, |root, _, cx| {
                root.mascot().read(cx).bubble_shown().map(str::to_string)
            })
            .expect("window open");
        assert_eq!(
            speech,
            None,
            "{}: Kimbo's own bubble waits",
            corner_name(corner)
        );
        let place = placement(corner, true, SIZE);
        let what = corner_name(corner);

        // Inside the card, in its padding by the edge it is laid out from.
        let x = f32::from(place.origin.x) + 6.0;
        let y = f32::from(place.origin.y);
        let inside = if place.above { y - 6.0 } else { y + 6.0 };
        assert_within(
            pixel(&after, scale, at(x, inside)),
            SURFACE,
            2,
            &format!("{what}: the card"),
        );

        // The tail: its middle is the card's fill; a point level with it,
        // but past its slanted edge, is the window as it was.
        let tip = place.tail.expect("a tail with the badge on");
        let (tx, ty) = (f32::from(tip.x), f32::from(tip.y));
        let mid = if place.above {
            ty - TAIL_H / 2.0 - 1.0
        } else {
            ty + TAIL_H / 2.0 + 1.0
        };
        assert_within(
            pixel(&after, scale, at(tx, mid)),
            SURFACE,
            2,
            &format!("{what}: inside the tail"),
        );
        // The tail's base is open to the card: the card's edge line does
        // not run across it.
        let base = f32::from(place.origin.y);
        let edge = if place.above { base - 0.5 } else { base + 0.5 };
        assert_within(
            pixel(&after, scale, at(tx, edge)),
            SURFACE,
            2,
            &format!("{what}: no edge line across the tail's base"),
        );
        let near_tip = if place.above { ty - 1.5 } else { ty + 1.5 };
        let beside = at(tx + 5.0, near_tip);
        assert_within(
            pixel(&after, scale, beside),
            pixel(&before, scale, beside),
            2,
            &format!("{what}: beside the tail's tip"),
        );
        close_bubble(&mut cx, window);
    }
}

/// With the badge off: the card where the badge would be, and nothing
/// past its edge at the badge's centre, where a tail would stick out.
fn without_the_badge_the_card_takes_its_place() {
    let mut cx = app("whats-new-plain");
    let window = window(&mut cx);
    let scale = scale_factor(&mut cx, window);
    for corner in [Corner::TopRight, Corner::BottomLeft] {
        let what = corner_name(corner);
        set_badge(&mut cx, corner, false);
        show_bubble(&mut cx, window);
        let after = capture(&mut cx, window);
        save(&after, &format!("plain-{what}"));
        let place = placement(corner, false, SIZE);
        let centre_x = placement(corner, true, SIZE)
            .tail
            .expect("the badge's centre")
            .x;
        let edge = f32::from(place.origin.y);
        let past = if place.above { edge + 3.0 } else { edge - 3.0 };
        // A tail would be the card's fill there; the card's shadow may
        // darken it, but nothing may fill it.
        let got = pixel(&after, scale, gpui::point(centre_x, px(past)));
        let off = got[..3]
            .iter()
            .zip(&SURFACE[..3])
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(off > 4, "{what}: no tail, got {got:?}");
        let x = f32::from(place.origin.x) + 6.0;
        let y = f32::from(place.origin.y);
        let inside = if place.above { y - 6.0 } else { y + 6.0 };
        assert_within(
            pixel(&after, scale, at(x, inside)),
            SURFACE,
            2,
            &format!("{what}: the card in the badge's place"),
        );
        close_bubble(&mut cx, window);
    }
}

/// Read all notes: the bubble gives way to the dialog. Saved as a shot.
fn read_all_opens_the_dialog() {
    let mut cx = app("whats-new-dialog");
    let window = window(&mut cx);
    set_badge(&mut cx, Corner::BottomRight, true);
    show_bubble(&mut cx, window);
    let images: ImageLoader = Arc::new(|_: &str| None);
    window
        .update(&mut cx, |root, window, cx| {
            root.dismiss_whats_new_bubble(cx);
            root.show_whats_new(parse(NOTES), images, window, cx)
        })
        .expect("window open");
    cx.run_until_parked();
    let shot = capture(&mut cx, window);
    save(&shot, "dialog");
    let up = window
        .update(&mut cx, |root, _, _| {
            (
                root.whats_new_bubble().is_some(),
                root.whats_new().is_some(),
            )
        })
        .expect("window open");
    assert_eq!(up, (false, true));
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 3] = [
        (
            "bubble_points_at_the_badge_in_every_corner",
            bubble_points_at_the_badge_in_every_corner,
        ),
        (
            "without_the_badge_the_card_takes_its_place",
            without_the_badge_the_card_takes_its_place,
        ),
        ("read_all_opens_the_dialog", read_all_opens_the_dialog),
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
