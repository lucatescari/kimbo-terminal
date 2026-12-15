//! A restored pane on the real Metal renderer: the scrollback a session
//! saved is replayed with its colours and links, so the next launch draws
//! it as it was.
//!
//! The pane runs a `/bin/sh` with a temporary `HOME` that prints nothing;
//! the session and its scrollback file sit in a temporary own folder.
//!
//! `harness = false`, same runner as `tests/theme_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, Bounds, HeadlessAppContext, Pixels, Size, WindowHandle};
use image::RgbaImage;
use kimbo_next::data::DataPaths;
use kimbo_next::engine::conformance::row_text;
use kimbo_next::engine::RenderRow;
use kimbo_next::session::scrollback_file;
use kimbo_next::settings::model::Settings;
use kimbo_next::startup::Startup;
use kimbo_next::themes::builtin::builtin;
use kimbo_next::{KimboWindow, TerminalLaunch, TerminalView};

use support::{activate, headless, scale_factor};

const SMALL: Size<Pixels> = Size {
    width: px(640.0),
    height: px(400.0),
};
const OUTPUT_WAIT: Duration = Duration::from_secs(10);

/// The largest channel difference between `a` and `b`.
fn distance(a: [u8; 4], b: [u8; 4]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

/// The device pixel of `bounds` closest to `target`, and its distance.
fn nearest(
    image: &RgbaImage,
    scale: f32,
    bounds: Bounds<Pixels>,
    target: [u8; 4],
) -> ([u8; 4], u8) {
    let x0 = (f32::from(bounds.origin.x) * scale).ceil() as u32;
    let y0 = (f32::from(bounds.origin.y) * scale).ceil() as u32;
    let x1 = (f32::from(bounds.origin.x + bounds.size.width) * scale).floor() as u32;
    let y1 = (f32::from(bounds.origin.y + bounds.size.height) * scale).floor() as u32;
    let mut best = ([0, 0, 0, 0], u8::MAX);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y).0;
            let d = distance(p, target);
            if d < best.1 {
                best = (p, d);
            }
        }
    }
    best
}

fn terminal(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
) -> gpui::Entity<TerminalView> {
    cx.update(|cx| {
        window
            .read(cx)
            .expect("window open")
            .terminal()
            .cloned()
            .expect("the window has a terminal")
    })
}

fn restored_colours_draw() {
    let dark = builtin("kimbo-dark").expect("kimbo-dark is built in");
    let rgb = |c: kimbo_config::look::Color| [c.r, c.g, c.b, 255];
    let red = rgb(dark.tokens.ansi[1]);
    let fg = rgb(dark.tokens.fg);
    assert!(
        distance(red, fg) > 8,
        "red and fg differ, or the test means nothing"
    );

    let mut cx = headless();
    let root = support::test_home("session-pixels");
    let own = root.join("own");
    let data = DataPaths::new(root.join("legacy"), own.clone());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    scrollback_file::write(
        &data,
        "main-1-0.ksb",
        b"\x1b[31mRED\x1b[0m \x1b]8;;https://example.com/\x1b\\LINK\x1b]8;;\x1b\\\r\n",
    )
    .expect("scrollback written");
    let session = serde_json::json!({"version": 2, "savedAt": 1, "windows": [
        {"key": "main", "activeTab": 0, "tabs": [{"name": "t", "focusedLeaf": 0,
            "tree": {"kind": "leaf", "cwd": cwd.to_str().unwrap(), "scrollback": "main-1-0.ksb"}}]}
    ]});
    std::fs::write(
        own.join("session.json"),
        serde_json::to_vec(&session).unwrap(),
    )
    .unwrap();

    let mut launch = TerminalLaunch::isolated_sh(root.join("home"));
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "stty -echo; printf '\\033[?25l'; exec cat >/dev/null".into(),
    ]);
    cx.update(|cx| {
        cx.set_global(launch);
        cx.set_global(Startup::load(data.clone(), &Settings::defaults()));
        cx.set_reduce_motion(true);
    });
    let opening = cx.update(kimbo_next::open_launch_windows);
    cx.run_until_parked();
    drop(opening);
    let window = cx
        .update(|cx| cx.windows())
        .into_iter()
        .find_map(|w| w.downcast::<KimboWindow>())
        .expect("the restored window opened");
    // The first restored window shows the welcome (on by default); its
    // scrim would dim the terminal.
    let welcome = cx.update(|cx| window.read(cx).expect("open").welcome().is_some());
    assert!(welcome, "the launch's first window shows the welcome");
    cx.update_window(window.into(), |root, window, cx| {
        let root = root.downcast::<KimboWindow>().expect("KimboWindow");
        root.update(cx, |root, cx| root.close_welcome(window, cx));
    })
    .expect("window open");
    activate(&mut cx, window);
    support::resize(&mut cx, window, SMALL);

    let view = terminal(&mut cx, window);
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        cx.run_until_parked();
        let first = cx.update(|cx| row_text(&**view.read(cx).pane().engine(), 0));
        if first.as_deref().unwrap_or_default().starts_with("RED LINK") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the restored row never showed: {first:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let link = cx.update(|cx| {
        let engine = view.read(cx).pane().engine();
        let mut row = RenderRow::default();
        assert!(engine.read_row(0, &mut row));
        row.cells
            .get(4)
            .and_then(|c| c.hyperlink)
            .and_then(|id| engine.hyperlink_uri(id))
    });
    assert_eq!(
        link.as_deref(),
        Some("https://example.com/"),
        "LINK keeps its link"
    );

    cx.update_window(window.into(), |_, window, _| window.refresh())
        .expect("window open");
    cx.run_until_parked();
    let image = cx.capture_screenshot(window.into()).expect("Metal capture");
    let scale = scale_factor(&mut cx, window);
    let first = cx
        .update(|cx| view.read(cx).cell_bounds(0, 0))
        .expect("a frame");
    let last = cx
        .update(|cx| view.read(cx).cell_bounds(2, 0))
        .expect("a frame");
    let word = Bounds::new(
        first.origin,
        gpui::size(
            last.origin.x + last.size.width - first.origin.x,
            first.size.height,
        ),
    );
    let (closest, d) = nearest(&image, scale, word, red);
    assert!(
        d <= 8,
        "RED's ink nearest kimbo-dark's red {red:?} is {closest:?} (±{d})"
    );
    let (as_fg, d_fg) = nearest(&image, scale, word, fg);
    assert!(d_fg > 8, "RED is not drawn in fg: {as_fg:?} (±{d_fg})");
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 1] = [("restored_colours_draw", restored_colours_draw)];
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
