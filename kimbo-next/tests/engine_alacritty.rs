//! The alacritty_terminal safety-net engine against the shared engine
//! conformance suite (`kimbo_next::engine::conformance`), plus the checks
//! specific to the adapter: the synchronized output hold ends on its own,
//! OSC 52 reads, OSC 8 link ids, key modes and engine selection.
//!
//! Run with `cargo test --features engine-alacritty --test engine_alacritty`.
#![cfg(feature = "engine-alacritty")]

use std::thread::sleep;
use std::time::{Duration, Instant};

use kimbo_next::engine::conformance::{self, row_text, MakeEngine};
use kimbo_next::engine::{
    encode_key_legacy, AlacrittyEngine, EngineEvent, EngineKind, KeyCode, KeyInput, KeyMods,
    LegacyKeyModes, RenderRow, TerminalEngine,
};

const SCROLLBACK: usize = 10_000;

fn make(cols: u16, rows: u16) -> Box<dyn TerminalEngine> {
    Box::new(AlacrittyEngine::new(cols, rows, SCROLLBACK))
}

const MAKE: &MakeEngine = &make;

fn drained(engine: &mut dyn TerminalEngine) -> Vec<EngineEvent> {
    let mut out = Vec::new();
    engine.drain_events(&mut out);
    out
}

#[test]
fn conformance_suite_passes() {
    conformance::conformance_suite(make);
}

#[test]
fn prints_and_reads_back() {
    conformance::prints_and_reads_back(MAKE);
}

#[test]
fn sgr_colours_reach_render_cells() {
    conformance::sgr_colours_reach_render_cells(MAKE);
}

#[test]
fn resize_reflows_and_reports_full_damage() {
    conformance::resize_reflows_and_reports_full_damage(MAKE);
}

#[test]
fn osc_title_and_cwd_become_events() {
    conformance::osc_title_and_cwd_become_events(MAKE);
}

#[test]
fn osc133_c_and_d_raise_command_events() {
    conformance::osc133_c_and_d_raise_command_events(MAKE);
}

#[test]
fn device_attributes_reply_is_buffered_until_taken() {
    conformance::device_attributes_reply_is_buffered_until_taken(MAKE);
}

#[test]
fn osc_10_reply_uses_theme_foreground() {
    conformance::osc_10_reply_uses_theme_foreground(MAKE);
}

#[test]
fn shift_enter_encodes_esc_cr() {
    conformance::shift_enter_encodes_esc_cr(MAKE);
}

#[test]
fn option_as_alt_prefixes_esc() {
    conformance::option_as_alt_prefixes_esc(MAKE);
}

#[test]
fn bracketed_paste_wraps_text() {
    conformance::bracketed_paste_wraps_text(MAKE);
}

#[test]
fn bracketed_paste_cannot_end_itself() {
    conformance::bracketed_paste_cannot_end_itself(MAKE);
}

#[test]
fn colors_follow_theme_then_program() {
    conformance::colors_follow_theme_then_program(MAKE);
}

#[test]
fn mouse_reports_follow_mouse_mode() {
    conformance::mouse_reports_follow_mouse_mode(MAKE);
}

#[test]
fn two_engines_share_nothing() {
    conformance::two_engines_share_nothing(MAKE);
}

#[test]
fn row_ids_follow_rows_into_history() {
    conformance::row_ids_follow_rows_into_history(MAKE);
}

/// No compression: the check asserts `hibernate()` returns 0 and that the
/// 10,000 lines of history read back.
#[test]
fn hibernate_saves_memory_and_keeps_rows() {
    conformance::hibernate_saves_memory_and_keeps_rows(MAKE);
}

#[test]
fn alacritty_reports_only_the_common_contract() {
    let mut e = make(80, 24);
    let caps = e.capabilities();
    assert!(!caps.row_ids && !caps.prompt_marks && !caps.cwd_osc7 && !caps.compression);
    assert_eq!(e.hibernate(), 0);
    assert!(e.memory_bytes() > 0);
}

/// A program begins a synchronized update (mode 2026) and then writes
/// nothing more, not even the end. The hold is reported, the held text is
/// not drawn yet, and within 1 s the hold ends by itself and the text is
/// readable, with no further feed. A second engine is never held.
#[test]
fn sync_hold_without_further_output_ends_within_a_second() {
    let mut e = make(80, 24);
    let other = make(80, 24);
    e.feed(b"\x1b[?2026hheld text");
    assert!(e.synchronized(), "the hold is reported");
    assert_eq!(drained(&mut *e), vec![EngineEvent::RenderHold(true)]);
    assert_eq!(
        row_text(&*e, 0).as_deref(),
        Some(""),
        "held text is not shown during the hold"
    );
    assert!(!other.synchronized(), "the hold is per engine");

    let start = Instant::now();
    sleep(Duration::from_secs(1));
    // Reads only: no feed, no take_damage.
    assert!(!e.synchronized(), "the hold ended within 1 s");
    assert_eq!(row_text(&*e, 0).as_deref(), Some("held text"));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(drained(&mut *e), vec![EngineEvent::RenderHold(false)]);
}

/// The same, read through `read_row` first (the renderer's path), and an
/// explicit end of the update ends the hold at once.
#[test]
fn sync_hold_ends_on_esu_and_on_timeout_through_row_reads() {
    let mut e = make(80, 24);
    e.feed(b"\x1b[?2026hone\x1b[?2026l");
    assert!(!e.synchronized());
    assert_eq!(row_text(&*e, 0).as_deref(), Some("one"));

    e.feed(b"\r\n\x1b[?2026htwo");
    assert!(e.synchronized());
    sleep(Duration::from_secs(1));
    let mut row = RenderRow::default();
    assert!(e.read_row(1, &mut row));
    assert_eq!(row_text(&*e, 1).as_deref(), Some("two"));
    assert!(!e.synchronized());
}

/// OSC 52 read: an empty reply (ruling P6, as kimbo-vt answers), so the
/// program does not wait. OSC 52 write: a clipboard event.
#[test]
fn osc_52_read_gets_an_empty_reply_and_write_an_event() {
    let mut e = make(80, 24);
    e.feed(b"\x1b]52;c;?\x07");
    assert_eq!(
        e.take_pty_output().escape_ascii().to_string(),
        b"\x1b]52;c;\x07".escape_ascii().to_string()
    );
    // "hi" in base64.
    e.feed(b"\x1b]52;c;aGk=\x07");
    assert_eq!(
        drained(&mut *e),
        vec![EngineEvent::Clipboard {
            kind: kimbo_next::engine::ClipboardKind::Standard,
            data: b"hi".to_vec(),
        }]
    );
}

/// OSC 12 queries answer the theme cursor colour, OSC 4 above 15 the xterm
/// cube, and a pixel size report uses the cell size of the last resize.
#[test]
fn cursor_colour_cube_and_pixel_size_replies() {
    let mut e = make(80, 24);
    e.resize(80, 24, (10, 20));
    let _ = e.take_pty_output();
    let cursor = e.colors().cursor;
    e.feed(b"\x1b]12;?\x07");
    assert_eq!(
        String::from_utf8(e.take_pty_output()).unwrap(),
        format!(
            "\x1b]12;rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}\x07",
            cursor.r, cursor.g, cursor.b
        )
    );
    e.feed(b"\x1b]4;196;?\x07");
    assert_eq!(
        e.take_pty_output(),
        b"\x1b]4;196;rgb:ffff/0000/0000\x07".to_vec()
    );
    e.feed(b"\x1b[14t");
    assert_eq!(e.take_pty_output(), b"\x1b[4;480;800t".to_vec());
}

/// OSC 8: every cell of one link has the same id, across rows and reads;
/// another link has another id; plain cells have none.
#[test]
fn hyperlink_ids_name_one_link() {
    let mut e = make(10, 5);
    e.feed(b"\x1b]8;id=a;https://a.example\x1b\\abcdefghijkl\x1b]8;;\x1b\\ ");
    e.feed(b"\x1b]8;;https://b.example\x1b\\bb\x1b]8;;\x1b\\");
    let mut r0 = RenderRow::default();
    let mut r1 = RenderRow::default();
    assert!(e.read_row(0, &mut r0));
    assert!(e.read_row(1, &mut r1));
    let a = r0.cells[0].hyperlink.expect("first link has an id");
    assert!(r0.cells.iter().all(|c| c.hyperlink == Some(a)));
    assert_eq!(r1.cells[0].hyperlink, Some(a), "the link continues");
    assert_eq!(r1.cells[1].hyperlink, Some(a));
    assert_eq!(r1.cells[2].hyperlink, None, "the space after it");
    let b = r1.cells[3].hyperlink.expect("second link has an id");
    assert_ne!(a, b);
    assert_eq!(r1.cells[4].hyperlink, Some(b));
    assert_eq!(r1.cells[5].hyperlink, None);
    let mut again = RenderRow::default();
    assert!(e.read_row(0, &mut again));
    assert_eq!(again.cells[0].hyperlink, Some(a), "stable across reads");
}

/// A program opening a new link on every line (`ls --hyperlink`) does
/// not grow the link table without end: links no cell holds are dropped,
/// and a link still on screen or in history keeps its id through that.
#[test]
fn link_table_drops_links_no_cell_holds() {
    use kimbo_next::engine::MIN_LINK_PRUNE;
    let mut e = AlacrittyEngine::new(80, 24, 100);
    let mut row = RenderRow::default();
    let mut n = 0;
    let mut kept_checks = 0;
    let mut link_lines = |e: &mut AlacrittyEngine, count: usize| {
        for _ in 0..count {
            n += 1;
            e.feed(
                format!("\r\n\x1b]8;;https://e.example/{n}\x1b\\link {n}\x1b]8;;\x1b\\").as_bytes(),
            );
        }
    };
    link_lines(&mut e, 30);
    for _ in 0..60 {
        // The link on the bottom row before this batch scrolls into
        // history; read it again after the batch.
        assert!(e.read_row(23, &mut row));
        let before = row.cells[0].hyperlink.expect("a link");
        link_lines(&mut e, 50);
        for y in 0..24 {
            assert!(e.read_row(y, &mut row));
        }
        assert!(e.read_row(-27, &mut row));
        assert_eq!(
            row.cells[0].hyperlink,
            Some(before),
            "a live link keeps its id"
        );
        kept_checks += 1;
    }
    assert_eq!(kept_checks, 60);
    // 60 x 25 = 1500 distinct links read, at most 124 alive at a time.
    let len = e.link_table_len();
    assert!(
        len <= MIN_LINK_PRUNE + 25,
        "link table holds {len} links after pruning"
    );
}

/// Keys go through Kimbo's legacy table with the modes alacritty tracks:
/// DECCKM switches the arrows to `ESC O A`.
#[test]
fn keys_follow_the_cursor_key_mode() {
    let mut e = make(80, 24);
    let up = KeyInput::new(KeyCode::ArrowUp, "", KeyMods::default());
    let mut out = Vec::new();
    assert!(e.encode_key(&up, &mut out));
    assert_eq!(out, b"\x1b[A");
    e.feed(b"\x1b[?1h");
    out.clear();
    assert!(e.encode_key(&up, &mut out));
    assert_eq!(out, b"\x1bOA");
    let mut legacy = Vec::new();
    let modes = LegacyKeyModes {
        cursor_key_application: true,
        ..LegacyKeyModes::default()
    };
    assert!(encode_key_legacy(&up, modes, &mut legacy));
    assert_eq!(out, legacy);
}

/// `KIMBO_NEXT_ENGINE=alacritty` picks this engine when the feature is
/// built; anything else, or nothing, picks kimbo-vt.
#[test]
fn engine_selection_reads_the_env_value() {
    assert_eq!(
        EngineKind::from_env_value(Some("alacritty")),
        EngineKind::Alacritty
    );
    assert_eq!(EngineKind::from_env_value(None), EngineKind::KimboVt);
    assert_eq!(
        EngineKind::from_env_value(Some("kimbo-vt")),
        EngineKind::KimboVt
    );
    assert_eq!(
        EngineKind::from_env_value(Some("bogus")),
        EngineKind::KimboVt
    );
    let e = EngineKind::Alacritty.create(20, 4, SCROLLBACK);
    assert!(!e.capabilities().row_ids, "an alacritty engine");
    let e = EngineKind::KimboVt.create(20, 4, SCROLLBACK);
    assert!(e.capabilities().row_ids, "a kimbo-vt engine");
}

#[test]
fn renderer_ends_a_synchronized_hold() {
    conformance::renderer_ends_a_synchronized_hold(MAKE);
}

#[test]
fn alternate_screen_has_no_history() {
    conformance::alternate_screen_has_no_history(MAKE);
}

#[test]
fn clear_buffer_keeps_cursor_row_on_top() {
    conformance::clear_buffer_keeps_cursor_row_on_top(MAKE);
}

#[test]
fn clear_buffer_at_top_is_a_noop() {
    conformance::clear_buffer_at_top_is_a_noop(MAKE);
}

#[test]
fn clear_buffer_on_alternate_screen() {
    conformance::clear_buffer_on_alternate_screen(MAKE);
}

#[test]
fn cursor_default_applies_until_decscusr() {
    conformance::cursor_default_applies_until_decscusr(MAKE);
}

#[test]
fn scrollback_limit_shrinks_history() {
    conformance::scrollback_limit_shrinks_history(MAKE);
}
