//! The scrubber: every input here is synthetic. The identity is a made-up
//! user `jdoe` on a made-up machine `jdoe-mbp`.

use vt_record::format::{Frame, Recording};
use vt_record::scrub::{self, mask, Category, Secrets};

fn secrets() -> Secrets {
    let mut s = Secrets::new();
    s.add(Category::User, "jdoe");
    s.add(Category::Home, "/Users/jdoe");
    s.add(Category::Host, "jdoe-mbp");
    s
}

fn width(s: &str) -> usize {
    s.chars()
        .map(|c| kimbo_vt::unicode::width(c) as usize)
        .sum()
}

fn contains(hay: &[u8], needle: &str) -> bool {
    let hay = String::from_utf8_lossy(hay).to_lowercase();
    hay.contains(&needle.to_lowercase())
}

#[test]
fn scrub_keeps_byte_length() {
    let token = format!("ya29.{}", "a0AfB_byC3dE4fG5hI6jK7lM8nO9pQ0rS1tU2vW3xY4z");
    let line = format!("mail jane.roe@example.com, cd /Users/jdoe/src/app, export T={token}\r\n");
    let out = scrub::scrub(line.as_bytes(), &secrets());
    assert_eq!(out.bytes.len(), line.len());
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    assert_eq!(width(&text), width(&line));
    for original in ["jane.roe@example.com", "jdoe", &token[5..]] {
        assert!(
            !contains(&out.bytes, original),
            "{original} left in {text:?}"
        );
    }
    // What is not secret stays.
    assert!(text.starts_with("mail "), "{text}");
    assert!(text.contains("/src/app"), "{text}");
    assert!(text.contains("export T=ya29."), "{text}");
    assert!(text.ends_with("\r\n"));
    let counts = out.report.counts();
    assert_eq!(counts.get(&Category::Email), Some(&1));
    assert_eq!(counts.get(&Category::Home), Some(&1));
    assert_eq!(counts.get(&Category::Token), Some(&1));
}

#[test]
fn scrub_does_not_touch_escape_sequences() {
    // CSI, SGR, OSC titles, cwd, hyperlinks, prompt marks, colour queries,
    // DCS, a clipboard query and plain text, with no secrets in any of it.
    let stream: &[u8] = b"\x1b[?1049h\x1b[2J\x1b[1;1H\x1b[38;2;255;128;0mhi\x1b[0m\
\x1b]0;vim README.md\x07\x1b]2;make test\x1b\\\x1b]133;A\x07$ \x1b]133;B\x07\
\x1b]8;id=1;https://example.com/docs\x1b\\docs\x1b]8;;\x1b\\\
\x1b]11;?\x07\x1b]4;1;rgb:ffff/0000/0000\x07\x1bP$q m\x1b\\\x1b]52;c;?\x07\
\x1b[?2026h\x1b[3;5r\x1b(B\x1b7\x1b8\x1b[>4;1m\x1b[?1049l\r\nplain text 123\r\n";
    let out = scrub::scrub(stream, &secrets());
    assert_eq!(out.bytes, stream);
    assert!(out.report.counts().is_empty());
}

#[test]
fn sequence_structure_survives_secrets_around_it() {
    // Secrets right before, after and between sequences: only text changes.
    let input = b"jdoe\x1b[1;31mjdoe-mbp\x1b[0m:/Users/jdoe\x1b[K\x1b]0;jdoe@jdoe-mbp\x07";
    let out = scrub::scrub(input, &secrets());
    let s = String::from_utf8(out.bytes.clone()).unwrap();
    assert_eq!(out.bytes.len(), input.len());
    assert!(!contains(&out.bytes, "jdoe"), "{s:?}");
    // Every escape sequence is in the same place with the same bytes.
    for (i, (&a, &b)) in input.iter().zip(&out.bytes).enumerate() {
        if a == 0x1b || a == 0x07 || a == b'[' || a == b']' || a == b';' {
            assert_eq!(a, b, "byte {i} changed in {s:?}");
        }
    }
    assert_eq!(&out.bytes[4..11], b"\x1b[1;31m");
    // The home path is one replacement of the same shape.
    assert!(s.contains("\x1b[0m:/xxxxx/xxxx\x1b[K"), "{s:?}");
    assert!(s.contains("\x1b[K\x1b]0;"), "{s:?}");
}

#[test]
fn a_non_ascii_user_keeps_byte_length_and_width() {
    // Precomposed (é, ß), a combining mark (e + U+0301), a wide CJK name
    // and an astral wide character.
    let mut s = Secrets::new();
    s.add(Category::User, "jöße");
    s.add(Category::Name, "Jose\u{301} 山田𠮷");
    s.add(Category::Home, "/Users/jöße");
    let line = "cd /Users/jöße/Projekte; author Jose\u{301} 山田𠮷 <x>\r\n";
    let out = scrub::scrub(line.as_bytes(), &s);
    let text = String::from_utf8(out.bytes.clone()).expect("valid UTF-8 out");
    assert_eq!(out.bytes.len(), line.len());
    assert_eq!(width(&text), width(line), "{text:?}");
    assert_eq!(text.chars().count(), line.chars().count(), "{text:?}");
    // Char by char, each replacement has the byte length and width of the
    // character it replaces.
    for (a, b) in line.chars().zip(text.chars()) {
        assert_eq!(a.len_utf8(), b.len_utf8(), "{a:?} -> {b:?}");
        assert_eq!(
            kimbo_vt::unicode::width(a),
            kimbo_vt::unicode::width(b),
            "{a:?} -> {b:?}"
        );
    }
    for gone in ["jöße", "山田", "𠮷", "Jose\u{301}"] {
        assert!(!text.contains(gone), "{gone} left in {text:?}");
    }
    assert!(text.contains("/Projekte; author "), "{text:?}");
}

#[test]
fn osc_payloads_are_scrubbed_but_not_their_numbers() {
    let input = b"\x1b]7;file://jdoe-mbp.fritz.box/Users/jdoe/src\x07\
\x1b]0;jdoe@jdoe-mbp: ~/src\x07\x1b]2;vim /Users/jdoe/notes.txt\x1b\\\
\x1b]8;;https://example.com/a?key=AIzaSyA1b2C3d4E5f6G7h8I9j0KlMnOpQrStUvW\x1b\\link\x1b]8;;\x1b\\";
    let out = scrub::scrub(input, &secrets());
    let s = String::from_utf8(out.bytes.clone()).unwrap();
    assert_eq!(out.bytes.len(), input.len());
    for gone in ["jdoe", "fritz", "AIzaSyA1b2"] {
        assert!(!contains(&out.bytes, gone), "{gone} left in {s:?}");
    }
    assert!(s.starts_with("\x1b]7;file://"), "{s:?}");
    assert!(s.contains("/src\x07\x1b]0;"), "{s:?}");
    assert!(s.contains("\x07\x1b]2;vim /xxxxx/xxxx/notes.txt"), "{s:?}");
    assert!(
        s.contains("\x1b]8;;https://example.com/a?key=AIza"),
        "{s:?}"
    );
    assert!(s.ends_with("\x1b\\link\x1b]8;;\x1b\\"), "{s:?}");
    // The OSC 7 host is a host even though it is not the detected one.
    assert!(out.report.counts().contains_key(&Category::Host));
}

#[test]
fn an_osc52_clipboard_payload_is_replaced_entirely() {
    // "secret text" in base64, with BEL and with ST.
    let input = b"a\x1b]52;c;c2VjcmV0IHRleHQ=\x07b\x1b]52;p;c2VjcmV0\x1b\\c";
    let out = scrub::scrub(input, &secrets());
    assert_eq!(
        out.bytes,
        b"a\x1b]52;c;AAAAAAAAAAAAAAAA\x07b\x1b]52;p;AAAAAAAA\x1b\\c".to_vec()
    );
    assert_eq!(out.report.counts().get(&Category::Clipboard), Some(&2));
}

#[test]
fn a_literal_split_by_escape_sequences_is_still_found() {
    // Syntax highlighting and autosuggestions colour parts of a word.
    let input = b"cd /Users/jd\x1b[38;5;8mo\x1b[39me\x1b[1D/x";
    let out = scrub::scrub(input, &secrets());
    let s = String::from_utf8_lossy(&out.bytes).to_string();
    assert_eq!(out.bytes.len(), input.len());
    assert!(s.contains("\x1b[38;5;8m"), "{s:?}");
    assert!(s.contains("\x1b[39m"), "{s:?}");
    assert!(s.contains("\x1b[1D/x"), "{s:?}");
    let text: String = s.replace("\x1b[38;5;8m", "").replace("\x1b[39m", "");
    assert!(!text.contains("jdoe"), "{s:?}");
}

#[test]
fn matching_ignores_ascii_case() {
    let out = scrub::scrub(b"JDOE-MBP and Jdoe", &secrets());
    assert!(!contains(&out.bytes, "jdoe"), "{:?}", out.bytes);
}

#[test]
fn tokens_and_project_ids_are_found_by_shape() {
    let ghp = "ghp_0123456789abcdefABCDEF0123456789abcd";
    let sk = "sk-ant-api03-AbCdEf0123456789GhIjKl0123456789MnOpQr";
    let hex = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    let b64 = "Zm9vYmFyQmF6UXV4MTIzNDU2Nzg5MEFiQ2RFZkdoSWo";
    let input = format!(
        "{ghp} {sk}\r\nsha256 {hex}\r\n{b64}\r\ngcloud --project=acme-prod-4821 x\r\n\
projects/acme-dev-77/locations\r\nNow using project acme-web-9x.\r\n"
    );
    let out = scrub::scrub(input.as_bytes(), &secrets());
    let s = String::from_utf8(out.bytes.clone()).unwrap();
    assert_eq!(s.len(), input.len());
    for gone in [
        &ghp[4..],
        &sk[3..],
        hex,
        b64,
        "acme-prod-4821",
        "acme-dev-77",
        "acme-web-9x",
    ] {
        assert!(!s.contains(gone), "{gone} left in {s:?}");
    }
    assert!(s.contains("ghp_"), "{s:?}");
    assert!(s.contains("gcloud --project="), "{s:?}");
    assert!(s.contains("projects/"), "{s:?}");
    assert!(out.report.counts()[&Category::Project] >= 3);
}

#[test]
fn ordinary_text_is_left_alone() {
    // Paths, package names, short hashes, versions and English.
    let input = "node_modules/@scope/some-long-package-name-with-dashes-v2/index.js \
a1b2c3d v1.2.3-beta.4 the task-list is done, ask-me later\r\n";
    let out = scrub::scrub(input.as_bytes(), &secrets());
    assert_eq!(String::from_utf8(out.bytes).unwrap(), input);
}

#[test]
fn extra_literals_are_replaced() {
    let mut s = secrets();
    s.add(Category::Extra, "Project Kestrel");
    let out = scrub::scrub(b"Deploying project kestrel now", &s);
    assert!(!contains(&out.bytes, "kestrel"), "{:?}", out.bytes);
    assert_eq!(out.report.counts().get(&Category::Extra), Some(&1));
}

#[test]
fn the_self_check_finds_what_was_not_scrubbed() {
    let s = secrets();
    assert!(scrub::remaining(b"all clean", &s).is_empty());
    let left = scrub::remaining(b"x JDoe y", &s);
    assert_eq!(left, vec![(Category::User, "jdoe".to_string())]);
    // Hidden between escape sequences counts too.
    assert!(!scrub::remaining(b"jd\x1b[1moe", &s).is_empty());
    // And so does a literal inside a sequence the scrubber does not touch.
    let mut digits = Secrets::new();
    digits.add(Category::Extra, "4242");
    assert!(!scrub::remaining(b"\x1b[4242m", &digits).is_empty());
    let out = scrub::scrub(b"\x1b[4242m", &digits);
    assert_eq!(out.bytes, b"\x1b[4242m");
}

#[test]
fn a_secret_split_across_frames_is_scrubbed_and_frames_keep_their_lengths() {
    let rec = Recording {
        cols: 80,
        rows: 24,
        frames: vec![
            Frame::Output(b"cd /Users/jd".to_vec()),
            Frame::Resize(100, 30),
            Frame::Output(b"oe/src\r\n\x1b]0;jd".to_vec()),
            Frame::Output(b"oe\x07".to_vec()),
        ],
    };
    let (out, report) = scrub::scrub_recording(&rec, &secrets());
    assert_eq!((out.cols, out.rows), (80, 24));
    assert_eq!(out.frames.len(), rec.frames.len());
    let mut all = Vec::new();
    for (a, b) in rec.frames.iter().zip(&out.frames) {
        match (a, b) {
            (Frame::Output(a), Frame::Output(b)) => {
                assert_eq!(a.len(), b.len());
                all.extend_from_slice(b);
            }
            (Frame::Resize(..), Frame::Resize(..)) => assert_eq!(a, b),
            _ => panic!("frame kinds changed"),
        }
    }
    assert!(
        !contains(&all, "jdoe"),
        "{:?}",
        String::from_utf8_lossy(&all)
    );
    assert!(report.counts()[&Category::Home] >= 1);
    assert!(report.counts()[&Category::User] >= 1);
}

#[test]
fn originals_are_masked_for_review() {
    assert_eq!(mask("jdoetest"), "j***t");
    assert_eq!(mask("ab"), "**");
    assert_eq!(mask("a"), "*");
    assert_eq!(mask("jöße"), "j***e");
}

#[test]
fn the_summary_lists_categories_and_at_most_20_masked_originals() {
    let mut s = secrets();
    let mut input = String::from("jdoe /Users/jdoe ");
    for i in 0..30 {
        let lit = format!("extra{i:02}word");
        s.add(Category::Extra, &lit);
        input.push_str(&lit);
        input.push(' ');
    }
    let out = scrub::scrub(input.as_bytes(), &s);
    let summary = out.report.summary();
    assert!(summary.contains("user: 1"), "{summary}");
    assert!(summary.contains("home: 1"), "{summary}");
    assert!(summary.contains("extra: 30"), "{summary}");
    assert!(summary.contains("j***e"), "{summary}");
    // No original appears in the summary.
    assert!(!summary.contains("jdoe"), "{summary}");
    assert!(!summary.contains("extra00word"), "{summary}");
    let listed = summary.lines().filter(|l| l.contains("***")).count();
    assert_eq!(listed, 20, "{summary}");
    assert_eq!(out.report.originals().len(), 32);
}

/// A longer made-up identity, so cut-off parts of it are still long.
fn long_secrets() -> Secrets {
    let mut s = Secrets::new();
    s.add(Category::User, "jdoeexample");
    s.add(Category::Home, "/Users/jdoeexample");
    s.add(Category::Host, "Jdoes-MacBook-Pro");
    s.add(Category::Name, "Jane Doeson");
    s
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn a_literal_cut_off_by_a_fixed_width_column_is_replaced() {
    // htop cuts a long user name to its USER column.
    let input =
        b"  PID USER      PRI  NI\r\n 4242 jdoeexamp  17   0 x\r\n 4243 jdoeexamp  17   0 y\r\n";
    let s = long_secrets();
    assert!(
        !scrub::remaining(input, &s).is_empty(),
        "the self-check must see the cut-off name"
    );
    let out = scrub::scrub(input, &s);
    let text = lossy(&out.bytes);
    assert_eq!(out.bytes.len(), input.len());
    assert!(!contains(&out.bytes, "jdoe"), "{text:?}");
    assert!(
        text.contains("  PID USER      PRI  NI\r\n 4242 "),
        "{text:?}"
    );
    assert!(scrub::remaining(&out.bytes, &s).is_empty(), "{text:?}");
}

#[test]
fn a_partly_typed_literal_redrawn_by_the_shell_is_replaced() {
    // zsh-syntax-highlighting: the typed part, backspaces, and a redraw in
    // another style.
    let mut input = b"cd /Users/jdoeexa".to_vec();
    input.extend(std::iter::repeat_n(b'\x08', 14));
    input.extend_from_slice(b"\x1b[4m/Users/jdoeexam\x1b[24m");
    let s = long_secrets();
    assert!(!scrub::remaining(&input, &s).is_empty());
    let out = scrub::scrub(&input, &s);
    let text = lossy(&out.bytes);
    assert_eq!(out.bytes.len(), input.len());
    assert!(!contains(&out.bytes, "jdoe"), "{text:?}");
    assert!(text.contains("\x1b[4m/"), "{text:?}");
    assert!(text.ends_with("\x1b[24m"), "{text:?}");
    assert!(scrub::remaining(&out.bytes, &s).is_empty(), "{text:?}");
}

#[test]
fn a_hard_wrapped_literal_is_replaced_on_both_rows() {
    let s = long_secrets();
    for input in [
        // A plain hard wrap with a gutter.
        &b"| /Users/jdoeexa\r\n| mple/src/main.rs"[..],
        // Ink: a box with padding and borders on both rows.
        "\u{2502} /Users/jdoeexa \u{2502}\r\n\u{2502} mple/src      \u{2502}".as_bytes(),
        // ratatui: the next row is reached by a cursor move, not CR LF.
        b"\x1b[3;3H/Users/jdoeex\x1b[4;3Hample/src",
        // Wrapped after only three characters.
        b"  jdo\r\n  eexample is here",
    ] {
        assert!(
            !scrub::remaining(input, &s).is_empty(),
            "self-check misses {:?}",
            lossy(input)
        );
        let out = scrub::scrub(input, &s);
        let text = lossy(&out.bytes);
        assert_eq!(out.bytes.len(), input.len());
        for gone in ["jdo", "mple", "ample", "eexample"] {
            assert!(!contains(&out.bytes, gone), "{gone} left in {text:?}");
        }
        assert!(scrub::remaining(&out.bytes, &s).is_empty(), "{text:?}");
    }
}

#[test]
fn public_path_parts_and_short_words_are_left() {
    // `Users` (a public folder name), `MacBook` and `Pro` (generic host
    // name words) and words under four letters are not personal.
    let input = b"ls /Users/other /Users\r\na MacBook Pro, Jan\r\n";
    let out = scrub::scrub(input, &long_secrets());
    assert_eq!(lossy(&out.bytes), lossy(input));
}

#[test]
fn more_token_shapes_are_found() {
    let input = "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE ASIAY34FZKBOKMUTVV7A\r\n\
Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U\r\n\
stripe sk_live_51HabcdefGHIJKLmnop rk_test_51HabcdefGHIJKLmnop\r\n";
    let out = scrub::scrub(input.as_bytes(), &secrets());
    let text = lossy(&out.bytes);
    assert_eq!(text.len(), input.len());
    for gone in [
        "IOSFODNN7EXAMPLE",
        "Y34FZKBOKMUTVV7A",
        "hbGciOiJIUzI1NiJ9",
        "dozjgNryP4J3",
        "51HabcdefGHIJKLmnop",
    ] {
        assert!(!text.contains(gone), "{gone} left in {text:?}");
    }
    assert!(text.contains("AWS_ACCESS_KEY_ID=AKIA"), "{text:?}");
}

#[test]
fn the_account_in_a_git_hosting_url_is_replaced() {
    let input = "origin  git@github.com:octo-person/secret-client-repo.git (fetch)\r\n\
origin  https://gitlab.com/octo-person/secret-client-repo (push)\r\n\
see https://bitbucket.org/octo-person/other\r\n";
    let out = scrub::scrub(input.as_bytes(), &secrets());
    let text = lossy(&out.bytes);
    assert_eq!(text.len(), input.len());
    for gone in ["octo-person", "secret-client-repo", "other"] {
        assert!(!text.contains(gone), "{gone} left in {text:?}");
    }
    assert!(text.contains("git@github.com:"), "{text:?}");
    assert!(text.contains("https://gitlab.com/"), "{text:?}");
    assert!(text.contains(".git (fetch)"), "{text:?}");
}

#[test]
fn ip_addresses_are_replaced_except_loopback_and_any() {
    let input = "inet 192.0.2.107 netmask 0xffffff00 peer 10.0.0.2\r\n\
listening on 127.0.0.1:8080 and 0.0.0.0:22\r\n\
inet6 fe80::1c2b:3d4e:5f60:7182%en0 and 2001:db8:85a3::8a2e:370:7334, lo ::1\r\n\
ether a4:83:e7:1f:2b:9c\r\n\
std::io::Read at 10:42:01, v1.2.3\r\n";
    let out = scrub::scrub(input.as_bytes(), &secrets());
    let text = lossy(&out.bytes);
    assert_eq!(text.len(), input.len());
    for gone in [
        "192.0.2.107",
        "10.0.0.2",
        "1c2b:3d4e",
        "2001:db8",
        "8a2e:370",
        "a4:83:e7",
    ] {
        assert!(!text.contains(gone), "{gone} left in {text:?}");
    }
    for kept in [
        "127.0.0.1:8080",
        "0.0.0.0:22",
        "lo ::1",
        "std::io::Read at 10:42:01, v1.2.3",
    ] {
        assert!(text.contains(kept), "{kept} changed in {text:?}");
    }
}

#[test]
fn percent_encoded_literals_in_uris_are_replaced() {
    let mut s = long_secrets();
    s.add(Category::User, "jöße");
    let input =
        b"\x1b]7;file://h/Users/j%64oeexample/x\x07\x1b]7;file://h/Users/j%C3%B6%C3%9Fe\x07\
\x1b]8;;file:///home/Jane%20Doeson/cv.pdf\x1b\\cv\x1b]8;;\x1b\\";
    assert!(!scrub::remaining(input, &s).is_empty());
    let out = scrub::scrub(input, &s);
    let text = lossy(&out.bytes);
    assert_eq!(out.bytes.len(), input.len());
    assert!(scrub::remaining(&out.bytes, &s).is_empty(), "{text:?}");
    for gone in ["%64oe", "%C3%B6", "Jane%20Doeson"] {
        assert!(!text.contains(gone), "{gone} left in {text:?}");
    }
    assert!(text.starts_with("\x1b]7;file://"), "{text:?}");
    assert!(text.ends_with("\x1b\\cv\x1b]8;;\x1b\\"), "{text:?}");
}

/// The cursor column after `bytes`, as kimbo-vt prints them.
fn cursor_x(bytes: &[u8]) -> u16 {
    let mut t = kimbo_vt::Terminal::new(80, 4, kimbo_vt::Config::default());
    t.feed(bytes);
    t.cursor().x
}

#[test]
fn emoji_sequences_keep_their_width() {
    // VS16 widens a narrow emoji base, ZWJ joins two wide emoji into one
    // wide cluster: a replacement must print as wide as the original.
    let mut s = Secrets::new();
    s.add(Category::Name, "zoe\u{263a}\u{fe0f}");
    s.add(Category::Extra, "dev\u{1f469}\u{200d}\u{1f4bb}");
    for line in [
        "hi zoe\u{263a}\u{fe0f}!",
        "by dev\u{1f469}\u{200d}\u{1f4bb} ok",
    ] {
        let out = scrub::scrub(line.as_bytes(), &s);
        let text = String::from_utf8(out.bytes.clone()).expect("valid UTF-8");
        assert_eq!(text.len(), line.len(), "{text:?}");
        assert_eq!(cursor_x(&out.bytes), cursor_x(line.as_bytes()), "{text:?}");
        assert!(!text.contains("zoe") && !text.contains("dev"), "{text:?}");
        assert!(
            !text.contains('\u{263a}') && !text.contains('\u{1f469}'),
            "{text:?}"
        );
    }
}

#[test]
fn project_ids_in_firebase_and_app_engine_host_names_are_replaced() {
    let input =
        "Hosting URL: https://acme-web-4821.web.app and https://other-proj-77.firebaseapp.com\r\n\
db https://acme-rtdb-11.firebaseio.com, app https://acme-gae-5.appspot.com\r\n";
    let out = scrub::scrub(input.as_bytes(), &secrets());
    let text = lossy(&out.bytes);
    assert_eq!(text.len(), input.len());
    for gone in [
        "acme-web-4821",
        "other-proj-77",
        "acme-rtdb-11",
        "acme-gae-5",
    ] {
        assert!(!text.contains(gone), "{gone} left in {text:?}");
    }
    assert!(text.contains(".web.app and https://"), "{text:?}");
}

// Ruling R21: the self-check judges the screen.

use scrub::screen_check;

/// One output chunk, no resize (a resize makes the screen check rescan
/// everything, which would hide a miss in its incremental scan).
fn rec(bytes: &[u8]) -> Recording {
    Recording {
        cols: 80,
        rows: 24,
        frames: vec![Frame::Output(bytes.to_vec())],
    }
}

/// zsh-autosuggestions: every key prints the typed character, then the
/// rest of the suggestion in grey, then moves the cursor back over it.
fn autosuggest(prefix: &str, typed: &str) -> Vec<u8> {
    let mut out = prefix.as_bytes().to_vec();
    let chars: Vec<char> = typed.chars().collect();
    for i in 0..chars.len() {
        out.extend(chars[i].to_string().as_bytes());
        let rest: String = chars[i + 1..].iter().collect();
        if !rest.is_empty() {
            out.extend(format!("\x1b[90m{rest}\x1b[39m\x1b[{}D", rest.chars().count()).as_bytes());
        }
    }
    out.extend(b"\r\n");
    out
}

/// The shapes the re-review found: text placed by cursor moves, typos and
/// backspaces, per-key redraws, quote markers and wide padding.
fn screen_shapes() -> Vec<(&'static str, Vec<u8>)> {
    let wide_pad = format!(
        "\u{2502} /Users/jdoeexa{}\u{2502}\r\n\u{2502} mple/src",
        " ".repeat(30)
    );
    vec![
        (
            "cursor move after a cut column",
            b" 4242 jdoeexamp\x1b[2C17\r\n".to_vec(),
        ),
        (
            "CUP-addressed column",
            b"\x1b[5;7Hjdoeexamp\x1b[5;17H17".to_vec(),
        ),
        (
            "typo then backspace",
            b"cd /Users/jdoeexx\x08 \x08ample/src\r\n".to_vec(),
        ),
        (
            "typo then backspace and EL",
            b"cd /Users/jdoeexx\x08\x1b[Kample/src\r\n".to_vec(),
        ),
        (
            "per-key autosuggest redraw",
            autosuggest("% cd /Users/", "jdoeexample/proj"),
        ),
        (
            "quote marker wrap",
            b"> /Users/jdoeexa\r\n> mple/src\r\n".to_vec(),
        ),
        ("wide padding wrap", wide_pad.into_bytes()),
    ]
}

#[test]
fn the_screen_check_sees_what_a_weak_scrub_leaves() {
    let s = long_secrets();
    // A weakened scrubber: the same strings, but treated as project ids
    // (whole matches only, no pieces).
    let mut weak = Secrets::new();
    for (_, l) in s.literals() {
        weak.add(Category::Project, l);
    }
    for (name, bytes) in screen_shapes() {
        let r = rec(&bytes);
        // Nothing scrubbed: the screen check fails.
        let hits = screen_check(&r, &s);
        assert!(!hits.is_empty(), "{name}: unscrubbed text not seen");
        assert_eq!(hits[0].frame, 0, "{name}");
        let (weakened, _) = scrub::scrub_recording(&r, &weak);
        if name != "quote marker wrap" && name != "wide padding wrap" {
            assert!(
                !screen_check(&weakened, &s).is_empty(),
                "{name}: the weakened scrub was not caught"
            );
        }
    }
}

#[test]
fn no_piece_of_four_characters_is_left_on_screen() {
    let s = long_secrets();
    for (name, bytes) in screen_shapes() {
        let r = rec(&bytes);
        let (out, _) = scrub::scrub_recording(&r, &s);
        let hits = screen_check(&out, &s);
        assert!(hits.is_empty(), "{name}: {:?}", hits);
        assert!(
            scrub::remaining(&scrub_bytes(&out), &s).is_empty(),
            "{name}"
        );
    }
}

fn scrub_bytes(r: &Recording) -> Vec<u8> {
    let mut all = Vec::new();
    for f in &r.frames {
        if let Frame::Output(b) = f {
            all.extend_from_slice(b);
        }
    }
    all
}

#[test]
fn the_screen_check_reads_scrollback_titles_and_wrapped_rows() {
    let s = long_secrets();
    // A burst that scrolls the name far into scrollback within one frame,
    // a soft wrap that splits it, and a window title.
    let mut burst = b"jdoeexample\r\n".to_vec();
    for i in 0..100 {
        burst.extend(format!("line {i}\r\n").as_bytes());
    }
    // 77 + 3 columns: `jdo` ends row 0, `e` starts row 1.
    let mut soft = vec![b'a'; 77];
    soft.extend(b"jdoe x");
    for bytes in [burst, soft, b"\x1b]0;~/x jdoee\x07".to_vec()] {
        assert!(
            !screen_check(&rec(&bytes), &s).is_empty(),
            "{:?}",
            lossy(&bytes)
        );
    }
    // A clean recording passes.
    assert!(screen_check(&rec(b"hello world\r\n"), &s).is_empty());
}

#[test]
fn an_ip_address_before_a_full_stop_is_replaced() {
    let input = b"Connection closed by 192.168.1.20.\r\nv1.2.3.4.5 stays\r\n";
    let out = scrub::scrub(input, &secrets());
    let text = lossy(&out.bytes);
    assert!(!text.contains("192.168"), "{text:?}");
    assert!(text.contains("by xxx.xxx.x.xx.\r\n"), "{text:?}");
    assert!(text.contains("v1.2.3.4.5 stays"), "{text:?}");
}

#[test]
fn the_gh_auth_status_account_is_replaced_everywhere() {
    let input =
        "github.com\r\n  \u{2713} Logged in to github.com account octo-person (keyring)\r\n\
  Logged in to github.com as octo-person\r\nhello octo-person\r\n";
    let out = scrub::scrub(input.as_bytes(), &secrets());
    let text = lossy(&out.bytes);
    assert!(!text.contains("octo"), "{text:?}");
    assert!(
        text.contains("Logged in to github.com account "),
        "{text:?}"
    );
    assert!(
        out.report.counts()[&Category::Account] >= 3,
        "{:?}",
        out.report.counts()
    );
}

#[test]
fn a_key_is_still_a_key_when_it_holds_a_piece_of_a_name() {
    // `EXAMPLE` is a piece of the user name `jdoeexample`.
    let input = b"aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\r\n";
    let out = scrub::scrub(input, &long_secrets());
    let text = lossy(&out.bytes);
    assert!(!text.contains("wJalrXUtnFEMI"), "{text:?}");
    assert!(!text.contains("bPxRfiCY"), "{text:?}");
}

#[test]
fn the_screen_check_after_a_resize_still_sees_everything() {
    let s = long_secrets();
    let r = Recording {
        cols: 80,
        rows: 24,
        frames: vec![
            Frame::Output(b"x jdoeexample\r\n".to_vec()),
            Frame::Resize(70, 24),
        ],
    };
    let hits = screen_check(&r, &s);
    assert!(hits.iter().any(|h| h.frame == 1), "{hits:?}");
}

// Ruling R23: rows edited after they were scanned, short-word and public
// names, overstrike.

fn out(b: &[u8]) -> Frame {
    Frame::Output(b.to_vec())
}

fn user(name: &str) -> Secrets {
    let mut s = Secrets::new();
    s.add(Category::User, name);
    s
}

/// Everything on the final screen (scrollback and active rows, soft
/// wrapped rows joined) and the title, ASCII-lowercased.
fn final_screen(r: &Recording) -> String {
    let mut t = kimbo_vt::Terminal::new(r.cols, r.rows, kimbo_vt::Config::default());
    for f in &r.frames {
        match f {
            Frame::Output(b) => t.feed(b),
            Frame::Resize(c, rows) => t.resize(*c, *rows),
        }
    }
    let mut all = String::new();
    let mut y = 0;
    while let Some(id) = t.row_id_at(y) {
        let row = t.row_text(id).unwrap();
        all.push_str(&row.text);
        if !row.soft_wrapped {
            all.push('\n');
        }
        y += 1;
    }
    all.push_str(t.title());
    all.to_ascii_lowercase()
}

/// Every four-character window of `lit` (and `lit` itself).
fn windows(lit: &str) -> Vec<String> {
    let c: Vec<char> = lit.to_ascii_lowercase().chars().collect();
    let mut w: Vec<String> = c.windows(4).map(|w| w.iter().collect()).collect();
    w.push(c.iter().collect());
    w
}

fn r23_cases() -> Vec<(&'static str, Secrets, Vec<Frame>, &'static str)> {
    let mut a1 = b"\x1b[1;7He\x1b[24;1H".to_vec();
    a1.extend(b"\r\n".repeat(30));
    let mut b0 = b"\x1b[24;1H".to_vec();
    b0.extend(vec![b'a'; 77]);
    b0.extend(b"jdoQ");
    b0.extend(b"\r\n".repeat(23));
    let mut c1 =
        b"AUTHOR j\x08jd\x08do\x08oe\x08ee\x08ex\x08xa\x08am\x08mp\x08pl\x08le\x08e\r\n".to_vec();
    c1.extend(b"more text\r\n".repeat(40));
    let keys: Vec<Frame> = [
        &b"% cd /Users/"[..],
        b"j",
        b"a",
        b"n",
        b".",
        b"x",
        b"\x08 \x08",
        b"l",
        b"i",
        b"\r\n",
    ]
    .iter()
    .map(|k| out(k))
    .collect();
    let mut host = Secrets::new();
    host.add(Category::Host, "MacBook-Pro-7");
    vec![
        (
            "A: a row edited and scrolled off in the same chunk",
            user("jdoe"),
            vec![out(b"\x1b[Hxx jdoa\r\n"), out(&a1)],
            "jdoe",
        ),
        (
            "B: a wrap continuation written after the first row scrolled",
            user("jdoe"),
            vec![out(&b0), out(b"\x1b[1;1He")],
            "jdoe",
        ),
        (
            "C: man-style bold overstrike on the cursor row of a burst",
            user("jdoeexample"),
            vec![out(b"% man x\r\n"), out(&c1)],
            "jdoeexample",
        ),
        (
            "D: jan.li typed key by key with a typo",
            user("jan.li"),
            keys,
            "jan.li",
        ),
        (
            "D2: jan.li cut by a column and a cursor move",
            user("jan.li"),
            vec![out(b" 4242 jan.l\x1b[2C17\r\n")],
            "jan.li",
        ),
        (
            "E: j_doe with a typo",
            user("j_doe"),
            vec![out(b"cd /Users/j_dx\x08 \x08oe\r\n")],
            "j_doe",
        ),
        (
            "F: a user named like a public word, with a typo",
            user("mini"),
            vec![out(b"cd /Users/minx\x08 \x08i\r\n")],
            "mini",
        ),
        (
            "host MacBook-Pro-7",
            host,
            vec![out(
                b"\x1b]0;me@MacBook-Pro-7\x07% ssh MacBook-Pr\x08\x1b[Ko-7\r\n",
            )],
            "MacBook-Pro-7",
        ),
    ]
}

#[test]
fn r23_scrubbed_screens_are_clean() {
    for (name, s, frames, lit) in r23_cases() {
        let r = Recording {
            cols: 80,
            rows: 24,
            frames,
        };
        let (scrubbed, report) = scrub::scrub_recording(&r, &s);
        let hits = screen_check(&scrubbed, &s);
        if name.starts_with("A:") || name.starts_with("B:") {
            // The last letter arrives by itself at a cursor address, after
            // the rest of the name was printed: no byte rule can tie them
            // together, so the scrub must fail loudly on the screen check.
            assert!(!hits.is_empty(), "{name}: the screen check passed");
            continue;
        }
        assert!(hits.is_empty(), "{name}: {hits:?}");
        let screen = final_screen(&scrubbed);
        for w in windows(lit) {
            assert!(!screen.contains(&w), "{name}: {w:?} on screen: {screen:?}");
        }
        assert!(!report.counts().is_empty(), "{name}");
    }
}

#[test]
fn r23_a_weakened_scrub_is_caught_without_a_resize() {
    for (name, s, frames, lit) in r23_cases() {
        let r = Recording {
            cols: 80,
            rows: 24,
            frames,
        };
        // Weakest: nothing scrubbed.
        let hits = screen_check(&r, &s);
        assert!(!hits.is_empty(), "{name}: the unscrubbed screen passed");
        // Weakened: the same literal as a whole-match-only project id.
        let mut weak = Secrets::new();
        weak.add(Category::Project, lit);
        let (weakened, _) = scrub::scrub_recording(&r, &weak);
        let screen = final_screen(&weakened);
        let visible = windows(lit).iter().any(|w| screen.contains(w));
        if visible {
            assert!(
                !screen_check(&weakened, &s).is_empty(),
                "{name}: the weakened scrub left {screen:?} and passed"
            );
        }
    }
}
