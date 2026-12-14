//! Recorded sessions replayed through kimbo-vt and Ghostty (Task 15).
//!
//! Every `.kvtrec` in `crates/kimbo-vt/tests/recordings/` (committed:
//! synthetic, or scrubbed and approved by the owner) and in
//! `recordings/local/` (git-ignored, the owner's own) is fed to both
//! engines frame by frame. The grids are compared after every resize and
//! at the end, as `differential_steps` does. A recording is evidence: a
//! difference is fixed in kimbo-vt or recorded in `differences.toml` (an
//! entry of kind `recording` per differing step), never by editing the
//! recording.

use std::io::Write;
use std::path::{Path, PathBuf};
use vt_record::format::{self, Frame, Recording};
use vt_reference::{compare_steps, judge_recording, Step};

const SCROLLBACK: usize = 10_000;

fn kimbo_next() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn recordings_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "kvtrec"))
        .collect();
    found.sort();
    found
}

/// The differences of one recording not accounted for in
/// differences.toml, or `None` when it passes.
fn replay(path: &Path) -> Option<String> {
    let rec = format::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let file = path.file_name().unwrap().to_string_lossy();
    let lines = judge_recording(&file, &rec).err()?;
    Some(format!(
        "recording {} ({}x{}):\n{}",
        path.display(),
        rec.cols,
        rec.rows,
        lines.join("\n")
    ))
}

fn replay_all(paths: &[PathBuf]) {
    let failures: Vec<String> = paths.iter().filter_map(|p| replay(p)).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn committed_recordings_match_ghostty() {
    let paths = recordings_in(&kimbo_next().join("crates/kimbo-vt/tests/recordings"));
    assert!(
        paths.iter().any(|p| p.ends_with("synthetic-shell.kvtrec")),
        "the synthetic recording is missing: {paths:?}"
    );
    replay_all(&paths);
}

#[test]
fn local_recordings_match_ghostty() {
    let paths = recordings_in(&kimbo_next().join("recordings/local"));
    // Straight to stderr, past libtest's capture, so it shows on a pass.
    let mut err = std::io::stderr();
    if paths.is_empty() {
        let _ = writeln!(err, "SKIPPED (no local recordings)");
        return;
    }
    let _ = writeln!(err, "replaying {} local recordings", paths.len());
    replay_all(&paths);
}

#[test]
fn a_differing_recording_fails_with_the_diff_lines() {
    // The comparison can fail: a recording whose bytes the engines treat
    // differently. Replaying is checked on a known difference from
    // differences.toml ("alt ED 22"), cut into frames with a resize.
    let entry = vt_reference::differences()
        .into_iter()
        .find(|d| d.name == "alt ED 22")
        .expect("the alt ED 22 entry");
    let bytes = vt_reference::unescape(&entry.input);
    let dir = std::env::temp_dir().join(format!("vt-replay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("differs.kvtrec");
    format::write(
        &path,
        &Recording {
            cols: entry.cols,
            rows: entry.rows,
            frames: vec![Frame::Output(bytes), Frame::Resize(entry.cols, entry.rows)],
        },
    )
    .unwrap();
    let msg = replay(&path).expect("the engines differ on this recording");
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(msg.contains("after step 1 of 2 (resize to 10x6)"), "{msg}");
    assert!(msg.contains("scrollback rows: kimbo=0 ghostty=5"), "{msg}");
}

#[test]
fn a_scrubbed_recording_still_matches_ghostty() {
    // Scrubbing keeps every sequence intact, so the scrubbed synthetic
    // session (its made-up user and host replaced) replays as cleanly.
    use vt_record::scrub::{scrub_recording, Category, Secrets};
    let path = kimbo_next().join("crates/kimbo-vt/tests/recordings/synthetic-shell.kvtrec");
    let rec = format::read(&path).unwrap();
    let mut secrets = Secrets::new();
    secrets.add(Category::User, "jdoe");
    secrets.add(Category::Home, "/home/jdoe");
    secrets.add(Category::Host, "demo-host");
    let (scrubbed, report) = scrub_recording(&rec, &secrets);
    assert_ne!(scrubbed, rec);
    assert!(report.counts()[&Category::Host] > 0);
    let hits = vt_record::scrub::screen_check(&scrubbed, &secrets);
    assert!(hits.is_empty(), "{hits:?}");
    let steps: Vec<Step<'_>> = scrubbed
        .frames
        .iter()
        .map(|f| match f {
            Frame::Output(b) => Step::Feed(b),
            Frame::Resize(c, r) => Step::Resize(*c, *r),
        })
        .collect();
    if let Err(d) = compare_steps(scrubbed.cols, scrubbed.rows, SCROLLBACK, &steps) {
        panic!(
            "scrubbed recording differs after frame {}:\n{}",
            d.step + 1,
            d.diffs.join("\n")
        );
    }
}

#[test]
fn a_recording_without_output_fails() {
    let dir = std::env::temp_dir().join(format!("vt-replay-empty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("empty.kvtrec");
    format::write(
        &path,
        &Recording {
            cols: 80,
            rows: 24,
            frames: vec![Frame::Resize(100, 30)],
        },
    )
    .unwrap();
    let msg = replay(&path);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(msg.is_some_and(|m| m.contains("no output")));
}
