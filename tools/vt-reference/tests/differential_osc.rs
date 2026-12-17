//! Differential cases for OSC, DCS and APC (Task 11), through kimbo-vt and
//! Ghostty.
//!
//! The dump carries the title, the working directory, each cell's
//! hyperlink URI and OSC 133 content kind, and each row's prompt mark, so
//! those are compared as values. libghostty-vt does not expose a link's
//! id, so links with the same URI and different ids read the same (see
//! `vt_reference::ghostty`). DCS replies are compared as the bytes each
//! engine writes to the pty. A case that differs belongs in
//! `differences.toml`, not here.

use vt_reference::Step::{Feed, Resize};
use vt_reference::{differential_case, differential_steps, ghostty_pty_output, kimbo_pty_output};

fn case(name: &str, bytes: &[u8]) {
    differential_case(name, 12, 5, bytes);
}

fn reply_case(name: &str, bytes: &[u8]) {
    let kimbo = kimbo_pty_output(20, 4, bytes);
    let ghostty = ghostty_pty_output(20, 4, bytes);
    assert_eq!(
        String::from_utf8_lossy(&kimbo),
        String::from_utf8_lossy(&ghostty),
        "reply case {name:?}: kimbo vs ghostty"
    );
}

#[test]
fn titles_match() {
    for (i, seq) in [
        &b"\x1b]0;hello\x07"[..],
        b"\x1b]2;hello\x1b\\",
        b"\x1b]1;icon only\x07",
        b"\x1b]0;first\x07\x1b]2;second\x07",
        b"\x1b]2;\x07",
        b"\x1b]2;caf\xc3\xa9 \xf0\x9f\x98\x80\x07",
        // Invalid UTF-8 is ignored.
        b"\x1b]2;ok\x07\x1b]2;bad\xff\x07",
        // Cancelled by CAN and SUB, and an unterminated one.
        b"\x1b]2;ok\x07\x1b]2;no\x18x",
        b"\x1b]2;ok\x07\x1b]2;no\x1ax",
        b"\x1b]2;pending",
        // ESC that is not ST ends it too.
        b"\x1b]2;esc\x1b[1mx",
        // Reset clears it.
        b"\x1b]2;gone\x07\x1bc",
    ]
    .into_iter()
    .enumerate()
    {
        let mut bytes = seq.to_vec();
        bytes.extend_from_slice(b"after");
        case(&format!("title {i}"), &bytes);
    }
}

#[test]
fn long_titles_match() {
    for len in [1023, 1024, 1025, 2046, 2047, 2048, 5000] {
        let mut bytes = b"\x1b]2;".to_vec();
        bytes.resize(bytes.len() + len, b't');
        bytes.extend_from_slice(b"\x07ok");
        case(&format!("title of {len} bytes"), &bytes);
    }
    // A multi-byte character across the 1024-byte cut.
    let mut bytes = b"\x1b]2;".to_vec();
    bytes.resize(bytes.len() + 1023, b't');
    bytes.extend_from_slice("é".as_bytes());
    bytes.extend_from_slice(b"\x07ok");
    case("title cut inside a character", &bytes);
}

#[test]
fn cwd_matches() {
    for (i, seq) in [
        &b"\x1b]7;file://host/tmp\x07"[..],
        b"\x1b]7;file://host/a%20b\x1b\\",
        b"\x1b]7;\x07",
        b"\x1b]9;9;/conemu/dir\x07",
        b"\x1b]1337;CurrentDir=/iterm/dir\x07",
        b"\x1b]7;file://h/one\x07\x1bc",
    ]
    .into_iter()
    .enumerate()
    {
        case(&format!("cwd {i}"), seq);
    }
}

#[test]
fn hyperlinks_match() {
    for (i, seq) in [
        &b"a\x1b]8;;http://x\x07link\x1b]8;;\x07b"[..],
        b"\x1b]8;id=1;http://x\x1b\\ab\x1b]8;;\x1b\\cd",
        // Wraps onto the next row and scrolls.
        b"\x1b]8;;http://long\x07abcdefghijklmnopqrstuvwxyz\r\n\r\n\r\n\r\n\r\nend",
        // Wide characters and a wide character at the right edge.
        b"\x1b]8;;http://w\x07\xe4\xb8\x80\xe4\xb8\x80 abcdefgh\xf0\x9f\x98\x80",
        // A link over a link, ended, then text without one.
        b"\x1b]8;;http://a\x07aa\x1b]8;;http://b\x07bb\x1b]8;;\x07cc",
        // Overwriting linked cells without a link.
        b"\x1b]8;;http://a\x07abcd\x1b]8;;\x07\rxy",
        // Erase, insert and delete with a link open.
        b"\x1b]8;;http://a\x07abcdef\x1b[3D\x1b[K\x1b[2@x\x1b[P",
        b"\x1b]8;;http://a\x07abc\x1b[2J\x1b[Hz",
        // ECH and scroll regions.
        b"\x1b]8;;http://a\x07abcdef\x1b[1;1H\x1b[3X\x1b[2;3r\x1b[3;1Hq\nr\ns",
        // Alternate screen round trips end the link.
        b"\x1b]8;;http://a\x07a\x1b[?1049hb\x1b[?1049lc",
        b"\x1b]8;;http://a\x07a\x1b[?47hb\x1b[?47lc",
        b"\x1b]8;;http://a\x07a\x1b[?1047hb\x1b[?1047lc",
        // Save and restore keep the link; a reset ends it.
        b"\x1b]8;;http://a\x07a\x1b7\x1b]8;;\x07b\x1b8c",
        b"\x1b]8;;http://a\x07a\x1bcb",
        // Malformed: no URI separator, empty URI with an id.
        b"\x1b]8;id=x\x07a",
        b"\x1b]8;id=x;\x07a",
        // Combining marks and VS16 on linked cells.
        b"\x1b]8;;http://a\x07e\xcc\x81\xe2\x9d\xa4\xef\xb8\x8f",
    ]
    .into_iter()
    .enumerate()
    {
        case(&format!("hyperlink {i}"), seq);
    }
}

/// Explicit OSC 8 ids per cell and the link the cursor writes with (the
/// converter reads them through Ghostty's VT formatter).
#[test]
fn hyperlink_ids_and_the_cursor_link_match() {
    for (i, seq) in [
        // Same URI, different ids, then no id.
        &b"\x1b]8;id=a;http://x\x07ab\x1b]8;id=b;http://x\x07cd\x1b]8;;http://x\x07ef"[..],
        // Other params next to the id; the id is case-sensitive.
        b"\x1b]8;foo=1:id=Q:bar=2;http://y\x07ab\x1b]8;id=q;http://y\x07c",
        // The link stays open at the cursor, with and without an id.
        b"\x1b]8;id=open;http://z\x07a",
        b"\x1b]8;;http://z\x07a",
        // Ended: the cursor has none.
        b"\x1b]8;id=k;http://z\x07a\x1b]8;;\x07",
        // Wide characters and a wrap with an id, into scrollback.
        b"\x1b]8;id=w;http://w\x07\xe4\xb8\x80abcdefghij\xe4\xb8\x80\r\n\r\n\r\n\r\n\r\nq",
        // Save and restore bring the link back to the cursor.
        b"\x1b]8;id=s;http://s\x07a\x1b7\x1b]8;;\x07b\x1b8",
        // The alternate screen ends it.
        b"\x1b]8;id=s;http://s\x07a\x1b[?1049hb",
    ]
    .into_iter()
    .enumerate()
    {
        case(&format!("hyperlink id {i}"), seq);
    }
}

#[test]
fn semantic_prompts_match() {
    for (i, seq) in [
        &b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07"[..],
        // A after output starts a fresh line; L too.
        b"out\x1b]133;A\x07$ ",
        b"out\x1b]133;L\x07x",
        // Continuations: explicit k=c/k=s, and implicit on line feed.
        b"\x1b]133;A\x07> one\r\n\x1b]133;A;k=s\x07. two\r\n\x1b]133;B\x07in",
        b"\x1b]133;A\x07$ \x1b]133;B\x07line one\r\nline two\r\nline three",
        // Input ended at the end of the line (I).
        b"\x1b]133;A\x07$ \x1b]133;I\x07cmd\r\noutput",
        // A prompt that wraps.
        b"\x1b]133;A\x07$ a long prompt that wraps\x1b]133;B\x07x",
        // C at column 0 clears the row mark; at x > 0 it does not.
        b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out",
        b"\x1b]133;A\x07$ \x1b]133;B\x07ls\x1b]133;C\x07out",
        // P, N and options.
        b"\x1b]133;P;k=r\x07right",
        b"\x1b]133;N;aid=1;cl=line\x07$ x",
        b"\x1b]9;12\x07$ conemu",
        // Clearing at a prompt keeps the screen in history.
        b"one\r\ntwo\r\n\x1b]133;A\x07$ \x1b[2J",
        b"one\r\ntwo\r\n\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\x1b[2J",
        b"one\r\n\x1b]133;A\x07$ \x1b[H\x1b[2Jx",
        // The alternate screen has no prompt handling.
        b"\x1b[?1049h\x1b]133;A\x07$ \x1b[2J",
        // Reset.
        b"\x1b]133;A\x07$ \x1bcx",
    ]
    .into_iter()
    .enumerate()
    {
        case(&format!("prompt {i}"), seq);
    }
}

#[test]
fn other_oscs_are_ignored_like_ghostty() {
    for (i, seq) in [
        // iTerm2 inline image (Kimbo's app handles these in front of the
        // engine), notifications, progress, mouse shape, kitty, unknown.
        &b"\x1b]1337;File=inline=1:AAAA\x07a"[..],
        b"\x1b]9;hello\x07a",
        b"\x1b]777;notify;title;body\x07a",
        b"\x1b]9;4;1;50\x07a",
        b"\x1b]22;pointer\x07a",
        b"\x1b]99;;hi\x07a",
        b"\x1b]66;s=2;big\x07a",
        b"\x1b]5522;type=read\x07a",
        b"\x1b]12345;whatever\x07a",
        b"\x1b]x\x07a",
        b"\x1b]\x07a",
        b"\x1b]52;c;aGVsbG8=\x07a",
        b"\x1b]52;c;?\x07a",
    ]
    .into_iter()
    .enumerate()
    {
        case(&format!("other osc {i}"), seq);
    }
}

#[test]
fn oversized_oscs_match() {
    // Past Ghostty's fixed buffer (title) and past its allocating limit
    // (clipboard): nothing happens and the text after prints.
    let mut bytes = b"\x1b]2;".to_vec();
    bytes.resize(bytes.len() + 100_000, b'x');
    bytes.extend_from_slice(b"\x07ok");
    case("oversized title", &bytes);
    let mut bytes = b"\x1b]52;c;".to_vec();
    bytes.resize(bytes.len() + 9 * 1024 * 1024, b'A');
    bytes.extend_from_slice(b"\x07ok");
    case("oversized clipboard", &bytes);
    let mut bytes = b"\x1b]8;;http://".to_vec();
    bytes.resize(bytes.len() + 3000, b'a');
    bytes.extend_from_slice(b"\x07link");
    case("oversized hyperlink", &bytes);
}

#[test]
fn dcs_and_apc_match() {
    for (i, seq) in [
        &b"\x1bPAhello\x1b\\a"[..],
        b"\x1bP1000p%begin\x1b\\b",
        b"\x1bP$qm\x1b\\c",
        b"\x1b_Gf=100;AAAA\x1b\\d",
        b"\x1b^private\x1b\\e",
        b"\x1bXsos\x1b\\f",
    ]
    .into_iter()
    .enumerate()
    {
        case(&format!("dcs/apc {i}"), seq);
    }
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02X}")).collect()
}

#[test]
fn dcs_replies_match() {
    for (i, req) in [
        "\x1bP$qm\x1b\\",
        "\x1b[1;2;3;4:3;5;7;8;9;53;38;5;100;48;2;1;2;3m\x1bP$qm\x1b\\",
        "\x1b[31;102m\x1bP$qm\x1b\\",
        "\x1b[3 q\x1bP$q q\x1b\\",
        "\x1bP$q q\x1b\\",
        "\x1b[2;3r\x1bP$qr\x1b\\",
        "\x1bP$qs\x1b\\",
        "\x1b[?69h\x1b[2;7s\x1bP$qs\x1b\\",
        "\x1bP$qz\x1b\\",
        "\x1bP$q\x1b\\",
        "\x1bP$qfoo\x1b\\",
        "\x1bP$q\" q\x1b\\",
    ]
    .into_iter()
    .enumerate()
    {
        reply_case(&format!("DECRQSS {i}"), req.as_bytes());
    }
    let names = [
        "Co", "RGB", "TN", "am", "bce", "colors", "smcup", "rmcup", "kbs", "Smulx", "Setulc", "Ss",
        "Se", "Ms", "kcuu1", "kf1", "kf12", "cup", "setaf", "sitm", "u6", "XM", "fullkbd", "nope",
        "", "xyz",
    ];
    for name in names {
        reply_case(
            &format!("XTGETTCAP {name}"),
            format!("\x1bP+q{}\x1b\\", hex(name)).as_bytes(),
        );
    }
    let all: Vec<String> = names.iter().map(|n| hex(n)).collect();
    reply_case(
        "XTGETTCAP all at once",
        format!("\x1bP+q{}\x1b\\", all.join(";")).as_bytes(),
    );
    reply_case(
        "XTGETTCAP lowercase hex",
        format!("\x1bP+q{}\x1b\\", hex("Co").to_lowercase()).as_bytes(),
    );
    reply_case("XTGETTCAP malformed", b"\x1bP+qWHO;5;GG\x1b\\");
}

/// Prompt marks and links through resizes. libghostty-vt leaves prompt
/// redraw off unless the shell asks with `redraw=`, as kimbo-vt's default
/// `Config` does; these cases cover both.
#[test]
fn prompts_and_links_through_resize_match() {
    let streams: [&[u8]; 6] = [
        b"out\r\n\x1b]133;A\x07$ \x1b]133;B\x07a long command line",
        b"out\r\n\x1b]133;A;redraw=1\x07$ \x1b]133;B\x07a long command line",
        b"out\r\n\x1b]133;A;redraw=last\x07> one\r\n. two\x1b]133;B\x07typed",
        b"out\r\n\x1b]133;A;redraw=1\x07> one\r\n\x1b]133;A;k=s\x07. two\x1b]133;B\x07typed",
        b"\x1b]133;A;redraw=1\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07output here\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ",
        b"\x1b]8;;http://a\x07linked text that wraps\x1b]8;;\x07 plain \x1b]8;id=2;http://b\x07more",
    ];
    let sizes = [(5, 4), (30, 6), (3, 8), (12, 3), (1, 2), (12, 5)];
    for (i, s) in streams.iter().enumerate() {
        let mut steps = vec![Feed(s)];
        for &(c, r) in &sizes {
            steps.push(Resize(c, r));
            steps.push(Feed(b""));
        }
        steps.push(Feed(b"X"));
        differential_steps(&format!("prompt resize {i}"), 12, 5, 1000, &steps);
    }
}

#[test]
fn kitty_color_protocol_matches() {
    for (i, seq) in [
        &b"\x1b]21;5=rgb:ff/00/ff\x1b\\x"[..],
        b"\x1b]21;7=rgb:aa/bb/cc\x1b\\\x1b]21;7=\x1b\\x",
        b"\x1b]21;foreground=rgb:12/34/56;background=aliceblue;cursor=#102030\x07x",
        b"\x1b]21;foreground=red\x07\x1b]21;foreground=\x07x",
        b"\x1b]21;cursor_text=red;visual_bell=;selection_background=blue;256=red;1_0=red\x07x",
        b"\x1b]21;3=rgbi:1.0/1.0/1.0;4= rgb:01/02/03 ;9\x07x",
        b"\x1b]21\x07x",
        b"\x1b]21;\x07x",
    ]
    .into_iter()
    .enumerate()
    {
        case(&format!("kitty color {i}"), seq);
    }
    for (i, req) in [
        "\x1b]21;background=?\x1b\\",
        "\x1b]21;foreground=rgb:12/34/56;2=rgb:aa/bb/cc\x1b\\\x1b]21;foreground=?;background=?;2=?\x1b\\",
        "\x1b]21;cursor=?;selection_background=?;cursor_text=?;255=?\x07",
        "\x1b]21;0=?;0=red;0=?;0=;0=?\x07",
        "\x1b]21;visual_bell=?\x07",
    ]
    .into_iter()
    .enumerate()
    {
        reply_case(&format!("kitty color query {i}"), req.as_bytes());
    }
    // Short items: OSC 21 uses the 2048-byte fixed capture.
    let many = format!("\x1b]21;0=?;{}1=red\x07x", "1;".repeat(524));
    case("kitty color 526 requests", many.as_bytes());
    reply_case("kitty color 526 requests reply", many.as_bytes());
    let too_many = format!("\x1b]21;0=?;{}1=red\x07x", "1;".repeat(525));
    case("kitty color 527 requests", too_many.as_bytes());
    reply_case("kitty color 527 requests reply", too_many.as_bytes());
}
