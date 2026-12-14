// Ported from Ghostty (MIT), src/terminal/dcs.zig, stream_terminal.zig and
// Terminal.zig at vt-1.0.2.

//! DCS end to end: XTGETTCAP and DECRQSS requests fed as bytes, the
//! replies read from the terminal's PTY output. Ghostty's `dcs.zig` tests
//! check its DCS handler's parsed command; here the reply that command
//! produces is checked instead. `Terminal: printAttributes` is checked
//! through the DECRQSS SGR reply, which is that function's output between
//! `DCS 1 $ r` and `m ST`.

mod common;

use common::*;
use kimbo_vt::Terminal;

fn reply(t: &mut Terminal, request: &[u8]) -> String {
    t.take_pty_output();
    t.feed(request);
    String::from_utf8(t.take_pty_output()).unwrap()
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02X}")).collect()
}

/// The SGR attributes Ghostty's `printAttributes` gives for the pen.
fn print_attributes(t: &mut Terminal) -> String {
    let r = reply(t, b"\x1bP$qm\x1b\\");
    r.strip_prefix("\x1bP1$r")
        .and_then(|r| r.strip_suffix("m\x1b\\"))
        .unwrap_or_else(|| panic!("not an SGR reply: {r:?}"))
        .to_string()
}

// Ghostty: Terminal.zig "Terminal: printAttributes".
#[test]
fn print_attributes_of_the_pen() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[38;2;1;2;3m");
    assert_eq!(print_attributes(&mut t), "0;38:2::1:2:3");
    // Each of Ghostty's blocks ends with `setAttribute(.unset)`.
    t.feed(b"\x1b[0m");
    t.feed(b"\x1b[1m\x1b[48;2;1;2;3m");
    assert_eq!(print_attributes(&mut t), "0;1;48:2::1:2:3");
    t.feed(b"\x1b[0m");
    t.feed(b"\x1b[1m\x1b[2m\x1b[3m\x1b[4m\x1b[5m\x1b[7m\x1b[8m\x1b[9m\x1b[53m");
    t.feed(b"\x1b[38;2;100;200;255m\x1b[48;2;101;102;103m");
    assert_eq!(
        print_attributes(&mut t),
        "0;1;2;3;4;53;5;7;8;9;38:2::100:200:255;48:2::101:102:103"
    );
    for (sgr, expected) in [
        ("4", "0;4"),
        ("4:2", "0;4:2"),
        ("4:3", "0;4:3"),
        ("4:4", "0;4:4"),
        ("4:5", "0;4:5"),
    ] {
        t.feed(format!("\x1b[0m\x1b[{sgr}m").as_bytes());
        assert_eq!(print_attributes(&mut t), expected, "SGR {sgr}");
    }
    t.feed(b"\x1b[0m");
    assert_eq!(print_attributes(&mut t), "0");
}

// kimbo-vt: the palette forms of printAttributes, which Ghostty's test
// leaves out: the 8 base colours, the 8 bright ones and the rest.
#[test]
fn print_attributes_palette_colors() {
    let mut t = term(5, 5);
    t.feed(b"\x1b[31;42m");
    assert_eq!(print_attributes(&mut t), "0;31;42");
    t.feed(b"\x1b[0;91;102m");
    assert_eq!(print_attributes(&mut t), "0;91;102");
    t.feed(b"\x1b[0;38;5;200;48;5;16m");
    assert_eq!(print_attributes(&mut t), "0;38:5:200;48:5:16");
}

// Ghostty: dcs.zig "DECRQSS response encoding".
#[test]
fn decrqss_response_encoding() {
    let mut t = term(80, 24);
    // An empty request is `.none`.
    assert_eq!(reply(&mut t, b"\x1bP$q\x1b\\"), "\x1bP0$r\x1b\\");
    assert_eq!(reply(&mut t, b"\x1bP$qm\x1b\\"), "\x1bP1$r0m\x1b\\");
    t.feed(b"\x1b[1m\x1b[4:3m");
    assert_eq!(reply(&mut t, b"\x1bP$qm\x1b\\"), "\x1bP1$r0;1;4:3m\x1b\\");
    // Steady underline.
    t.feed(b"\x1b[4 q");
    assert_eq!(reply(&mut t, b"\x1bP$q q\x1b\\"), "\x1bP1$r4 q\x1b\\");
    t.feed(b"\x1b[5;20r");
    assert_eq!(reply(&mut t, b"\x1bP$qr\x1b\\"), "\x1bP1$r5;20r\x1b\\");
    assert_eq!(reply(&mut t, b"\x1bP$qs\x1b\\"), "\x1bP0$r\x1b\\");
    t.feed(b"\x1b[?69h\x1b[3;70s");
    assert_eq!(reply(&mut t, b"\x1bP$qs\x1b\\"), "\x1bP1$r3;70s\x1b\\");
}

// kimbo-vt: the other DECSCUSR styles, blinking and steady, as Ghostty's
// `DECRQSS.encode` maps them.
#[test]
fn decrqss_cursor_styles() {
    let mut t = term(80, 24);
    for n in 1..=6 {
        t.feed(format!("\x1b[{n} q").as_bytes());
        assert_eq!(
            reply(&mut t, b"\x1bP$q q\x1b\\"),
            format!("\x1bP1$r{n} q\x1b\\"),
            "DECSCUSR {n}"
        );
    }
}

// Ghostty: dcs.zig "DECRQSS largest response fits fixed buffer".
#[test]
fn decrqss_largest_response() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[1;2;3;4:5;5;7;8;9;53m\x1b[38;2;255;255;255m\x1b[48;2;255;255;255m");
    assert_eq!(
        reply(&mut t, b"\x1bP$qm\x1b\\"),
        "\x1bP1$r0;1;2;3;4:5;53;5;7;8;9;38:2::255:255:255;48:2::255:255:255m\x1b\\"
    );
}

// Ghostty: dcs.zig "DECRQSS invalid command".
#[test]
fn decrqss_invalid_command() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, b"\x1bP$qz\x1b\\"), "\x1bP0$r\x1b\\");
    // Three bytes do not fit the request buffer: no reply at all.
    assert_eq!(reply(&mut t, b"\x1bP$q\" q\x1b\\"), "");
}

// Ghostty: stream_terminal.zig "DECRQSS responses".
#[test]
fn decrqss_responses() {
    let mut t = term(80, 24);
    assert_eq!(
        reply(&mut t, b"\x1b[1m\x1bP$qm\x1b\\"),
        "\x1bP1$r0;1m\x1b\\"
    );
    assert_eq!(
        reply(&mut t, b"\x1b[0;53m\x1bP$qm\x1b\\"),
        "\x1bP1$r0;53m\x1b\\"
    );
    assert_eq!(
        reply(&mut t, b"\x1b[0;1;3;4:3;38;5;100;48;2;1;2;3m\x1bP$qm\x1b\\"),
        "\x1bP1$r0;1;3;4:3;38:5:100;48:2::1:2:3m\x1b\\"
    );
    t.feed(b"\x1b[0;53m");
    // Requests larger than the fixed request buffer are ignored, and the
    // next DCS is still processed.
    assert_eq!(reply(&mut t, b"\x1bP$qfoo\x1b\\"), "");
    assert_eq!(reply(&mut t, b"\x1bP$qm\x1b\\"), "\x1bP1$r0;53m\x1b\\");
}

// Ghostty: stream_terminal.zig "XTGETTCAP responses".
#[test]
fn xtgettcap_responses() {
    let mut t = term(80, 24);
    let co = format!("\x1bP1+r{}={}\x1b\\", hex("Co"), hex("256"));
    assert_eq!(
        reply(&mut t, format!("\x1bP+q{}\x1b\\", hex("Co")).as_bytes()),
        co
    );
    let am = format!("\x1bP1+r{}\x1b\\", hex("am"));
    assert_eq!(
        reply(&mut t, format!("\x1bP+q{}\x1b\\", hex("am")).as_bytes()),
        am
    );
    // One reply per key; lowercase hex is accepted.
    let keys = format!("{};{}", hex("am"), hex("Co")).to_lowercase();
    let req = format!("\x1bP+q{keys}\x1b\\");
    assert_eq!(reply(&mut t, req.as_bytes()), format!("{am}{co}"));
    // Unknown and malformed keys get no reply.
    assert_eq!(reply(&mut t, b"\x1bP+qWHO;5;GG\x1b\\"), "");
}

// Ghostty: dcs.zig "XTGETTCAP command invalid data".
#[test]
fn xtgettcap_skips_invalid_keys() {
    let mut t = term(80, 24);
    let req = format!("\x1bP+qwho;{}\x1b\\", hex("Smulx"));
    assert_eq!(
        reply(&mut t, req.as_bytes()),
        format!("\x1bP1+r{}={}\x1b\\", hex("Smulx"), hex("\\E[4:%p1%dm"))
    );
}

// kimbo-vt: XTGETTCAP string values in the form Ghostty's `xtgettcapMap`
// gives them: `\E` as ESC and a leading `^X` as a control character,
// unless the string has `%` parameters (Smulx above keeps `\E`).
#[test]
fn xtgettcap_string_values() {
    let mut t = term(80, 24);
    for (cap, value) in [("smcup", "\x1b[?1049h"), ("kbs", "\x7f"), ("colors", "256")] {
        let req = format!("\x1bP+q{}\x1b\\", hex(cap));
        assert_eq!(
            reply(&mut t, req.as_bytes()),
            format!("\x1bP1+r{}={}\x1b\\", hex(cap), hex(value)),
            "{cap}"
        );
    }
}

// Ghostty: stream_terminal.zig "XTGETTCAP TN responses".
#[test]
fn xtgettcap_tn_unanswered_without_a_name() {
    // kimbo-vt configures no terminfo name, so TN goes unanswered as in
    // Ghostty with none configured; the other keys still get replies.
    let mut t = term(80, 24);
    let req = format!("\x1bP+q{};{}\x1b\\", hex("TN"), hex("am"));
    assert_eq!(
        reply(&mut t, req.as_bytes()),
        format!("\x1bP1+r{}\x1b\\", hex("am"))
    );
}

// Ghostty: dcs.zig "unknown DCS command".
#[test]
fn unknown_dcs_is_ignored() {
    let mut t = term(10, 2);
    // Unknown DCS strings, Ghostty's tmux control mode (off in its
    // library) and an over-long XTGETTCAP: no reply, and the text after
    // each prints.
    assert_eq!(reply(&mut t, b"\x1bPAhello\x1b\\a"), "");
    assert_eq!(reply(&mut t, b"\x1bP1000p%begin\x1b\\b"), "");
    let mut long = b"\x1bP+q".to_vec();
    long.resize(long.len() + 2 * 1024 * 1024, b'6');
    long.extend_from_slice(b"\x1b\\c");
    assert_eq!(reply(&mut t, &long), "");
    assert_eq!(plain(&t), "abc");
}

// kimbo-vt: APC strings (kitty graphics among them) are dropped whole,
// Ghostty's handling with its kitty support off.
#[test]
fn apc_is_ignored() {
    let mut t = term(10, 2);
    t.feed(b"a\x1b_Gf=100;AAAA\x1b\\b\x1b_whatever\x1b\\c");
    assert_eq!(plain(&t), "abc");
    assert!(t.take_pty_output().is_empty());
}
