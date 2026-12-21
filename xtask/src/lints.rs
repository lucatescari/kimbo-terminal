//! The workspace lint table in the root `Cargo.toml`.

/// The `[workspace.lints.*]` sections of `manifest`, as written.
pub fn workspace_lints(manifest: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed.starts_with("[workspace.lints");
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    fn repo() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    #[test]
    fn extracts_only_the_lint_sections() {
        let manifest = "[workspace]\nmembers = []\n\n[workspace.lints.rust]\na = \"warn\"\n\n[workspace.lints.clippy]\nb = \"warn\"\n\n[package]\nname = \"x\"\n";
        assert_eq!(
            workspace_lints(manifest),
            "[workspace.lints.rust]\na = \"warn\"\n\n[workspace.lints.clippy]\nb = \"warn\"\n\n"
        );
    }

    fn toolchain() -> String {
        let text =
            std::fs::read_to_string(repo().join("rust-toolchain.toml")).expect("toolchain file");
        text.lines()
            .find_map(|l| l.trim().strip_prefix("channel"))
            .and_then(|v| v.trim().strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').to_owned())
            .expect("channel")
    }

    /// Clippy on a one-file crate that inherits this workspace's lints.
    fn clippy_on(source: &str, name: &str) -> (bool, String) {
        let root = repo().join("target").join("xtask-fixtures").join(name);
        std::fs::create_dir_all(root.join("src")).expect("fixture dir");
        let lints =
            workspace_lints(&std::fs::read_to_string(repo().join("Cargo.toml")).expect("manifest"));
        let manifest = format!(
            "[workspace]\n\n{lints}\n[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lints]\nworkspace = true\n"
        );
        std::fs::write(root.join("Cargo.toml"), manifest).expect("fixture manifest");
        std::fs::write(root.join("src/lib.rs"), source).expect("fixture source");
        let out = Command::new("cargo")
            .args(["clippy", "--quiet", "--", "-D", "warnings"])
            .current_dir(&root)
            .env("RUSTUP_TOOLCHAIN", toolchain())
            .env("CARGO_TARGET_DIR", root.join("target"))
            .output()
            .expect("cargo clippy runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    #[test]
    fn a_suppression_without_a_reason_fails() {
        let (ok, stderr) = clippy_on("#[allow(dead_code)]\nfn unused() {}\n", "bare-allow");
        assert!(!ok, "a bare allow passed clippy");
        assert!(
            stderr.contains("allow_attributes_without_reason"),
            "{stderr}"
        );
    }

    #[test]
    fn a_suppression_with_a_reason_passes() {
        let (ok, stderr) = clippy_on(
            "#[expect(dead_code, reason = \"fixture\")]\nfn unused() {}\n",
            "expect-reason",
        );
        assert!(ok, "{stderr}");
    }
}
