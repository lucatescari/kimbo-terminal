//! Keyboard, paste and mouse input on the gpui test platform.
//!
//! Every input goes in the way a user's does: `simulate_keystrokes` and
//! simulated mouse and wheel events on a real window, never OS events. The
//! assertions read what the program in the pane received, as it shows it on
//! the grid the user sees.
//!
//! Instead of an engine wrapper that records the bytes the view writes,
//! the pane runs a real program that prints every byte it reads from the
//! tty as two hex digits: `stty raw -echo`, then one `dd bs=1 count=1` per
//! byte. That records what reached the program through the real PTY (the
//! pane's write path included), with no stub anywhere. The program first
//! writes any setup sequences (a mouse mode, cursor key mode, bracketed
//! paste), then `ready` on row 0; the hex follows from row 1. Rows are 80
//! columns, so two digit pairs never straddle a row and the rows joined
//! are the byte stream.
//!
//! The key table test needs no window.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, ClipboardEntry, ClipboardItem, ClipboardString, Entity, ExternalPaths, Image,
    ImageFormat, KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext,
    WindowHandle,
};
use kimbo::engine::{MouseFormat, OptionAsAlt};
use kimbo::term_view::input::key_input_from;
use kimbo::term_view::menu::MenuRow;
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

/// How long a pane gets to show what it received.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);
/// The pastes get longer: the program sleeps a second first.
const PASTE_WAIT: Duration = Duration::from_secs(30);
const COLS: u16 = 80;
/// 22 rows of 20 px fit between the pane head (its grid starts at y 122)
/// and the status bar (its line at y 571) in the 600 px window, so every
/// row can be clicked.
const ROWS: u16 = 22;

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// The hex dump program, after printing `setup` (a `printf` format).
fn hex_script(setup: &str) -> String {
    format!(
        "stty raw -echo; printf '{setup}'; printf 'ready\\r\\n'; \
         while :; do b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
         printf '%s' \"$b\"; done"
    )
}

/// Windows opened from now on run `script` in an 80 x 22 pane that keeps
/// its size.
fn install(cx: &mut TestAppContext, script: &str) {
    // Why: the pane's reader thread wakes the view from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-term-input-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = COLS;
    launch.pane.rows = ROWS;
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    launch.fit_to_window = false;
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(launch);
        // A second install in one test replaces the guard, which deletes
        // the first HOME; that shell has read its (empty) config by then.
        cx.set_global(TempHome(home));
    });
}

/// Points later windows at `script` without a new `HOME`.
fn relaunch(cx: &mut TestAppContext, script: &str) {
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
        cx.set_global(launch);
    });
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
    (handle, vcx, view)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn shown(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| view.read(cx).visible_text())
}

/// Draws frames until the drawn rows satisfy `pred`, for at most `wait`.
fn wait_shown(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    what: &str,
    wait: Duration,
    pred: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let deadline = Instant::now() + wait;
    loop {
        draw(vcx);
        let rows = shown(vcx, view);
        if pred(&rows) {
            return rows;
        }
        assert!(
            Instant::now() < deadline,
            "the view never showed {what}; it shows: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Opens a window running the hex dump program and waits for `ready`.
async fn open_hex(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    Entity<TerminalView>,
) {
    let (handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "ready", OUTPUT_WAIT, |rows| {
        rows.first().map(String::as_str) == Some("ready")
    });
    (handle, vcx, view)
}

/// Every byte the program received, as hex.
fn received(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> String {
    shown(vcx, view)[1..].concat()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Waits until the program has received exactly `bytes` in all. Fails at
/// once if it received anything else.
fn expect_received(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, bytes: &[u8]) {
    let want = hex(bytes);
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        let got = received(vcx, view);
        if got == want {
            return;
        }
        assert!(
            want.starts_with(&got),
            "the program received {got}, expected {want}"
        );
        assert!(
            Instant::now() < deadline,
            "the program received {got}, expected {want}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Checks that nothing more than `bytes` arrives: the program reads one
/// byte per `dd`, so a short settle shows any extra byte.
fn expect_nothing_more(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, bytes: &[u8]) {
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline {
        draw(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(received(vcx, view), hex(bytes), "nothing else was sent");
}

/// The centre of cell (`col`, `row`) in window coordinates.
fn cell_center(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    col: u16,
    row: u16,
) -> Point<Pixels> {
    vcx.update(|_, cx| view.read(cx).cell_bounds(col, row))
        .expect("a frame was drawn")
        .center()
}

fn wheel(vcx: &mut VisualTestContext, at: Point<Pixels>, lines: f32, modifiers: Modifiers) {
    vcx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0.0, lines)),
        modifiers,
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
    draw(vcx);
}

fn key(source: &'static str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke::parse(source).expect("a valid keystroke"),
        is_held: false,
        prefer_character_input: false,
    }
}

/// The bytes the engine sends for `source` (as gpui on macOS reports it) in
/// its default modes, with Option as Meta set to `option`.
fn encoded(source: &'static str, option: OptionAsAlt) -> Option<Vec<u8>> {
    encoded_after(b"", source, option)
}

/// [`encoded`], after it was fed
/// `program` (a mode the program set).
fn encoded_after(program: &[u8], source: &'static str, option: OptionAsAlt) -> Option<Vec<u8>> {
    // gpui's test platform fills `key_char` for plain keys as typing does.
    let mut event = key(source);
    event.keystroke = event.keystroke.with_simulated_ime();
    let input = key_input_from(&event, option)?;
    let mut engine = kimbo::engine::new_engine(80, 24, 100);
    engine.feed(program);
    let mut out = Vec::new();
    engine.encode_key(&input, &mut out);
    Some(out)
}

/// The gpui keystroke to `KeyInput` table, through the engine's encoder:
/// letters, digits, punctuation, named keys, F1 to F12, Control and
/// Option as Meta. Shift+Option+1 sends ESC ! (the shifted character), in
/// the form macOS reports it (key `!`, Shift used up by the layout) and
/// with Shift still held on `1`.
#[test]
fn key_table() {
    let both = OptionAsAlt::Both;
    let table: &[(&'static str, &[u8])] = &[
        ("a", b"a"),
        ("z", b"z"),
        ("shift-a", b"A"),
        ("1", b"1"),
        ("0", b"0"),
        ("-", b"-"),
        ("=", b"="),
        (",", b","),
        (".", b"."),
        ("/", b"/"),
        (";", b";"),
        ("'", b"'"),
        ("[", b"["),
        ("]", b"]"),
        ("\\", b"\\"),
        ("`", b"`"),
        ("!", b"!"),
        ("shift-1", b"!"),
        ("shift-/", b"?"),
        ("space", b" "),
        ("enter", b"\r"),
        ("shift-enter", b"\x1b\r"),
        ("tab", b"\t"),
        ("shift-tab", b"\x1b[Z"),
        ("backspace", b"\x7f"),
        ("escape", b"\x1b"),
        ("delete", b"\x1b[3~"),
        ("up", b"\x1b[A"),
        ("down", b"\x1b[B"),
        ("right", b"\x1b[C"),
        ("left", b"\x1b[D"),
        ("shift-left", b"\x1b[1;2D"),
        ("home", b"\x1b[H"),
        ("end", b"\x1b[F"),
        ("pageup", b"\x1b[5~"),
        ("pagedown", b"\x1b[6~"),
        ("f1", b"\x1bOP"),
        ("f2", b"\x1bOQ"),
        ("f3", b"\x1bOR"),
        ("f4", b"\x1bOS"),
        ("f5", b"\x1b[15~"),
        ("f6", b"\x1b[17~"),
        ("f7", b"\x1b[18~"),
        ("f8", b"\x1b[19~"),
        ("f9", b"\x1b[20~"),
        ("f10", b"\x1b[21~"),
        ("f11", b"\x1b[23~"),
        ("f12", b"\x1b[24~"),
        ("ctrl-c", b"\x03"),
        ("ctrl-a", b"\x01"),
        ("ctrl-d", b"\x04"),
        // Claude Code reads the clipboard's image on Ctrl+V.
        ("ctrl-v", b"\x16"),
        ("alt-b->∫", b"\x1bb"),
        ("alt-shift-b->ı", b"\x1bB"),
        ("alt-!->⁄", b"\x1b!"),
        ("alt-shift-1", b"\x1b!"),
        ("alt-.->≥", b"\x1b."),
        // Kimbo's binding: Ctrl+[ is ESC, as in xterm and Kimbo 1,
        // while no kitty keyboard flags are set.
        ("ctrl-[", b"\x1b"),
        ("ctrl-]", b"\x1d"),
        ("ctrl-\\", b"\x1c"),
        ("ctrl-space", b"\x00"),
        ("ctrl-/", b"\x1f"),
        ("ctrl-2", b"\x00"),
    ];
    for (source, want) in table {
        assert_eq!(
            encoded(source, both).as_deref(),
            Some(*want),
            "{source}: got {:?}",
            encoded(source, both).map(|b| String::from_utf8_lossy(&b).into_owned())
        );
    }
    // Option types macOS characters when it is not Meta.
    assert_eq!(
        encoded("alt-b->∫", OptionAsAlt::None).as_deref(),
        Some("∫".as_bytes())
    );
    // Option as Meta by side: gpui does not tell the sides apart, so
    // `Left` and `Right` act as `Both` (Meta on either Option key).
    for side in [OptionAsAlt::Left, OptionAsAlt::Right] {
        assert_eq!(encoded("alt-b->∫", side).as_deref(), Some(&b"\x1bb"[..]));
    }
    // With kitty flags set the engine's encoding stands: `CSI 91;5u`.
    let kitty_ctrl_bracket: &[u8] = b"\x1b[91;5u";
    assert_eq!(
        encoded_after(b"\x1b[>1u", "ctrl-[", both).as_deref(),
        Some(kitty_ctrl_bracket)
    );
    // Ctrl+V with kitty flags: kimbo-vt's `CSI 118;5u`, the form the
    // program asked for.
    let kitty_ctrl_v: &[u8] = b"\x1b[118;5u";
    assert_eq!(
        encoded_after(b"\x1b[>1u", "ctrl-v", both).as_deref(),
        Some(kitty_ctrl_v)
    );
    // A modifier on its own is no key press for the program.
    assert_eq!(encoded("shift", both), None);
    // ⌘ keys are the app's and macOS's: never sent to the program.
    for source in [
        "cmd-c",
        "cmd-up",
        "cmd-backspace",
        "cmd-left",
        "cmd-1",
        "cmd-shift-k",
    ] {
        assert_eq!(encoded(source, both), None, "{source}");
    }
}

/// A letter and Control+C, typed into the window.
#[gpui::test]
async fn letters_and_ctrl_keys_encode(cx: &mut TestAppContext) {
    install(cx, &hex_script(""));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.simulate_keystrokes("a");
    expect_received(&mut vcx, &view, b"a");
    vcx.simulate_keystrokes("ctrl-c");
    expect_received(&mut vcx, &view, b"a\x03");
    vcx.simulate_keystrokes("shift-a escape");
    expect_received(&mut vcx, &view, b"a\x03A\x1b");
}

/// Arrows send `ESC [ A` in normal cursor key mode and `ESC O A` after
/// `CSI ? 1 h`, per pane: two windows, one in each mode.
#[gpui::test]
async fn arrows_follow_cursor_key_mode(cx: &mut TestAppContext) {
    install(cx, &hex_script(""));
    let (_normal_handle, mut normal, normal_view) = open_hex(cx).await;
    relaunch(cx, &hex_script("\\033[?1h"));
    let (_app_handle, mut app, app_view) = open_hex(cx).await;

    app.simulate_keystrokes("up");
    expect_received(&mut app, &app_view, b"\x1bOA");
    normal.simulate_keystrokes("up");
    expect_received(&mut normal, &normal_view, b"\x1b[A");
    app.simulate_keystrokes("left");
    expect_received(&mut app, &app_view, b"\x1bOA\x1bOD");
    expect_nothing_more(&mut normal, &normal_view, b"\x1b[A");
}

#[gpui::test]
async fn shift_enter_sends_esc_cr(cx: &mut TestAppContext) {
    install(cx, &hex_script(""));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.simulate_keystrokes("shift-enter");
    expect_received(&mut vcx, &view, b"\x1b\r");
    vcx.simulate_keystrokes("enter");
    expect_received(&mut vcx, &view, b"\x1b\r\r");
}

/// Option types its character by default: on a Swiss
/// German layout Option+G is `@`, and the program receives exactly that.
#[gpui::test]
async fn option_key_types_its_character_by_default(cx: &mut TestAppContext) {
    install(cx, &hex_script(""));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.simulate_keystrokes("alt-g->@");
    expect_received(&mut vcx, &view, b"@");
}

/// Choosing Option as Meta (`Both`) sends ESC before the key: Option+b
/// sends ESC b, Shift+Option+1 ESC !, and Option+g ESC g.
#[gpui::test]
async fn option_as_alt_still_sends_escape_when_chosen(cx: &mut TestAppContext) {
    install(cx, &hex_script(""));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    view.update(&mut vcx, |view, _| {
        view.set_option_as_alt(OptionAsAlt::Both)
    });
    vcx.simulate_keystrokes("alt-g->@");
    expect_received(&mut vcx, &view, b"\x1bg");
    vcx.simulate_keystrokes("alt-b->∫");
    expect_received(&mut vcx, &view, b"\x1bg\x1bb");
    vcx.simulate_keystrokes("alt-!->⁄");
    expect_received(&mut vcx, &view, b"\x1bg\x1bb\x1b!");
}

/// ⌘V pastes the clipboard, bracketed when the program asked (mode 2004).
/// A newline is a CR inside the brackets too, and CRLF one CR, as
/// xterm.js pastes (`prepareTextForTerminal`).
#[gpui::test]
async fn cmd_v_pastes_bracketed(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?2004h"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("hi\nyou\r\n".into())));
    vcx.simulate_keystrokes("cmd-v");
    expect_received(&mut vcx, &view, b"\x1b[200~hi\ryou\r\x1b[201~");
}

/// Without bracketed paste a newline is sent as Enter (CR), and CRLF as
/// one Enter, once the user said yes. Until then, and after a no, the
/// program gets nothing. The other window keeps its keys.
#[gpui::test]
async fn cmd_v_asks_before_lines_the_program_would_run(cx: &mut TestAppContext) {
    install(cx, &hex_script(""));
    let (other, mut vcx_other, view_other) = open_hex(cx).await;
    let (handle, mut vcx, view) = open_hex(cx).await;
    let asks = |handle: WindowHandle<KimboWindow>, vcx: &mut VisualTestContext| {
        draw(vcx);
        handle
            .update(vcx, |root, _, _| root.confirm().is_some())
            .unwrap()
    };
    vcx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("a\nb\r\nc".into())));

    vcx.simulate_keystrokes("cmd-v");
    assert!(asks(handle, &mut vcx));
    assert!(!asks(other, &mut vcx_other));
    // Enter presses Cancel, and the terminal has the keys again.
    vcx.simulate_keystrokes("enter");
    assert!(!asks(handle, &mut vcx));
    vcx.simulate_keystrokes("x");
    expect_received(&mut vcx, &view, b"x");

    vcx.simulate_keystrokes("cmd-v");
    assert!(asks(handle, &mut vcx));
    vcx.simulate_keystrokes("tab enter");
    assert!(!asks(handle, &mut vcx));
    expect_received(&mut vcx, &view, b"xa\rb\rc");
    expect_nothing_more(&mut vcx, &view, b"xa\rb\rc");
    expect_received(&mut vcx_other, &view_other, b"");
}

/// An image-only clipboard (a screenshot copied with ⌃⇧⌘4): Kimbo
/// pastes the empty `text/plain` and still writes the
/// bracketed paste markers, which Claude Code reads as "attach the
/// clipboard's image". The clipboard is the test platform's, never the
/// user's.
#[gpui::test]
async fn cmd_v_with_an_image_only_clipboard_sends_the_empty_bracketed_pair(
    cx: &mut TestAppContext,
) {
    install(cx, &hex_script("\\033[?2004h"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.update(|_, cx| cx.write_to_clipboard(image_only_clipboard()));
    vcx.simulate_keystrokes("cmd-v");
    expect_received(&mut vcx, &view, b"\x1b[200~\x1b[201~");
    expect_nothing_more(&mut vcx, &view, b"\x1b[200~\x1b[201~");
}

/// Without bracketed paste the empty text sends nothing: the key typed
/// after ⌘V is the only byte the program reads.
#[gpui::test]
async fn cmd_v_with_an_image_only_clipboard_sends_nothing_without_mode_2004(
    cx: &mut TestAppContext,
) {
    install(cx, &hex_script(""));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.update(|_, cx| cx.write_to_clipboard(image_only_clipboard()));
    vcx.simulate_keystrokes("cmd-v a");
    expect_received(&mut vcx, &view, b"a");
    expect_nothing_more(&mut vcx, &view, b"a");
}

/// Finder's copied files: WebKit hides `text/plain` while files are on
/// the clipboard, so Kimbo pastes the empty text, neither the
/// names Finder writes nor the paths.
#[gpui::test]
async fn cmd_v_with_finder_files_pastes_the_empty_text(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?2004h"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    let files = ClipboardItem {
        entries: vec![
            ClipboardEntry::ExternalPaths(ExternalPaths(
                vec![std::path::PathBuf::from("/Users/me/Desktop/shot.png")].into(),
            )),
            ClipboardEntry::String(ClipboardString::new("shot.png".into())),
        ],
    };
    vcx.update(|_, cx| cx.write_to_clipboard(files));
    vcx.simulate_keystrokes("cmd-v");
    expect_received(&mut vcx, &view, b"\x1b[200~\x1b[201~");
    expect_nothing_more(&mut vcx, &view, b"\x1b[200~\x1b[201~");
}

/// Control+V reaches the program (Claude Code reads the clipboard's
/// image on it): 0x16 in the legacy encoding, and kimbo-vt's
/// `CSI 118;5u` once the program set kitty keyboard flags (it asked for
/// Ctrl+V in that form). No Kimbo binding
/// takes it.
#[gpui::test]
async fn ctrl_v_reaches_the_program(cx: &mut TestAppContext) {
    install(cx, &hex_script(""));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.simulate_keystrokes("ctrl-v");
    expect_received(&mut vcx, &view, b"\x16");
    expect_nothing_more(&mut vcx, &view, b"\x16");

    relaunch(cx, &hex_script("\\033[>1u"));
    let (_handle, mut kitty, kitty_view) = open_hex(cx).await;
    kitty.simulate_keystrokes("ctrl-v");
    let want: &[u8] = b"\x1b[118;5u";
    expect_received(&mut kitty, &kitty_view, want);
    expect_nothing_more(&mut kitty, &kitty_view, want);
}

/// The rows of the open terminal menu (labels, separators as `---`),
/// with `!` before a disabled item; `None` with no menu.
fn menu(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<Vec<String>> {
    draw(vcx);
    handle
        .update(vcx, |root, window, cx| root.terminal_menu(window, cx))
        .expect("window open")
        .map(|rows| {
            rows.into_iter()
                .map(|row| match row {
                    MenuRow::Separator => "---".to_string(),
                    MenuRow::Item { label, enabled, .. } => {
                        format!("{}{label}", if enabled { "" } else { "!" })
                    }
                })
                .collect()
        })
}

fn right_click(vcx: &mut VisualTestContext, at: Point<Pixels>, modifiers: Modifiers) {
    vcx.simulate_mouse_down(at, MouseButton::Right, modifiers);
    vcx.simulate_mouse_up(at, MouseButton::Right, modifiers);
    draw(vcx);
}

/// Clicks the terminal menu's item `label`.
fn pick(vcx: &mut VisualTestContext, label: &str) {
    draw(vcx);
    let at = vcx
        .debug_bounds(Box::leak(
            format!("terminal-menu-item:{label}").into_boxed_str(),
        ))
        .unwrap_or_else(|| panic!("menu item {label} was not laid out"))
        .center();
    vcx.simulate_click(at, Modifiers::none());
    draw(vcx);
}

/// Paste from the terminal's right click menu goes through the same path
/// as ⌘V: an image-only clipboard sends the empty bracketed pair (Claude
/// Code attaches the image), and text pastes bracketed. The menu closes.
#[gpui::test]
async fn menu_paste_sends_what_cmd_v_sends(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?2004h"));
    let (handle, mut vcx, view) = open_hex(cx).await;
    vcx.update(|_, cx| cx.write_to_clipboard(image_only_clipboard()));
    let ready = cell_center(&mut vcx, &view, 1, 0);
    right_click(&mut vcx, ready, Modifiers::none());
    assert!(menu(&mut vcx, handle).is_some(), "the menu opened");
    pick(&mut vcx, "Paste");
    assert_eq!(menu(&mut vcx, handle), None, "the menu closed");
    expect_received(&mut vcx, &view, b"\x1b[200~\x1b[201~");

    vcx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("hi\n".into())));
    right_click(&mut vcx, ready, Modifiers::none());
    pick(&mut vcx, "Paste");
    let both = b"\x1b[200~\x1b[201~\x1b[200~hi\r\x1b[201~";
    expect_received(&mut vcx, &view, both);
    expect_nothing_more(&mut vcx, &view, both);
}

/// With mouse reporting on, a right click is the program's and
/// opens no menu; Shift+right click opens the menu and
/// sends nothing.
#[gpui::test]
async fn right_click_under_mouse_reporting_is_the_programs(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?1000h\\033[?1006h"));
    let (handle, mut vcx, view) = open_hex(cx).await;
    let at = cell_center(&mut vcx, &view, 4, 2);
    right_click(&mut vcx, at, Modifiers::none());
    let report = b"\x1b[<2;5;3M\x1b[<2;5;3m";
    expect_received(&mut vcx, &view, report);
    assert_eq!(
        menu(&mut vcx, handle),
        None,
        "no menu under mouse reporting"
    );

    right_click(&mut vcx, at, Modifiers::shift());
    assert!(
        menu(&mut vcx, handle).is_some(),
        "Shift+right click opens it"
    );
    expect_nothing_more(&mut vcx, &view, report);
    vcx.simulate_keystrokes("escape");
    assert_eq!(menu(&mut vcx, handle), None, "Escape closes it");
    expect_nothing_more(&mut vcx, &view, report);
}

fn image_only_clipboard() -> ClipboardItem {
    ClipboardItem::new_image(&Image::from_bytes(
        ImageFormat::Png,
        b"\x89PNG\r\n\x1a\n".to_vec(),
    ))
}

async fn paste_into_a_slow_reader(cx: &mut TestAppContext, lines: usize) {
    install(
        cx,
        "stty -echo; printf 'ready\\n'; sleep 1; wc -c | tr -d ' '",
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "ready", OUTPUT_WAIT, |rows| {
        rows.first().map(String::as_str) == Some("ready")
    });
    // Lines of 64 bytes: no line is near the tty's line limit.
    let text = format!("{}\n", "x".repeat(63)).repeat(lines);
    let len = text.len();
    vcx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
    vcx.simulate_keystrokes("cmd-v");
    // Yes to the question: this program takes each line break as Return.
    draw(&mut vcx);
    vcx.simulate_keystrokes("tab enter");
    vcx.simulate_keystrokes("ctrl-d");
    let rows = wait_shown(&mut vcx, &view, "wc's count", PASTE_WAIT, |rows| {
        rows.iter().skip(1).any(|r| !r.is_empty())
    });
    assert_eq!(
        rows[1],
        len.to_string(),
        "every pasted byte arrived: {rows:#?}"
    );
}

/// A 2 MiB paste (over the pane's 1 MiB pending input cap, which applies
/// only behind input already waiting) into a slow reader arrives whole.
#[gpui::test]
async fn paste_of_2_mib_into_a_slow_reader_arrives_whole(cx: &mut TestAppContext) {
    paste_into_a_slow_reader(cx, 32 * 1024).await;
}

/// A 256 KiB paste into a program that does not read for a second arrives
/// whole: the tty's input queue fills, and the pane keeps the rest until
/// the program reads it, instead of dropping it. Control+D typed after
/// the paste arrives after it (wc's end of input), so the order holds.
#[gpui::test]
async fn paste_of_256_kib_into_a_slow_reader_arrives_whole(cx: &mut TestAppContext) {
    paste_into_a_slow_reader(cx, 4096).await;
}

/// With any-motion tracking (1003, SGR 1006), motion is reported once per
/// cell: moving within a cell sends nothing. Each pane keeps its own last
/// cell: a second window reports a move to the same cell.
#[gpui::test]
async fn mouse_motion_reports_once_per_cell(cx: &mut TestAppContext) {
    let script = hex_script("\\033[?1003h\\033[?1006h");
    install(cx, &script);
    let (_handle, mut vcx, view) = open_hex(cx).await;
    let a = cell_center(&mut vcx, &view, 2, 3);
    vcx.simulate_mouse_move(a, None, Modifiers::none());
    expect_received(&mut vcx, &view, b"\x1b[<35;3;4M");
    // Elsewhere in the same cell: no report.
    vcx.simulate_mouse_move(
        a + point(gpui::px(2.0), gpui::px(1.0)),
        None,
        Modifiers::none(),
    );
    let b = cell_center(&mut vcx, &view, 3, 3);
    vcx.simulate_mouse_move(b, None, Modifiers::none());
    expect_received(&mut vcx, &view, b"\x1b[<35;3;4M\x1b[<35;4;4M");

    let (_second_handle, mut second, second_view) = open_hex(cx).await;
    let b2 = cell_center(&mut second, &second_view, 3, 3);
    second.simulate_mouse_move(b2, None, Modifiers::none());
    expect_received(&mut second, &second_view, b"\x1b[<35;4;4M");
    expect_nothing_more(&mut vcx, &view, b"\x1b[<35;3;4M\x1b[<35;4;4M");
}

/// A drag with the left button held (button tracking, 1002) reports the
/// press, motion per cell with the button, and the release.
#[gpui::test]
async fn drag_reports_press_motion_and_release(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?1002h\\033[?1006h"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    let a = cell_center(&mut vcx, &view, 0, 0);
    let b = cell_center(&mut vcx, &view, 1, 0);
    vcx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(b, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    // Motion with no button is not reported in this mode.
    vcx.simulate_mouse_move(a, None, Modifiers::none());
    expect_received(&mut vcx, &view, b"\x1b[<0;1;1M\x1b[<32;2;1M\x1b[<0;2;1m");
    expect_nothing_more(&mut vcx, &view, b"\x1b[<0;1;1M\x1b[<32;2;1M\x1b[<0;2;1m");
}

/// Shift held bypasses mouse reporting (it is for the terminal's own
/// selection); a plain click is reported.
#[gpui::test]
async fn shift_click_is_not_reported(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?1000h\\033[?1006h"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    let at = cell_center(&mut vcx, &view, 4, 2);
    vcx.simulate_click(at, Modifiers::shift());
    vcx.simulate_click(at, Modifiers::none());
    expect_received(&mut vcx, &view, b"\x1b[<0;5;3M\x1b[<0;5;3m");
    expect_nothing_more(&mut vcx, &view, b"\x1b[<0;5;3M\x1b[<0;5;3m");
}

/// A release outside the grid still ends a reported press; a press with
/// Shift held is never reported, nor is its release.
#[gpui::test]
async fn release_follows_the_reported_press_only(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?1000h\\033[?1006h"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    let at = cell_center(&mut vcx, &view, 1, 1);
    vcx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::shift(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    // Shift let go before the button: still the terminal's own click.
    vcx.simulate_event(MouseUpEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    // The control: a plain click right after is reported, press and
    // release, and nothing else is.
    vcx.simulate_click(at, Modifiers::none());
    expect_received(&mut vcx, &view, b"\x1b[<0;2;2M\x1b[<0;2;2m");
    expect_nothing_more(&mut vcx, &view, b"\x1b[<0;2;2M\x1b[<0;2;2m");
}

/// With a mouse mode the wheel goes to the program as button 4 and 5
/// presses, one per line.
#[gpui::test]
async fn wheel_reports_to_a_mouse_program(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?1000h\\033[?1006h"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    let at = cell_center(&mut vcx, &view, 2, 2);
    wheel(&mut vcx, at, 2.0, Modifiers::none());
    wheel(&mut vcx, at, -1.0, Modifiers::none());
    expect_received(&mut vcx, &view, b"\x1b[<64;3;3M\x1b[<64;3;3M\x1b[<65;3;3M");
    let offset = vcx.update(|_, cx| view.read(cx).viewport_offset());
    assert_eq!(offset, 0, "the viewport did not move");
}

/// On the alternate screen with no mouse mode the wheel sends arrow keys
/// (alternate scroll, mode 1007, on by default), in the cursor key mode in
/// effect; with 1007 off it sends nothing.
#[gpui::test]
async fn wheel_on_the_alternate_screen_sends_arrows(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?1049h"));
    let (_alt_handle, mut alt, alt_view) = open_hex(cx).await;
    let at = cell_center(&mut alt, &alt_view, 2, 2);
    wheel(&mut alt, at, 2.0, Modifiers::none());
    wheel(&mut alt, at, -1.0, Modifiers::none());
    expect_received(&mut alt, &alt_view, b"\x1b[A\x1b[A\x1b[B");

    relaunch(cx, &hex_script("\\033[?1049h\\033[?1h"));
    let (_app_handle, mut app, app_view) = open_hex(cx).await;
    let at = cell_center(&mut app, &app_view, 2, 2);
    wheel(&mut app, at, 1.0, Modifiers::none());
    expect_received(&mut app, &app_view, b"\x1bOA");

    relaunch(cx, &hex_script("\\033[?1049h\\033[?1007l"));
    let (_off_handle, mut off, off_view) = open_hex(cx).await;
    let at = cell_center(&mut off, &off_view, 2, 2);
    wheel(&mut off, at, 3.0, Modifiers::none());
    expect_nothing_more(&mut off, &off_view, b"");
}

/// Kitty keyboard flags come from the engine: after `CSI > 1 u` kimbo-vt
/// sends Escape as `CSI 27 u`.
#[gpui::test]
async fn kitty_keyboard_flags_come_from_the_engine(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[>1u"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.simulate_keystrokes("escape");
    let want: &[u8] = b"\x1b[27u";
    expect_received(&mut vcx, &view, want);
}

/// Typing while scrolled back jumps to the bottom; a mouse report does
/// not.
#[gpui::test]
async fn typing_scrolls_to_the_bottom_and_mouse_reports_do_not(cx: &mut TestAppContext) {
    install(
        cx,
        "stty raw -echo; i=0; while [ $i -lt 60 ]; do printf 'line %s\\r\\n' $i; i=$((i+1)); done; \
         printf '\\033[?1000h\\033[?1006hready\\r\\n'; \
         while :; do b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
         printf '%s' \"$b\"; done",
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_shown(&mut vcx, &view, "ready", OUTPUT_WAIT, |rows| {
        rows.iter().any(|r| r == "ready")
    });
    let offset = |vcx: &mut VisualTestContext| vcx.update(|_, cx| view.read(cx).viewport_offset());
    // Scroll back with the view's own API: the wheel goes to the program
    // in a mouse mode.
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.scroll_lines(10);
            cx.notify();
        })
    });
    draw(&mut vcx);
    assert_eq!(offset(&mut vcx), 10);
    // Row 0 shows a history row: a click there is not the program's.
    let history_row = cell_center(&mut vcx, &view, 0, 0);
    vcx.simulate_click(history_row, Modifiers::none());
    // The last row shows screen row 11 (22 rows, 10 back): reported as
    // row 12 (1-based), its real number on the program's screen.
    let screen_row = cell_center(&mut vcx, &view, 0, ROWS - 1);
    vcx.simulate_click(screen_row, Modifiers::none());
    draw(&mut vcx);
    assert_eq!(offset(&mut vcx), 10, "a mouse report keeps the viewport");
    vcx.simulate_keystrokes("a");
    assert_eq!(offset(&mut vcx), 0, "typing jumps to the bottom");
    let rows = wait_shown(&mut vcx, &view, "the key", OUTPUT_WAIT, |rows| {
        rows.last().is_some_and(|r| r.ends_with("61"))
    });
    let tail = rows.last().unwrap();
    assert!(
        tail.ends_with(&hex(b"\x1b[<0;1;12M\x1b[<0;1;12ma")),
        "only the screen row click, with its screen row: {tail}"
    );
    assert!(
        !tail.contains(&hex(b"\x1b[<0;1;1M")),
        "the history row click was not sent: {tail}"
    );
}

/// ⌘ keys never reach the program, also in kitty keyboard mode where an
/// unbound ⌘C would otherwise be sent as `CSI 99;9u`.
#[gpui::test]
async fn cmd_keys_are_not_sent_to_the_program(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[>1u"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    vcx.simulate_keystrokes("cmd-c cmd-up cmd-backspace cmd-b");
    // ⌘K opens the command palette now; Escape closes it, and neither key
    // reaches the program.
    vcx.simulate_keystrokes("cmd-k escape");
    // The control: a plain key after them is the only thing sent.
    vcx.simulate_keystrokes("a");
    expect_received(&mut vcx, &view, b"a");
    expect_nothing_more(&mut vcx, &view, b"a");
}

/// The grid starts under the title bar, the tab row (and their lines) and
/// the pane head, inside the terminal padding (2 px top, 14 px left): a
/// click at an absolute window position (not taken from the view's own
/// cell bounds) lands on the cell it should.
#[gpui::test]
async fn mouse_cells_are_measured_from_under_the_chrome_rows(cx: &mut TestAppContext) {
    install(cx, &hex_script("\\033[?1000h\\033[?1006h"));
    let (_handle, mut vcx, view) = open_hex(cx).await;
    let cell = vcx.update(|_, cx| view.read(cx).cell_size());
    use kimbo::look::metrics::{PANE_HEAD_HEIGHT, PANE_TOP, TERMINAL_PAD_TOP, TERMINAL_PAD_X};
    let top = PANE_TOP + PANE_HEAD_HEIGHT + TERMINAL_PAD_TOP;
    let at = point(
        gpui::px(TERMINAL_PAD_X) + cell.width * 3.0 + gpui::px(1.0),
        gpui::px(top) + cell.height * 2.0 + gpui::px(1.0),
    );
    vcx.simulate_click(at, Modifiers::none());
    expect_received(&mut vcx, &view, b"\x1b[<0;4;3M\x1b[<0;4;3m");
}

/// The motion dedup cell is forgotten when the pointer leaves the grid and
/// when the program changes its mouse mode: coming back to the same cell,
/// or the same cell under the new mode, is reported again.
#[gpui::test]
async fn motion_dedup_resets_on_leaving_and_on_mode_change(cx: &mut TestAppContext) {
    // After it reads a `t`, the program turns SGR reports off (X10 from
    // then on, still any-motion tracking).
    install(
        cx,
        "stty raw -echo; printf '\\033[?1003h\\033[?1006hready\\r\\n'; \
         while :; do b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
         printf '%s' \"$b\"; if [ \"$b\" = 74 ]; then printf '\\033[?1006l'; fi; done",
    );
    let (_handle, mut vcx, view) = open_hex(cx).await;
    let a = cell_center(&mut vcx, &view, 2, 3);
    vcx.simulate_mouse_move(a, None, Modifiers::none());
    // Out over the title bar and back into the same cell.
    vcx.simulate_mouse_move(
        point(gpui::px(300.0), gpui::px(5.0)),
        None,
        Modifiers::none(),
    );
    vcx.simulate_mouse_move(a, None, Modifiers::none());
    let sgr = b"\x1b[<35;3;4M\x1b[<35;3;4M".to_vec();
    expect_received(&mut vcx, &view, &sgr);

    vcx.simulate_keystrokes("t");
    let deadline = Instant::now() + OUTPUT_WAIT;
    while vcx.update(|_, cx| view.read(cx).pane().engine().mouse_mode().1) != MouseFormat::X10 {
        assert!(Instant::now() < deadline, "the program never left SGR mode");
        std::thread::sleep(Duration::from_millis(20));
        draw(&mut vcx);
    }
    // The same cell, new mode: reported, in X10.
    vcx.simulate_mouse_move(a, None, Modifiers::none());
    let mut want = sgr;
    want.extend_from_slice(b"t\x1b[MC#$");
    expect_received(&mut vcx, &view, &want);
}
