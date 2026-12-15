//! The kimbo-vt engine against the shared engine conformance suite
//! (`kimbo_next::engine::conformance`), plus the checks only kimbo-vt
//! can pass (compression). The alacritty adapter runs the same suite in
//! `tests/engine_alacritty.rs`.

use kimbo_next::engine::conformance::{self, MakeEngine};
use kimbo_next::engine::{
    encode_key_legacy, KeyCode, KeyInput, KeyMods, KimboVtEngine, LegacyKeyModes, OptionAsAlt,
    TerminalEngine,
};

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

/// The alacritty adapter's key path (`encode_key_legacy`) sends exactly
/// what kimbo-vt sends in the legacy encoding, in normal and application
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
