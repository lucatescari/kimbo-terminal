//! `scripts/check-data-rule.sh` on planted temp trees: the shared paths
//! (the notify socket, `~/.kimbo`, Claude's settings and Kimbo's hook and
//! status line scripts) may be named only in the files that write them
//! (`src/claude/notify_socket.rs`, `src/claude/claude_install.rs`,
//! `src/updater/bundle_swap.rs`), in `src/` and in `build.rs` next to it.
//! Then the clean tree passes. `scripts/check-data-rule-test.sh` covers
//! the writer rules.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The files the script lets name the shared paths, relative to `src/`.
const WRITER_FILES: [&str; 3] = [
    "claude/notify_socket.rs",
    "claude/claude_install.rs",
    "updater/bundle_swap.rs",
];

/// A temp folder holding `kimbo-next/src`, removed on drop.
struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kimbo-data-rule-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("kimbo-next/src")).unwrap();
        Tree(dir)
    }

    fn src(&self) -> PathBuf {
        self.0.join("kimbo-next/src")
    }

    fn put(&self, rel: &str, body: &str) -> &Self {
        let path = self.src().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        self
    }

    /// Exit code and output of the check on this tree's `src`.
    fn check(&self) -> (i32, String) {
        run(&self.src())
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/check-data-rule.sh")
}

fn run(src: &Path) -> (i32, String) {
    let out = Command::new(script())
        .arg(src)
        .output()
        .expect("the script runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn notify_sock_outside_the_writer_files_fails() {
    for rel in ["x.rs", "claude/mod.rs", "updater/state.rs"] {
        let tree = Tree::new();
        tree.put(rel, "const P: &str = \"notify.sock\";\n");
        let (code, out) = tree.check();
        assert_eq!(code, 1, "{rel}: {out}");
    }
}

/// The shared files, named any other way, are caught outside the writer
/// files too.
#[test]
fn other_shared_paths_outside_the_writer_files_fail() {
    for body in [
        "fn f(h: &Path) -> PathBuf { h.join(\".kimbo\") }",
        "const S: &str = \"~/.kimbo/bin\";",
        "fn f(h: &Path) -> PathBuf { h.join(\".claude\").join(\"settings.json\") }",
        "const W: &str = \"kimbo-statusline.sh\";",
        "const W: &str = \"kimbo-notify.sh\";",
        "const B: &str = \"claude-statusline-backup.json\";",
        "fn f() { kimbo_claude_notify::resolve_socket_path(); }",
        "fn f() { kimbo_claude_statusline::write_cache(p, c).ok(); }",
        "fn f(h: &str) -> String { format!(\"{h}/.kimbo\") }",
        "const S: &str = \"/tmp/kimbo-123.sock\";",
        "fn f(h: &Path) -> PathBuf { h.join(\"notify\") }",
    ] {
        let tree = Tree::new();
        tree.put("x.rs", body);
        let (code, out) = tree.check();
        assert_eq!(code, 1, "not caught: {body}\n{out}");
    }
}

#[test]
fn shared_paths_in_the_writer_files_pass() {
    for rel in WRITER_FILES {
        let tree = Tree::new();
        tree.put(
            rel,
            "const S: &str = \".claude/settings.json\";\nconst K: &str = \"~/.kimbo/notify.sock\";\n",
        );
        let (code, out) = tree.check();
        assert_eq!(code, 0, "{rel}: {out}");
    }
}

/// The real tree passes, and the writer files the script names exist, so
/// its exemptions point at real code.
#[test]
fn the_clean_tree_passes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (code, out) = run(&root.join("src"));
    assert_eq!(code, 0, "{out}");
    for rel in WRITER_FILES {
        assert!(root.join("src").join(rel).is_file(), "no src/{rel}");
    }
}

/// A bundle id that merely contains ".kimbo" is not a shared path.
#[test]
fn bundle_id_is_not_a_shared_path() {
    let tree = Tree::new();
    tree.put("x.rs", "const C: &str = \"com.kimbo.terminal\";\n");
    let (code, out) = tree.check();
    assert_eq!(code, 0, "{out}");
}

/// build.rs, next to src/, is scanned for the shared paths too.
#[test]
fn shared_path_in_build_rs_fails() {
    let tree = Tree::new();
    tree.put("lib.rs", "pub mod data;\n");
    std::fs::write(
        tree.0.join("kimbo-next/build.rs"),
        "fn main() { let _ = \"~/.kimbo/notify.sock\"; }\n",
    )
    .unwrap();
    let (code, out) = tree.check();
    assert_eq!(code, 1, "{out}");
}
