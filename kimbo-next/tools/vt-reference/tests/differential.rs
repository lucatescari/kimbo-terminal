//! Differential cases: the same bytes through kimbo-vt and Ghostty
//! (libghostty-vt), compared cell by cell. Later tasks add their cases here
//! with `differential_case`.

use vt_reference::{
    compare, compare_dumps, compare_dumps_at_limit, differential_case, ghostty_dump, kimbo_dump,
};

#[test]
fn plain_text_matches() {
    differential_case("plain text", 20, 5, b"hello world");
    differential_case("crlf and scrollback", 5, 2, b"1\r\n2\r\n3");
    differential_case("lines", 10, 4, b"one\r\ntwo\r\n\r\nfour\r\nfive\r\nsix");
    assert_eq!(compare(20, 5, b"hello world"), Ok(()));
}

#[test]
fn wrap_matches() {
    differential_case("wrap", 5, 3, b"abcdefg");
    differential_case("wrap exactly at the edge", 5, 3, b"abcde");
    differential_case("wrap then newline", 5, 3, b"abcde\r\nf");
    differential_case("wrap into scrollback", 4, 2, b"aaaabbbbccccdddd");
}

#[test]
fn sgr_matches() {
    let params = [
        "1",
        "3",
        "7",
        "1;2;22",
        "1;3;23",
        "7;27",
        "4",
        "4;24",
        "1;4;31;42;0",
        "",
        "30",
        "37",
        "31;39",
        "40",
        "47",
        "41;49",
        "90",
        "97",
        "100",
        "107",
        "38;5;208",
        "48;5;17",
        "38;2;1;2;3",
        "48;2;4;5;6",
        "38;2;1;2;3;48;5;9;1",
        "38:2:1:2:3",
        "38:2::1:2:3",
        "4:3",
        "1000;1",
        "38;2;1",
        "7:1:1;3",
    ];
    for p in params {
        let bytes = format!("\x1b[{p}mX");
        differential_case(&format!("sgr {p:?}"), 4, 1, bytes.as_bytes());
    }
    differential_case("private sgr", 4, 1, b"\x1b[>4mX");
    // Erase and scroll with a coloured pen: blank cells carry only the
    // background.
    differential_case("erase with bg", 6, 3, b"\x1b[1;41mab\x1b[K\r\n\x1b[44m\n\n");
}

#[test]
fn reference_sees_a_real_difference() {
    // Ghostty moves the cursor; kimbo-vt is fed nothing. If the harness
    // compared nothing, or compared Ghostty with itself, this would pass.
    let ghostty = ghostty_dump(10, 10, 100, b"\x1b[5;5H");
    let kimbo = kimbo_dump(10, 10, 100, b"");
    let diffs = compare_dumps(&kimbo, &ghostty).expect_err("the cursor differs");
    assert!(
        diffs.iter().any(|d| d.starts_with("cursor:")
            && d.contains("x: 0, y: 0")
            && d.contains("x: 4, y: 4")),
        "{diffs:?}"
    );
    // A cell difference is seen as well, not only the cursor.
    let ghostty = ghostty_dump(10, 10, 100, b"ab");
    let kimbo = kimbo_dump(10, 10, 100, b"ac");
    let diffs = compare_dumps(&kimbo, &ghostty).expect_err("the text differs");
    assert!(
        diffs.contains(&r#"row 0 col 1: text kimbo="c" ghostty="b""#.to_string()),
        "{diffs:?}"
    );
    // And a style difference.
    let ghostty = ghostty_dump(10, 10, 100, b"\x1b[1;48;5;3mX\x1b[K");
    let kimbo = kimbo_dump(10, 10, 100, b"\x1b[48;5;3mX\x1b[K");
    let diffs = compare_dumps(&kimbo, &ghostty).expect_err("bold differs");
    assert_eq!(
        diffs[1..],
        ["row 0 col 0: flags kimbo=StyleFlags(0x0) ghostty=StyleFlags(BOLD)"],
        "{diffs:?}"
    );
}

#[test]
fn scrollback_past_the_limit_compares_the_rows_both_kept() {
    // Past the limit kimbo-vt keeps exactly 10_000 lines. Ghostty removes
    // whole pages once the history is over the limit, so it keeps fewer
    // (here about half: at 8 columns one of its pages holds ~5000 rows).
    // compare() checks the newest rows both engines kept.
    let mut bytes = Vec::new();
    for i in 0..10_300 {
        bytes.extend_from_slice(format!("{i}\r\n").as_bytes());
    }
    let kimbo = kimbo_dump(8, 3, 10_000, &bytes);
    let ghostty = ghostty_dump(8, 3, 10_000, &bytes);
    assert_eq!(kimbo.scrollback.len(), 10_000);
    assert!(
        ghostty.scrollback.len() < 10_000,
        "{}",
        ghostty.scrollback.len()
    );
    assert!(
        ghostty.scrollback.len() > 1_000,
        "{}",
        ghostty.scrollback.len()
    );
    assert_eq!(compare(8, 3, &bytes), Ok(()));
    // The trimmed comparison still sees a difference in the kept rows.
    let mut changed = ghostty.clone();
    changed.scrollback.last_mut().unwrap().cells[0].text = "z".into();
    assert!(compare_dumps_at_limit(&kimbo, &changed, 10_000).is_err());
    let mut changed = ghostty.clone();
    changed.scrollback[0].cells[0].text = "z".into();
    assert!(
        compare_dumps_at_limit(&kimbo, &changed, 10_000).is_err(),
        "oldest kept row too"
    );
    // Without the limit allowance the length difference is reported.
    assert!(compare_dumps(&kimbo, &ghostty).is_err());
}

#[test]
fn reference_is_ghostty_vt_1_0_2() {
    assert_eq!(vt_reference::ghostty_version(), "1.0.2");
}

#[test]
fn history_length_differences_are_reported() {
    // Below the limit both engines keep every line, so a length difference
    // is a real one: lost history, or history CSI 3 J failed to clear.
    let lines = b"a\r\n".repeat(5);
    let cleared = [lines.as_slice(), b"\x1b[3J"].concat();
    let kept = kimbo_dump(5, 2, 10_000, &lines);
    let gone = ghostty_dump(5, 2, 10_000, &cleared);
    assert_eq!((kept.scrollback.len(), gone.scrollback.len()), (4, 0));
    let diffs = compare_dumps(&kept, &gone).expect_err("kimbo-vt kept history");
    assert!(
        diffs.contains(&"scrollback rows: kimbo=4 ghostty=0".to_string()),
        "{diffs:?}"
    );
    // And the other way round: kimbo-vt lost history Ghostty kept.
    let lost = kimbo_dump(5, 2, 10_000, &cleared);
    let had = ghostty_dump(5, 2, 10_000, &lines);
    assert!(compare_dumps(&lost, &had).is_err());
}

#[test]
fn pending_differences_are_listed() {
    // Every entry of differences.toml is re-run. Pending entries pass but are
    // listed for the owner's batch review (Task 17 counts them); an entry
    // whose case no longer differs, or differs in other ways, fails.
    match vt_reference::check_differences() {
        Ok(pending) => {
            for name in &pending {
                eprintln!("PENDING DIFFERENCE: {name}");
            }
            eprintln!("{} pending differences", pending.len());
        }
        Err(problems) => panic!("differences.toml:\n{}", problems.join("\n")),
    }
}
