//! The checks every [`TerminalEngine`] must pass, shared by the kimbo-vt
//! engine (`tests/engine.rs`) and the alacritty_terminal adapter
//! (`tests/engine_alacritty.rs`).
//!
//! Each check builds its own engines through the `make` function, drives
//! them through the trait only and asserts on what the user would see: row
//! contents, cell colours, the bytes the program receives. A check that
//! needs a capability reads [`TerminalEngine::capabilities`] and skips only
//! the part the engine turns off, printing what it skipped. Nothing else is
//! ever skipped.
//!
//! Always compiled (not `cfg(test)`) so integration tests can call it.

use super::{CellText, CellWidth, RenderRow};
use super::{
    Color, CommandEvent, CursorShape, EngineColors, EngineDamage, EngineEvent, KeyCode, KeyInput,
    KeyMods, MouseAction, MouseButton, MouseInput, OptionAsAlt, Rgb, TerminalEngine,
};

/// Builds a fresh engine of `cols` x `rows`. The engine keeps at least
/// 10,000 lines of history (Kimbo's default scrollback).
pub type MakeEngine = dyn Fn(u16, u16) -> Box<dyn TerminalEngine>;

/// Run every check.
pub fn conformance_suite(make: impl Fn(u16, u16) -> Box<dyn TerminalEngine> + 'static) {
    let make: &MakeEngine = &make;
    prints_and_reads_back(make);
    sgr_colours_reach_render_cells(make);
    resize_reflows_and_reports_full_damage(make);
    osc_title_and_cwd_become_events(make);
    device_attributes_reply_is_buffered_until_taken(make);
    osc_10_reply_uses_theme_foreground(make);
    shift_enter_encodes_esc_cr(make);
    option_as_alt_prefixes_esc(make);
    bracketed_paste_wraps_text(make);
    bracketed_paste_cannot_end_itself(make);
    colors_follow_theme_then_program(make);
    mouse_reports_follow_mouse_mode(make);
    two_engines_share_nothing(make);
    row_ids_follow_rows_into_history(make);
    hibernate_saves_memory_and_keeps_rows(make);
    renderer_ends_a_synchronized_hold(make);
    alternate_screen_has_no_history(make);
    alternate_scroll_follows_screen_and_mode_1007(make);
    row_ids_resolve_both_ways(make);
    row_ids_follow_output(make);
    row_ids_stop_on_screen_switch(make);
    hyperlink_uri_names_osc8_cells(make);
    prompt_starts_follow_osc133(make);
    osc133_c_and_d_raise_command_events(make);
    prompt_starts_follow_rows_into_history(make);
    primary_row_ids_resolve_after_alt_screen(make);
    clear_buffer_keeps_cursor_row_on_top(make);
    clear_buffer_at_top_is_a_noop(make);
    clear_buffer_on_alternate_screen(make);
    cursor_default_applies_until_decscusr(make);
    scrollback_limit_shrinks_history(make);
    clear_buffer_ends_cleared_row_ids(make);
    serialised_history_replays_identically(make);
    alt_screen_saves_nothing_main_history_returns(make);
}

fn skipped(check: &str, cap: &str) {
    println!("conformance: skipped {check}: the engine's capabilities turn off {cap}");
}

/// The text of row `y` as the user sees it: wide characters once, blank
/// cells as spaces, trailing blanks trimmed. `None` outside the grid.
pub fn row_text(engine: &dyn TerminalEngine, y: isize) -> Option<String> {
    let mut row = RenderRow::default();
    if !engine.read_row(y, &mut row) {
        return None;
    }
    let mut s = String::new();
    for cell in &row.cells {
        if cell.width == CellWidth::Spacer {
            continue;
        }
        match &cell.text {
            CellText::Empty => s.push(' '),
            CellText::Char(c) => s.push(*c),
            CellText::Cluster(g) => s.push_str(g),
        }
    }
    Some(s.trim_end().to_owned())
}

fn screen_text(engine: &dyn TerminalEngine) -> Vec<String> {
    let (_, rows) = engine.size();
    (0..rows as isize)
        .map(|y| row_text(engine, y).expect("screen row reads"))
        .collect()
}

fn drained(engine: &mut dyn TerminalEngine) -> Vec<EngineEvent> {
    let mut out = Vec::new();
    engine.drain_events(&mut out);
    out
}

fn bytes(s: &[u8]) -> String {
    s.escape_ascii().to_string()
}

/// `"hello\r\nworld"` lands on rows 0 and 1, the cursor after "world".
pub fn prints_and_reads_back(make: &MakeEngine) {
    let mut e = make(80, 24);
    assert_eq!(e.size(), (80, 24));
    e.feed(b"hello\r\nworld");
    let mut row = RenderRow::default();
    assert!(e.read_row(0, &mut row));
    assert_eq!(row.cells.len(), 80, "a row has one cell per column");
    assert_eq!(row_text(&*e, 0).as_deref(), Some("hello"));
    assert_eq!(row_text(&*e, 1).as_deref(), Some("world"));
    assert_eq!(row_text(&*e, 2).as_deref(), Some(""));
    assert_eq!(row_text(&*e, 24), None, "below the screen");
    assert_eq!(e.history_len(), 0);
    assert_eq!(row_text(&*e, -1), None, "no history yet");
    let c = e.cursor();
    assert_eq!((c.x, c.y, c.visible), (5, 1, true));
    // Output split inside a UTF-8 character and an escape sequence.
    e.feed("\r\n\u{e9}".as_bytes().split_at(3).0);
    e.feed(&"\r\n\u{e9}".as_bytes()[3..]);
    e.feed(b"\x1b[");
    e.feed(b"1mB");
    assert_eq!(row_text(&*e, 2).as_deref(), Some("\u{e9}B"));
}

/// `ESC [ 31 m R`: the cell holds palette colour 1, unresolved, so the
/// renderer applies the theme.
pub fn sgr_colours_reach_render_cells(make: &MakeEngine) {
    let mut e = make(80, 24);
    e.feed(b"\x1b[31mR\x1b[0m\x1b[38;2;1;2;3mT\x1b[0mN");
    let mut row = RenderRow::default();
    assert!(e.read_row(0, &mut row));
    assert_eq!(row.cells[0].text, CellText::Char('R'));
    assert_eq!(row.cells[0].style.fg, Color::Palette(1));
    assert_eq!(row.cells[1].text, CellText::Char('T'));
    assert_eq!(row.cells[1].style.fg, Color::Rgb(1, 2, 3));
    assert_eq!(row.cells[2].text, CellText::Char('N'));
    assert_eq!(row.cells[2].style.fg, Color::Default);
}

/// A line that wrapped at 10 columns joins again at 20, and the resize
/// asks for a full redraw.
pub fn resize_reflows_and_reports_full_damage(make: &MakeEngine) {
    let mut e = make(10, 5);
    e.feed(b"abcdefghijklmno");
    assert_eq!(row_text(&*e, 0).as_deref(), Some("abcdefghij"));
    assert_eq!(row_text(&*e, 1).as_deref(), Some("klmno"));
    let _ = e.take_damage();
    e.feed(b"p");
    assert_ne!(e.take_damage(), EngineDamage::Rows(Vec::new()));
    let _ = e.take_damage();
    e.resize(20, 5, (8, 16));
    assert_eq!(e.size(), (20, 5));
    assert_eq!(e.take_damage(), EngineDamage::Full);
    assert_eq!(row_text(&*e, 0).as_deref(), Some("abcdefghijklmnop"));
    assert_eq!(row_text(&*e, 1).as_deref(), Some(""));
    let c = e.cursor();
    assert_eq!((c.x, c.y), (16, 0), "the cursor follows its text");
    let mut row = RenderRow::default();
    assert!(e.read_row(0, &mut row));
    assert_eq!(row.cells.len(), 20);
}

/// OSC 2 raises a title event; OSC 7 a cwd event (when the engine reports
/// OSC 7).
pub fn osc_title_and_cwd_become_events(make: &MakeEngine) {
    let mut e = make(80, 24);
    e.feed(b"\x1b]2;t\x07");
    assert_eq!(drained(&mut *e), vec![EngineEvent::Title("t".into())]);
    e.feed(b"\x1b]0;both\x1b\\");
    assert_eq!(drained(&mut *e), vec![EngineEvent::Title("both".into())]);
    e.feed(b"\x07");
    assert_eq!(drained(&mut *e), vec![EngineEvent::Bell]);
    if e.capabilities().cwd_osc7 {
        e.feed(b"\x1b]7;file://h/tmp\x07");
        assert_eq!(
            drained(&mut *e),
            vec![EngineEvent::Cwd("file://h/tmp".into())]
        );
    } else {
        skipped("osc_title_and_cwd_become_events (OSC 7 part)", "cwd_osc7");
    }
    assert!(drained(&mut *e).is_empty(), "events are drained once");
}

/// `CSI c` gets a DA1 reply that waits in the engine until taken, across
/// later feeds, and is handed out once.
pub fn device_attributes_reply_is_buffered_until_taken(make: &MakeEngine) {
    let mut e = make(80, 24);
    e.feed(b"\x1b[c");
    e.feed(b"more output");
    e.feed(b"\x1b[c");
    let reply = e.take_pty_output();
    let text = bytes(&reply);
    assert!(
        reply.starts_with(b"\x1b[?") && reply.ends_with(b"c"),
        "DA1 reply, got {text}"
    );
    let one = reply.len() / 2;
    assert_eq!(
        reply[..one],
        reply[one..],
        "two queries, two replies: {text}"
    );
    assert!(e.take_pty_output().is_empty(), "taken once");
    assert_eq!(row_text(&*e, 0).as_deref(), Some("more output"));
}

fn test_colors() -> EngineColors {
    let defaults = EngineColors::default();
    let mut ansi = defaults.ansi;
    ansi[1] = Rgb::new(0xab, 0xcd, 0xef);
    EngineColors {
        foreground: Rgb::new(0x12, 0x34, 0x56),
        background: Rgb::new(0xfe, 0xdc, 0xba),
        ansi,
        ..defaults
    }
}

/// After `set_theme_colors`, OSC 10, 11 and 4 queries answer the theme's
/// colours.
pub fn osc_10_reply_uses_theme_foreground(make: &MakeEngine) {
    let mut e = make(80, 24);
    e.set_theme_colors(&test_colors());
    let _ = e.take_pty_output();
    e.feed(b"\x1b]10;?\x07");
    assert_eq!(
        bytes(&e.take_pty_output()),
        bytes(b"\x1b]10;rgb:1212/3434/5656\x07")
    );
    e.feed(b"\x1b]11;?\x07");
    assert_eq!(
        bytes(&e.take_pty_output()),
        bytes(b"\x1b]11;rgb:fefe/dcdc/baba\x07")
    );
    e.feed(b"\x1b]4;1;?\x07");
    assert_eq!(
        bytes(&e.take_pty_output()),
        bytes(b"\x1b]4;1;rgb:abab/cdcd/efef\x07")
    );
}

/// Kimbo's Shift+Enter binding sends `ESC CR`; plain Enter sends CR.
pub fn shift_enter_encodes_esc_cr(make: &MakeEngine) {
    let e = make(80, 24);
    let shift = KeyMods {
        shift: true,
        ..KeyMods::default()
    };
    let mut out = Vec::new();
    assert!(e.encode_key(&KeyInput::new(KeyCode::Enter, "\r", shift), &mut out));
    assert_eq!(bytes(&out), bytes(b"\x1b\r"));
    out.clear();
    assert!(e.encode_key(
        &KeyInput::new(KeyCode::Enter, "\r", KeyMods::default()),
        &mut out
    ));
    assert_eq!(bytes(&out), bytes(b"\r"));
}

/// Option+b with Option as Meta sends `ESC b`; without it, the macOS
/// character Option typed.
pub fn option_as_alt_prefixes_esc(make: &MakeEngine) {
    let e = make(80, 24);
    let alt = KeyMods {
        alt: true,
        ..KeyMods::default()
    };
    let key = KeyInput::new(KeyCode::Char('b'), "\u{222b}", alt);
    let mut out = Vec::new();
    assert!(e.encode_key(&key.clone().with_option_as_alt(OptionAsAlt::Both), &mut out));
    assert_eq!(bytes(&out), bytes(b"\x1bb"));
    out.clear();
    assert!(e.encode_key(&key.with_option_as_alt(OptionAsAlt::None), &mut out));
    assert_eq!(bytes(&out), bytes("\u{222b}".as_bytes()));
}

/// With mode 2004 a paste is wrapped in `ESC [ 200 ~` / `ESC [ 201 ~`;
/// without it newlines become CR.
pub fn bracketed_paste_wraps_text(make: &MakeEngine) {
    let mut e = make(80, 24);
    let mut out = Vec::new();
    e.encode_paste("a\nb", &mut out);
    assert_eq!(bytes(&out), bytes(b"a\rb"));
    e.feed(b"\x1b[?2004h");
    out.clear();
    e.encode_paste("hi", &mut out);
    assert_eq!(bytes(&out), bytes(b"\x1b[200~hi\x1b[201~"));
    e.feed(b"\x1b[?2004l");
    out.clear();
    e.encode_paste("hi", &mut out);
    assert_eq!(bytes(&out), bytes(b"hi"));
}

/// A paste holding the end marker cannot close the bracket early: the
/// program sees exactly one `ESC [ 201 ~`, the one the encoder adds.
pub fn bracketed_paste_cannot_end_itself(make: &MakeEngine) {
    let mut e = make(80, 24);
    e.feed(b"\x1b[?2004h");
    let mut out = Vec::new();
    e.encode_paste("a\x1b[201~rm -rf ~\n", &mut out);
    let end = b"\x1b[201~";
    let ends = out.windows(end.len()).filter(|w| w == end).count();
    assert_eq!(ends, 1, "one end marker: {}", bytes(&out));
    assert!(out.starts_with(b"\x1b[200~"), "{}", bytes(&out));
    assert!(out.ends_with(end), "{}", bytes(&out));
}

/// The 256 xterm colours: the 6x6x6 cube from 16, the greyscale ramp from
/// 232.
fn xterm_color(i: usize) -> Rgb {
    if i >= 232 {
        let v = (8 + 10 * (i - 232)) as u8;
        return Rgb::new(v, v, v);
    }
    let i = i - 16;
    let level = |n: usize| if n == 0 { 0 } else { (55 + 40 * n) as u8 };
    Rgb::new(level(i / 36), level((i / 6) % 6), level(i % 6))
}

/// `colors()` gives the theme's colours (with xterm's cube and greyscale
/// above 15) until a program changes them, then the program's.
pub fn colors_follow_theme_then_program(make: &MakeEngine) {
    let mut e = make(80, 24);
    let theme = test_colors();
    e.set_theme_colors(&theme);
    let c = e.colors();
    assert_eq!(c.foreground, theme.foreground);
    assert_eq!(c.background, theme.background);
    assert_eq!(c.cursor, theme.cursor);
    assert_eq!(c.palette[..16], theme.ansi[..]);
    for (i, rgb) in c.palette.iter().enumerate().skip(16) {
        assert_eq!(*rgb, xterm_color(i), "palette entry {i}");
    }

    e.feed(b"\x1b]4;1;rgb:01/02/03\x07\x1b]4;200;#0a0b0c\x07\x1b]11;rgb:20/30/40\x07");
    assert!(
        drained(&mut *e).contains(&EngineEvent::ColorsChanged),
        "a colour change is announced"
    );
    let c = e.colors();
    assert_eq!(c.palette[1], Rgb::new(1, 2, 3));
    assert_eq!(c.palette[200], Rgb::new(10, 11, 12));
    assert_eq!(c.palette[2], theme.ansi[2], "unchanged entries stay");
    assert_eq!(c.background, Rgb::new(0x20, 0x30, 0x40));
    assert_eq!(c.foreground, theme.foreground);

    // A new theme keeps what the program set and changes the rest.
    let mut next = EngineColors::default();
    next.ansi[2] = Rgb::new(7, 7, 7);
    e.set_theme_colors(&next);
    let c = e.colors();
    assert_eq!(c.palette[1], Rgb::new(1, 2, 3));
    assert_eq!(c.palette[2], Rgb::new(7, 7, 7));
    assert_eq!(c.background, Rgb::new(0x20, 0x30, 0x40));
    assert_eq!(c.foreground, next.foreground);

    // OSC 104 and 111 reset to the theme.
    e.feed(b"\x1b]104\x07\x1b]111\x07");
    let c = e.colors();
    assert_eq!(c.palette[1], next.ansi[1]);
    assert_eq!(c.palette[200], xterm_color(200));
    assert_eq!(c.background, next.background);
}

/// With mouse tracking and SGR format on, a left press over cell (3, 2)
/// reports `CSI < 0 ; 4 ; 3 M`; with no mouse mode nothing is written.
pub fn mouse_reports_follow_mouse_mode(make: &MakeEngine) {
    let mut e = make(80, 24);
    e.resize(80, 24, (8, 16));
    let press = MouseInput {
        action: MouseAction::Press,
        button: Some(MouseButton::Left),
        x: (8 * 3 + 1) as f32,
        y: (16 * 2 + 1) as f32,
        any_button_pressed: true,
        ..MouseInput::default()
    };
    let mut out = Vec::new();
    assert!(!e.encode_mouse(&press, &mut out));
    assert!(out.is_empty(), "no mouse mode: {}", bytes(&out));

    e.feed(b"\x1b[?1000h\x1b[?1006h");
    assert!(e.encode_mouse(&press, &mut out));
    assert_eq!(bytes(&out), bytes(b"\x1b[<0;4;3M"));
    out.clear();
    let release = MouseInput {
        action: MouseAction::Release,
        any_button_pressed: false,
        ..press
    };
    assert!(e.encode_mouse(&release, &mut out));
    assert_eq!(bytes(&out), bytes(b"\x1b[<0;4;3m"));
    out.clear();
    let wheel = MouseInput {
        button: Some(MouseButton::WheelUp),
        any_button_pressed: false,
        ..press
    };
    assert!(e.encode_mouse(&wheel, &mut out));
    assert_eq!(bytes(&out), bytes(b"\x1b[<64;4;3M"));
    out.clear();
    // Mode 1000 reports no motion.
    let motion = MouseInput {
        action: MouseAction::Motion,
        button: None,
        any_button_pressed: false,
        ..press
    };
    assert!(!e.encode_mouse(&motion, &mut out));
    // The cell size comes from the last resize.
    e.resize(80, 24, (10, 20));
    let press = MouseInput {
        x: 10.0 * 5.0 + 1.0,
        y: 20.0 * 7.0 + 1.0,
        ..press
    };
    assert!(e.encode_mouse(&press, &mut out));
    assert_eq!(bytes(&out), bytes(b"\x1b[<0;6;8M"));
    out.clear();
    e.feed(b"\x1b[?1000l");
    assert!(!e.encode_mouse(&press, &mut out));
}

/// Two engines: everything done to one leaves the other as it was (grid,
/// replies, events, theme colours, modes).
pub fn two_engines_share_nothing(make: &MakeEngine) {
    let mut a = make(80, 24);
    let mut b = make(80, 24);
    b.feed(b"untouched");
    let _ = b.take_damage();
    let b_before = screen_text(&*b);

    a.set_theme_colors(&test_colors());
    a.feed(b"\x1b]2;a\x07\x1b[c\x1b[?2004h\x1b[?1h\x1b[2J\x1b[Hpane a");
    a.resize(40, 10, (9, 18));
    assert_eq!(row_text(&*a, 0).as_deref(), Some("pane a"));

    assert_eq!(screen_text(&*b), b_before);
    assert_eq!(b.size(), (80, 24));
    assert!(b.take_pty_output().is_empty(), "no reply leaked into b");
    assert!(drained(&mut *b).is_empty(), "no event leaked into b");
    let mut out = Vec::new();
    b.encode_paste("x", &mut out);
    assert_eq!(out, b"x", "a's bracketed paste mode is not b's");
    out.clear();
    b.encode_key(
        &KeyInput::new(KeyCode::ArrowUp, "", KeyMods::default()),
        &mut out,
    );
    assert_eq!(
        bytes(&out),
        bytes(b"\x1b[A"),
        "a's cursor key mode is not b's"
    );
    b.feed(b"\x1b]10;?\x07");
    let reply = b.take_pty_output();
    assert!(!reply.is_empty(), "b answers OSC 10");
    assert!(
        !bytes(&reply).contains("1212/3434/5656"),
        "a's theme is not b's: {}",
        bytes(&reply)
    );
}

/// A row keeps its id as it scrolls into history (engines with
/// `row_ids`); every engine scrolls the text itself into history.
pub fn row_ids_follow_rows_into_history(make: &MakeEngine) {
    let mut e = make(20, 3);
    e.feed(b"first\r\nsecond\r\nthird");
    let mut row = RenderRow::default();
    assert!(e.read_row(0, &mut row));
    let id = row.id;
    e.feed(b"\r\nfourth\r\nfifth");
    assert_eq!(e.history_len(), 2);
    assert_eq!(row_text(&*e, -2).as_deref(), Some("first"));
    assert_eq!(row_text(&*e, -1).as_deref(), Some("second"));
    assert_eq!(row_text(&*e, 0).as_deref(), Some("third"));
    assert_eq!(row_text(&*e, -3), None, "above the oldest row");
    if e.capabilities().row_ids {
        assert!(e.read_row(-2, &mut row));
        assert_eq!(row.id, id, "the id follows the row");
        assert!(e.read_row(-1, &mut row));
        assert_ne!(row.id, id);
    } else {
        skipped("row_ids_follow_rows_into_history (id part)", "row_ids");
    }
}

/// Fill 10,000 lines, hibernate: memory drops by at least 65 % and history
/// reads back unchanged. Engines without `compression` return 0.
pub fn hibernate_saves_memory_and_keeps_rows(make: &MakeEngine) {
    let mut e = make(80, 24);
    let mut text = Vec::new();
    for i in 0..10_000 {
        text.extend_from_slice(
            format!("line {i:05} \x1b[3{}mcoloured\x1b[0m tail\r\n", i % 8).as_bytes(),
        );
    }
    e.feed(&text);
    assert!(
        e.history_len() >= 5_000,
        "history kept: {}",
        e.history_len()
    );
    let mut before = RenderRow::default();
    assert!(e.read_row(-5000, &mut before));
    let before_text = row_text(&*e, -5000);
    if !e.capabilities().compression {
        assert_eq!(e.hibernate(), 0, "no compression, nothing saved");
        skipped("hibernate_saves_memory_and_keeps_rows", "compression");
        return;
    }
    let mem_before = e.memory_bytes();
    let saved = e.hibernate();
    let mem_after = e.memory_bytes();
    println!("conformance: hibernate {mem_before} -> {mem_after} bytes (saved {saved})");
    assert!(saved > 0, "hibernate saved nothing");
    assert!(
        mem_after * 100 <= mem_before * 35,
        "memory {mem_before} -> {mem_after} bytes, less than 65 % saved"
    );
    let mut after = RenderRow::default();
    assert!(e.read_row(-5000, &mut after));
    assert_eq!(after, before);
    assert_eq!(row_text(&*e, -5000), before_text);
    assert!(before_text.is_some_and(|t| t.starts_with("line ")));
}

/// The renderer's timeout ends a synchronized hold (mode 2026): after
/// [`TerminalEngine::end_synchronized`] the hold is off and what the program
/// wrote during it is on the grid, and the program's next `CSI ? 2026 h`
/// begins a new hold, with `RenderHold(true)`.
pub fn renderer_ends_a_synchronized_hold(make: &MakeEngine) {
    let mut e = make(20, 4);
    e.feed(b"old");
    let _ = drained(&mut *e);
    e.feed(b"\x1b[?2026h\rnew");
    assert!(e.synchronized(), "the hold began");
    assert!(
        drained(&mut *e).contains(&EngineEvent::RenderHold(true)),
        "the hold's start is reported"
    );
    e.end_synchronized();
    assert!(!e.synchronized(), "the renderer ended the hold");
    assert_eq!(
        row_text(&*e, 0).as_deref(),
        Some("new"),
        "what the program wrote during the hold is on the grid"
    );
    let _ = drained(&mut *e);
    e.feed(b"\x1b[?2026h");
    assert!(e.synchronized(), "a later begin starts a new hold");
    assert!(
        drained(&mut *e).contains(&EngineEvent::RenderHold(true)),
        "the new hold's start is reported"
    );
    e.feed(b"\x1b[?2026l");
    assert!(!e.synchronized(), "the program ends its new hold");
}

/// The alternate screen (`CSI ? 1049 h`) has no history, also when the
/// primary screen has some; leaving it brings the primary's history back.
pub fn alternate_screen_has_no_history(make: &MakeEngine) {
    let mut e = make(10, 4);
    for i in 0..20 {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
    let primary = e.history_len();
    assert!(primary > 0, "the primary screen has history");
    e.feed(b"\x1b[?1049h\x1b[Halt");
    assert_eq!(e.history_len(), 0, "the alternate screen has no history");
    assert_eq!(row_text(&*e, -1), None, "no history row to read");
    assert_eq!(row_text(&*e, 0).as_deref(), Some("alt"));
    e.feed(b"\x1b[?1049l");
    assert_eq!(e.history_len(), primary, "the primary's history is back");
}

/// The wheel sends arrows (alternate scroll) only on the alternate screen,
/// while mode 1007 is on (its default); each engine keeps its own.
pub fn alternate_scroll_follows_screen_and_mode_1007(make: &MakeEngine) {
    let mut e = make(20, 5);
    let other = make(20, 5);
    assert!(!e.alternate_scroll(), "not on the primary screen");
    e.feed(b"\x1b[?1049h");
    assert!(
        e.alternate_scroll(),
        "on the alternate screen, 1007 on by default"
    );
    assert!(!other.alternate_scroll(), "the other engine is untouched");
    e.feed(b"\x1b[?1007l");
    assert!(!e.alternate_scroll(), "1007 off");
    e.feed(b"\x1b[?1007h\x1b[?1049l");
    assert!(!e.alternate_scroll(), "back on the primary screen");
}

/// Every row of history and screen has an id that resolves back to the
/// same row; rows outside them have none.
pub fn row_ids_resolve_both_ways(make: &MakeEngine) {
    let mut e = make(80, 5);
    for i in 0..8 {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
    let history = e.history_len() as isize;
    assert!(history > 0, "the lines scrolled into history");
    for y in -history..5 {
        let id = e
            .row_id_at(y)
            .unwrap_or_else(|| panic!("row {y} has an id"));
        assert_eq!(e.row_y(id), Some(y), "row {y} resolves back");
    }
    assert_eq!(e.row_id_at(5), None, "below the screen");
    assert_eq!(e.row_id_at(-history - 1), None, "above the oldest row");
}

/// A row id follows its row as output scrolls it into history (engines
/// with `row_ids`).
pub fn row_ids_follow_output(make: &MakeEngine) {
    let mut e = make(80, 5);
    if !e.capabilities().row_ids {
        skipped("row_ids_follow_output", "row_ids");
        return;
    }
    e.feed(b"first\r\n");
    let id = e.row_id_at(0).expect("row 0 has an id");
    for _ in 0..10 {
        e.feed(b"x\r\n");
    }
    // Lines 0 ("first") to 11 (the cursor's, empty): the 5-row screen
    // shows lines 7 to 11, so "first" is 7 rows above its top.
    assert_eq!(e.history_len(), 7);
    assert_eq!(e.row_y(id), Some(-7), "the id follows the row");
    assert_eq!(row_text(&*e, -7).as_deref(), Some("first"));
}

/// A switch to the alternate screen leaves primary row ids unresolved, and
/// [`TerminalEngine::alt_screen`] says which screen is shown.
pub fn row_ids_stop_on_screen_switch(make: &MakeEngine) {
    let mut e = make(80, 5);
    e.feed(b"primary");
    assert!(!e.alt_screen(), "the primary screen at start");
    let id = e.row_id_at(0).expect("row 0 has an id");
    e.feed(b"\x1b[?1049h");
    assert!(e.alt_screen(), "the alternate screen is shown");
    assert_eq!(e.row_y(id), None, "a primary row is not on this screen");
    e.feed(b"\x1b[?1049l");
    assert!(!e.alt_screen(), "back on the primary screen");
}

/// The cells of an OSC 8 link share a link id that names its URI; plain
/// cells have none, and an unknown id names nothing.
pub fn hyperlink_uri_names_osc8_cells(make: &MakeEngine) {
    let mut e = make(80, 5);
    e.feed(b"\x1b]8;;https://a.example/x\x1b\\link\x1b]8;;\x1b\\ plain");
    let mut row = RenderRow::default();
    assert!(e.read_row(0, &mut row));
    assert_eq!(row_text(&*e, 0).as_deref(), Some("link plain"));
    let id = row.cells[0]
        .hyperlink
        .expect("the link's first cell has an id");
    for (x, cell) in row.cells[..4].iter().enumerate() {
        assert_eq!(cell.hyperlink, Some(id), "cell {x} is in the link");
    }
    assert_eq!(row.cells[5].hyperlink, None, "plain text has no link");
    assert_eq!(e.hyperlink_uri(id).as_deref(), Some("https://a.example/x"));
    assert_eq!(e.hyperlink_uri(u32::MAX), None, "no such link");
}

/// OSC 133 `A` marks the rows prompts start on, oldest first (engines with
/// `prompt_marks`; the others report none).
pub fn prompt_starts_follow_osc133(make: &MakeEngine) {
    let mut e = make(80, 5);
    e.feed(b"\x1b]133;A\x07$ a\r\nout\r\n\x1b]133;A\x07$ b");
    if e.capabilities().prompt_marks {
        assert_eq!(e.prompt_starts(), vec![0, 2]);
    } else {
        assert!(e.prompt_starts().is_empty(), "no prompt marks, no starts");
        skipped("prompt_starts_follow_osc133", "prompt_marks");
    }
}

/// OSC 133 `C` and `D` raise [`EngineEvent::Command`]: `C` starts a
/// command, `D;<code>` ends it, a bare `D` or a code that is not an `i32`
/// ends it without a code (engines with `prompt_marks`; the others raise
/// none).
pub fn osc133_c_and_d_raise_command_events(make: &MakeEngine) {
    let mut e = make(80, 5);
    e.feed(b"\x1b]133;C\x1b\\");
    e.feed(b"\x1b]133;D;2\x1b\\");
    e.feed(b"\x1b]133;C\x07\x1b]133;D\x07");
    // Edge exit values: not a number and out of range give no code, a
    // negative one is kept.
    e.feed(b"\x1b]133;D;abc\x07");
    e.feed(b"\x1b]133;D;99999999999\x07");
    e.feed(b"\x1b]133;D;-1\x07");
    let got = drained(&mut *e);
    if !e.capabilities().prompt_marks {
        assert!(got.is_empty(), "no prompt marks, no command events");
        skipped("osc133_c_and_d_raise_command_events", "prompt_marks");
        return;
    }
    assert_eq!(
        got,
        vec![
            EngineEvent::Command(CommandEvent::Started),
            EngineEvent::Command(CommandEvent::Ended { exit: Some(2) }),
            EngineEvent::Command(CommandEvent::Started),
            EngineEvent::Command(CommandEvent::Ended { exit: None }),
            EngineEvent::Command(CommandEvent::Ended { exit: None }),
            EngineEvent::Command(CommandEvent::Ended { exit: None }),
            EngineEvent::Command(CommandEvent::Ended { exit: Some(-1) }),
        ]
    );
}

/// Prompt starts that scrolled into history come back as negative rows,
/// through the same row identity as `row_y` (engines with `prompt_marks`).
pub fn prompt_starts_follow_rows_into_history(make: &MakeEngine) {
    let mut e = make(80, 5);
    e.feed(b"\x1b]133;A\x07$ a\r\n");
    for _ in 0..10 {
        e.feed(b"x\r\n");
    }
    e.feed(b"\x1b]133;A\x07$ b");
    if !e.capabilities().prompt_marks {
        assert!(e.prompt_starts().is_empty(), "no prompt marks, no starts");
        skipped("prompt_starts_follow_rows_into_history", "prompt_marks");
        return;
    }
    assert_eq!(e.history_len(), 7, "lines 0 to 11 on a 5-row screen");
    assert_eq!(e.prompt_starts(), vec![-7, 4]);
    assert_eq!(row_text(&*e, -7).as_deref(), Some("$ a"));
    assert_eq!(row_text(&*e, 4).as_deref(), Some("$ b"));
}

/// A primary row's id stops resolving on the alternate screen and resolves
/// to the same row again after leaving it (engines with `row_ids`; the
/// others may end their ids at the switch).
pub fn primary_row_ids_resolve_after_alt_screen(make: &MakeEngine) {
    let mut e = make(80, 5);
    e.feed(b"one\r\nprimary");
    let id = e.row_id_at(1).expect("row 1 has an id");
    e.feed(b"\x1b[?1049halt screen text");
    assert_eq!(e.row_y(id), None, "a primary row is not on this screen");
    e.feed(b"\x1b[?1049l");
    if !e.capabilities().row_ids {
        skipped("primary_row_ids_resolve_after_alt_screen", "row_ids");
        return;
    }
    assert_eq!(e.row_y(id), Some(1), "the primary row is back");
    assert_eq!(row_text(&*e, 1).as_deref(), Some("primary"));
}

/// Clear buffer (xterm.js `Terminal.clear()`): the cursor's row becomes
/// the top row, the other rows and all history are erased, the cursor keeps
/// its column, the whole screen is damaged and the program gets nothing.
pub fn clear_buffer_keeps_cursor_row_on_top(make: &MakeEngine) {
    let mut e = make(80, 24);
    for i in 1..=100 {
        e.feed(format!("{i}\r\n").as_bytes());
    }
    e.feed(b"prompt> ");
    assert!(e.history_len() > 0, "the output scrolled into history");
    let _ = e.take_damage();
    let _ = e.take_pty_output();
    e.clear_buffer();
    assert_eq!(e.history_len(), 0, "history is gone");
    assert_eq!(row_text(&*e, -1), None, "no history row to read");
    let screen = screen_text(&*e);
    assert_eq!(screen[0], "prompt>", "the cursor's row is on top");
    for (y, row) in screen.iter().enumerate().skip(1) {
        assert_eq!(row, "", "row {y} is empty");
    }
    let c = e.cursor();
    assert_eq!((c.x, c.y), (8, 0), "the cursor keeps its column");
    assert_eq!(e.take_damage(), EngineDamage::Full, "everything redraws");
    assert!(e.take_pty_output().is_empty(), "the program gets nothing");
    // Output goes on after the prompt.
    e.feed(b"next");
    assert_eq!(row_text(&*e, 0).as_deref(), Some("prompt> next"));
}

/// With the cursor on the top row and no history, clearing changes
/// nothing (as in xterm.js).
pub fn clear_buffer_at_top_is_a_noop(make: &MakeEngine) {
    let mut e = make(80, 24);
    e.feed(b"abc");
    e.clear_buffer();
    assert_eq!(row_text(&*e, 0).as_deref(), Some("abc"));
    let c = e.cursor();
    assert_eq!((c.x, c.y), (3, 0));
    assert_eq!(e.history_len(), 0);
}

/// On the alternate screen the same rule holds, and leaving it brings the
/// primary screen back as it was.
pub fn clear_buffer_on_alternate_screen(make: &MakeEngine) {
    let mut e = make(20, 8);
    e.feed(b"primary");
    e.feed(b"\x1b[?1049h\x1b[H");
    for i in 0..5 {
        e.feed(format!("alt {i}\r\n").as_bytes());
    }
    e.feed(b"r5");
    let c = e.cursor();
    assert_eq!((c.x, c.y), (2, 5), "setup: cursor on row 5, column 2");
    e.clear_buffer();
    let screen = screen_text(&*e);
    assert_eq!(screen[0], "r5", "the cursor's row is on top");
    for (y, row) in screen.iter().enumerate().skip(1) {
        assert_eq!(row, "", "row {y} is empty");
    }
    let c = e.cursor();
    assert_eq!((c.x, c.y), (2, 0));
    assert_eq!(e.history_len(), 0);
    e.feed(b"\x1b[?1049l");
    assert_eq!(row_text(&*e, 0).as_deref(), Some("primary"), "primary kept");
}

/// The cursor the settings pick is the one a program gets until it sends
/// DECSCUSR, and the one `CSI 0 SP q` returns to. A shape the program set
/// stays when the settings change.
pub fn cursor_default_applies_until_decscusr(make: &MakeEngine) {
    let mut e = make(20, 5);
    let shape = |e: &dyn TerminalEngine| (e.cursor().shape, e.cursor().blinking);
    e.set_cursor_default(CursorShape::Bar, false);
    assert_eq!(shape(&*e), (CursorShape::Bar, false), "the default applies");
    e.set_cursor_default(CursorShape::Underline, true);
    assert_eq!(shape(&*e), (CursorShape::Underline, true), "and follows");
    e.set_cursor_default(CursorShape::Bar, false);
    e.feed(b"\x1b[2 q");
    assert_eq!(shape(&*e), (CursorShape::Block, false), "the program's");
    e.set_cursor_default(CursorShape::Underline, true);
    assert_eq!(
        shape(&*e),
        (CursorShape::Block, false),
        "a shape the program set stays"
    );
    e.set_cursor_default(CursorShape::Bar, false);
    e.feed(b"\x1b[0 q");
    assert_eq!(
        shape(&*e),
        (CursorShape::Bar, false),
        "CSI 0 SP q: the default"
    );
    e.set_cursor_default(CursorShape::Underline, false);
    assert_eq!(
        shape(&*e),
        (CursorShape::Underline, false),
        "after CSI 0 SP q the default follows again"
    );
}

/// A smaller history limit drops the oldest history at once; a larger one
/// keeps what is there and lets history grow again.
pub fn scrollback_limit_shrinks_history(make: &MakeEngine) {
    let mut e = make(80, 5);
    e.set_scrollback_lines(1000);
    for i in 1..=300 {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
    assert_eq!(e.history_len(), 296);
    assert_eq!(row_text(&*e, -1).as_deref(), Some("line 296"));
    e.set_scrollback_lines(100);
    assert!(e.history_len() <= 100, "history {}", e.history_len());
    assert!(e.history_len() > 0, "history kept up to the limit");
    assert_eq!(
        row_text(&*e, -1).as_deref(),
        Some("line 296"),
        "the newest history row stays"
    );
    assert_eq!(row_text(&*e, 0).as_deref(), Some("line 297"), "screen kept");
    let kept = e.history_len();
    e.set_scrollback_lines(1000);
    assert_eq!(e.history_len(), kept, "a larger limit keeps history");
    for i in 301..=350 {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
    assert_eq!(e.history_len(), kept + 50, "history grows again");
    assert_eq!(row_text(&*e, -1).as_deref(), Some("line 346"));
}

/// Clearing the buffer ends the ids of the rows it erased: a history row
/// and a screen row above the cursor resolve to nothing afterwards, never
/// to the rows that took their place.
pub fn clear_buffer_ends_cleared_row_ids(make: &MakeEngine) {
    let mut e = make(80, 5);
    for i in 0..8 {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
    e.feed(b"prompt> ");
    let history = e.history_len() as isize;
    assert!(history > 0, "the lines scrolled into history");
    let oldest = e.row_id_at(-history).expect("the oldest row has an id");
    let above = e.row_id_at(0).expect("the top screen row has an id");
    assert!(e.cursor().y > 0, "setup: the cursor is below the top row");
    e.clear_buffer();
    assert_eq!(e.row_y(oldest), None, "a cleared history row");
    assert_eq!(e.row_y(above), None, "a cleared row above the cursor");
}

/// What the user sees of a cell, for comparing two engines: blank cells
/// are spaces, links are their URIs (ids differ between engines).
fn seen_row(
    e: &dyn TerminalEngine,
    y: isize,
) -> Vec<(String, super::Style, CellWidth, Option<String>)> {
    let mut row = RenderRow::default();
    assert!(e.read_row(y, &mut row), "row {y} reads");
    row.cells
        .iter()
        .map(|c| {
            let text = match &c.text {
                CellText::Empty => " ".to_owned(),
                CellText::Char(ch) => ch.to_string(),
                CellText::Cluster(g) => g.to_string(),
            };
            (
                text,
                c.style,
                c.width,
                c.hyperlink.and_then(|id| e.hyperlink_uri(id)),
            )
        })
        .collect()
}

/// Replaying a pane's serialised history and screen into a second engine
/// of the same size gives the same text, styles, widths and links on every
/// row but the cursor's.
pub fn serialised_history_replays_identically(make: &MakeEngine) {
    let mut a = make(40, 6);
    a.feed(b"\x1b[31mred\x1b[0m \x1b[1mbold\x1b[0m \x1b[38;2;10;200;30mtrue\x1b[0m\r\n");
    a.feed("\x1b[4:3m\x1b[58;2;250;10;10mcurly\x1b[0m \u{65e5}\u{672c} \u{1f468}\u{200d}\u{1f469} e\u{301}\r\n".as_bytes());
    a.feed(b"\x1b]8;;https://a.example/x\x1b\\link\x1b]8;;\x1b\\ \x1b[48;5;22mon green\x1b[0m\r\n");
    a.feed("w".repeat(100).as_bytes());
    a.feed(b"\r\n");
    for i in 0..26 {
        a.feed(format!("filler {i}\r\n").as_bytes());
    }
    assert!(a.history_len() > 20, "the rows reach history");
    let out = crate::session::ansi::serialise(&*a, crate::session::ansi::MAX_PANE_BYTES);
    let mut b = make(40, 6);
    b.feed(&out);
    let cursor_y = a.cursor().y as isize;
    for y in -(a.history_len() as isize)..6 {
        if y == cursor_y {
            continue;
        }
        assert_eq!(
            seen_row(&*b, y),
            seen_row(&*a, y),
            "row {y} after the replay"
        );
    }
    assert_eq!(b.history_len(), a.history_len(), "same history length");
}

/// Ruling (plan 5, task 10 review): the engines expose no main-screen
/// history while the alternate screen is up, so `serialise` returns nothing
/// there, and the session saver (task 12) keeps the last main-screen
/// snapshot. Quitting inside vim therefore keeps the scrollback taken before
/// vim started. Back on the main screen the history is saved again.
pub fn alt_screen_saves_nothing_main_history_returns(make: &MakeEngine) {
    let mut e = make(40, 6);
    for i in 1..=10 {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
    let text = |e: &dyn TerminalEngine| {
        String::from_utf8(crate::session::ansi::serialise(e, 1 << 20)).unwrap()
    };
    let main = text(&*e);
    for i in 1..=10 {
        assert!(
            main.contains(&format!("line {i}")),
            "main: line {i} in {main:?}"
        );
    }
    e.feed(b"\x1b[?1049h\x1b[Hvim stuff\r\nmore vim");
    assert_eq!(
        crate::session::ansi::serialise(&*e, 1 << 20),
        Vec::<u8>::new(),
        "the alternate screen saves nothing"
    );
    e.feed(b"\x1b[?1049l");
    let back = text(&*e);
    for i in 1..=10 {
        assert!(
            back.contains(&format!("line {i}")),
            "back: line {i} in {back:?}"
        );
    }
    assert!(!back.contains("vim stuff"));
}
