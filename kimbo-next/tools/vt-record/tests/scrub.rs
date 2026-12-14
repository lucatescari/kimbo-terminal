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
    assert!(s.contains("\x1b[0m:/homex/xxxx\x1b[K"), "{s:?}");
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
    assert!(s.contains("\x07\x1b]2;vim /homex/xxxx/notes.txt"), "{s:?}");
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
