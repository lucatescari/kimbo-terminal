//! IME and dead keys on a real window.
//!
//! Each test opens the main window through a real gpui `Application` and
//! plays what an input method does: it calls the window's own view through
//! `NSTextInputClient` (`setMarkedText:`, `insertText:`, `unmarkText`,
//! `firstRectForCharacterRange:`), and presses keys as `NSEvent`s handed to
//! `-[NSApplication sendEvent:]` in this process, so they take the route a
//! typed key takes through the window's `NSTextInputContext`. Nothing is
//! posted to the OS and the input source is never switched
//! (`support::ime`).
//!
//! The pane runs a real program: `stty raw -echo`, then `cat` from the tty
//! into a file, so the file holds exactly the bytes that reached the
//! program through the PTY. A background loop prints the contents of a
//! `go` file when the test writes one, for output that arrives while text
//! is marked. Assertions read that file, the real window's pixels (its own
//! Metal read-back) and screen rectangles from AppKit.
//!
//! `harness = false`: a real gpui `Application` must run on the process's
//! main thread. The tests run one after another inside one app; a
//! watchdog ends the process with a failure after [`TIMEOUT`]. Pass a
//! substring to run only matching tests. The engine is the one
//! `KIMBO_NEXT_ENGINE` picks.

mod support;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{px, AsyncApp, Bounds, Entity, Pixels, Rgba, WindowHandle};
use image::RgbaImage;
use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow};
use objc2_foundation::NSRect;

use kimbo_next::term_view::row_cache::rgb_to_rgba;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};
use support::ime;

/// Hard limit for the whole run.
const TIMEOUT: Duration = Duration::from_secs(240);
/// Limit for one wait (a window opening, a program starting, output).
const WAIT: Duration = Duration::from_secs(10);
/// How long a key or commit gets to reach the program before the bytes
/// are read; also how long nothing must arrive.
const SETTLE_MS: u64 = 300;

const TESTS: [&str; 11] = [
    "marked_text_is_shown_and_not_sent",
    "commit_sends_utf8_once",
    "dead_key_composes",
    "unmark_discards",
    "candidate_window_opens_at_the_cursor",
    "output_while_composing_keeps_marked_text_at_cursor",
    "enter_while_composing_goes_to_the_ime",
    "escape_while_composing_goes_to_the_ime",
    "cmd_t_while_composing_opens_a_tab",
    "enter_after_commit_reaches_the_program_once",
    "keys_the_input_context_hands_back_arrive_once",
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

/// The files of one program: `out` gets every byte it reads, `ready` is
/// made once the tty is raw, and `go` makes it print what `go` holds.
struct Probe {
    dir: PathBuf,
}

impl Probe {
    fn new(name: &str) -> Self {
        let dir = support::test_home("ime-probes").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("probe directory");
        Probe { dir }
    }

    fn script(&self) -> String {
        format!(
            "cd '{}' || exit 1; stty raw -echo; \
             (while [ ! -e go ]; do sleep 0.05; done; printf '%s' \"$(cat go)\") & \
             : > ready; exec cat > out",
            self.dir.display()
        )
    }

    fn ready(&self) -> bool {
        self.dir.join("ready").exists()
    }

    /// Every byte the program has read so far.
    fn received(&self) -> Vec<u8> {
        std::fs::read(self.dir.join("out")).unwrap_or_default()
    }

    /// Makes the program print `text` (no newline).
    fn print(&self, text: &str) {
        let tmp = self.dir.join("go.tmp");
        std::fs::write(&tmp, text).expect("write go");
        std::fs::rename(tmp, self.dir.join("go")).expect("rename go");
    }

    /// Fails unless the program has read nothing, after [`SETTLE_MS`].
    async fn expect_nothing(&self, cx: &mut AsyncApp, after: &str) -> TestResult {
        wait(cx, SETTLE_MS).await;
        let got = self.received();
        if got.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "after {after} the program received {} ({got:02x?}), expected nothing",
                String::from_utf8_lossy(&got).escape_debug()
            ))
        }
    }

    /// Fails unless the program has read exactly `want`: waits until that
    /// many bytes arrived, then [`SETTLE_MS`] more so a second copy shows.
    async fn expect_exactly(&self, cx: &mut AsyncApp, want: &[u8], after: &str) -> TestResult {
        let _ = wait_for(cx, "the program's input", |_| {
            self.received().len() >= want.len()
        })
        .await;
        wait(cx, SETTLE_MS).await;
        let got = self.received();
        if got == want {
            Ok(())
        } else {
            Err(format!(
                "after {after} the program received {got:02x?}, expected exactly {want:02x?}"
            ))
        }
    }
}

/// Windows opened from now on run `probe`'s program, with a temporary
/// `HOME` and an empty `ENV`.
fn launch(cx: &mut AsyncApp, probe: &Probe, tag: &str) {
    let script = probe.script();
    let home = support::test_home(tag);
    cx.update(|cx| {
        let mut launch = TerminalLaunch::isolated_sh(home);
        launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script]);
        cx.set_global(launch);
    });
}

/// One real window running one probe program, with the AppKit objects an
/// input method talks to.
struct Pane {
    window: WindowHandle<KimboWindow>,
    view: Entity<TerminalView>,
    ns_view: Retained<NSView>,
    ns_window: Retained<NSWindow>,
    probe: Probe,
}

impl Pane {
    async fn open(cx: &mut AsyncApp, name: &str) -> Result<Pane, String> {
        let probe = Probe::new(name);
        launch(cx, &probe, name);
        let window = cx
            .update(open_main_window)
            .await
            .map_err(|e| format!("main window did not open: {e:#}"))?;
        window
            .update(cx, |_, window, _| window.activate_window())
            .map_err(closed)?;
        wait_for(cx, "the window to become active", |cx| {
            window
                .update(cx, |_, window, _| window.is_window_active())
                .unwrap_or(false)
        })
        .await?;
        wait_for(cx, "the program to start", |_| probe.ready()).await?;
        let view = window
            .update(cx, |root, _, _| root.terminal().cloned())
            .map_err(closed)?
            .ok_or("the window has no terminal")?;
        wait_for(cx, "a drawn frame", |cx| {
            view.read_with(cx, |v, _| v.cell_bounds(0, 0).is_some())
        })
        .await?;
        let (ns_view, ns_window) = window
            .update(cx, |_, window, _| {
                Ok::<_, String>((
                    support::appkit::gpui_view(window)?,
                    support::appkit::ns_window(window)?,
                ))
            })
            .map_err(closed)??;
        Ok(Pane {
            window,
            view,
            ns_view,
            ns_window,
            probe,
        })
    }

    fn close(&self, cx: &mut AsyncApp) {
        let _ = self
            .window
            .update(cx, |_, window, _| window.remove_window());
    }

    fn marked(&self, cx: &mut AsyncApp) -> Option<String> {
        self.view
            .read_with(cx, |v, _| v.marked_text().map(str::to_owned))
    }

    fn expect_marked(&self, cx: &mut AsyncApp, want: Option<&str>, when: &str) -> TestResult {
        let got = self.marked(cx);
        if got.as_deref() == want {
            Ok(())
        } else {
            Err(format!(
                "{when}: marked_text() is {got:?}, expected {want:?}"
            ))
        }
    }

    fn cell(&self, cx: &mut AsyncApp, col: u16, row: u16) -> Result<Bounds<Pixels>, String> {
        self.view
            .read_with(cx, |v, _| v.cell_bounds(col, row))
            .ok_or_else(|| "no frame drawn yet".to_string())
    }

    /// The theme foreground the grid draws with.
    fn foreground(&self, cx: &mut AsyncApp) -> Rgba {
        self.view
            .read_with(cx, |v, _| rgb_to_rgba(v.colors().foreground))
    }

    fn shown(&self, cx: &mut AsyncApp) -> Vec<String> {
        self.view.read_with(cx, |v, _| v.visible_text())
    }

    /// Waits until row 0 shows `text`.
    async fn wait_row0(&self, cx: &mut AsyncApp, text: &str) -> TestResult {
        let result = wait_for(cx, &format!("row 0 to show {text:?}"), |cx| {
            self.shown(cx).first().map(String::as_str) == Some(text)
        })
        .await;
        result.map_err(|e| format!("{e}; shown: {:?}", self.shown(cx)))
    }

    /// Draws a fresh frame and reads it back from the window's renderer.
    async fn capture(&self, cx: &mut AsyncApp) -> Result<(RgbaImage, f32), String> {
        self.window
            .update(cx, |_, window, _| window.refresh())
            .map_err(closed)?;
        // Let the display link draw the refreshed frame.
        wait(cx, SETTLE_MS).await;
        self.window
            .update(cx, |_, window, _| {
                window
                    .render_to_image()
                    .map(|image| (image, window.scale_factor()))
                    .map_err(|e| format!("Metal read-back of the real window failed: {e:#}"))
            })
            .map_err(closed)?
    }
}

fn pixel(image: &RgbaImage, scale: f32, x: Pixels, y: Pixels) -> [u8; 4] {
    let dx = ((f32::from(x) * scale).floor() as u32).min(image.width() - 1);
    let dy = ((f32::from(y) * scale).floor() as u32).min(image.height() - 1);
    image.get_pixel(dx, dy).0
}

/// Whether `cell` is underlined in the foreground: the pixel half a point
/// above its bottom edge, at its centre, is `fg`.
fn underlined(image: &RgbaImage, scale: f32, cell: Bounds<Pixels>, fg: Rgba) -> bool {
    let x = cell.origin.x + cell.size.width / 2.0;
    let y = cell.origin.y + cell.size.height - px(0.5);
    support::matches(pixel(image, scale, x, y), fg)
}

/// Fails unless, of `cells` (row 0 from column 0), exactly those at
/// `want` are underlined in the foreground.
fn expect_underline(
    image: &RgbaImage,
    scale: f32,
    cells: &[Bounds<Pixels>],
    want: std::ops::Range<usize>,
    fg: Rgba,
    what: &str,
) -> TestResult {
    let got: Vec<usize> = cells
        .iter()
        .enumerate()
        .filter(|(_, cell)| underlined(image, scale, **cell, fg))
        .map(|(i, _)| i)
        .collect();
    let want: Vec<usize> = want.collect();
    if got == want {
        Ok(())
    } else {
        Err(format!(
            "{what}: underlined cells of row 0 are {got:?}, expected {want:?} (foreground {:?})",
            support::to_u8(fg)
        ))
    }
}

/// Pixels that differ between two captures inside `area`.
fn changed_pixels(a: &RgbaImage, b: &RgbaImage, scale: f32, area: Bounds<Pixels>) -> usize {
    let x0 = (f32::from(area.origin.x) * scale).floor() as u32;
    let y0 = (f32::from(area.origin.y) * scale).floor() as u32;
    let x1 = (f32::from(area.origin.x + area.size.width) * scale).floor() as u32;
    let y1 = (f32::from(area.origin.y + area.size.height) * scale).floor() as u32;
    let mut n = 0;
    for y in y0..y1.min(a.height()).min(b.height()) {
        for x in x0..x1.min(a.width()).min(b.width()) {
            if a.get_pixel(x, y) != b.get_pixel(x, y) {
                n += 1;
            }
        }
    }
    n
}

/// Fails unless `rect` (screen) lies inside `window`'s frame and within
/// one cell of `cell` (screen) in both directions.
fn expect_near(rect: NSRect, cell: NSRect, window: NSRect, what: &str) -> TestResult {
    let inside = rect.size.width > 0.0
        && rect.size.height > 0.0
        && rect.origin.x >= window.origin.x
        && rect.origin.y >= window.origin.y
        && rect.origin.x + rect.size.width <= window.origin.x + window.size.width
        && rect.origin.y + rect.size.height <= window.origin.y + window.size.height;
    let near = (rect.origin.x - cell.origin.x).abs() <= cell.size.width
        && (rect.origin.y - cell.origin.y).abs() <= cell.size.height;
    if inside && near {
        Ok(())
    } else {
        Err(format!(
            "{what}: firstRectForCharacterRange is {rect:?}; expected inside the window \
             {window:?} (inside: {inside}) and within one cell of the cursor cell {cell:?} \
             (near: {near})"
        ))
    }
}

/// The cells of row 0 from column 0 through `last`.
fn row0_cells(pane: &Pane, cx: &mut AsyncApp, last: u16) -> Result<Vec<Bounds<Pixels>>, String> {
    (0..=last).map(|col| pane.cell(cx, col, 0)).collect()
}

async fn marked_text_is_shown_and_not_sent(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "marked_text_is_shown_and_not_sent").await?;
    let (before, scale) = pane.capture(cx).await?;
    ime::set_marked_text(&pane.ns_view, "に", 1..1);
    pane.probe
        .expect_nothing(cx, "setMarkedText \"に\"")
        .await?;
    pane.expect_marked(cx, Some("に"), "after setMarkedText")?;
    if !ime::has_marked_text(&pane.ns_view) {
        return Err("the view tells AppKit it has no marked text".into());
    }
    let (after, _) = pane.capture(cx).await?;
    let cell = pane.cell(cx, 0, 0)?;
    let changed = changed_pixels(&before, &after, scale, cell);
    if changed == 0 {
        return Err("the cursor cell looks the same with text marked as without".into());
    }
    // `に` is two cells wide: both are underlined, the next is not.
    let cells = row0_cells(&pane, cx, 3)?;
    let fg = pane.foreground(cx);
    expect_underline(&after, scale, &cells, 0..2, fg, "with \"に\" marked")?;
    pane.close(cx);
    Ok(())
}

async fn commit_sends_utf8_once(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "commit_sends_utf8_once").await?;
    ime::set_marked_text(&pane.ns_view, "にほん", 3..3);
    ime::insert_text(&pane.ns_view, "日本");
    pane.probe
        .expect_exactly(
            cx,
            &[0xe6, 0x97, 0xa5, 0xe6, 0x9c, 0xac],
            "committing \"日本\"",
        )
        .await?;
    pane.expect_marked(cx, None, "after the commit")?;
    pane.close(cx);
    Ok(())
}

async fn dead_key_composes(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "dead_key_composes").await?;
    ime::set_marked_text(&pane.ns_view, "¨", 1..1);
    pane.expect_marked(cx, Some("¨"), "after the dead key")?;
    ime::insert_text(&pane.ns_view, "ä");
    pane.probe
        .expect_exactly(cx, &[0xc3, 0xa4], "the dead key then a")
        .await?;
    pane.expect_marked(cx, None, "after the composed character")?;
    pane.close(cx);
    Ok(())
}

async fn unmark_discards(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "unmark_discards").await?;
    ime::set_marked_text(&pane.ns_view, "x", 1..1);
    pane.expect_marked(cx, Some("x"), "after setMarkedText")?;
    ime::unmark_text(&pane.ns_view);
    pane.probe.expect_nothing(cx, "unmarkText").await?;
    pane.expect_marked(cx, None, "after unmarkText")?;
    pane.close(cx);
    Ok(())
}

async fn candidate_window_opens_at_the_cursor(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "candidate_window_opens_at_the_cursor").await?;
    let frame = pane.ns_window.frame();
    let cell = ime::window_rect_to_screen(&pane.ns_view, pane.cell(cx, 0, 0)?);
    let rect = ime::first_rect(&pane.ns_view, 0..0);
    expect_near(rect, cell, frame, "cursor at column 0")?;

    pane.probe.print("0123456789");
    pane.wait_row0(cx, "0123456789").await?;
    wait(cx, SETTLE_MS).await;
    let cell = ime::window_rect_to_screen(&pane.ns_view, pane.cell(cx, 10, 0)?);
    let rect = ime::first_rect(&pane.ns_view, 0..0);
    expect_near(rect, cell, frame, "cursor at column 10")?;
    pane.close(cx);
    Ok(())
}

async fn output_while_composing_keeps_marked_text_at_cursor(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "output_while_composing_keeps_marked_text_at_cursor").await?;
    ime::set_marked_text(&pane.ns_view, "に", 1..1);
    pane.expect_marked(cx, Some("に"), "after setMarkedText")?;
    pane.probe.print("abc");
    pane.wait_row0(cx, "abc").await?;
    let (image, scale) = pane.capture(cx).await?;
    let cells = row0_cells(&pane, cx, 6)?;
    let fg = pane.foreground(cx);
    expect_underline(
        &image,
        scale,
        &cells,
        3..5,
        fg,
        "\"abc\" printed with \"に\" marked",
    )?;
    pane.expect_marked(cx, Some("に"), "after the output")?;
    pane.probe
        .expect_nothing(cx, "output while composing")
        .await?;
    pane.close(cx);
    Ok(())
}

/// Return or Escape pressed with text marked belongs to the input method
/// (commit or cancel), never to the program.
async fn key_while_composing(cx: &mut AsyncApp, name: &str, code: u16, chars: &str) -> TestResult {
    let pane = Pane::open(cx, name).await?;
    ime::set_marked_text(&pane.ns_view, "に", 1..1);
    pane.expect_marked(cx, Some("に"), "after setMarkedText")?;
    ime::press_key(&pane.ns_window, code, chars, 0);
    pane.probe
        .expect_nothing(cx, &format!("{name}: the key pressed with text marked"))
        .await?;
    pane.close(cx);
    Ok(())
}

async fn cmd_t_while_composing_opens_a_tab(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "cmd_t_while_composing_opens_a_tab").await?;
    ime::set_marked_text(&pane.ns_view, "に", 1..1);
    pane.expect_marked(cx, Some("に"), "after setMarkedText")?;
    // The new tab's program writes its own file.
    let second = Probe::new("cmd_t_while_composing_opens_a_tab-2");
    launch(cx, &second, "cmd_t_while_composing_opens_a_tab-2");
    ime::press_key(&pane.ns_window, ime::KEY_T, "t", ime::COMMAND);
    let window = pane.window;
    wait_for(cx, "a second tab", |cx| {
        window
            .update(cx, |root, _, _| root.tabs().len() == 2)
            .unwrap_or(false)
    })
    .await?;
    pane.probe.expect_nothing(cx, "⌘T with text marked").await?;
    pane.close(cx);
    Ok(())
}

async fn enter_after_commit_reaches_the_program_once(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "enter_after_commit_reaches_the_program_once").await?;
    ime::set_marked_text(&pane.ns_view, "に", 1..1);
    ime::insert_text(&pane.ns_view, "に");
    pane.expect_marked(cx, None, "after the commit")?;
    ime::press_key(&pane.ns_window, ime::KEY_RETURN, "\r", 0);
    pane.probe
        .expect_exactly(cx, &[0xe3, 0x81, 0xab, b'\r'], "a commit then Return")
        .await?;
    pane.close(cx);
    Ok(())
}

/// Up and Escape go to the input context first (they type no text); with
/// nothing marked it hands them back through `doCommandBySelector:`, and
/// each must reach the program exactly once.
async fn keys_the_input_context_hands_back_arrive_once(cx: &mut AsyncApp) -> TestResult {
    let pane = Pane::open(cx, "keys_the_input_context_hands_back_arrive_once").await?;
    // What a real arrow key carries: the function and numeric pad flags.
    let arrow_flags = (1 << 23) | (1 << 21);
    ime::press_key(&pane.ns_window, ime::KEY_UP, "\u{F700}", arrow_flags);
    ime::press_key(&pane.ns_window, ime::KEY_ESCAPE, "\u{1b}", 0);
    pane.probe
        .expect_exactly(cx, b"\x1b[A\x1b", "Up then Escape")
        .await?;
    pane.close(cx);
    Ok(())
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "marked_text_is_shown_and_not_sent" => marked_text_is_shown_and_not_sent(cx).await,
        "commit_sends_utf8_once" => commit_sends_utf8_once(cx).await,
        "dead_key_composes" => dead_key_composes(cx).await,
        "unmark_discards" => unmark_discards(cx).await,
        "candidate_window_opens_at_the_cursor" => candidate_window_opens_at_the_cursor(cx).await,
        "output_while_composing_keeps_marked_text_at_cursor" => {
            output_while_composing_keeps_marked_text_at_cursor(cx).await
        }
        "enter_while_composing_goes_to_the_ime" => {
            key_while_composing(cx, name, ime::KEY_RETURN, "\r").await
        }
        "escape_while_composing_goes_to_the_ime" => {
            key_while_composing(cx, name, ime::KEY_ESCAPE, "\u{1b}").await
        }
        "cmd_t_while_composing_opens_a_tab" => cmd_t_while_composing_opens_a_tab(cx).await,
        "enter_after_commit_reaches_the_program_once" => {
            enter_after_commit_reaches_the_program_once(cx).await
        }
        "keys_the_input_context_hands_back_arrive_once" => {
            keys_the_input_context_hands_back_arrive_once(cx).await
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
        eprintln!("term_ime tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });

    gpui_platform::application().run(move |cx| {
        kimbo_next::init(cx);
        support::isolate_shell(cx, "term_ime");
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
