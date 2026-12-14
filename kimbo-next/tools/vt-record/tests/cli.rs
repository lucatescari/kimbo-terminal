//! The `vt-record` command line. Every recording here is of a synthetic
//! command (`printf`), written to a temporary folder outside the repo.

use std::path::Path;
use std::process::{Command, Output};
use vt_record::format::{self, Frame, Recording};
use vt_record::paths::repo_root;

fn vt_record(args: &[&str], home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vt-record"))
        .args(args)
        // A made-up identity, so the real one is never part of a test.
        .env("USER", "jdoe")
        .env("LOGNAME", "jdoe")
        .env("HOME", home)
        .env_remove("CLOUDSDK_CORE_PROJECT")
        .env_remove("GOOGLE_CLOUD_PROJECT")
        .env_remove("GCLOUD_PROJECT")
        .output()
        .unwrap()
}

/// `scrub` arguments that turn off reading the identity from the
/// environment and name a made-up one instead, so a test never depends on
/// (or prints) the real user, host or full name.
fn hermetic<'a>(args: &[&'a str], home: &'a str) -> Vec<&'a str> {
    let mut v = args.to_vec();
    v.extend(["--no-detect", "--user", "jdoe", "--home", home]);
    v
}

fn text(o: &Output) -> String {
    format!(
        "status {:?}\nstdout:\n{}\nstderr:\n{}",
        o.status,
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn output_bytes(rec: &Recording) -> Vec<u8> {
    let mut all = Vec::new();
    for f in &rec.frames {
        if let Frame::Output(b) = f {
            all.extend_from_slice(b);
        }
    }
    all
}

#[test]
fn record_runs_the_command_in_a_pty_and_records_its_output() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("printf.kvtrec");
    let o = vt_record(
        &[
            "record",
            "--size",
            "40x10",
            "--out",
            out.to_str().unwrap(),
            "--",
            "/bin/sh",
            "-c",
            "printf 'hi\\033[1mthere\\n'; [ -t 1 ] && echo tty; stty size",
        ],
        dir.path(),
    );
    assert!(o.status.success(), "{}", text(&o));
    let rec = format::read(&out).unwrap();
    assert_eq!((rec.cols, rec.rows), (40, 10));
    let all = String::from_utf8_lossy(&output_bytes(&rec)).to_string();
    // Output went through a PTY: \n became \r\n, stdout is a tty, and the
    // PTY has the recording's size.
    assert!(all.contains("hi\x1b[1mthere\r\n"), "{all:?}");
    assert!(all.contains("tty\r\n"), "{all:?}");
    assert!(all.contains("10 40"), "{all:?}");
}

#[test]
fn record_refuses_to_overwrite_a_recording() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("a.kvtrec");
    std::fs::write(&out, b"keep").unwrap();
    let o = vt_record(
        &[
            "record",
            "--out",
            out.to_str().unwrap(),
            "--",
            "/usr/bin/true",
        ],
        dir.path(),
    );
    assert!(!o.status.success(), "{}", text(&o));
    assert_eq!(std::fs::read(&out).unwrap(), b"keep");
}

#[test]
fn record_refuses_a_path_in_the_repo_outside_the_local_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = repo_root().join("kimbo-next/vt-record-test-refused.kvtrec");
    let o = vt_record(
        &[
            "record",
            "--out",
            out.to_str().unwrap(),
            "--",
            "/usr/bin/true",
        ],
        dir.path(),
    );
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("recordings/local"), "{}", text(&o));
    assert!(!out.exists());
}

fn write_rec(path: &Path, bytes: &[u8]) {
    format::write(
        path,
        &Recording {
            cols: 80,
            rows: 24,
            frames: vec![Frame::Output(bytes.to_vec()), Frame::Resize(90, 20)],
        },
    )
    .unwrap();
}

#[test]
fn scrub_writes_a_scrubbed_copy_and_prints_the_summary() {
    let dir = tempfile::tempdir().unwrap();
    // The made-up home the child sees.
    let home = dir.path().join("Users").join("jdoe");
    std::fs::create_dir_all(&home).unwrap();
    let input = dir.path().join("in.kvtrec");
    let out = dir.path().join("out.kvtrec");
    let raw = format!(
        "\x1b]7;file://somehost{h}\x07jdoe$ cd {h}/acme-launch\r\nSecretCodename\r\n",
        h = home.display()
    );
    write_rec(&input, raw.as_bytes());
    let o = vt_record(
        &hermetic(
            &[
                "scrub",
                input.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--extra",
                "acme-launch",
                "--extra",
                "SecretCodename",
            ],
            home.to_str().unwrap(),
        ),
        &home,
    );
    assert!(o.status.success(), "{}", text(&o));
    let rec = format::read(&out).unwrap();
    let all = output_bytes(&rec);
    assert_eq!(all.len(), raw.len());
    let s = String::from_utf8_lossy(&all).to_lowercase();
    for gone in ["jdoe", "acme-launch", "secretcodename", "somehost"] {
        assert!(!s.contains(gone), "{gone} left in {s:?}");
    }
    assert_eq!(rec.frames[1], Frame::Resize(90, 20));
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(stdout.contains("extra: 2"), "{}", text(&o));
    assert!(stdout.contains("a***h"), "{}", text(&o));
    assert!(stdout.contains("self-check"), "{}", text(&o));
    assert!(!stdout.contains("SecretCodename"), "{}", text(&o));
    // The input is untouched.
    assert_eq!(output_bytes(&format::read(&input).unwrap()), raw.as_bytes());
}

#[test]
fn scrub_refuses_to_overwrite_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.kvtrec");
    write_rec(&input, b"jdoe here");
    let before = std::fs::read(&input).unwrap();
    // The same file, also through another spelling of its path.
    let other_spelling = dir.path().join(".").join("in.kvtrec");
    for out in [&input, &other_spelling] {
        let o = vt_record(
            &hermetic(
                &[
                    "scrub",
                    input.to_str().unwrap(),
                    "--out",
                    out.to_str().unwrap(),
                ],
                dir.path().to_str().unwrap(),
            ),
            dir.path(),
        );
        assert!(!o.status.success(), "{}", text(&o));
        assert!(text(&o).contains("input"), "{}", text(&o));
    }
    assert_eq!(std::fs::read(&input).unwrap(), before);
}

#[test]
fn scrub_fails_and_writes_nothing_when_the_self_check_finds_a_literal() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.kvtrec");
    let out = dir.path().join("out.kvtrec");
    // The literal only occurs inside a CSI parameter, which is never altered.
    write_rec(&input, b"a\x1b[4242mb");
    let o = vt_record(
        &hermetic(
            &[
                "scrub",
                input.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--extra",
                "4242",
            ],
            dir.path().to_str().unwrap(),
        ),
        dir.path(),
    );
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("self-check"), "{}", text(&o));
    assert!(!out.exists());
}

#[test]
fn scrub_refuses_a_path_in_the_repo_outside_the_local_folder() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.kvtrec");
    write_rec(&input, b"hello");
    let out = repo_root().join("kimbo-next/crates/kimbo-vt/tests/vt-record-test-refused.kvtrec");
    let o = vt_record(
        &hermetic(
            &[
                "scrub",
                input.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ],
            dir.path().to_str().unwrap(),
        ),
        dir.path(),
    );
    assert!(!o.status.success(), "{}", text(&o));
    assert!(!out.exists());
}

#[test]
fn scrub_refuses_to_overwrite_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.kvtrec");
    let out = dir.path().join("out.kvtrec");
    write_rec(&input, b"jdoe here");
    std::fs::write(&out, b"keep").unwrap();
    let o = vt_record(
        &hermetic(
            &[
                "scrub",
                input.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ],
            dir.path().to_str().unwrap(),
        ),
        dir.path(),
    );
    assert!(!o.status.success(), "{}", text(&o));
    assert_eq!(std::fs::read(&out).unwrap(), b"keep");
}

#[test]
fn no_detect_reads_no_identity_from_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.kvtrec");
    write_rec(&input, b"jdoe here");
    let run = |args: &[&str]| {
        // USER, HOME and everything else unset.
        Command::new(env!("CARGO_BIN_EXE_vt-record"))
            .env_clear()
            .args(args)
            .output()
            .unwrap()
    };
    let out = dir.path().join("a.kvtrec");
    let o = run(&[
        "scrub",
        input.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--no-detect",
        "--user",
        "jdoe",
    ]);
    assert!(o.status.success(), "{}", text(&o));
    let stdout = String::from_utf8_lossy(&o.stdout);
    // Only the named literal: no host name, full name or git identity.
    assert!(stdout.contains("searched for 1 literals:"), "{}", text(&o));
    assert!(stdout.contains("user: 1"), "{}", text(&o));
    // Without --no-detect and with neither USER nor HOME, it refuses.
    let b = dir.path().join("b.kvtrec");
    let o = run(&[
        "scrub",
        input.to_str().unwrap(),
        "--out",
        b.to_str().unwrap(),
    ]);
    assert!(!o.status.success(), "{}", text(&o));
    assert!(!b.exists());
}

#[test]
fn scrub_fails_when_a_piece_shows_on_screen_only() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.kvtrec");
    let out = dir.path().join("out.kvtrec");
    // REP (CSI 3 b) repeats the `q`: the bytes never hold `qqqq`, the
    // screen does.
    write_rec(&input, b"q\x1b[3b\r\n");
    let o = vt_record(
        &hermetic(
            &[
                "scrub",
                input.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--extra",
                "qqqq",
            ],
            dir.path().to_str().unwrap(),
        ),
        dir.path(),
    );
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("on screen after frame 0"), "{}", text(&o));
    assert!(!out.exists());
}
