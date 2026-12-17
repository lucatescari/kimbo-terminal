// Ported from Ghostty (MIT), src/terminal/stream.zig, stream_terminal.zig,
// Terminal.zig, modes.zig, device_attributes.zig, device_status.zig and
// size_report.zig at vt-1.0.2.

//! Replies, queries and synchronized output, driven through the byte stream.
//!
//! Ghostty's stream tests check which action a sequence dispatches to; here
//! the observable is the reply in [`Terminal::take_pty_output`] (or its
//! absence), the events, and the grid. The expected reply bytes are the
//! literals in Ghostty's own tests (`device_attributes.zig`, `modes.zig`,
//! `size_report.zig`, `device_status.zig`); the differential suite
//! (`tools/vt-reference/tests/differential_reports.rs`) checks the same
//! bytes against the running engine.
//!
//! The tests of `getReport` and `Report.encode` need crate-private types and
//! live in `src/terminal/reports.rs`, as do the CSI t parsing tests.

mod common;

use common::*;
use kimbo_vt::{ColorScheme, Config, DeviceAttributes, Event, StatusDisplay, Terminal};

/// Feed `bytes` and return what the terminal wrote back.
fn reply(t: &mut Terminal, bytes: &str) -> String {
    t.feed(bytes.as_bytes());
    String::from_utf8(t.take_pty_output()).expect("replies are ASCII")
}

fn reply_of(bytes: &str) -> String {
    reply(&mut term(80, 24), bytes)
}

fn events(t: &mut Terminal) -> Vec<Event> {
    t.drain_events().collect()
}

fn holds(t: &mut Terminal) -> Vec<bool> {
    events(t)
        .into_iter()
        .filter_map(|e| match e {
            Event::RenderHold(h) => Some(h),
            _ => None,
        })
        .collect()
}

// Ghostty: stream.zig "stream: DECRQM dispatch". The cases and their split
// at every byte are the same; a dispatched request answers once, anything
// else is silent.
#[test]
fn decrqm_dispatch() {
    let cases: &[(&str, Option<&str>)] = &[
        ("\x1b[4$p", Some("\x1b[4;2$y")),
        ("\x1b[?4$p", Some("\x1b[?4;2$y")),
        ("\x1b[9999$p", Some("\x1b[9999;0$y")),
        ("\x1b[?9999$p", Some("\x1b[?9999;0$y")),
        ("\x1b[4p", None),
        ("\x1b[?4p", None),
        ("\x1b[4!p", None),
        ("\x1b[4 p", None),
        ("\x1b[>4$p", None),
        ("\x1b[?4!p", None),
        ("\x1b[$p", None),
        ("\x1b[?$p", None),
        ("\x1b[4;20$p", None),
        ("\x1b[?4;7$p", None),
        ("\x1b[4:20$p", None),
    ];
    for (input, want) in cases {
        for split in 0..=input.len() {
            let mut t = term(80, 24);
            t.feed(&input.as_bytes()[..split]);
            if split < input.len() {
                assert!(t.take_pty_output().is_empty(), "{input:?} split {split}");
            }
            t.feed(&input.as_bytes()[split..]);
            let got = String::from_utf8(t.take_pty_output()).unwrap();
            assert_eq!(got, want.unwrap_or(""), "{input:?} split {split}");
        }
    }
}

// Ghostty: modes.zig getReport and Report.encode (known DEC and ANSI modes,
// DECECM, the unsupported ANSI modes, unknown and large modes) end to end,
// through the sequence. The tests of the functions themselves are in
// `src/terminal/reports.rs`.
#[test]
fn decrqm_states() {
    let mut t = term(80, 24);
    // Known DEC mode, reset then set.
    assert_eq!(reply(&mut t, "\x1b[?1$p"), "\x1b[?1;2$y");
    assert_eq!(reply(&mut t, "\x1b[?1h\x1b[?1$p"), "\x1b[?1;1$y");
    // Default-on mode.
    assert_eq!(reply(&mut t, "\x1b[?7$p"), "\x1b[?7;1$y");
    // Known ANSI mode.
    assert_eq!(reply(&mut t, "\x1b[4h\x1b[4$p"), "\x1b[4;1$y");
    assert_eq!(reply(&mut t, "\x1b[4l\x1b[4$p"), "\x1b[4;2$y");
    // DECECM is permanently reset.
    assert_eq!(reply(&mut t, "\x1b[?117$p"), "\x1b[?117;4$y");
    // The unimplemented ANSI modes report permanently reset.
    for v in [1u16, 5, 7, 10, 11, 13, 14, 15, 16, 17, 18, 19] {
        assert_eq!(
            reply(&mut t, &format!("\x1b[{v}$p")),
            format!("\x1b[{v};4$y"),
            "ANSI mode {v}"
        );
    }
    // An unlisted ANSI mode and unknown DEC modes are not recognised.
    assert_eq!(reply(&mut t, "\x1b[9$p"), "\x1b[9;0$y");
    assert_eq!(reply(&mut t, "\x1b[?9999$p"), "\x1b[?9999;0$y");
    // Large numbers must not alias the packed tags of insert mode or
    // DECECM.
    assert_eq!(reply(&mut t, "\x1b[32772$p"), "\x1b[32772;0$y");
    assert_eq!(reply(&mut t, "\x1b[?32885$p"), "\x1b[?32885;0$y");
    // The largest parameter.
    assert_eq!(reply(&mut t, "\x1b[?65535$p"), "\x1b[?65535;0$y");
}

// Ghostty: stream_terminal.zig requestMode: kitty paste events (5522) are
// "not recognized" without a clipboard read effect. kimbo-vt has no OSC 5522
// support, so the mode stays unrecognised even when a program sets it.
#[test]
fn kitty_paste_events_is_not_recognised() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[?5522$p"), "\x1b[?5522;0$y");
    assert_eq!(reply(&mut t, "\x1b[?5522h\x1b[?5522$p"), "\x1b[?5522;0$y");
}

#[test]
fn decrqm_reports_every_mode_state_after_saving_and_restoring() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[?2004h\x1b[?2004$p"), "\x1b[?2004;1$y");
    assert_eq!(
        reply(&mut t, "\x1b[?2004s\x1b[?2004l\x1b[?2004$p"),
        "\x1b[?2004;2$y"
    );
    assert_eq!(reply(&mut t, "\x1b[?2004r\x1b[?2004$p"), "\x1b[?2004;1$y");
}

// device_attributes.zig: "primary default", "secondary default", "tertiary
// default".
#[test]
fn device_attributes_defaults() {
    assert_eq!(reply_of("\x1b[c"), "\x1b[?62;22c");
    assert_eq!(reply_of("\x1b[0c"), "\x1b[?62;22c");
    assert_eq!(reply_of("\x1b[>c"), "\x1b[>1;0;0c");
    assert_eq!(reply_of("\x1b[>0c"), "\x1b[>1;0;0c");
    assert_eq!(reply_of("\x1b[=c"), "\x1bP!|00000000\x1b\\");
    // DECID is DA1.
    assert_eq!(reply_of("\x1bZ"), "\x1b[?62;22c");
}

#[test]
fn device_attributes_with_other_intermediates_are_ignored() {
    assert_eq!(reply_of("\x1b[?c"), "");
    assert_eq!(reply_of("\x1b[<c"), "");
    assert_eq!(reply_of("\x1b[>=c"), "");
    assert_eq!(reply_of("\x1b[ c"), "");
    assert_eq!(reply_of("\x1bZ\x1b[?c"), "\x1b[?62;22c");
}

// device_attributes.zig: "primary with clipboard", "primary with multiple
// features", "primary no features", "tertiary custom unit id".
#[test]
fn device_attributes_from_the_config() {
    let mut t = Terminal::new(
        80,
        24,
        Config {
            device_attributes: DeviceAttributes {
                conformance_level: 64,
                features: vec![1, 6, 22, 52],
                device_type: 41,
                firmware_version: 7,
                rom_cartridge: 3,
                unit_id: 0xAABBCCDD,
            },
            ..Config::default()
        },
    );
    assert_eq!(reply(&mut t, "\x1b[c"), "\x1b[?64;1;6;22;52c");
    assert_eq!(reply(&mut t, "\x1b[>c"), "\x1b[>41;7;3c");
    assert_eq!(reply(&mut t, "\x1b[=c"), "\x1bP!|AABBCCDD\x1b\\");

    let mut bare = Terminal::new(
        80,
        24,
        Config {
            device_attributes: DeviceAttributes {
                conformance_level: 1,
                features: vec![],
                ..DeviceAttributes::default()
            },
            ..Config::default()
        },
    );
    assert_eq!(reply(&mut bare, "\x1b[c"), "\x1b[?1c");
}

// device_status.zig and stream_terminal.zig deviceStatus.
#[test]
fn device_status_reports() {
    assert_eq!(reply_of("\x1b[5n"), "\x1b[0n");
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[6n"), "\x1b[1;1R");
    assert_eq!(reply(&mut t, "\x1b[5;10H\x1b[6n"), "\x1b[5;10R");
    // DECXCPR adds the page, which is always 1.
    assert_eq!(reply(&mut t, "\x1b[?6n"), "\x1b[?5;10;1R");
}

#[test]
fn cursor_position_report_is_relative_to_the_region_in_origin_mode() {
    let mut t = term(40, 24);
    t.feed(b"\x1b[5;10r\x1b[?6h\x1b[2;3H");
    // Row 2, column 3 of the region.
    assert_eq!(reply(&mut t, "\x1b[6n"), "\x1b[2;3R");
    assert_eq!(reply(&mut t, "\x1b[?6n"), "\x1b[?2;3;1R");
    // With left and right margins the column is relative to the left one.
    t.feed(b"\x1b[?69h\x1b[10;20s\x1b[?6h\x1b[1;4H");
    assert_eq!(reply(&mut t, "\x1b[6n"), "\x1b[1;4R");
    // Without origin mode it is absolute.
    t.feed(b"\x1b[?6l\x1b[3;7H");
    assert_eq!(reply(&mut t, "\x1b[6n"), "\x1b[3;7R");
}

#[test]
fn invalid_device_status_requests_are_silent() {
    for bad in [
        "\x1b[n",
        "\x1b[5;6n",
        "\x1b[7n",
        "\x1b[?5n",
        "\x1b[?7n",
        "\x1b[6;1n",
        "\x1b[>6n",
        "\x1b[ 6n",
        "\x1b[?>6n",
        "\x1b[996n",
    ] {
        assert_eq!(reply_of(bad), "", "{bad:?}");
    }
}

// Ghostty: stream_terminal.zig reportXtversion; the default name is a
// recorded difference (differences.toml, "xtversion").
#[test]
fn xtversion_default_names_kimbo_vt() {
    assert_eq!(
        reply_of("\x1b[>q"),
        format!("\x1bP>|kimbo-vt {}\x1b\\", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(reply_of("\x1b[>0q"), reply_of("\x1b[>q"));
}

#[test]
fn xtversion_from_the_config() {
    let config = |v: &str| Config {
        xtversion: Some(v.to_string()),
        ..Config::default()
    };
    let mut t = Terminal::new(80, 24, config("myterm 1.0"));
    assert_eq!(reply(&mut t, "\x1b[>q"), "\x1bP>|myterm 1.0\x1b\\");
    // An empty name falls back to the default, as in Ghostty (which falls
    // back to its own).
    let mut t = Terminal::new(80, 24, config(""));
    assert_eq!(reply(&mut t, "\x1b[>q"), reply_of("\x1b[>q"));
    // Ghostty's reply buffer holds 281 bytes of name; a longer one is not
    // sent.
    let mut t = Terminal::new(80, 24, config(&"a".repeat(281)));
    assert_eq!(reply(&mut t, "\x1b[>q").len(), 281 + 6);
    let mut t = Terminal::new(80, 24, config(&"a".repeat(282)));
    assert_eq!(reply(&mut t, "\x1b[>q"), "");
}

// Ghostty: stream.zig "stream: send report with CSI t" and size_report.zig
// "encode csi 14 t" and friends (9x18 cells, 80x24).
#[test]
fn size_reports() {
    let mut t = term(80, 24);
    t.set_cell_pixel_size(9, 18);
    assert_eq!(reply(&mut t, "\x1b[14t"), "\x1b[4;432;720t");
    assert_eq!(reply(&mut t, "\x1b[16t"), "\x1b[6;18;9t");
    assert_eq!(reply(&mut t, "\x1b[18t"), "\x1b[8;24;80t");
    assert_eq!(reply(&mut t, "\x1b[19t"), "\x1b[9;24;80t");
    // The grid is the current one.
    t.resize(100, 40);
    assert_eq!(reply(&mut t, "\x1b[14t"), "\x1b[4;720;900t");
    assert_eq!(reply(&mut t, "\x1b[18t"), "\x1b[8;40;100t");
}

#[test]
fn size_reports_before_the_cell_size_is_known_say_zero_pixels() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[14t"), "\x1b[4;0;0t");
    assert_eq!(reply(&mut t, "\x1b[16t"), "\x1b[6;0;0t");
    assert_eq!(reply(&mut t, "\x1b[18t"), "\x1b[8;24;80t");
}

#[test]
fn size_reports_with_extra_parameters_are_ignored() {
    let mut t = term(80, 24);
    t.set_cell_pixel_size(9, 18);
    for bad in [
        "\x1b[14;1t",
        "\x1b[16;2t",
        "\x1b[18;1;1t",
        "\x1b[19;3t",
        "\x1b[21;1t",
        "\x1b[t",
        "\x1b[15t",
        "\x1b[14 t",
        "\x1b[?14t",
    ] {
        assert_eq!(reply(&mut t, bad), "", "{bad:?}");
    }
}

#[test]
fn size_report_maximum_values_do_not_overflow() {
    // size_report.zig "encode max values for all fields": the product of
    // 65535 columns and a u32 cell width needs 64 bits.
    let mut t = term(1, 1);
    t.resize_with_cell_size(u16::MAX, 1, u32::MAX, u32::MAX);
    assert_eq!(
        reply(&mut t, "\x1b[14t"),
        format!(
            "\x1b[4;{};{}t",
            u64::from(u32::MAX),
            u64::from(u16::MAX) * u64::from(u32::MAX)
        )
    );
}

// Ghostty: stream_terminal.zig reportSize .csi_21_t (the title report is off
// unless the embedder turns it on).
#[test]
fn title_report_is_off_by_default() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b]2;secret\x07\x1b[21t"), "");
}

#[test]
fn title_report_when_enabled() {
    let mut t = Terminal::new(
        80,
        24,
        Config {
            title_report: true,
            ..Config::default()
        },
    );
    assert_eq!(reply(&mut t, "\x1b[21t"), "\x1b]l\x1b\\");
    assert_eq!(
        reply(&mut t, "\x1b]2;hello\x07\x1b[21t"),
        "\x1b]lhello\x1b\\"
    );
    assert_eq!(reply(&mut t, "\x1b[21;1t"), "");
}

// Ghostty: stream.zig "stream: CSI t push title" and friends. The handler
// ignores them (no terminal effect), so they must leave no trace.
#[test]
fn push_and_pop_title_change_nothing() {
    let mut t = term(20, 4);
    t.feed(b"\x1b]2;kept\x07abc");
    let before = t.dump();
    for seq in [
        "\x1b[22;0t",
        "\x1b[22;2t",
        "\x1b[22;1t",
        "\x1b[22;0;5t",
        "\x1b[23;0t",
        "\x1b[23;2t",
        "\x1b[23;1t",
        "\x1b[23;0;5t",
        "\x1b[22t",
        "\x1b[23;0;5;6t",
    ] {
        assert_eq!(reply(&mut t, seq), "", "{seq:?}");
    }
    assert_eq!(t.dump(), before);
    assert_eq!(t.title(), "kept");
}

// The `CSI 8 t` window resize is the embedder's decision and Ghostty
// ignores it without an effect; so does kimbo-vt.
#[test]
fn csi_8_t_resize_window_is_ignored() {
    let mut t = term(20, 4);
    assert_eq!(reply(&mut t, "\x1b[8;30;100t"), "");
    assert_eq!((t.dump().cols, t.dump().rows), (20, 4));
}

// device_status.zig: encodeColorSchemeReport. Without a scheme set, the
// query is ignored (Ghostty: the `color_scheme` effect returned null).
#[test]
fn color_scheme_report() {
    let mut t = term(80, 24);
    assert_eq!(t.color_scheme(), None);
    assert_eq!(reply(&mut t, "\x1b[?996n"), "");
    t.set_color_scheme(ColorScheme::Dark);
    assert_eq!(reply(&mut t, "\x1b[?996n"), "\x1b[?997;1n");
    t.set_color_scheme(ColorScheme::Light);
    assert_eq!(reply(&mut t, "\x1b[?996n"), "\x1b[?997;2n");
    assert_eq!(t.color_scheme(), Some(ColorScheme::Light));
}

// Ghostty: termio/Termio.zig colorSchemeReportLocked: an unsolicited report
// only while mode 2031 is set.
#[test]
fn color_scheme_change_is_reported_only_under_mode_2031() {
    let mut t = term(80, 24);
    t.set_color_scheme(ColorScheme::Dark);
    assert_eq!(t.take_pty_output(), b"");
    t.feed(b"\x1b[?2031h");
    // Setting the mode does not report by itself.
    assert_eq!(t.take_pty_output(), b"");
    t.set_color_scheme(ColorScheme::Light);
    assert_eq!(t.take_pty_output(), b"\x1b[?997;2n");
    // The same scheme again is not a change.
    t.set_color_scheme(ColorScheme::Light);
    assert_eq!(t.take_pty_output(), b"");
    t.set_color_scheme(ColorScheme::Dark);
    assert_eq!(t.take_pty_output(), b"\x1b[?997;1n");
    t.feed(b"\x1b[?2031l");
    t.set_color_scheme(ColorScheme::Light);
    assert_eq!(t.take_pty_output(), b"");
    assert_eq!(reply(&mut t, "\x1b[?2031$p"), "\x1b[?2031;2$y");
}

#[test]
fn the_first_scheme_is_reported_under_mode_2031() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[?2031h");
    t.set_color_scheme(ColorScheme::Dark);
    assert_eq!(t.take_pty_output(), b"\x1b[?997;1n");
}

// device_status.zig: encodeVisibilityReport; Surface.occlusionCallback.
#[test]
fn visibility_reports() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[?998n"), "\x1b[?999;1n");
    t.set_visible(false);
    // No mode 2033: no unsolicited report.
    assert_eq!(t.take_pty_output(), b"");
    assert_eq!(reply(&mut t, "\x1b[?998n"), "\x1b[?999;2n");
    // Enabling mode 2033 reports the current state.
    assert_eq!(reply(&mut t, "\x1b[?2033h"), "\x1b[?999;2n");
    t.set_visible(true);
    assert_eq!(t.take_pty_output(), b"\x1b[?999;1n");
    // No change, no report.
    t.set_visible(true);
    assert_eq!(t.take_pty_output(), b"");
    assert_eq!(reply(&mut t, "\x1b[?2033l"), "");
    t.set_visible(false);
    assert_eq!(t.take_pty_output(), b"");
}

// Ghostty: Terminal.zig "Terminal: resize updates pixels without changing
// cell dimensions", "resize pixel dimensions saturate", and stream_terminal's
// in-band size report on enable and on resize.
#[test]
fn in_band_size_reports() {
    let mut t = term(100, 40);
    t.set_cell_pixel_size(9, 18);
    assert_eq!(reply(&mut t, "\x1b[?2048h"), "\x1b[48;40;100;720;900t");
    // A resize reports the new size while the mode is on.
    t.resize(80, 24);
    assert_eq!(t.take_pty_output(), b"\x1b[48;24;80;432;720t");
    // The same size again still reports (the pixels may have changed).
    t.resize_with_cell_size(80, 24, 10, 20);
    assert_eq!(t.take_pty_output(), b"\x1b[48;24;80;480;800t");
    t.feed(b"\x1b[?2048l");
    t.resize(10, 10);
    assert_eq!(t.take_pty_output(), b"");
    // Disabling the mode does not report.
    assert_eq!(reply(&mut t, "\x1b[?2048l"), "");
}

// Ghostty: Terminal.zig "Terminal: resize rejects zero dimensions before
// mutation".
#[test]
fn zero_dimension_resize_changes_nothing() {
    let mut t = term(10, 5);
    t.set_cell_pixel_size(10, 20);
    t.feed(b"\x1b[?2026h\x1b[?2048habc");
    let _ = (t.take_pty_output(), events(&mut t));
    let before = t.dump();
    t.resize(0, 5);
    t.resize(10, 0);
    t.resize_with_cell_size(0, 5, 9, 18);
    t.resize_with_cell_size(10, 0, 9, 18);
    assert_eq!(t.dump(), before);
    assert_eq!(t.pixel_size(), (100, 100));
    assert!(t.synchronized(), "a rejected resize leaves the hold alone");
    assert_eq!(t.take_pty_output(), b"");
    assert!(events(&mut t).is_empty());
}

// Ghostty: Terminal.zig "Terminal: resize updates pixels without changing
// cell dimensions".
#[test]
fn resize_updates_pixels_without_changing_cell_dimensions() {
    let mut t = term(10, 5);
    t.resize_with_cell_size(10, 5, 9, 18);
    assert_eq!(t.pixel_size(), (90, 90));
    assert_eq!((t.dump().cols, t.dump().rows), (10, 5));
}

// Ghostty: Terminal.zig "Terminal: resize pixel dimensions saturate".
#[test]
fn resize_pixel_dimensions_saturate() {
    let mut t = term(2, 3);
    t.resize_with_cell_size(2, 3, u32::MAX, u32::MAX);
    assert_eq!(t.pixel_size(), (u32::MAX, u32::MAX));
}

#[test]
fn set_cell_pixel_size_sets_the_pixel_size_of_the_grid() {
    let mut t = term(80, 24);
    assert_eq!(t.pixel_size(), (0, 0));
    t.set_cell_pixel_size(9, 18);
    assert_eq!(t.pixel_size(), (720, 432));
    t.resize(10, 10);
    assert_eq!(t.pixel_size(), (90, 180));
    // Two terminals share nothing.
    let other = term(80, 24);
    assert_eq!(other.pixel_size(), (0, 0));
}

// Enquiry: stream_terminal.zig reportEnquiry.
#[test]
fn enquiry_answers_the_answerback() {
    assert_eq!(reply_of("\x05"), "");
    let config = |a: &[u8]| Config {
        answerback: a.to_vec(),
        ..Config::default()
    };
    let mut t = Terminal::new(80, 24, config(b"kimbo"));
    assert_eq!(reply(&mut t, "\x05"), "kimbo");
    // 255 bytes are sent, 256 are not.
    let mut t = Terminal::new(80, 24, config(&[b'x'; 255]));
    assert_eq!(reply(&mut t, "\x05").len(), 255);
    let mut t = Terminal::new(80, 24, config(&[b'x'; 256]));
    assert_eq!(reply(&mut t, "\x05"), "");
}

// Synchronized output (mode 2026): the engine exposes whether a hold is in
// progress and raises RenderHold on its start and end, as Ghostty's
// `render_hold` effect does. Ghostty's one second timeout lives in its
// termio thread, so the renderer owns it (`SYNC_OUTPUT_TIMEOUT`).
#[test]
fn synchronized_output_hold() {
    let mut t = term(20, 4);
    assert!(!t.synchronized());
    t.feed(b"\x1b[?2026h");
    assert!(t.synchronized());
    assert_eq!(holds(&mut t), [true]);
    assert_eq!(reply(&mut t, "\x1b[?2026$p"), "\x1b[?2026;1$y");
    // Setting it again during the hold does nothing.
    t.feed(b"\x1b[?2026h");
    assert!(holds(&mut t).is_empty());
    t.feed(b"\x1b[?2026l");
    assert!(!t.synchronized());
    assert_eq!(holds(&mut t), [false]);
    assert_eq!(reply(&mut t, "\x1b[?2026$p"), "\x1b[?2026;2$y");
    // Resetting when there is no hold does nothing.
    t.feed(b"\x1b[?2026l");
    assert!(holds(&mut t).is_empty());
}

#[test]
fn synchronized_output_text_still_lands_in_the_grid() {
    // The hold is the renderer's: the engine keeps processing.
    let mut t = term(20, 4);
    t.feed(b"\x1b[?2026hhello");
    assert!(t.synchronized());
    assert_eq!(plain(&t), "hello");
}

// Ghostty: stream_terminal.zig "render hold effect fires on synchronized
// output transitions only".
#[test]
fn synchronized_output_events_come_in_pairs_in_order() {
    let mut t = term(20, 4);
    t.feed(b"\x1b[?2026h\x1b[?2026h\x1b[?2026l\x1b[?2026l\x1b[?2026h");
    assert_eq!(holds(&mut t), [true, false, true]);
}

// Ghostty: "resize clears synchronized output on unchanged cell
// dimensions" and Terminal.zig "Terminal: resize resets synchronized
// output".
#[test]
fn resize_ends_the_hold_even_at_the_same_size() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[?2026h");
    holds(&mut t);
    t.resize(10, 5);
    assert!(!t.synchronized());
    assert_eq!(holds(&mut t), [false]);
    t.feed(b"\x1b[?2026h");
    holds(&mut t);
    t.resize(20, 8);
    assert!(!t.synchronized());
    assert_eq!(holds(&mut t), [false]);
    // No hold, no event.
    t.resize(10, 5);
    assert!(holds(&mut t).is_empty());
}

#[test]
fn full_reset_ends_the_hold_and_soft_reset_does_not() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[?2026h");
    holds(&mut t);
    t.feed(b"\x1b[!p");
    assert!(t.synchronized(), "DECSTR leaves synchronized output alone");
    assert!(holds(&mut t).is_empty());
    t.feed(b"\x1bc");
    assert!(!t.synchronized());
    assert_eq!(holds(&mut t), [false]);
    t.feed(b"\x1bc");
    assert!(holds(&mut t).is_empty());
}

// Ghostty: stream_terminal.zig restore_mode: restoring mode 2026 goes
// through the same transition check as setting it.
#[test]
fn restoring_the_mode_reports_the_hold() {
    let mut t = term(10, 5);
    // Saved while off; set; restore ends the hold.
    t.feed(b"\x1b[?2026s\x1b[?2026h");
    assert_eq!(holds(&mut t), [true]);
    t.feed(b"\x1b[?2026r");
    assert!(!t.synchronized());
    assert_eq!(holds(&mut t), [false]);
    // Saved while on; reset; restore begins a hold again.
    t.feed(b"\x1b[?2026h\x1b[?2026s\x1b[?2026l");
    assert_eq!(holds(&mut t), [true, false]);
    t.feed(b"\x1b[?2026r");
    assert!(t.synchronized());
    assert_eq!(holds(&mut t), [true]);
}

// The timeout reset (Ghostty: Termio.resetSynchronizedOutput) is the
// renderer's call; it raises no event (the caller knows).
#[test]
fn end_synchronized_output_resets_the_mode() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[?2026h");
    holds(&mut t);
    t.end_synchronized_output();
    assert!(!t.synchronized());
    assert!(holds(&mut t).is_empty());
    // A program that then sets it again starts a new hold.
    t.feed(b"\x1b[?2026h");
    assert_eq!(holds(&mut t), [true]);
    assert_eq!(
        kimbo_vt::terminal::SYNC_OUTPUT_TIMEOUT,
        std::time::Duration::from_millis(1000)
    );
}

#[test]
fn synchronized_output_is_per_terminal() {
    let mut a = term(10, 5);
    let b = term(10, 5);
    a.feed(b"\x1b[?2026h");
    assert!(a.synchronized());
    assert!(!b.synchronized());
}

// Ghostty: Terminal.zig "Terminal: fullReset status display" and
// "Terminal: softReset status display and checksum" (the checksum half,
// DECRQCRA, is not implemented). Printing is dropped on the status line.
#[test]
fn status_line_drops_printing() {
    let mut t = term(10, 3);
    assert_eq!(t.status_display(), StatusDisplay::Main);
    t.feed(b"\x1b[1$}");
    assert_eq!(t.status_display(), StatusDisplay::StatusLine);
    t.feed(b"abc\xe2\x82\xac");
    assert_eq!(plain(&t), "");
    assert_eq!(t.cursor().x, 0);
    t.feed(b"\x1b[0$}");
    assert_eq!(t.status_display(), StatusDisplay::Main);
    t.feed(b"abc");
    assert_eq!(plain(&t), "abc");
}

#[test]
fn status_display_other_values_are_ignored() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[1$}");
    t.feed(b"\x1b[2$}");
    assert_eq!(t.status_display(), StatusDisplay::StatusLine);
    t.feed(b"\x1b[$}");
    assert_eq!(t.status_display(), StatusDisplay::StatusLine);
    t.feed(b"\x1b[0;1$}");
    assert_eq!(t.status_display(), StatusDisplay::StatusLine);
}

// Ghostty: Terminal.zig "Terminal: fullReset status display".
#[test]
fn full_reset_status_display() {
    let mut t = term(10, 10);
    t.feed(b"\x1b[1$}");
    t.feed(b"\x1bc");
    assert_eq!(t.status_display(), StatusDisplay::Main);
    t.feed(b"x");
    assert_eq!(plain(&t), "x");
}

// Ghostty: Terminal.zig "Terminal: softReset status display and checksum"
// (the status display half; DECRQCRA and XTCHECKSUM are not implemented).
#[test]
fn soft_reset_status_display() {
    let mut t = term(10, 10);
    t.feed(b"\x1b[1$}\x1b[!p");
    assert_eq!(t.status_display(), StatusDisplay::Main);
    t.feed(b"x");
    assert_eq!(plain(&t), "x");
}

#[test]
fn status_line_keeps_controls_working() {
    // Ghostty's print returns early; C0 controls still act.
    let mut t = term(10, 3);
    t.feed(b"ab\x1b[1$}\r\n\n");
    assert_eq!((t.cursor().x, t.cursor().y), (0, 2));
    t.feed(b"zz");
    assert_eq!(t.dump().active[2].cells[0].text, "");
}

// Replies accumulate in order and nothing is lost between queries.
#[test]
fn replies_queue_in_order() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[c\x1b[5n\x1b[6n\x1b[?7$p");
    assert_eq!(
        String::from_utf8(t.take_pty_output()).unwrap(),
        "\x1b[?62;22c\x1b[0n\x1b[1;1R\x1b[?7;1$y"
    );
    assert!(t.take_pty_output().is_empty());
}

#[test]
fn queries_split_across_feeds_answer_once() {
    let mut t = term(80, 24);
    let q = b"\x1b[?996n\x1b[>q\x1b[18t";
    t.set_color_scheme(ColorScheme::Dark);
    t.take_pty_output();
    for b in q {
        t.feed(std::slice::from_ref(b));
    }
    let want = format!(
        "\x1b[?997;1n\x1bP>|kimbo-vt {}\x1b\\\x1b[8;24;80t",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(String::from_utf8(t.take_pty_output()).unwrap(), want);
}

// The documented hand-off (see `Event::RenderHold`): `feed` runs to the end
// of its input, so the grid already holds what followed the sequence that
// began the hold. A renderer must not capture the grid on the event.
#[test]
fn the_grid_already_holds_the_frame_when_the_hold_is_seen() {
    let mut t = term(20, 4);
    t.feed(b"\x1b[?2026hHALF");
    assert!(t.synchronized());
    assert_eq!(plain(&t), "HALF");
    assert_eq!(holds(&mut t), [true]);
}

// A hold can end without an event: DECCOLM (as in Ghostty) and the
// renderer's timeout. `synchronized()` is the truth.
#[test]
fn a_hold_can_end_without_an_event() {
    let mut t = term(20, 4);
    t.feed(b"\x1b[?40h\x1b[?2026h");
    assert_eq!(holds(&mut t), [true]);
    t.feed(b"\x1b[?3h");
    assert!(!t.synchronized());
    assert!(holds(&mut t).is_empty(), "no RenderHold(false) on DECCOLM");
    t.feed(b"\x1b[?2026h");
    holds(&mut t);
    t.end_synchronized_output();
    assert!(!t.synchronized());
    assert!(holds(&mut t).is_empty());
}
