//! The Markdown reader on the real Metal renderer: beside the terminal,
//! over it in a narrow window, and while the file it shows is written.
//!
//! `KIMBO_SHOTS=<dir>` saves the frames as PNGs there.
//!
//! `harness = false`, same runner as `tests/theme_pixels.rs`. Pass a
//! substring to run only matching tests.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, Bounds, HeadlessAppContext, Pixels, Size, WindowHandle};
use image::{Rgba, RgbaImage};
use kimbo::links::open::PathResolver;
use kimbo::ui::probe;
use kimbo::{KimboWindow, TerminalEvent, TerminalLaunch};
use kimbo_core::reading::Target;

use support::{activate, capture, headless, open, pixel, scale_factor};

const WIDE: Size<Pixels> = Size {
    width: px(1280.0),
    height: px(860.0),
};
const PLAN: &str = include_str!("fixtures/reader/plan.md");
const WAIT: Duration = Duration::from_secs(10);

fn app(tag: &str) -> (HeadlessAppContext, PathBuf) {
    let mut cx = headless();
    probe::enable();
    probe::clear();
    let home = support::test_home(tag);
    std::fs::create_dir_all(&home).expect("temp HOME");
    std::fs::write(home.join("plan.md"), PLAN).expect("a document");
    RgbaImage::from_fn(300, 90, |x, _| Rgba([(x / 2) as u8, 90, 200, 255]))
        .save(home.join("chart.png"))
        .expect("a picture");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "stty -echo; printf '\\033[?25l⏺ Write(plan.md)\\r\\n  Wrote 48 lines to plan.md\\r\\n'; exec cat >/dev/null".into(),
    ]);
    cx.update(|cx| {
        cx.set_global(launch);
        cx.set_global(PathResolver {
            home: Some(home.clone()),
        });
        cx.set_reduce_motion(true);
        kimbo::settings::update(cx, |s| s.config.kimbo.enabled = false);
    });
    (cx, home)
}

fn read(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>, path: &Path) {
    window
        .update(cx, |root, _, cx| {
            let view = root.terminal().expect("a terminal").clone();
            let event = TerminalEvent::Document(path.to_path_buf().into());
            view.update(cx, |_, cx| cx.emit(event));
        })
        .expect("window open");
}

fn window(cx: &mut HeadlessAppContext, size: Size<Pixels>) -> WindowHandle<KimboWindow> {
    let window = open(cx);
    activate(cx, window);
    support::resize(cx, window, size);
    window
}

/// Draws until the reader has `done`.
fn wait(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    what: &str,
    done: impl Fn(&kimbo::reader::ReaderView) -> bool,
) -> RgbaImage {
    let deadline = Instant::now() + WAIT;
    loop {
        cx.advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        let ready = window
            .update(cx, |root, _, cx| {
                root.reader().is_some_and(|r| done(r.read(cx)))
            })
            .expect("window open");
        if ready {
            return capture(cx, window);
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn bounds(window: WindowHandle<KimboWindow>, name: &str) -> Bounds<Pixels> {
    probe::bounds(window.window_id(), name).unwrap_or_else(|| panic!("{name} is not drawn"))
}

fn save(image: &RgbaImage, name: &str) {
    let Some(dir) = std::env::var_os("KIMBO_SHOTS") else {
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    image
        .save(dir.join(format!("reader-{name}.png")))
        .expect("save the shot");
}

/// Whether anything but `ground` is drawn in `area`.
fn drawn(image: &RgbaImage, scale: f32, area: Bounds<Pixels>, ground: [u8; 4]) -> bool {
    let steps = |from: Pixels, len: Pixels| {
        let count = (f32::from(len) * 2.0) as usize;
        (0..count).map(move |i| from + px(i as f32 * 0.5))
    };
    steps(area.top(), area.size.height).any(|y| {
        steps(area.left(), area.size.width)
            .any(|x| pixel(image, scale, gpui::point(x, y)) != ground)
    })
}

fn a_document_is_drawn_beside_the_terminal() {
    let (mut cx, home) = app("reader-beside");
    let window = window(&mut cx, WIDE);
    read(&mut cx, window, &home.join("plan.md"));
    wait(&mut cx, window, "the document", |r| r.document().is_some());
    let shot = wait(&mut cx, window, "its pictures", |r| r.pictures_shown() == 1);
    save(&shot, "top");
    let scale = scale_factor(&mut cx, window);

    let reader = bounds(window, "reader");
    assert!(reader.left() > px(600.0) && reader.right() == px(1280.0));
    let title = bounds(window, "reader-row:1");
    let text = bounds(window, "reader-row:2");
    assert!(title.bottom() <= text.top(), "rows follow each other");
    assert!(text.left() >= reader.left() && text.right() <= reader.right());
    let ground = pixel(
        &shot,
        scale,
        gpui::point(reader.left() + px(6.0), title.center().y),
    );
    assert!(drawn(&shot, scale, title, ground), "the title shows");
    let beside = Bounds {
        origin: gpui::point(px(4.0), reader.top()),
        size: gpui::size(reader.left() - px(20.0), px(120.0)),
    };
    assert!(drawn(&shot, scale, beside, ground), "the terminal shows");

    window
        .update(&mut cx, |root, window, cx| {
            let reader = root.reader().expect("open").clone();
            window.focus(&gpui::Focusable::focus_handle(reader.read(cx), cx), cx);
        })
        .expect("window open");
    cx.run_until_parked();
    window
        .update(&mut cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::reader::ToEnd), cx)
        })
        .expect("window open");
    cx.run_until_parked();
    let end = capture(&mut cx, window);
    save(&end, "end");
}

/// Every line has its number at the left, a long one goes on under itself,
/// and the line it was opened at stands out.
fn a_text_file_shows_its_lines() {
    let (mut cx, home) = app("reader-lines");
    let file = home.join("app.toml");
    let long = format!("words = \"{}\"", "a longer line ".repeat(20));
    let text = format!("[app]\nname = \"kimbo\"\n\n\ttabbed = true\n{long}\nlast = 1 -> 2\n");
    std::fs::write(&file, text).expect("a file");
    let window = window(&mut cx, WIDE);
    window
        .update(&mut cx, |root, _, cx| {
            let view = root.terminal().expect("a terminal").clone();
            let target = Target {
                path: file.clone(),
                line: Some(2),
            };
            view.update(cx, |_, cx| cx.emit(TerminalEvent::Document(target)));
        })
        .expect("window open");
    wait(&mut cx, window, "the file", |r| r.document().is_some());
    let image = capture(&mut cx, window);
    save(&image, "lines");
    let scale = scale_factor(&mut cx, window);
    let row = |ix: usize| bounds(window, &format!("reader-row:{ix}"));
    let ground = |ix: usize| {
        let row = row(ix);
        let at = gpui::point(row.right() - px(30.0), row.bottom() - px(2.0));
        pixel(&image, scale, at)
    };
    assert_ne!(ground(1), ground(0), "line 2 is marked");
    assert_eq!(ground(3), ground(0));
    let numbers = |ix: usize| {
        let mut area = row(ix);
        area.size.width = px(24.0 + 16.0);
        area
    };
    for ix in 0..6 {
        assert!(drawn(&image, scale, numbers(ix), ground(ix)), "number {ix}");
    }
    let one = f32::from(row(3).size.height);
    assert!(f32::from(row(4).size.height) >= 2.0 * one, "wrapped");
    assert_eq!(f32::from(row(2).size.height), one, "an empty line");
}

fn a_narrow_window_shows_only_the_document() {
    let (mut cx, home) = app("reader-narrow");
    let size = gpui::size(px(600.0), px(700.0));
    let window = window(&mut cx, size);
    read(&mut cx, window, &home.join("plan.md"));
    let shot = wait(&mut cx, window, "the document", |r| r.document().is_some());
    save(&shot, "narrow");
    let reader = bounds(window, "reader");
    assert_eq!((reader.left(), reader.right()), (px(0.0), px(600.0)));
}

/// The outline is drawn around what has the keys.
fn the_outline_follows_the_keys() {
    let (mut cx, home) = app("reader-outline");
    let window = window(&mut cx, WIDE);
    let scale = scale_factor(&mut cx, window);
    read(&mut cx, window, &home.join("plan.md"));
    let reading = wait(&mut cx, window, "the document", |r| r.document().is_some());
    save(&reading, "active");
    window
        .update(&mut cx, |root, window, cx| {
            let pane = root.tabs().panes(0).active();
            root.focus_pane(pane, window, cx)
        })
        .expect("window open");
    cx.run_until_parked();
    let typing = capture(&mut cx, window);
    save(&typing, "inactive");

    let reader = bounds(window, "reader");
    let middle = reader.center().y;
    let of_reader = gpui::point(reader.left() + px(0.5), middle);
    let of_terminal = gpui::point(px(0.5), middle);
    let inside = gpui::point(reader.left() + px(6.0), middle);
    let ground = pixel(&reading, scale, inside);
    assert_eq!(pixel(&typing, scale, inside), ground);
    assert_ne!(pixel(&reading, scale, of_reader), ground);
    assert_eq!(pixel(&typing, scale, of_reader), ground);
    assert_eq!(
        pixel(&typing, scale, of_terminal),
        pixel(&reading, scale, of_reader),
        "the same outline"
    );
    assert_ne!(
        pixel(&reading, scale, of_terminal),
        pixel(&typing, scale, of_terminal)
    );
}

/// What is read stays in place while the file grows below it.
fn a_growing_file_keeps_its_place() {
    let (mut cx, home) = app("reader-grows");
    let window = window(&mut cx, WIDE);
    let file = home.join("long.md");
    let text = |n: usize| {
        (0..n)
            .map(|i| format!("Paragraph {i}\n\n"))
            .collect::<String>()
    };
    std::fs::write(&file, text(100)).expect("a document");
    read(&mut cx, window, &file);
    wait(&mut cx, window, "the document", |r| r.document().is_some());
    window
        .update(&mut cx, |root, _, cx| {
            root.reader()
                .expect("open")
                .update(cx, |r, cx| r.scroll(900.0, cx))
        })
        .expect("window open");
    let before = capture(&mut cx, window);
    std::fs::write(home.join("next"), text(120)).expect("a new version");
    std::fs::rename(home.join("next"), &file).expect("saved in place");
    let after = wait(&mut cx, window, "the new version", |r| {
        r.document().is_some_and(|d| d.rows.len() == 120)
    });
    save(&after, "grown");
    let reader = bounds(window, "reader");
    let scale = scale_factor(&mut cx, window);
    let crop = |image: &RgbaImage| {
        let at = |v: Pixels| (f32::from(v) * scale) as u32;
        image::imageops::crop_imm(
            image,
            at(reader.left()),
            at(reader.top()),
            at(reader.size.width),
            at(reader.size.height),
        )
        .to_image()
    };
    assert!(crop(&before) == crop(&after), "the page moved");
}

/// What a search finds and what is selected is drawn as such.
fn matches_and_the_selection_show() {
    let (mut cx, home) = app("reader-marks");
    let window = window(&mut cx, WIDE);
    read(&mut cx, window, &home.join("plan.md"));
    let plain = wait(&mut cx, window, "the document", |r| r.document().is_some());
    let handle: gpui::AnyWindowHandle = window.into();
    let row = bounds(window, "reader-row:2");
    let ends = [
        row.origin + gpui::point(px(24.0), px(20.0)),
        gpui::point(row.left() + px(300.0), row.bottom() - px(10.0)),
    ];
    cx.update_window(handle, |_, window, cx| {
        use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
        let button = MouseButton::Left;
        let down = MouseDownEvent {
            position: ends[0],
            button,
            click_count: 1,
            ..Default::default()
        };
        let moved = MouseMoveEvent {
            position: ends[1],
            pressed_button: Some(button),
            ..Default::default()
        };
        let up = MouseUpEvent {
            position: ends[1],
            button,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        window.dispatch_event(PlatformInput::MouseMove(moved), cx);
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
        window.dispatch_action(Box::new(kimbo::actions::Find), cx);
    })
    .expect("window open");
    cx.run_until_parked();
    let bar = window
        .update(&mut cx, |root, _, cx| {
            root.reader().expect("open").read(cx).find_bar().cloned()
        })
        .expect("window open")
        .expect("the bar");
    cx.update_window(handle, |_, _, cx| {
        let field = bar.read(cx).field().clone();
        field.update(cx, |field, cx| field.set_text("log", cx));
    })
    .expect("window open");
    cx.run_until_parked();
    let marked = capture(&mut cx, window);
    save(&marked, "marks");
    let scale = scale_factor(&mut cx, window);
    let colour = |cx: &mut HeadlessAppContext, key| {
        cx.update(|cx| {
            let c = kimbo::look::current(cx).rgba(key);
            [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8)
        })
    };
    let count = |image: &RgbaImage, area: Bounds<Pixels>, want: [u8; 3]| {
        let mut n = 0;
        for y in 0..f32::from(area.size.height) as usize {
            for x in 0..f32::from(area.size.width) as usize {
                let at = area.origin + gpui::point(px(x as f32), px(y as f32));
                n += usize::from(pixel(image, scale, at)[..3] == want);
            }
        }
        n
    };
    let current = colour(&mut cx, kimbo::look::TokenKey::MatchCurrent);
    // The text around the match has the same colour in this theme.
    let line = bounds(window, "reader-row:0");
    let (before, after) = (count(&plain, line, current), count(&marked, line, current));
    assert!(
        after > before + 100,
        "{before} px, then {after} with a match"
    );
    let start = Bounds::new(ends[0], gpui::size(px(60.0), px(14.0)));
    let ground = pixel(&plain, scale, start.origin);
    let tinted = pixel(&marked, scale, start.origin);
    assert_ne!(tinted, ground, "the selection is drawn");
}

/// Only what shows is laid out, whatever the length of the file.
fn a_huge_file_draws_only_what_shows() {
    let (mut cx, home) = app("reader-huge");
    let window = window(&mut cx, WIDE);
    let file = home.join("huge.md");
    let text = PLAN.repeat(1_900_000 / PLAN.len());
    std::fs::write(&file, &text).expect("a document");
    let start = Instant::now();
    read(&mut cx, window, &file);
    wait(&mut cx, window, "the document", |r| r.document().is_some());
    println!("1.9 MB read and drawn in {:?}", start.elapsed());
    probe::clear();
    let start = Instant::now();
    window
        .update(&mut cx, |root, _, cx| {
            root.reader()
                .expect("open")
                .update(cx, |r, cx| r.scroll(5_000.0, cx))
        })
        .expect("window open");
    capture(&mut cx, window);
    println!("scrolled and drawn in {:?}", start.elapsed());
    let top = window
        .update(&mut cx, |root, _, cx| {
            root.reader().expect("open").read(cx).scroll_top().item_ix
        })
        .expect("window open");
    assert!((10..60).contains(&top), "one step down is row {top}");
    let drawn = (0..20_000)
        .filter(|ix| probe::bounds(window.window_id(), &format!("reader-row:{ix}")).is_some())
        .count();
    assert!((5..200).contains(&drawn), "{drawn} rows laid out");
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 7] = [
        (
            "a_document_is_drawn_beside_the_terminal",
            a_document_is_drawn_beside_the_terminal,
        ),
        ("a_text_file_shows_its_lines", a_text_file_shows_its_lines),
        (
            "a_narrow_window_shows_only_the_document",
            a_narrow_window_shows_only_the_document,
        ),
        ("the_outline_follows_the_keys", the_outline_follows_the_keys),
        (
            "a_growing_file_keeps_its_place",
            a_growing_file_keeps_its_place,
        ),
        (
            "matches_and_the_selection_show",
            matches_and_the_selection_show,
        ),
        (
            "a_huge_file_draws_only_what_shows",
            a_huge_file_draws_only_what_shows,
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
