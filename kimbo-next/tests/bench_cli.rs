//! The bench harness from the command line: `kimbo-next --bench idle1`
//! opens a real window (real gpui `Application`, real Metal), runs one
//! idle shell, writes its result as JSON and quits on its own.
//!
//! The shell is `/bin/sh` with an empty `ENV` and a `HOME` inside the
//! `--data-dir` this test makes, never the user's shell config or data.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The bench quits by itself well within this; a run still going after it
/// is killed and fails the test.
const RUN_TIMEOUT: Duration = Duration::from_secs(90);

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(tag: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!(
        "kimbo-next-test-bench-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    TempDir(dir)
}

/// Runs the bench binary with `args` and waits for it to quit.
fn run_bench(args: &[&str], dir: &Path) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kimbo-next"))
        .args(args)
        .arg("--data-dir")
        .arg(dir.join("data"))
        // Belt and braces: even a binary that ignored the bench flags
        // would start /bin/sh with no config, never the user's shell.
        .env("SHELL", "/bin/sh")
        .env("ENV", "")
        .env("HOME", dir.join("home"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("kimbo-next starts");
    let start = Instant::now();
    loop {
        if child.try_wait().expect("child status").is_some() {
            break;
        }
        if start.elapsed() > RUN_TIMEOUT {
            let _ = child.kill();
            let out = child.wait_with_output().expect("child output");
            panic!(
                "the bench was still running after {RUN_TIMEOUT:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().expect("child output")
}

#[test]
fn idle1_writes_its_result_and_quits() {
    let dir = temp_dir("idle1");
    let out_file = dir.0.join("idle1.json");
    let out = run_bench(
        &[
            "--bench",
            "idle1",
            "--bench-out",
            out_file.to_str().expect("utf-8 path"),
            "--bench-settle",
            "0.5",
            "--bench-hold",
            "0",
        ],
        &dir.0,
    );
    assert!(
        out.status.success(),
        "the bench exits cleanly: {:?}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(&out_file).expect("the bench wrote its result");
    let json: serde_json::Value = serde_json::from_str(&text).expect("the result is JSON");
    assert_eq!(json["scenario"], "idle1", "{text}");
    for field in ["bytes", "seconds", "frames", "engine_memory_bytes"] {
        assert!(json[field].is_number(), "{field} is a number in {text}");
    }
    let seconds = json["seconds"].as_f64().expect("seconds");
    assert!(seconds > 0.0, "seconds > 0 in {text}");
    // The shell's prompt reached the engine and the window drew it.
    assert!(json["bytes"].as_u64().expect("bytes") > 0, "{text}");
    assert!(json["frames"].as_u64().expect("frames") > 0, "{text}");
    assert!(
        json["engine_memory_bytes"].as_u64().expect("memory") > 0,
        "{text}"
    );
}

#[test]
fn unknown_scenario_is_refused_without_opening_a_window() {
    let dir = temp_dir("unknown");
    let out_file = dir.0.join("nope.json");
    let out = run_bench(
        &[
            "--bench",
            "nope",
            "--bench-out",
            out_file.to_str().expect("utf-8 path"),
        ],
        &dir.0,
    );
    assert!(!out.status.success(), "an unknown scenario fails");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unknown bench scenario"),
        "stderr names the problem: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out_file.exists(), "no result written");
}
