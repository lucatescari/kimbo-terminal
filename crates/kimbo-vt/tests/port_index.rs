//! `PORTED.md` must list every named test in the pinned Ghostty source.

use std::path::Path;
use std::process::Command;

#[test]
fn port_index_is_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !root.join(".ghostty-src/src/terminal").is_dir() {
        println!("SKIPPED (no .ghostty-src)");
        return;
    }
    let out = Command::new(root.join("scripts/port-index.sh"))
        .arg("--check")
        .output()
        .expect("run scripts/port-index.sh");
    assert!(
        out.status.success(),
        "port-index.sh --check failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
