//! The kimbo-vt engine against the shared engine conformance suite
//! (`kimbo_next::engine::conformance`), plus the checks only kimbo-vt
//! can pass (compression). The alacritty adapter runs the same suite in
//! `tests/engine_alacritty.rs`.

use kimbo_next::engine::conformance::{self, MakeEngine};
use kimbo_next::engine::{KimboVtEngine, TerminalEngine};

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
