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
    Color, EngineColors, EngineDamage, EngineEvent, KeyCode, KeyInput, KeyMods, OptionAsAlt, Rgb,
    TerminalEngine,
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
    two_engines_share_nothing(make);
    row_ids_follow_rows_into_history(make);
    hibernate_saves_memory_and_keeps_rows(make);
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
