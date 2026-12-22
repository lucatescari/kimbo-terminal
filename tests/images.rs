//! Inline images (OSC 1337) in a real pane on the gpui test platform.
//!
//! Every window runs zsh with no config (`-f`), an empty `ENV`, a temporary
//! `HOME` and a fixed `PATH`, with Kimbo's `kimbo-init.zsh` sourced so
//! `imgcat` is the shell function Kimbo ships. Echo is off, and each line
//! the test writes is either `img:<path>` (runs `imgcat <path>`),
//! `seq:<n>` (runs `seq 1 <n>`), `clear-bells:<n>` (ED 2, `<n>` bells and
//! `done` in one printf), `cat:<path>`, `env:<NAME>` (prints the variable)
//! or a `printf` format. The assertions read
//! what the view keeps and drew (`TerminalView::images`,
//! `TerminalView::drawn_images`) and the engine's grid; the pixels of the
//! same frames are covered by `tests/parity6_pixels.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use kimbo::engine::conformance::row_text;
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);
const ROWS: u16 = 26;

/// The shell integration for zsh, which defines `imgcat`.
const KIMBO_INIT_ZSH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/shell/kimbo-init.zsh");

const SCRIPT: &str = "source \"$KIMBO_INIT\"; stty -echo; printf 'ready\\n'; \
    while IFS= read -r l; do case \"$l\" in \
    img:*) imgcat \"${l#img:}\";; \
    seq:*) seq 1 \"${l#seq:}\";; \
    clear-bells:*) n=${l#clear-bells:}; b=${(pl:$n::\\a:)}; printf '\\033[2J%s\\033[20;1Hdone\\n' \"$b\";; \
    cat:*) cat \"${l#cat:}\";; \
    env:*) printf '%s\\n' \"${(P)${l#env:}}\";; \
    *) printf \"$l\";; esac; done";

struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// Windows run [`SCRIPT`] at 80 x 26 and keep `scrollback` lines. Returns
/// the temporary `HOME`.
fn install(cx: &mut TestAppContext, scrollback: Option<usize>) -> std::path::PathBuf {
    // Why: the pane's reader thread wakes the view from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-images-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = 80;
    launch.pane.rows = ROWS;
    launch
        .pane
        .env
        .push(("PATH".into(), "/usr/bin:/bin".into()));
    launch
        .pane
        .env
        .push(("KIMBO_INIT".into(), KIMBO_INIT_ZSH.into()));
    launch.pane.command = Some(vec![
        "/bin/zsh".into(),
        "-f".into(),
        "-c".into(),
        SCRIPT.into(),
    ]);
    if let Some(lines) = scrollback {
        launch.pane.scrollback_lines = lines;
    }
    launch.fit_to_window = false;
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(launch);
        cx.set_global(TempHome(home.clone()));
    });
    home
}

async fn open(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    Entity<TerminalView>,
) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    let view = handle
        .update(&mut vcx, |root, _, _| root.terminal().cloned())
        .expect("window open")
        .expect("the window has a terminal");
    // Input sent before `stty -echo` ran would be echoed onto the grid.
    wait_for(&mut vcx, &view, "the shell ready", |v| {
        v.visible_text().first().is_some_and(|r| r == "ready")
    });
    (handle, vcx, view)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn send(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, line: &str) {
    let bytes = format!("{line}\n");
    let sent = vcx.update(|_, cx| view.update(cx, |v, cx| v.send_input(bytes.as_bytes(), cx)));
    assert!(sent, "the pane took the input");
}

/// Draws frames until `pred` holds for the view.
fn wait_for(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&TerminalView) -> bool,
) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        if vcx.update(|_, cx| pred(view.read(cx))) {
            return;
        }
        let shown = vcx.update(|_, cx| view.read(cx).visible_text());
        assert!(
            Instant::now() < deadline,
            "the view never showed {what}; it shows: {shown:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Every row of history and screen, as text.
fn buffer_text(view: &TerminalView) -> Vec<String> {
    let engine = view.pane().engine();
    let history = engine.history_len() as isize;
    let (_, rows) = engine.size();
    (-history..rows as isize)
        .map(|y| row_text(&**engine, y).unwrap_or_default())
        .collect()
}

/// Writes a solid PNG of `w` x `h` px into `home` and returns its path.
fn write_png(home: &std::path::Path, name: &str, w: u32, h: u32) -> String {
    std::fs::create_dir_all(home).expect("home");
    let path = home.join(name);
    image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]))
        .save(&path)
        .expect("png written");
    path.display().to_string()
}

/// A PNG sized to take 4 x 2 cells at this view's cell size.
fn png_4x2(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    home: &std::path::Path,
) -> String {
    let cell = vcx.update(|_, cx| view.read(cx).cell_size());
    let w = (f32::from(cell.width) * 3.5).floor() as u32;
    let h = (f32::from(cell.height) * 1.5).floor() as u32;
    write_png(home, "fixture.png", w, h)
}

/// Opens a window and shows one 4 x 2 cell image through `imgcat`.
async fn open_with_image(
    cx: &mut TestAppContext,
    scrollback: Option<usize>,
) -> (VisualTestContext, Entity<TerminalView>) {
    let home = install(cx, scrollback);
    let (_handle, mut vcx, view) = open(cx).await;
    let png = png_4x2(&mut vcx, &view, &home);
    send(&mut vcx, &view, &format!("img:{png}"));
    wait_for(&mut vcx, &view, "the image drawn", |v| {
        v.drawn_images().len() == 1
    });
    (vcx, view)
}

#[gpui::test]
async fn imgcat_shows_and_scrolls(cx: &mut TestAppContext) {
    let (mut vcx, view) = open_with_image(cx, None).await;
    let images = vcx.update(|_, cx| view.read(cx).images());
    assert_eq!(images.len(), 1, "one image: {images:?}");
    let (anchor, col, cells) = images[0];
    assert_eq!((col, cells), (0, (4, 2)), "at column 0, 4 x 2 cells");
    let y0 = vcx
        .update(|_, cx| view.read(cx).pane().engine().row_y(anchor))
        .expect("the anchor row is on screen");
    // The output after the image lands below it, not over it.
    send(&mut vcx, &view, "after\\n");
    wait_for(&mut vcx, &view, "the text after the image", |v| {
        buffer_text(v).iter().any(|r| r == "after")
    });
    let after_y = vcx.update(|_, cx| {
        let v = view.read(cx);
        let text = buffer_text(v);
        let history = v.pane().engine().history_len() as isize;
        text.iter().position(|r| r == "after").unwrap() as isize - history
    });
    assert!(
        after_y >= y0 + 2,
        "text after the image starts below its 2 rows: {after_y} vs {y0}"
    );

    for i in 1..=30 {
        send(&mut vcx, &view, &format!("line {i}\\n"));
    }
    wait_for(&mut vcx, &view, "line 30", |v| {
        v.visible_text().iter().any(|r| r == "line 30")
    });
    let images = vcx.update(|_, cx| view.read(cx).images());
    assert_eq!(images.len(), 1, "still one image: {images:?}");
    assert_eq!(images[0].0, anchor, "still anchored to its row");
    let y1 = vcx
        .update(|_, cx| view.read(cx).pane().engine().row_y(anchor))
        .expect("the anchor row is in history");
    assert!(
        y1 < 0 && y1 < y0,
        "the row scrolled up into history: {y0} -> {y1}"
    );
    assert!(
        vcx.update(|_, cx| view.read(cx).drawn_images()).is_empty(),
        "the image left the screen with its row"
    );

    // Scrolled back to it, the image is drawn on its row again.
    let back = (-y1) as usize;
    vcx.update(|_, cx| view.update(cx, |v, _| v.scroll_lines(back as isize)));
    draw(&mut vcx);
    let (drawn, row0) = vcx.update(|_, cx| {
        let v = view.read(cx);
        (v.drawn_images(), v.cell_bounds(0, 0).expect("a frame"))
    });
    assert_eq!(drawn.len(), 1, "drawn again when scrolled back");
    assert_eq!(drawn[0].origin, row0.origin, "on its row's cell (0, 0)");
}

#[gpui::test]
async fn alt_screen_hides_images(cx: &mut TestAppContext) {
    let (mut vcx, view) = open_with_image(cx, None).await;
    send(&mut vcx, &view, "\\033[?1049halt\\n");
    wait_for(&mut vcx, &view, "the alternate screen", |v| {
        v.pane().engine().alt_screen() && v.visible_text().iter().any(|r| r == "alt")
    });
    assert!(
        vcx.update(|_, cx| view.read(cx).drawn_images()).is_empty(),
        "no image on the alternate screen"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).images()).len(),
        1,
        "the image is kept"
    );
    send(&mut vcx, &view, "\\033[?1049l");
    wait_for(&mut vcx, &view, "the image again", |v| {
        !v.pane().engine().alt_screen() && v.drawn_images().len() == 1
    });
}

#[gpui::test]
async fn refused_image_prints_fallback(cx: &mut TestAppContext) {
    let home = install(cx, None);
    let (_handle, mut vcx, view) = open(cx).await;
    let svg = home.join("x.svg");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/images/tiny.svg"
        ),
        &svg,
    )
    .expect("svg copied");
    send(&mut vcx, &view, &format!("img:{}", svg.display()));
    send(&mut vcx, &view, "done\\n");
    wait_for(&mut vcx, &view, "the fallback line", |v| {
        buffer_text(v).iter().any(|r| r == "done")
    });
    let text = vcx.update(|_, cx| buffer_text(view.read(cx)));
    let at = text
        .iter()
        .position(|r| r.starts_with("[inline image: x.svg"))
        .unwrap_or_else(|| panic!("no fallback line in {text:#?}"));
    assert!(
        text[at].contains("unsupported format"),
        "the reason: {}",
        text[at]
    );
    let done = text.iter().position(|r| r == "done").unwrap();
    assert!(done > at, "output after the image comes after its line");
    assert!(vcx.update(|_, cx| view.read(cx).images()).is_empty());
}

/// The UI thread can be late: a long frame, or a slow machine. The engine
/// stops holding output for an image after `IMAGE_HOLD_TIMEOUT`, and the
/// fallback line of an image Kimbo cannot draw must still come before the
/// output that followed it.
#[gpui::test]
async fn refused_image_keeps_its_place_when_the_ui_is_late(cx: &mut TestAppContext) {
    let home = install(cx, None);
    let (_handle, mut vcx, view) = open(cx).await;
    let svg = home.join("late.svg");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/images/tiny.svg"
        ),
        &svg,
    )
    .expect("svg copied");
    send(&mut vcx, &view, &format!("img:{}", svg.display()));
    send(&mut vcx, &view, "done\\n");
    std::thread::sleep(kimbo::engine::IMAGE_HOLD_TIMEOUT * 5);
    wait_for(&mut vcx, &view, "the fallback line", |v| {
        let text = buffer_text(v);
        text.iter().any(|r| r == "done")
            && text
                .iter()
                .any(|r| r.starts_with("[inline image: late.svg"))
    });
    let text = vcx.update(|_, cx| buffer_text(view.read(cx)));
    let at = text
        .iter()
        .position(|r| r.starts_with("[inline image: late.svg"))
        .expect("fallback line");
    let done = text.iter().position(|r| r == "done").expect("done line");
    assert!(
        done > at,
        "output after the image comes after its line: {text:#?}"
    );
}

#[gpui::test]
async fn evicted_row_frees_the_image(cx: &mut TestAppContext) {
    let (mut vcx, view) = open_with_image(cx, Some(1000)).await;
    assert!(vcx.update(|_, cx| view.read(cx).image_bytes()) > 0);
    send(&mut vcx, &view, "seq:2000");
    wait_for(&mut vcx, &view, "2000", |v| {
        v.visible_text().iter().any(|r| r == "2000")
    });
    draw(&mut vcx);
    let (images, bytes) = vcx.update(|_, cx| {
        let v = view.read(cx);
        (v.images(), v.image_bytes())
    });
    assert!(images.is_empty(), "the image left with its row: {images:?}");
    assert_eq!(bytes, 0, "its pixels are freed");
}

/// Asserts the image is gone from the view and its pixels freed once the
/// marker `done` is on screen.
fn assert_image_cleared(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, what: &str) {
    wait_for(vcx, view, "the marker after the clear", |v| {
        v.visible_text().iter().any(|r| r == "done")
    });
    draw(vcx);
    let (drawn, images, bytes) = vcx.update(|_, cx| {
        let v = view.read(cx);
        (v.drawn_images(), v.images(), v.image_bytes())
    });
    assert!(
        drawn.is_empty(),
        "{what}: the image is not drawn: {drawn:?}"
    );
    assert!(
        images.is_empty(),
        "{what}: the pane keeps no image: {images:?}"
    );
    assert_eq!(bytes, 0, "{what}: its pixels are freed");
}

/// RIS clears the screen and the images on it.
#[gpui::test]
async fn full_reset_removes_images(cx: &mut TestAppContext) {
    let (mut vcx, view) = open_with_image(cx, None).await;
    send(&mut vcx, &view, "\\033cdone\\n");
    assert_image_cleared(&mut vcx, &view, "after RIS");
}

/// ED 2 with no shell integration clears the rows in place
/// (they keep their ids), and the image on them goes too.
#[gpui::test]
async fn erase_display_removes_images(cx: &mut TestAppContext) {
    let (mut vcx, view) = open_with_image(cx, None).await;
    send(&mut vcx, &view, "\\033[2J\\033[20;1Hdone\\n");
    assert_image_cleared(&mut vcx, &view, "after ED 2");
}

/// EL 2 on the image's top row erases that row in full.
#[gpui::test]
async fn erase_line_over_the_image_removes_it(cx: &mut TestAppContext) {
    let (mut vcx, view) = open_with_image(cx, None).await;
    let anchor = vcx.update(|_, cx| view.read(cx).images()[0].0);
    let y = vcx
        .update(|_, cx| view.read(cx).pane().engine().row_y(anchor))
        .expect("the anchor row is on screen");
    send(
        &mut vcx,
        &view,
        &format!("\\033[{};1H\\033[2K\\033[20;1Hdone\\n", y + 1),
    );
    assert_image_cleared(&mut vcx, &view, "after EL 2");
}

/// A clear followed by more events than the pane's queue
/// holds (2000 bells in the same burst) still reaches the view. The queue
/// used to drop its oldest events past the cap, the clear among them, and
/// the image stayed drawn over the cleared text.
#[gpui::test]
async fn clear_survives_an_event_burst(cx: &mut TestAppContext) {
    let (mut vcx, view) = open_with_image(cx, None).await;
    // One line: the tty's line limit (1024) cuts a longer input line.
    send(&mut vcx, &view, "clear-bells:2000");
    assert_image_cleared(&mut vcx, &view, "after ED 2 and 2000 bells");
}

/// Text erased next to the image (EL 0 right of column 10 on its row)
/// leaves it alone.
#[gpui::test]
async fn partial_erase_keeps_the_image(cx: &mut TestAppContext) {
    let (mut vcx, view) = open_with_image(cx, None).await;
    let anchor = vcx.update(|_, cx| view.read(cx).images()[0].0);
    let y = vcx
        .update(|_, cx| view.read(cx).pane().engine().row_y(anchor))
        .expect("the anchor row is on screen");
    send(
        &mut vcx,
        &view,
        &format!("\\033[{};11H\\033[K\\033[20;1Hdone\\n", y + 1),
    );
    wait_for(&mut vcx, &view, "the marker", |v| {
        v.visible_text().iter().any(|r| r == "done")
    });
    draw(&mut vcx);
    assert_eq!(vcx.update(|_, cx| view.read(cx).drawn_images()).len(), 1);
}

/// Review minor 3: a resize keeps the image on its row, also when a long
/// line above it reflows (70 columns wrap onto two rows at 40 and join
/// again at 100). kimbo-vt keeps a row's id through a resize and reflow,
/// so the image stays.
#[gpui::test]
async fn resize_keeps_the_image(cx: &mut TestAppContext) {
    let home = install(cx, None);
    let (_handle, mut vcx, view) = open(cx).await;
    let png = png_4x2(&mut vcx, &view, &home);
    send(&mut vcx, &view, &format!("{}\\n", "x".repeat(70)));
    send(&mut vcx, &view, &format!("img:{png}"));
    wait_for(&mut vcx, &view, "the image drawn", |v| {
        v.drawn_images().len() == 1
    });
    let before = vcx.update(|_, cx| view.read(cx).images());
    let cell = vcx.update(|_, cx| view.read(cx).metrics().cell_px());
    for (cols, rows) in [(40, 20), (100, 30)] {
        vcx.update(|_, cx| view.read(cx).pane().resize(cols, rows, cell));
        draw(&mut vcx);
        let text = vcx.update(|_, cx| buffer_text(view.read(cx)));
        let widest = text.iter().map(|r| r.matches('x').count()).max();
        assert_eq!(widest, Some(cols.min(70) as usize), "reflowed at {cols}");
        let images = vcx.update(|_, cx| view.read(cx).images());
        assert_eq!(images, before, "kept at {cols} x {rows}");
        assert_eq!(
            vcx.update(|_, cx| view.read(cx).drawn_images()).len(),
            1,
            "drawn at {cols} x {rows}"
        );
    }
}

/// The kitty graphics Claude Code 2.1.348 writes for an `<Image>` (captured
/// from its output): a PNG placed virtually over 6 x 2 cells (`U=1`), then
/// two rows of placeholder cells, the image id in a 256-colour foreground
/// and the row and column in diacritics.
fn claude_code_image_bytes(png: &[u8]) -> Vec<u8> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let marks = [
        '\u{305}', '\u{30D}', '\u{30E}', '\u{310}', '\u{312}', '\u{33D}',
    ];
    let mut out = format!("\x1b_Ga=T,U=1,q=2,f=100,i=214,c=6,r=2,p=1;{b64}\x1b\\");
    for (row, row_mark) in marks[..2].iter().enumerate() {
        out.push_str("\x1b[38;5;214m");
        for col_mark in &marks {
            out.push('\u{10EEEE}');
            out.push(*row_mark);
            out.push(*col_mark);
        }
        out.push_str("\x1b[39m");
        out.push_str(if row == 0 {
            "\r\n"
        } else {
            "\r\nkitty done\r\n"
        });
    }
    out.into_bytes()
}

// What a user sees when Claude Code shows an image: the shell gets the
// variables that turn Claude Code's images and its thumbnails of the
// images it reads on, and the placeholder cells
// draw the image over exactly their 6 x 2 cells, not as text.
#[gpui::test]
async fn claude_code_kitty_image_draws_over_its_placeholder_cells(cx: &mut TestAppContext) {
    let home = install(cx, None);
    let (_handle, mut vcx, view) = open(cx).await;
    send(&mut vcx, &view, "env:CLAUDE_CODE_FORCE_TERMINAL_IMAGES");
    wait_for(&mut vcx, &view, "the variable", |v| {
        v.visible_text().get(1).is_some_and(|r| r == "1")
    });
    send(&mut vcx, &view, "env:CLAUDE_CODE_IMAGE_THUMBNAILS");
    wait_for(&mut vcx, &view, "the thumbnails variable", |v| {
        v.visible_text().get(2).is_some_and(|r| r == "1")
    });

    let cell = vcx.update(|_, cx| view.read(cx).cell_size());
    let png_path = write_png(
        &home,
        "claude.png",
        (f32::from(cell.width) * 6.0) as u32,
        (f32::from(cell.height) * 2.0) as u32,
    );
    let png = std::fs::read(&png_path).expect("png");
    let bytes_path = home.join("claude.bin");
    std::fs::write(&bytes_path, claude_code_image_bytes(&png)).expect("bytes");
    send(&mut vcx, &view, &format!("cat:{}", bytes_path.display()));
    wait_for(&mut vcx, &view, "the kitty image drawn", |v| {
        v.drawn_images().len() == 2
    });

    let drawn = vcx.update(|_, cx| view.read(cx).drawn_images());
    let text = vcx.update(|_, cx| view.read(cx).visible_text());
    let first = text
        .iter()
        .position(|r| r.starts_with('\u{10EEEE}'))
        .expect("placeholder row");
    assert_eq!(text[first + 2], "kitty done", "{text:#?}");
    let (cw, ch) = (f32::from(cell.width), f32::from(cell.height));
    for (i, rect) in drawn.iter().enumerate() {
        assert!(
            (f32::from(rect.size.width) - 6.0 * cw).abs() < 0.5
                && (f32::from(rect.size.height) - ch).abs() < 0.5,
            "run {i} covers 6 x 1 cells: {rect:?}"
        );
    }
    assert_eq!(drawn[0].origin.x, drawn[1].origin.x);
    assert!((f32::from(drawn[1].origin.y - drawn[0].origin.y) - ch).abs() < 0.5);
}

// Six pictures of 4096 x 4096 pixels on screen at once: only as many as
// the pane's budget holds are decoded, and one that waits is drawn once
// another is deleted.
#[gpui::test]
async fn large_kitty_images_on_screen_share_a_fixed_budget(cx: &mut TestAppContext) {
    use base64::Engine as _;
    let home = install(cx, None);
    let (_handle, mut vcx, view) = open(cx).await;
    let png = std::fs::read(write_png(&home, "large.png", 4096, 4096)).expect("png");
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let mut bytes = String::new();
    for id in 1..=6 {
        // In chunks, as programs send them.
        let chunks: Vec<&[u8]> = b64.as_bytes().chunks(4096).collect();
        for (i, chunk) in chunks.iter().enumerate() {
            let more = u8::from(i + 1 < chunks.len());
            let keys = if i == 0 {
                format!("a=T,f=100,i={id},c=1,r=1,q=2,m={more}")
            } else {
                format!("m={more}")
            };
            let chunk = std::str::from_utf8(chunk).expect("base64");
            bytes.push_str(&format!("\x1b_G{keys};{chunk}\x1b\\"));
        }
    }
    let path = home.join("large.bin");
    std::fs::write(&path, bytes).expect("bytes");
    send(&mut vcx, &view, &format!("cat:{}", path.display()));
    wait_for(&mut vcx, &view, "four pictures", |v| {
        v.drawn_images().len() == 4
    });
    draw(&mut vcx);
    draw(&mut vcx);
    let budget = kimbo::images::kitty::MAX_KITTY_BYTES;
    vcx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.drawn_images().len(), 4, "the rest wait");
        assert_eq!(view.image_bytes(), budget);
    });
    let first = vcx.update(|_, cx| view.read(cx).drawn_images()[0]);

    let path = home.join("delete.bin");
    std::fs::write(&path, "\x1b_Ga=d,d=I,i=1\x1b\\").expect("bytes");
    send(&mut vcx, &view, &format!("cat:{}", path.display()));
    wait_for(&mut vcx, &view, "the fifth picture", |v| {
        let drawn = v.drawn_images();
        drawn.len() == 4 && !drawn.contains(&first)
    });
    vcx.update(|_, cx| assert_eq!(view.read(cx).image_bytes(), budget));
}
