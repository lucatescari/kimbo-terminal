//! `scripts/check-data-rule.sh` on planted temp trees: the crossover gate
//! (decision C as amended). Shared paths may be named only in
//! `src/crossover/`, a use of the module needs its cfg line, the preview
//! release script may never enable the feature, and the module exists only
//! behind its cfg line in `lib.rs`. Then the clean tree passes.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const CFG: &str = "#[cfg(feature = \"crossover\")]";
/// The preview release's bundle step, as scripts/release-next.sh has it:
/// four arguments, no helper folder.
const BUNDLE_LINE: &str = "APP_PATH=$(\"$NEXT_DIR/scripts/bundle-app.sh\" \"$NEXT_DIR/target/release/kimbo-next\" \"$VERSION\" \"$BUILD_ID\" \"$OUT_DIR\")";
const LIB_OK: &str = "#[cfg(feature = \"crossover\")]\npub mod crossover;\npub mod data;\n";

/// A temp folder holding `kimbo-next/src` and `scripts/` (with a clean
/// release script), removed on drop.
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
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        // A clean release script, so a planted violation is the only one.
        std::fs::write(
            dir.join("scripts/release-next.sh"),
            format!("#!/bin/sh\ncargo build --release\n{BUNDLE_LINE}\n"),
        )
        .unwrap();
        Tree(dir)
    }

    fn src(&self) -> PathBuf {
        self.0.join("kimbo-next/src")
    }

    fn release(&self) -> PathBuf {
        self.0.join("scripts/release-next.sh")
    }

    fn manifest(&self) -> PathBuf {
        self.0.join("kimbo-next/Cargo.toml")
    }

    fn put(&self, rel: &str, body: &str) -> &Self {
        let path = self.src().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        self
    }

    /// Exit code of the check on this tree's `src`, with this tree's
    /// release script (present or not).
    fn check(&self) -> (i32, String) {
        run(&self.src(), &self.release())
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

fn run(src: &Path, release: &Path) -> (i32, String) {
    let out = Command::new(script())
        .arg(src)
        .arg(release)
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
fn notify_sock_outside_crossover_fails() {
    let tree = Tree::new();
    tree.put("x.rs", "const P: &str = \"notify.sock\";\n");
    let (code, out) = tree.check();
    assert_eq!(code, 1, "{out}");
}

/// Today's shared files, named any other way, are caught outside
/// `src/crossover/` too.
#[test]
fn other_shared_paths_outside_crossover_fail() {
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
fn notify_sock_inside_crossover_passes() {
    let tree = Tree::new();
    tree.put("lib.rs", LIB_OK)
        .put("crossover/mod.rs", "pub mod a;\n")
        .put(
            "crossover/a.rs",
            "const S: &str = \".claude/settings.json\";\nconst K: &str = \"~/.kimbo/notify.sock\";\n",
        );
    let (code, out) = tree.check();
    assert_eq!(code, 0, "{out}");
}

#[test]
fn unguarded_crossover_use_fails() {
    let call = "fn f() {\n    crate::crossover::notify_socket::spawn();\n}\n";
    let tree = Tree::new();
    tree.put("lib.rs", LIB_OK)
        .put("crossover/mod.rs", "")
        .put("y.rs", call);
    let (code, out) = tree.check();
    assert_eq!(code, 1, "{out}");

    let guarded =
        format!("fn f() {{\n    {CFG}\n    crate::crossover::notify_socket::spawn();\n}}\n");
    let tree = Tree::new();
    tree.put("lib.rs", LIB_OK)
        .put("crossover/mod.rs", "")
        .put("y.rs", &guarded);
    let (code, out) = tree.check();
    assert_eq!(code, 0, "{out}");

    // On the same line, and a mention in a comment, are fine too.
    let same_line = format!("{CFG} use crate::crossover::notify_socket;\n// see crossover::x\n");
    let tree = Tree::new();
    tree.put("lib.rs", LIB_OK)
        .put("crossover/mod.rs", "")
        .put("y.rs", &same_line);
    let (code, out) = tree.check();
    assert_eq!(code, 0, "{out}");

    // `not(feature = "crossover")` is the opposite of a guard.
    let negated = "#[cfg(not(feature = \"crossover\"))]\nuse crate::crossover::x;\n";
    let tree = Tree::new();
    tree.put("lib.rs", LIB_OK)
        .put("crossover/mod.rs", "")
        .put("y.rs", negated);
    let (code, out) = tree.check();
    assert_eq!(code, 1, "{out}");
}

#[test]
fn release_script_enabling_crossover_fails() {
    let tree = Tree::new();
    tree.put("lib.rs", LIB_OK);
    std::fs::write(
        tree.release(),
        "#!/bin/sh\n(cd \"$NEXT_DIR\" && cargo build --release --features crossover)\n",
    )
    .unwrap();
    let (code, out) = tree.check();
    assert_eq!(code, 1, "{out}");

    std::fs::write(
        tree.release(),
        format!("#!/bin/sh\n(cd \"$NEXT_DIR\" && cargo build --release)\n{BUNDLE_LINE}\n"),
    )
    .unwrap();
    let (code, out) = tree.check();
    assert_eq!(code, 0, "{out}");
}

#[test]
fn crossover_module_without_its_cfg_line_fails() {
    // The folder without a declaration behind the cfg line.
    let tree = Tree::new();
    tree.put("lib.rs", "pub mod crossover;\npub mod data;\n")
        .put("crossover/mod.rs", "");
    let (code, out) = tree.check();
    assert_eq!(code, 1, "{out}");

    // A cfg line on something else does not count.
    let tree = Tree::new();
    tree.put(
        "lib.rs",
        &format!("{CFG}\npub mod data;\npub mod crossover;\n"),
    )
    .put("crossover/mod.rs", "");
    let (code, out) = tree.check();
    assert_eq!(code, 1, "{out}");

    // No lib.rs line at all.
    let tree = Tree::new();
    tree.put("lib.rs", "pub mod data;\n")
        .put("crossover/mod.rs", "");
    let (code, out) = tree.check();
    assert_eq!(code, 1, "{out}");
}

/// The real tree, with the real preview release script, passes.
#[test]
fn the_clean_tree_passes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (code, out) = run(&root.join("src"), &root.join("../scripts/release-next.sh"));
    assert_eq!(code, 0, "{out}");
    assert!(
        root.join("../scripts/release-next.sh").exists(),
        "the preview release script is checked"
    );
}

/// A bundle id that merely contains ".kimbo" is not a shared path.
#[test]
fn bundle_id_is_not_a_shared_path() {
    let tree = Tree::new();
    tree.put("x.rs", "const C: &str = \"com.kimbo.terminal.next\";\n");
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

/// The release check fails closed: a missing script is an error, not a
/// pass.
#[test]
fn missing_release_script_fails() {
    let tree = Tree::new();
    tree.put("lib.rs", "pub mod data;\n");
    std::fs::remove_file(tree.release()).unwrap();
    let (code, out) = tree.check();
    assert_ne!(code, 0, "{out}");
}

/// Any way of turning features on in the release script fails; a comment
/// that names the crossover build does not.
#[test]
fn release_script_feature_flags_fail() {
    for line in [
        "cargo build --release --all-features",
        "cargo build --release --features engine-alacritty",
        "cargo build --release --features=x",
        "cargo build --release -F x",
        "CARGO_FEATURE_CROSSOVER=1 cargo build --release",
        "RUSTFLAGS='--cfg feature=\"x\"' cargo build --release",
    ] {
        let tree = Tree::new();
        tree.put("lib.rs", "pub mod data;\n");
        std::fs::write(tree.release(), format!("#!/bin/sh\n{line}\n")).unwrap();
        let (code, out) = tree.check();
        assert_eq!(code, 1, "not caught: {line}\n{out}");
    }
    let tree = Tree::new();
    tree.put("lib.rs", "pub mod data;\n");
    std::fs::write(
        tree.release(),
        format!("#!/bin/sh\n# Never the crossover build.\n  # nor --features here\ncargo build --release\n{BUNDLE_LINE}\n"),
    )
    .unwrap();
    let (code, out) = tree.check();
    assert_eq!(code, 0, "{out}");
}

/// The preview release bundles with exactly four arguments: a fifth (the
/// helper folder) would bundle the crossover helpers, and without any
/// bundle call the check cannot tell, so it fails closed. A comment and a
/// call split over lines are read as the shell reads them.
#[test]
fn release_bundle_call_takes_exactly_four_arguments() {
    for (body, want) in [
        (BUNDLE_LINE.to_string(), 0),
        (
            "APP_PATH=$(\"$NEXT_DIR/scripts/bundle-app.sh\" \"$BIN\" \"$VERSION\" \"$BUILD_ID\" \"$OUT_DIR\" \"$SIDECARS\")".to_string(),
            1,
        ),
        (
            "APP_PATH=$(\"$NEXT_DIR/scripts/bundle-app.sh\" \"$BIN\" \"$VERSION\" \\\n  \"$BUILD_ID\" \"$OUT_DIR\" helpers)".to_string(),
            1,
        ),
        (
            "scripts/bundle-app.sh \"$BIN\" \"$VERSION\" \"$BUILD_ID\"".to_string(),
            1,
        ),
        (format!("{BUNDLE_LINE}\nscripts/bundle-app.sh a b c d e"), 1),
        ("# scripts/bundle-app.sh a b c d e\necho none".to_string(), 1),
        (format!("# scripts/bundle-app.sh a b c d e\n{BUNDLE_LINE}"), 0),
    ] {
        let tree = Tree::new();
        tree.put("lib.rs", "pub mod data;\n");
        std::fs::write(
            tree.release(),
            format!("#!/bin/sh\ncargo build --release\n{body}\n"),
        )
        .unwrap();
        let (code, out) = tree.check();
        assert_eq!(code, want, "{body}\n{out}");
    }
}

/// The crossover feature on by default fails, on one line or several.
#[test]
fn crossover_in_default_features_fails() {
    for features in [
        "[features]\ndefault = [\"crossover\"]\ncrossover = []\n",
        "[features]\ndefault = [\n  \"engine-alacritty\",\n  \"crossover\",\n]\ncrossover = []\n",
    ] {
        let tree = Tree::new();
        tree.put("lib.rs", "pub mod data;\n");
        std::fs::write(
            tree.manifest(),
            format!("[package]\nname = \"x\"\n\n{features}"),
        )
        .unwrap();
        let (code, out) = tree.check();
        assert_eq!(code, 1, "not caught: {features}\n{out}");
    }
    let tree = Tree::new();
    tree.put("lib.rs", "pub mod data;\n");
    std::fs::write(
        tree.manifest(),
        "[package]\nname = \"x\"\n\n[features]\ndefault = []\n# crossover stays off\ncrossover = []\n",
    )
    .unwrap();
    let (code, out) = tree.check();
    assert_eq!(code, 0, "{out}");
}

/// The hook helper's crate (it names today's notify socket) is linked
/// only into the crossover build: an optional dependency that only the
/// crossover feature turns on.
#[test]
fn notify_crate_only_in_the_crossover_build() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest: toml::Table = std::fs::read_to_string(root.join("Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let dep = &manifest["dependencies"]["kimbo-claude-notify"];
    assert_eq!(
        dep.get("optional").and_then(|v| v.as_bool()),
        Some(true),
        "{dep}"
    );
    let features = manifest["features"].as_table().unwrap();
    for (name, list) in features {
        let names_it = list.as_array().unwrap().iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.contains("kimbo-claude-notify"))
        });
        assert_eq!(names_it, name == "crossover", "feature {name}: {list}");
    }
}
