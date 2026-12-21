//! The kimbo-vt engine against the shared engine conformance suite
//! (`kimbo::engine::conformance`), plus the checks only kimbo-vt
//! can pass (compression).

use kimbo::engine::conformance::{self, MakeEngine};
use kimbo::engine::{
    encode_key_legacy, EngineEvent, Grid, InlineImage, KeyCode, KeyInput, KeyMods, KimboVtEngine,
    LegacyKeyModes, OptionAsAlt, TerminalEngine,
};

use std::time::{Duration, Instant};

const SCROLLBACK: usize = 10_000;

fn make(cols: u16, rows: u16) -> Box<dyn TerminalEngine> {
    Box::new(KimboVtEngine::new(cols, rows, SCROLLBACK))
}

const MAKE: &MakeEngine = &make;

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

/// kimbo-vt only: `hibernate` compresses cold history (the caps say
/// `compression`), and the history reads back the same afterwards.
#[test]
fn hibernate_saves_memory_and_keeps_rows() {
    let caps = make(80, 24).capabilities();
    assert!(caps.compression, "kimbo-vt must report compression");
    conformance::hibernate_saves_memory_and_keeps_rows(MAKE);
}

#[test]
fn kimbo_vt_reports_every_capability() {
    let caps = make(80, 24).capabilities();
    assert!(caps.row_ids && caps.prompt_marks && caps.cwd_osc7 && caps.compression);
}

/// Every key a view sends, with the modifier combinations that matter.
fn key_table() -> Vec<KeyInput> {
    let mut codes: Vec<(KeyCode, String)> = Vec::new();
    for c in ('a'..='z').chain('0'..='9').chain(r" -=[]\;',./`".chars()) {
        codes.push((KeyCode::Char(c), c.to_string()));
    }
    for n in 1..=12 {
        codes.push((KeyCode::F(n), String::new()));
    }
    for k in [
        KeyCode::ArrowUp,
        KeyCode::ArrowDown,
        KeyCode::ArrowLeft,
        KeyCode::ArrowRight,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::Insert,
        KeyCode::Delete,
    ] {
        codes.push((k, String::new()));
    }
    codes.push((KeyCode::Enter, "\r".into()));
    codes.push((KeyCode::Tab, "\t".into()));
    codes.push((KeyCode::Backspace, "\x7f".into()));
    codes.push((KeyCode::Escape, "\x1b".into()));

    let mods = [
        KeyMods::default(),
        KeyMods {
            shift: true,
            ..KeyMods::default()
        },
        KeyMods {
            ctrl: true,
            ..KeyMods::default()
        },
        KeyMods {
            alt: true,
            ..KeyMods::default()
        },
        KeyMods {
            alt: true,
            right_alt: true,
            ..KeyMods::default()
        },
        KeyMods {
            ctrl: true,
            shift: true,
            ..KeyMods::default()
        },
        KeyMods {
            ctrl: true,
            alt: true,
            ..KeyMods::default()
        },
        KeyMods {
            cmd: true,
            ..KeyMods::default()
        },
    ];
    let mut keys = Vec::new();
    for (code, text) in &codes {
        for m in mods {
            for opt in [OptionAsAlt::None, OptionAsAlt::Left, OptionAsAlt::Both] {
                let text = match code {
                    KeyCode::Char(c) if m.shift && c.is_ascii_lowercase() => {
                        c.to_ascii_uppercase().to_string()
                    }
                    // What macOS types for Option without Meta.
                    KeyCode::Char(_) if m.alt => "\u{222b}".to_string(),
                    _ => text.clone(),
                };
                keys.push(KeyInput::new(*code, &text, m).with_option_as_alt(opt));
            }
        }
    }
    keys
}

fn assert_same_encoding(engine: &KimboVtEngine, modes: LegacyKeyModes) {
    let mut checked = 0;
    for key in key_table() {
        let (mut legacy, mut vt) = (Vec::new(), Vec::new());
        let wrote_legacy = encode_key_legacy(&key, modes, &mut legacy);
        let wrote_vt = engine.encode_key(&key, &mut vt);
        assert_eq!(
            (wrote_legacy, legacy.escape_ascii().to_string()),
            (wrote_vt, vt.escape_ascii().to_string()),
            "{key:?} with {modes:?}"
        );
        checked += 1;
    }
    assert!(checked > 1000, "table too small: {checked}");
}

/// The legacy key path (`encode_key_legacy`) sends exactly what kimbo-vt
/// sends in the legacy encoding, in normal and application
/// cursor key mode.
#[test]
fn legacy_key_encoding_matches_kimbo_vt() {
    let mut engine = KimboVtEngine::new(80, 24, SCROLLBACK);
    assert_same_encoding(&engine, LegacyKeyModes::default());
    engine.feed(b"\x1b[?1h");
    let app = LegacyKeyModes {
        cursor_key_application: true,
        ..LegacyKeyModes::default()
    };
    assert_same_encoding(&engine, app);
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

/// The inline images an engine raised since the last drain.
fn images(engine: &mut KimboVtEngine) -> Vec<InlineImage> {
    let mut events = Vec::new();
    engine.drain_events(&mut events);
    events
        .into_iter()
        .filter_map(|e| match e {
            EngineEvent::InlineImage(img, _) => Some(img),
            _ => None,
        })
        .collect()
}

/// fastfetch's layout: an image 12 cells high, then cursor up 12 and right
/// past it, then the info text. The text must start on the image's first
/// row, right of it, even when the image scrolled the screen.
#[test]
fn fastfetch_layout_lands_right() {
    let mut e = KimboVtEngine::new(80, 24, SCROLLBACK);
    for i in 0..20 {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
    let mut stream = b"\x1b]1337;File=inline=1;width=20;height=12;preserveAspectRatio=1:".to_vec();
    stream.extend_from_slice(b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==");
    stream.extend_from_slice(b"\x07\x1b[12A\x1b[22Cuser@host\r\n\x1b[22COS: macOS");
    // Split mid-sequence, as PTY reads are.
    let (a, b) = stream.split_at(30);
    e.feed(a);
    e.feed(b);
    let got = images(&mut e);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].col, 0);
    let top = e
        .row_y(got[0].anchor)
        .expect("the image's row is still there");
    let top_text = conformance::row_text(&e, top).unwrap();
    assert_eq!(top_text.trim_end(), format!("{:22}user@host", ""));
    let next = conformance::row_text(&e, top + 1).unwrap();
    assert_eq!(next.trim_end(), format!("{:22}OS: macOS", ""));
}

/// A pixel-sized image: output after it waits until the app says how many
/// rows the image took, then lands below it.
#[test]
fn pixel_image_waits_for_the_app() {
    let mut e = KimboVtEngine::new(40, 10, SCROLLBACK);
    e.feed(b"\x1b]1337;File=inline=1;width=100px;height=50px:AAAA\x07below");
    let got = images(&mut e);
    assert_eq!(got.len(), 1);
    assert_eq!(e.image_hold(), Some(got[0].token));
    assert_eq!(conformance::row_text(&e, 0).unwrap().trim_end(), "");
    e.feed(b" more");
    e.advance_for_image(got[0].token, 3, None);
    assert_eq!(e.image_hold(), None);
    assert_eq!(conformance::row_text(&e, 0).unwrap().trim_end(), "");
    assert_eq!(
        conformance::row_text(&e, 3).unwrap().trim_end(),
        "below more"
    );
}

/// A flood of tiny pixel-sized images nobody answers: the engine keeps at
/// most its cap of held output, the text after the flood lands in the grid,
/// and the whole run stays linear in the input.
#[test]
fn unanswered_image_flood_stays_bounded() {
    let mut e = KimboVtEngine::new(40, 10, SCROLLBACK);
    let one: &[u8] = b"\x1b]1337;File=inline=1:\x07";
    let total = 12 * 1024 * 1024;
    let chunk: Vec<u8> = one.repeat(64 * 1024 / one.len());
    let start = Instant::now();
    let mut fed = 0;
    let mut peak = 0;
    while fed < total {
        e.feed(&chunk);
        fed += chunk.len();
        peak = peak.max(e.memory_bytes());
        let mut events = Vec::new();
        e.drain_events(&mut events);
    }
    e.feed(b"the end");
    let base = KimboVtEngine::new(40, 10, SCROLLBACK).memory_bytes();
    assert!(
        peak < base + kimbo::engine::MAX_IMAGE_HOLD + 512 * 1024,
        "held output grew past the cap: {peak} bytes"
    );
    // Linear work takes well under a second. The bound is loose so a
    // loaded machine does not flake it; the memory bound above is the
    // main check.
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "took {:?}",
        start.elapsed()
    );
    // The last images of the flood still hold the text; the reader's
    // timer releases them with no app involved.
    let timeout = kimbo::engine::IMAGE_HOLD_TIMEOUT;
    while e.expire_image_hold(Instant::now() + timeout).is_some() {}
    assert_eq!(e.image_hold(), None);
    assert_eq!(conformance::row_text(&e, 0).unwrap().trim_end(), "the end");
}

/// A hold nobody answers ends by itself after IMAGE_HOLD_TIMEOUT.
#[test]
fn image_hold_expires_without_an_answer() {
    let mut e = KimboVtEngine::new(40, 10, SCROLLBACK);
    e.feed(b"\x1b]1337;File=inline=1;width=10px;height=10px:AAAA\x07\x1b[6n");
    assert!(
        e.take_pty_output().is_empty(),
        "the query waits behind the image"
    );
    let deadline = e.expire_image_hold(Instant::now()).expect("a hold is on");
    assert!(e.take_pty_output().is_empty());
    assert_eq!(e.expire_image_hold(deadline), None);
    assert_eq!(e.take_pty_output(), b"\x1b[1;1R");
}

/// Two images on one row: a late answer for the first must not release the
/// second's hold.
#[test]
fn two_images_on_one_row_keep_their_own_holds() {
    let mut e = KimboVtEngine::new(40, 10, SCROLLBACK);
    let img: &[u8] = b"\x1b]1337;File=inline=1;width=10px;height=10px:AAAA\x07";
    let mut stream = img.repeat(2);
    stream.extend_from_slice(b"after");
    e.feed(&stream);
    let first = images(&mut e);
    assert_eq!(first.len(), 1);
    // Drawn 0 rows high, so the second image starts on the same row.
    e.advance_for_image(first[0].token, 0, None);
    let second = images(&mut e);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].anchor, first[0].anchor, "same row");
    assert_ne!(second[0].token, first[0].token);
    assert!(e.image_hold().is_some(), "the second image holds");
    // A stale answer for the first image.
    e.advance_for_image(first[0].token, 0, None);
    assert!(e.image_hold().is_some(), "still waiting for the second");
    assert_eq!(conformance::row_text(&e, 0).unwrap().trim_end(), "");
    e.advance_for_image(second[0].token, 0, None);
    assert_eq!(e.image_hold(), None);
    assert_eq!(conformance::row_text(&e, 0).unwrap().trim_end(), "after");
}

/// An image the app cannot draw: its fallback line goes where the image
/// was, above the output that waited behind it.
#[test]
fn fallback_line_goes_where_the_image_was() {
    let mut e = KimboVtEngine::new(40, 10, SCROLLBACK);
    e.feed(b"\x1b]1337;File=inline=1;width=100px;height=50px:AAAA\x07after");
    let got = images(&mut e);
    assert_eq!(e.image_hold(), Some(got[0].token));
    e.advance_for_image(got[0].token, 0, Some("[inline image: x]"));
    assert_eq!(e.image_hold(), None);
    assert_eq!(
        conformance::row_text(&e, 0).unwrap().trim_end(),
        "[inline image: x]"
    );
    assert_eq!(conformance::row_text(&e, 1).unwrap().trim_end(), "after");
}

const SVG_B64: &str = "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSI0IiBoZWlnaHQ9IjQiPjxyZWN0IHdpZHRoPSI0IiBoZWlnaHQ9IjQiIGZpbGw9InJlZCIvPjwvc3ZnPgo=";
const PNG_1PX_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

/// The fits the inline image events of the last drain carried.
fn fits(engine: &mut KimboVtEngine) -> Vec<Option<kimbo::images::ImageFit>> {
    let mut events = Vec::new();
    engine.drain_events(&mut events);
    events
        .into_iter()
        .filter_map(|e| match e {
            EngineEvent::InlineImage(_, fit) => Some(fit),
            _ => None,
        })
        .collect()
}

/// Once it knows the cell size, the engine prints an image it cannot draw
/// as its fallback line in place, with nobody to answer the hold: the
/// output after it follows on the next row at once.
#[test]
fn an_engine_that_knows_the_cell_size_places_a_refused_image_itself() {
    let mut e = KimboVtEngine::new(80, 24, SCROLLBACK);
    e.set_image_cell((8.0, 16.0));
    e.feed(format!("\x1b]1337;File=name=eC5zdmc=;inline=1:{SVG_B64}\x07after\r\n").as_bytes());
    assert_eq!(e.image_hold(), None, "nothing waits for the view");
    assert_eq!(fits(&mut e), [Some(kimbo::images::ImageFit::Refused)]);
    let row0 = conformance::row_text(&e, 0).unwrap();
    assert!(
        row0.starts_with("[inline image: x.svg") && row0.contains("unsupported format"),
        "{row0:?}"
    );
    assert_eq!(conformance::row_text(&e, 1).unwrap().trim_end(), "after");
}

/// A drawable image gets its rows from the engine at once: 48 px high in
/// cells 16 px high is 3 rows, and the output after it starts below them.
#[test]
fn an_engine_that_knows_the_cell_size_reserves_an_images_rows_itself() {
    let mut e = KimboVtEngine::new(80, 24, SCROLLBACK);
    e.set_image_cell((8.0, 16.0));
    e.feed(format!("\x1b]1337;File=inline=1;height=48px:{PNG_1PX_B64}\x07after").as_bytes());
    assert_eq!(e.image_hold(), None, "nothing waits for the view");
    let got = fits(&mut e);
    let Some(Some(kimbo::images::ImageFit::Placed(placed))) = got.first().copied() else {
        panic!("not placed: {got:?}");
    };
    assert_eq!(placed.cells.1, 3);
    assert_eq!(conformance::row_text(&e, 3).unwrap().trim_end(), "after");
}

/// Without the cell size the engine still waits for the view to answer.
#[test]
fn an_engine_without_the_cell_size_waits_for_the_view() {
    let mut e = KimboVtEngine::new(80, 24, SCROLLBACK);
    e.feed(format!("\x1b]1337;File=inline=1;height=48px:{PNG_1PX_B64}\x07after").as_bytes());
    assert!(e.image_hold().is_some());
    assert_eq!(fits(&mut e), [None]);
}
