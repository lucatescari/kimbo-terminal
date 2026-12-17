// Ported from Ghostty (MIT), src/terminal/Parser.zig at vt-1.0.2.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Print(char),
    Run(Vec<u8>),
    Execute(u8),
    Csi {
        params: Vec<u16>,
        colon_after: Vec<bool>,
        intermediates: Vec<u8>,
        final_byte: u8,
    },
    Esc {
        intermediates: Vec<u8>,
        final_byte: u8,
    },
    OscStart,
    OscPut(u8),
    OscEnd(u8),
    DcsHook {
        params: Vec<u16>,
        intermediates: Vec<u8>,
        final_byte: u8,
    },
    DcsPut(u8),
    DcsUnhook,
    ApcStart,
    ApcPut(u8),
    ApcEnd,
    ApcAbort,
}

#[derive(Default)]
struct Rec {
    events: Vec<Ev>,
}

impl Perform for Rec {
    fn print(&mut self, c: char) {
        self.events.push(Ev::Print(c));
    }
    fn print_ascii_run(&mut self, run: &[u8]) {
        self.events.push(Ev::Run(run.to_vec()));
    }
    fn execute(&mut self, byte: u8) {
        self.events.push(Ev::Execute(byte));
    }
    fn csi(&mut self, params: &Params, intermediates: &[u8], final_byte: u8) {
        self.events.push(Ev::Csi {
            params: params.as_slice().to_vec(),
            colon_after: (0..params.len())
                .map(|i| params.is_colon_after(i))
                .collect(),
            intermediates: intermediates.to_vec(),
            final_byte,
        });
    }
    fn esc(&mut self, intermediates: &[u8], final_byte: u8) {
        self.events.push(Ev::Esc {
            intermediates: intermediates.to_vec(),
            final_byte,
        });
    }
    fn osc_start(&mut self) {
        self.events.push(Ev::OscStart);
    }
    fn osc_put(&mut self, byte: u8) {
        self.events.push(Ev::OscPut(byte));
    }
    fn osc_end(&mut self, terminator: u8) {
        self.events.push(Ev::OscEnd(terminator));
    }
    fn dcs_hook(&mut self, params: &Params, intermediates: &[u8], final_byte: u8) {
        self.events.push(Ev::DcsHook {
            params: params.as_slice().to_vec(),
            intermediates: intermediates.to_vec(),
            final_byte,
        });
    }
    fn dcs_put(&mut self, byte: u8) {
        self.events.push(Ev::DcsPut(byte));
    }
    fn dcs_unhook(&mut self) {
        self.events.push(Ev::DcsUnhook);
    }
    fn apc_start(&mut self) {
        self.events.push(Ev::ApcStart);
    }
    fn apc_put(&mut self, byte: u8) {
        self.events.push(Ev::ApcPut(byte));
    }
    fn apc_end(&mut self) {
        self.events.push(Ev::ApcEnd);
    }
    fn apc_abort(&mut self) {
        self.events.push(Ev::ApcAbort);
    }
}

/// Feed `input` in one call and return the events.
fn run(input: &[u8]) -> Vec<Ev> {
    let mut p = Parser::new();
    let mut r = Rec::default();
    p.advance(input, &mut r);
    r.events
}

/// Feed `input` in one call and return the parser and the events.
fn run_keep(input: &[u8]) -> (Parser, Vec<Ev>) {
    let mut p = Parser::new();
    let mut r = Rec::default();
    p.advance(input, &mut r);
    (p, r.events)
}

/// Feed `prefix` and assert it produced nothing, then feed `last` and return
/// the parser and the events `last` produced. Mirrors the Ghostty tests that
/// check "no action" for every byte but the last.
fn run_quiet_then(prefix: &[u8], last: &[u8]) -> (Parser, Vec<Ev>) {
    let mut p = Parser::new();
    let mut r = Rec::default();
    p.advance(prefix, &mut r);
    assert_eq!(r.events, vec![], "prefix {prefix:?} must emit nothing");
    p.advance(last, &mut r);
    (p, r.events)
}

fn csi(params: &[u16], colons: &[usize], intermediates: &[u8], final_byte: u8) -> Ev {
    Ev::Csi {
        params: params.to_vec(),
        colon_after: (0..params.len()).map(|i| colons.contains(&i)).collect(),
        intermediates: intermediates.to_vec(),
        final_byte,
    }
}

// ---- Ported from Parser.zig ------------------------------------------------

#[test]
fn esc_esc_paren_b() {
    let (p, ev) = run_keep(b"\x1b(B");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(
        ev,
        vec![Ev::Esc {
            intermediates: vec![b'('],
            final_byte: b'B'
        }]
    );
}

#[test]
fn csi_esc_bracket_h() {
    let (p, ev) = run_keep(b"\x1b[H");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![csi(&[], &[], &[], b'H')]);
}

#[test]
fn csi_esc_bracket_1_4_h() {
    let (p, ev) = run_keep(b"\x1b[1;4H");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![csi(&[1, 4], &[], &[], b'H')]);
}

#[test]
fn csi_sgr_38_colon_2() {
    let (p, ev) = run_quiet_then(b"\x1b[38:2", b"m");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![csi(&[38, 2], &[0], &[], b'm')]);
}

#[test]
fn csi_sgr_colon_followed_by_semicolon() {
    let mut p = Parser::new();
    let mut r = Rec::default();
    p.advance(b"\x1b[48:2", &mut r);
    assert_eq!(r.events, vec![]);
    p.advance(b"m", &mut r);
    assert_eq!(p.state(), State::Ground);
    assert_eq!(r.events.len(), 1);
    assert!(matches!(
        r.events[0],
        Ev::Csi {
            final_byte: b'm',
            ..
        }
    ));

    // The colon did not leak into the next sequence.
    r.events.clear();
    p.advance(b"\x1b[H", &mut r);
    assert_eq!(p.state(), State::Ground);
    assert_eq!(r.events, vec![csi(&[], &[], &[], b'H')]);
}

#[test]
fn csi_sgr_mixed_colon_and_semicolon() {
    let (p, ev) = run_quiet_then(b"\x1b[38:5:1;48:5:0", b"m");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev.len(), 1);
    assert!(matches!(
        ev[0],
        Ev::Csi {
            final_byte: b'm',
            ..
        }
    ));
}

#[test]
fn csi_sgr_48_colon_2_rgb() {
    let (p, ev) = run_quiet_then(b"\x1b[48:2:240:143:104", b"m");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(
        ev,
        vec![csi(&[48, 2, 240, 143, 104], &[0, 1, 2, 3], &[], b'm')]
    );
}

#[test]
fn csi_sgr_4_colon_3_m() {
    let (p, ev) = run_quiet_then(b"\x1b[4:3", b"m");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![csi(&[4, 3], &[0], &[], b'm')]);
}

#[test]
fn csi_sgr_with_many_blank_and_colon() {
    let (p, ev) = run_quiet_then(b"\x1b[58:2::240:143:104", b"m");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(
        ev,
        vec![csi(&[58, 2, 0, 240, 143, 104], &[0, 1, 2, 3, 4], &[], b'm')]
    );
}

// From a real Kakoune SGR sequence.
#[test]
fn csi_sgr_mixed_colon_and_semicolon_with_blank() {
    let (p, ev) = run_quiet_then(b"\x1b[;4:3;38;2;175;175;215;58:2::190:80:70", b"m");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(
        ev,
        vec![csi(
            &[0, 4, 3, 38, 2, 175, 175, 215, 58, 2, 0, 190, 80, 70],
            &[1, 8, 9, 10, 11, 12],
            &[],
            b'm'
        )]
    );
}

// Also from Kakoune.
#[test]
fn csi_sgr_mixed_colon_and_semicolon_setting_underline_bg_fg() {
    let (p, ev) = run_quiet_then(
        b"\x1b[4:3;38;2;51;51;51;48;2;170;170;170;58;2;255;97;136",
        b"m",
    );
    assert_eq!(p.state(), State::Ground);
    assert_eq!(
        ev,
        vec![csi(
            &[4, 3, 38, 2, 51, 51, 51, 48, 2, 170, 170, 170, 58, 2, 255, 97, 136],
            &[0],
            &[],
            b'm'
        )]
    );
}

#[test]
fn csi_colon_for_non_m_final() {
    let (p, ev) = run_keep(b"\x1b[38:2h");
    assert_eq!(ev, vec![]);
    assert_eq!(p.state(), State::Ground);
}

#[test]
fn csi_request_mode_decrqm() {
    let (p, ev) = run_quiet_then(b"\x1b[?2026$", b"p");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![csi(&[2026], &[], b"?$", b'p')]);
}

#[test]
fn csi_change_cursor() {
    let (p, ev) = run_quiet_then(b"\x1b[3 ", b"q");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![csi(&[3], &[], b" ", b'q')]);
}

// OSC dispatch (parsing the payload into a command) is `osc`'s. The parser's
// part is to stream the bytes and report the terminator.
#[test]
fn osc_change_window_title() {
    let (p, ev) = run_keep(b"\x1b]0;abc\x07");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(
        ev,
        vec![
            Ev::OscStart,
            Ev::OscPut(b'0'),
            Ev::OscPut(b';'),
            Ev::OscPut(b'a'),
            Ev::OscPut(b'b'),
            Ev::OscPut(b'c'),
            Ev::OscEnd(0x07),
        ]
    );
}

#[test]
fn osc_change_window_title_end_in_esc() {
    let (p, ev) = run_keep(b"\x1b]0;abc\x1b\\");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(
        ev,
        vec![
            Ev::OscStart,
            Ev::OscPut(b'0'),
            Ev::OscPut(b';'),
            Ev::OscPut(b'a'),
            Ev::OscPut(b'b'),
            Ev::OscPut(b'c'),
            Ev::OscEnd(0x1B),
            // The `\` of ST is dispatched as an ordinary ESC sequence.
            Ev::Esc {
                intermediates: vec![],
                final_byte: b'\\'
            },
        ]
    );
}

#[test]
fn csi_too_many_params() {
    let mut input = b"\x1b[".to_vec();
    for _ in 0..100 {
        input.extend(b"1;");
    }
    input.extend(b"1C");
    let (p, ev) = run_keep(&input);
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![]);
}

#[test]
fn csi_sgr_with_up_to_our_max_parameters() {
    for max in 1..=MAX_PARAMS {
        let mut input = b"\x1b[".to_vec();
        for _ in 0..max - 1 {
            input.extend(b"1;");
        }
        input.extend(b"2H");
        let (p, ev) = run_keep(&input);
        assert_eq!(p.state(), State::Ground);
        assert_eq!(ev.len(), 1, "max {max}");
        let Ev::Csi { params, .. } = &ev[0] else {
            panic!("expected csi, got {:?}", ev[0]);
        };
        assert_eq!(params.len(), max);
        assert_eq!(params[max - 1], 2);
    }
}

#[test]
fn csi_sgr_beyond_our_max_drops_it() {
    let max = MAX_PARAMS + 2;
    let mut input = b"\x1b[".to_vec();
    for _ in 0..max - 1 {
        input.extend(b"1;");
    }
    input.extend(b"2H");
    let (p, ev) = run_keep(&input);
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![]);
}

#[test]
fn dcs_xtgettcap() {
    let (p, ev) = run_quiet_then(b"\x1bP+", b"q");
    assert_eq!(p.state(), State::DcsPassthrough);
    assert_eq!(
        ev,
        vec![Ev::DcsHook {
            params: vec![],
            intermediates: vec![b'+'],
            final_byte: b'q'
        }]
    );
}

#[test]
fn dcs_params() {
    let (p, ev) = run_quiet_then(b"\x1bP1000", b"p");
    assert_eq!(p.state(), State::DcsPassthrough);
    assert_eq!(
        ev,
        vec![Ev::DcsHook {
            params: vec![1000],
            intermediates: vec![],
            final_byte: b'p'
        }]
    );
}

// Regression from Ghostty fuzzing: more than MAX_PARAMS parameters plus a
// pending digit once wrote out of bounds. The DCS is dropped whole.
#[test]
fn dcs_too_many_params() {
    let mut input = b"\x1bP6".to_vec();
    input.extend(std::iter::repeat_n(b';', MAX_PARAMS));
    input.push(b'7');
    input.push(b'p');
    let (p, ev) = run_keep(&input);
    assert_eq!(p.state(), State::DcsPassthrough);
    assert_eq!(ev, vec![]);
}

// ---- Added by kimbo-vt -----------------------------------------------------

#[test]
fn invalid_utf8_prints_replacement() {
    assert_eq!(
        run(b"a\xffb"),
        vec![
            Ev::Run(b"a".to_vec()),
            Ev::Print('\u{FFFD}'),
            Ev::Run(b"b".to_vec())
        ]
    );
}

#[test]
fn utf8_split_across_calls() {
    let mut p = Parser::new();
    let mut r = Rec::default();
    let bytes = "é".as_bytes();
    p.advance(&bytes[..1], &mut r);
    assert_eq!(r.events, vec![]);
    assert!(!p.is_ground());
    p.advance(&bytes[1..], &mut r);
    assert_eq!(r.events, vec![Ev::Print('é')]);
    assert!(p.is_ground());
}

#[test]
fn ascii_run_is_one_callback() {
    assert_eq!(run(b"hello world"), vec![Ev::Run(b"hello world".to_vec())]);
}

#[test]
fn long_ascii_run_crosses_scan_chunks_unbroken() {
    let text: Vec<u8> = (0..1000).map(|i| b'a' + (i % 26) as u8).collect();
    assert_eq!(run(&text), vec![Ev::Run(text.clone())]);
}

#[test]
fn run_stops_at_the_exact_control_byte() {
    // Place a control at every offset around the 32 byte scan chunk.
    for pos in 0..80 {
        let mut text = vec![b'x'; 80];
        text[pos] = b'\n';
        let mut expected = Vec::new();
        if pos > 0 {
            expected.push(Ev::Run(vec![b'x'; pos]));
        }
        expected.push(Ev::Execute(b'\n'));
        if pos < 79 {
            expected.push(Ev::Run(vec![b'x'; 79 - pos]));
        }
        assert_eq!(run(&text), expected, "control at {pos}");
    }
}

#[test]
fn del_is_printed_not_run() {
    assert_eq!(
        run(b"a\x7fb"),
        vec![
            Ev::Run(b"a".to_vec()),
            Ev::Print('\u{7f}'),
            Ev::Run(b"b".to_vec())
        ]
    );
}

#[test]
fn c0_controls_execute_in_ground() {
    assert_eq!(
        run(b"\r\n\x08\x07\x00"),
        vec![
            Ev::Execute(b'\r'),
            Ev::Execute(b'\n'),
            Ev::Execute(0x08),
            Ev::Execute(0x07),
            Ev::Execute(0x00),
        ]
    );
}

#[test]
fn utf8_multibyte_prints_chars() {
    assert_eq!(
        run("a😄✤Á".as_bytes()),
        vec![
            Ev::Run(b"a".to_vec()),
            Ev::Print('😄'),
            Ev::Print('✤'),
            Ev::Print('Á')
        ]
    );
}

#[test]
fn truncated_utf8_before_esc_prints_replacement_then_sequence() {
    assert_eq!(
        run(b"\xe2\x82\x1b[H"),
        vec![Ev::Print('\u{FFFD}'), csi(&[], &[], &[], b'H')]
    );
}

#[test]
fn truncated_utf8_before_control_prints_replacement_then_executes() {
    assert_eq!(
        run(b"\xf0\x9f\n"),
        vec![Ev::Print('\u{FFFD}'), Ev::Execute(b'\n')]
    );
}

#[test]
fn c1_byte_in_ground_is_not_a_control() {
    // 0x9B alone is a stray continuation byte: a replacement, not a CSI.
    assert_eq!(run(b"\x9b"), vec![Ev::Print('\u{FFFD}')]);
    // U+009B encoded as UTF-8 is a decoded C1 control and is dropped.
    assert_eq!(run("\u{9b}x".as_bytes()), vec![Ev::Run(b"x".to_vec())]);
}

#[test]
fn c1_byte_outside_ground_executes() {
    // NEL (0x85) after ESC [ 1 acts from csi_param and returns to ground.
    let (p, ev) = run_keep(b"\x1b[1\x85");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![Ev::Execute(0x85)]);
}

#[test]
fn c1_csi_introducer_outside_ground() {
    // Inside an escape intermediate sequence, 0x9B starts a CSI.
    let (p, ev) = run_keep(b"\x1b(\x9bH");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![csi(&[], &[], &[], b'H')]);
}

#[test]
fn text_around_sequences() {
    assert_eq!(
        run(b"ab\x1b[1;31mcd\x1b[0m"),
        vec![
            Ev::Run(b"ab".to_vec()),
            csi(&[1, 31], &[], &[], b'm'),
            Ev::Run(b"cd".to_vec()),
            csi(&[0], &[], &[], b'm'),
        ]
    );
}

#[test]
fn param_values_saturate_at_u16_max() {
    assert_eq!(
        run(b"\x1b[99999999H"),
        vec![csi(&[u16::MAX], &[], &[], b'H')]
    );
}

#[test]
fn leading_empty_param_reads_as_zero_and_trailing_is_dropped() {
    assert_eq!(run(b"\x1b[;5H"), vec![csi(&[0, 5], &[], &[], b'H')]);
    assert_eq!(run(b"\x1b[5;H"), vec![csi(&[5], &[], &[], b'H')]);
}

#[test]
fn private_marker_is_an_intermediate() {
    assert_eq!(run(b"\x1b[?25l"), vec![csi(&[25], &[], b"?", b'l')]);
}

#[test]
fn control_inside_csi_executes_without_aborting() {
    assert_eq!(
        run(b"\x1b[1\n2H"),
        vec![Ev::Execute(b'\n'), csi(&[12], &[], &[], b'H')]
    );
}

#[test]
fn can_aborts_csi_and_executes() {
    let (p, ev) = run_keep(b"\x1b[1\x18H");
    assert_eq!(p.state(), State::Ground);
    assert_eq!(ev, vec![Ev::Execute(0x18), Ev::Run(b"H".to_vec())]);
}

#[test]
fn csi_with_invalid_marker_after_param_is_ignored() {
    // A second private marker byte after a digit moves to csi_ignore.
    assert_eq!(run(b"\x1b[1?2H"), vec![]);
}

#[test]
fn too_many_intermediates_are_dropped_not_fatal() {
    assert_eq!(
        run(b"\x1b !\"#$%B"),
        vec![Ev::Esc {
            intermediates: b" !\"#".to_vec(),
            final_byte: b'B'
        }]
    );
}

#[test]
fn osc_streams_bytes_and_start_end() {
    // 104 and 105 with no argument, 112 incomplete: the parser reports the
    // bytes; turning them into reset commands is `osc`'s.
    for body in [&b"112"[..], b"104", b"105"] {
        let mut input = b"\x1b]".to_vec();
        input.extend(body);
        input.push(7);
        let mut expected = vec![Ev::OscStart];
        expected.extend(body.iter().map(|&b| Ev::OscPut(b)));
        expected.push(Ev::OscEnd(7));
        assert_eq!(run(&input), expected);
    }
}

#[test]
fn osc_payload_with_utf8_and_split_across_calls() {
    let mut p = Parser::new();
    let mut r = Rec::default();
    let input = "\x1b]2;h\u{e9}llo \u{1f604}\x07".as_bytes();
    for chunk in input.chunks(3) {
        p.advance(chunk, &mut r);
    }
    let payload: Vec<u8> = r
        .events
        .iter()
        .filter_map(|e| match e {
            Ev::OscPut(b) => Some(*b),
            _ => None,
        })
        .collect();
    assert_eq!(payload, "2;h\u{e9}llo \u{1f604}".as_bytes());
    assert_eq!(r.events.first(), Some(&Ev::OscStart));
    assert_eq!(r.events.last(), Some(&Ev::OscEnd(7)));
    assert!(p.is_ground());
}

#[test]
fn osc_cancelled_by_can_and_sub_reports_the_cancel_byte() {
    for cancel in [0x18u8, 0x1A] {
        let input = [b"\x1b]0;x".as_slice(), &[cancel], b"y"].concat();
        assert_eq!(
            run(&input),
            vec![
                Ev::OscStart,
                Ev::OscPut(b'0'),
                Ev::OscPut(b';'),
                Ev::OscPut(b'x'),
                Ev::OscEnd(cancel),
                Ev::Execute(cancel),
                Ev::Run(b"y".to_vec()),
            ]
        );
    }
}

#[test]
fn osc_ignores_other_c0_bytes_in_payload() {
    assert_eq!(
        run(b"\x1b]0;a\x01b\x07"),
        vec![
            Ev::OscStart,
            Ev::OscPut(b'0'),
            Ev::OscPut(b';'),
            Ev::OscPut(b'a'),
            Ev::OscPut(b'b'),
            Ev::OscEnd(7),
        ]
    );
}

#[test]
fn dcs_payload_and_st_termination() {
    assert_eq!(
        run(b"\x1bP1$qabc\x1b\\"),
        vec![
            Ev::DcsHook {
                params: vec![1],
                intermediates: vec![b'$'],
                final_byte: b'q'
            },
            Ev::DcsPut(b'a'),
            Ev::DcsPut(b'b'),
            Ev::DcsPut(b'c'),
            Ev::DcsUnhook,
            Ev::Esc {
                intermediates: vec![],
                final_byte: b'\\'
            },
        ]
    );
}

#[test]
fn dcs_payload_keeps_high_bytes_and_drops_del() {
    let ev = run(b"\x1bPqa\xc3\x9c\x7f\x1b\\");
    assert_eq!(
        &ev[1..5],
        &[
            Ev::DcsPut(b'a'),
            Ev::DcsPut(0xC3),
            Ev::DcsPut(0x9C),
            Ev::DcsUnhook
        ]
    );
}

#[test]
fn dcs_cancelled_by_can_unhooks() {
    let ev = run(b"\x1bPqa\x18");
    assert_eq!(ev.last(), Some(&Ev::Execute(0x18)));
    assert!(ev.contains(&Ev::DcsUnhook));
}

#[test]
fn dropped_dcs_emits_no_put_or_unhook() {
    let mut input = b"\x1bP6".to_vec();
    input.extend(std::iter::repeat_n(b';', MAX_PARAMS));
    input.extend(b"7pabc\x1b\\");
    let ev = run(&input);
    assert_eq!(
        ev,
        vec![Ev::Esc {
            intermediates: vec![],
            final_byte: b'\\'
        }]
    );
}

#[test]
fn apc_streams_and_ends_with_st() {
    assert_eq!(
        run(b"\x1b_Gabc\x1b\\"),
        vec![
            Ev::ApcStart,
            Ev::ApcPut(b'G'),
            Ev::ApcPut(b'a'),
            Ev::ApcPut(b'b'),
            Ev::ApcPut(b'c'),
            Ev::ApcEnd,
            Ev::Esc {
                intermediates: vec![],
                final_byte: b'\\'
            },
        ]
    );
}

#[test]
fn apc_ends_with_8bit_st() {
    assert_eq!(
        run(b"\x1b_Ga\x9c"),
        vec![Ev::ApcStart, Ev::ApcPut(b'G'), Ev::ApcPut(b'a'), Ev::ApcEnd]
    );
}

#[test]
fn apc_aborted_by_can() {
    assert_eq!(
        run(b"\x1b_Ga\x18"),
        vec![
            Ev::ApcStart,
            Ev::ApcPut(b'G'),
            Ev::ApcPut(b'a'),
            Ev::ApcAbort,
            Ev::Execute(0x18)
        ]
    );
}

#[test]
fn pm_and_sos_share_the_apc_state() {
    for intro in *b"X^" {
        let ev = run(&[0x1B, intro, b'z', 0x1B, b'\\']);
        assert_eq!(ev[0], Ev::ApcStart);
        assert_eq!(ev[1], Ev::ApcPut(b'z'));
        assert_eq!(ev[2], Ev::ApcEnd);
    }
}

#[test]
fn esc_in_the_middle_of_csi_restarts() {
    assert_eq!(run(b"\x1b[12\x1b[3H"), vec![csi(&[3], &[], &[], b'H')]);
}

#[test]
fn sequences_do_not_leak_params_into_the_next() {
    assert_eq!(
        run(b"\x1b[1;2;3H\x1b[H"),
        vec![csi(&[1, 2, 3], &[], &[], b'H'), csi(&[], &[], &[], b'H')]
    );
}

#[test]
fn params_iter_groups_subparameters() {
    let mut p = Params::new();
    for (v, colon) in [(38, true), (2, true), (0, true), (1, false), (4, false)] {
        p.push(v, colon);
    }
    let groups: Vec<&[u16]> = p.iter().collect();
    assert_eq!(groups, vec![&[38u16, 2, 0, 1][..], &[4][..]]);
    assert_eq!(Params::new().iter().count(), 0);
}

#[test]
fn params_iter_trailing_colon_ends_the_last_group() {
    let (_, ev) = run_keep(b"\x1b[4:m");
    let mut seen = Vec::new();
    struct Grab<'a>(&'a mut Vec<Vec<u16>>);
    impl Perform for Grab<'_> {
        fn print(&mut self, _: char) {}
        fn execute(&mut self, _: u8) {}
        fn esc(&mut self, _: &[u8], _: u8) {}
        fn csi(&mut self, params: &Params, _: &[u8], _: u8) {
            self.0.extend(params.iter().map(<[u16]>::to_vec));
        }
    }
    let mut p = Parser::new();
    p.advance(b"\x1b[4:m", &mut Grab(&mut seen));
    assert_eq!(seen, vec![vec![4]]);
    assert_eq!(ev.len(), 1);
}

/// Expand runs to per-byte prints so event streams from different chunkings
/// compare equal.
fn normalize(events: Vec<Ev>) -> Vec<Ev> {
    events
        .into_iter()
        .flat_map(|e| match e {
            Ev::Run(bytes) => bytes
                .into_iter()
                .map(|b| Ev::Print(char::from(b)))
                .collect(),
            other => vec![other],
        })
        .collect()
}

fn corpus() -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = [
        &b"hello \x1b[1;31mworld\x1b[0m\r\n"[..],
        b"\x1b]0;title \xc3\xa9\x07text",
        b"\x1b]52;c;SGVsbG8=\x1b\\after",
        b"\x1bP1$qm\xc3\x9c data\x1b\\x",
        b"\x1b_Gf=24,s=1;AAAA\x1b\\y",
        b"\x1b[38:2::1:2:3m\x1b[4:3m\x1b[?2026$p\x1b[3 q",
        "mixed \u{1f604} \u{e9}\u{2724} text\n".as_bytes(),
        b"bad \xe2\x82 \xf0\x9f\x1b[H \xff\xfe \x80\x9b",
        b"\x1b[1\x18x\x1b]0;a\x1ab\x1b_c\x18d\x1bPqe\x1af",
        b"\x1b[1\x85\x1b(\x9bH\x1bX\x9c\x1b[99999999999;;;::H",
    ]
    .iter()
    .map(|s| s.to_vec())
    .collect();

    // Pseudo-random bytes with a bias toward control and escape bytes.
    let mut x: u64 = 0x2545F4914F6CDD1D;
    for _ in 0..40 {
        let mut buf = Vec::new();
        for _ in 0..300 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let b = match x % 8 {
                0 => 0x1B,
                1 => (x >> 8) as u8 % 0x20,
                2 => 0x80 | ((x >> 8) as u8 % 0x80),
                3 => b"[]P_\\;:?0123456789"[(x >> 8) as usize % 18],
                _ => 0x20 + ((x >> 8) as u8 % 0x5F),
            };
            buf.push(b);
        }
        v.push(buf);
    }
    v
}

#[test]
fn chunking_never_changes_the_events() {
    for input in corpus() {
        let whole = normalize(run(&input));
        // Every single split point.
        for split in 0..=input.len() {
            let mut p = Parser::new();
            let mut r = Rec::default();
            p.advance(&input[..split], &mut r);
            p.advance(&input[split..], &mut r);
            assert_eq!(
                normalize(r.events),
                whole,
                "split at {split} of {input:02x?}"
            );
        }
        // One byte at a time.
        let mut p = Parser::new();
        let mut r = Rec::default();
        for b in &input {
            p.advance(std::slice::from_ref(b), &mut r);
        }
        assert_eq!(normalize(r.events), whole, "bytewise {input:02x?}");
    }
}

#[test]
fn two_parsers_do_not_share_state() {
    let mut a = Parser::new();
    let mut b = Parser::new();
    let mut ra = Rec::default();
    let mut rb = Rec::default();
    a.advance(b"\x1b[1;2", &mut ra);
    b.advance(b"\x1b[9", &mut rb);
    a.advance(b"H", &mut ra);
    b.advance(b"H", &mut rb);
    assert_eq!(ra.events, vec![csi(&[1, 2], &[], &[], b'H')]);
    assert_eq!(rb.events, vec![csi(&[9], &[], &[], b'H')]);
}

/// Events with adjacent ASCII runs merged: runs may split where the input
/// chunks split, nothing else may differ.
/// The events with adjacent printable ASCII merged into one run: whether
/// a byte came through `print_ascii_run` or, between non-ASCII text,
/// through `print_chars`, depends on chunking.
fn merged(events: Vec<Ev>) -> Vec<Ev> {
    let mut out: Vec<Ev> = Vec::new();
    for ev in events {
        let ev = match ev {
            Ev::Print(c) if (' '..='~').contains(&c) => Ev::Run(vec![c as u8]),
            ev => ev,
        };
        if let (Some(Ev::Run(prev)), Ev::Run(next)) = (out.last_mut(), &ev) {
            prev.extend_from_slice(next);
            continue;
        }
        out.push(ev);
    }
    out
}

// Ground-state UTF-8 has a fast path for well-formed text in a chunk and
// the DFA for everything else. Fed one byte at a time, every multi-byte
// character goes through the DFA; fed whole or in odd chunks, most take the
// fast path. The events must be the same for any mix of valid, truncated,
// overlong, surrogate and stray bytes.
#[test]
fn utf8_decodes_the_same_in_any_chunking() {
    let pieces: [&[u8]; 16] = [
        "é".as_bytes(),
        "日本".as_bytes(),
        "🦀".as_bytes(),
        "\u{9b}".as_bytes(),
        "\u{85}x".as_bytes(),
        b"abc",
        b" ",
        b"\r\n",
        b"\x7f",
        b"\x1b[1m",
        b"\xff",
        b"\xe2\x82",
        b"\xf0\x9f\x98",
        b"\xc0\xaf",
        b"\xed\xa0\x80",
        b"\x80\xbf",
    ];
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    for _ in 0..500 {
        let mut input = Vec::new();
        for _ in 0..1 + next(40) {
            input.extend_from_slice(pieces[next(pieces.len())]);
        }
        let whole = merged(run(&input));

        let mut p = Parser::new();
        let mut r = Rec::default();
        for b in &input {
            p.advance(std::slice::from_ref(b), &mut r);
        }
        assert_eq!(merged(r.events), whole, "byte at a time, input {input:?}");

        let mut p = Parser::new();
        let mut r = Rec::default();
        let mut rest = &input[..];
        while !rest.is_empty() {
            let n = (1 + next(7)).min(rest.len());
            p.advance(&rest[..n], &mut r);
            rest = &rest[n..];
        }
        assert_eq!(merged(r.events), whole, "random chunks, input {input:?}");
    }
}

#[test]
fn long_utf8_text_crosses_print_batches_unbroken() {
    let text: String = "日本語éüñαβγ😀🦀€→\u{9b}"
        .chars()
        .cycle()
        .take(300)
        .collect();
    let expected: Vec<Ev> = text
        .chars()
        .filter(|c| *c != '\u{9b}')
        .map(Ev::Print)
        .collect();
    assert_eq!(run(text.as_bytes()), expected);
}

// The fast-path decoder against std's UTF-8 validation: every lead byte,
// every second byte, and the boundary values of the continuation ranges for
// the rest, including sequences cut short.
#[test]
fn fast_utf8_decoder_agrees_with_std() {
    let tails = [
        0x00, 0x41, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xFF,
    ];
    let mut checked = 0;
    for b0 in 0x80..=0xFFu8 {
        for b1 in 0..=0xFFu8 {
            for &b2 in &tails {
                for &b3 in &tails {
                    let full = [b0, b1, b2, b3];
                    for len in 1..=4 {
                        let bytes = &full[..len];
                        let expected = bytes
                            .utf8_chunks()
                            .next()
                            .and_then(|c| c.valid().chars().next())
                            .filter(|c| !c.is_ascii())
                            .map(|c| (c, c.len_utf8()));
                        assert_eq!(decode_utf8_char(bytes), expected, "bytes {bytes:x?}");
                        checked += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 100_000);
}

// The fast paths (ESC [ straight to csi_entry, csi_entry handled like
// csi_param) against the transition table alone: the reference below feeds
// one byte at a time and sends every byte outside ground through `step`.
#[test]
fn csi_fast_paths_match_the_table() {
    let pieces: [&[u8]; 24] = [
        b"\x1b[",
        b"\x1b",
        b"[",
        b"1",
        b"25",
        b";",
        b":",
        b"m",
        b"H",
        b"?",
        b">",
        b" ",
        b"q",
        b"\x1b[?25h",
        b"\x1b[38:2:1:2:3m",
        b"\x18",
        b"\x07",
        b"\x7f",
        b"\n",
        b"\x1b]0;t\x07",
        b"a",
        "é".as_bytes(),
        b"\x9b",
        b"\x1bP1$q\x1b\\",
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    for _ in 0..2000 {
        let mut input = Vec::new();
        for _ in 0..1 + next(12) {
            input.extend_from_slice(pieces[next(pieces.len())]);
        }
        let whole = merged(run(&input));

        let mut p = Parser::new();
        let mut r = Rec::default();
        for &b in &input {
            if p.state() == State::Ground {
                p.advance(&[b], &mut r);
            } else {
                p.step(b, &mut r);
            }
        }
        assert_eq!(merged(r.events), whole, "input {input:?}");
    }
}

#[test]
fn short_ascii_between_non_ascii_text_stays_in_the_char_batch() {
    #[derive(Default)]
    struct Batches(Vec<String>);
    impl Perform for Batches {
        fn print(&mut self, c: char) {
            self.0.push(format!("print {c}"));
        }
        fn print_ascii_run(&mut self, run: &[u8]) {
            self.0
                .push(format!("ascii {}", String::from_utf8_lossy(run)));
        }
        fn print_chars(&mut self, chars: &[char]) {
            self.0
                .push(format!("chars {}", chars.iter().collect::<String>()));
        }
        fn execute(&mut self, byte: u8) {
            self.0.push(format!("execute {byte}"));
        }
        fn esc(&mut self, _: &[u8], _: u8) {}
        fn csi(&mut self, _: &Params, _: &[u8], _: u8) {}
    }
    let mut p = Parser::new();
    let mut b = Batches::default();
    p.advance("日本 語, 中文 abcde 字 x\r\n".as_bytes(), &mut b);
    assert_eq!(
        b.0,
        [
            "chars 日本 語, 中文",
            "ascii  abcde ",
            "chars 字",
            "ascii  x",
            "execute 13",
            "execute 10"
        ]
        .map(String::from)
    );
}

#[test]
fn four_byte_decoder_matches_the_byte_at_a_time_decoder() {
    // Every lead and second byte, with the third and fourth bytes from
    // the boundaries of the well-formed ranges.
    let edges = [
        0x00, 0x41, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC2, 0xE0, 0xF0, 0xF4, 0xFF,
    ];
    for b0 in 0..=255u8 {
        for b1 in 0..=255u8 {
            for &b2 in &edges {
                for &b3 in &edges {
                    let w = [b0, b1, b2, b3];
                    assert_eq!(
                        super::decode_utf8_char4(w),
                        super::decode_utf8_char_short(&w),
                        "{w:02X?}"
                    );
                }
            }
        }
    }
    // And every scalar value, encoded.
    for c in (0..=0x10FFFF).filter_map(char::from_u32) {
        let mut w = [0x41; 4];
        let len = c.encode_utf8(&mut w).len();
        if len > 1 {
            assert_eq!(super::decode_utf8_char4(w), Some((c, len)));
        }
    }
}
