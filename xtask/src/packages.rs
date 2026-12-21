//! Which workspace package a file belongs to, and which files changed.

use std::collections::BTreeSet;
use std::path::{Component, Path};
use std::process::Command;

pub const ROOT_PACKAGE: &str = "kimbo";

/// What a change to one file asks to be checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// One package.
    Package(String),
    /// Every package: the workspace manifest, the lock file, the toolchain
    /// or a lint config changed.
    Workspace,
    /// Nothing cargo builds (docs, scripts, the separate fuzz and
    /// vt-reference workspaces).
    Nothing,
}

/// The packages to check, or every package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    All,
    Packages(BTreeSet<String>),
}

impl Scope {
    pub fn includes_root(&self) -> bool {
        match self {
            Scope::All => true,
            Scope::Packages(set) => set.contains(ROOT_PACKAGE),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Scope::Packages(set) if set.is_empty())
    }
}

const WORKSPACE_FILES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "clippy.toml",
    "rustfmt.toml",
    "deny.toml",
];

/// The owner of `rel`, a path relative to the workspace root.
pub fn owner(root: &Path, rel: &Path) -> Owner {
    let parts: Vec<&str> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    match parts.as_slice() {
        [file] if WORKSPACE_FILES.contains(file) => Owner::Workspace,
        [".cargo" | ".github", ..] => Owner::Workspace,
        ["src" | "tests" | "benches", ..] | ["build.rs"] => Owner::Package(ROOT_PACKAGE.into()),
        // Embedded in the app with include_str! or include_bytes!, or read
        // by its data rule or layer check.
        ["assets" | "whats-new" | "packaging", ..]
        | ["theme-tokens.json"]
        | ["scripts", "check-data-rule.sh" | "check-data-rule-test.sh"]
        | ["xtask", "layers.allow"] => Owner::Package(ROOT_PACKAGE.into()),
        ["tools", "vt-reference", ..] | ["fuzz", ..] => Owner::Nothing,
        ["crates" | "tools", dir, _, ..] => {
            package_name(&root.join(parts[0]).join(dir)).map_or(Owner::Nothing, Owner::Package)
        }
        ["xtask", _, ..] => Owner::Package("xtask".into()),
        _ => Owner::Nothing,
    }
}

/// The `name` of the `[package]` in `dir/Cargo.toml`.
fn package_name(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package {
            if let Some(value) = line.strip_prefix("name") {
                let value = value.trim_start().strip_prefix('=')?.trim();
                return Some(value.trim_matches('"').to_owned());
            }
        }
    }
    None
}

/// The scope that checks every file in `files` (relative to `root`).
pub fn scope_of<'a>(root: &Path, files: impl IntoIterator<Item = &'a Path>) -> Scope {
    let mut set = BTreeSet::new();
    for file in files {
        match owner(root, file) {
            Owner::Workspace => return Scope::All,
            Owner::Package(name) => {
                set.insert(name);
            }
            Owner::Nothing => {}
        }
    }
    Scope::Packages(set)
}

/// Files changed against the merge base with `base`, or with `main` when
/// none is given, uncommitted and untracked ones included, relative to
/// `root`. CI passes the pull request's base commit: `main` may already
/// hold the pull request by the time its run starts.
pub fn changed_files(root: &Path, base: Option<&str>) -> anyhow::Result<Vec<String>> {
    let candidates = base.map_or(vec!["main", "origin/main"], |b| vec![b]);
    let base = candidates
        .iter()
        .find_map(|rev| git(root, &["merge-base", "HEAD", rev]))
        .ok_or_else(|| anyhow::anyhow!("no merge base with {}", candidates.join(" or ")))?;
    let base = base.trim().to_owned();
    let mut files: BTreeSet<String> = BTreeSet::new();
    for args in [
        vec!["diff", "--name-only", base.as_str()],
        vec!["ls-files", "--others", "--exclude-standard"],
    ] {
        let out = git(root, &args).ok_or_else(|| anyhow::anyhow!("git {} failed", args[0]))?;
        files.extend(out.lines().filter(|l| !l.is_empty()).map(str::to_owned));
    }
    Ok(files.into_iter().collect())
}

pub fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    /// A repo whose `main` already holds the pull request's commit, as when
    /// a pull request is merged before its CI run starts. Returns the repo
    /// and the commit `main` was at before.
    fn repo_with_main_moved_on(name: &str) -> (std::path::PathBuf, String) {
        let dir =
            std::env::temp_dir().join(format!("kimbo-packages-{}-{name}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("old dir removed");
        }
        std::fs::create_dir_all(dir.join("src")).expect("dir");
        let run = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&dir)
                .output()
                .expect("git runs")
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("README.md"), "a").expect("write");
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "base"]);
        let base = git(&dir, &["rev-parse", "HEAD"])
            .expect("sha")
            .trim()
            .to_owned();
        std::fs::write(dir.join("src/lib.rs"), "").expect("write");
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "pull request"]);
        (dir, base)
    }

    #[test]
    fn the_pull_requests_base_finds_its_changes_after_main_moved_on() {
        let (dir, base) = repo_with_main_moved_on("base");
        assert_eq!(
            changed_files(&dir, None).expect("files"),
            Vec::<String>::new(),
            "against main itself nothing differs: why CI needs the base"
        );
        assert_eq!(
            changed_files(&dir, Some(&base)).expect("files"),
            ["src/lib.rs"]
        );
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    fn package(name: &str) -> Owner {
        Owner::Package(name.into())
    }

    #[test]
    fn maps_files_to_packages() {
        let root = repo();
        assert_eq!(owner(&root, Path::new("src/window.rs")), package("kimbo"));
        assert_eq!(owner(&root, Path::new("tests/tabs.rs")), package("kimbo"));
        assert_eq!(
            owner(&root, Path::new("crates/kimbo-vt/src/lib.rs")),
            package("kimbo-vt")
        );
        assert_eq!(
            owner(&root, Path::new("tools/sign-update/src/main.rs")),
            package("sign-update")
        );
        assert_eq!(
            owner(&root, Path::new("xtask/src/main.rs")),
            package("xtask")
        );
    }

    #[test]
    fn workspace_files_check_everything() {
        let root = repo();
        for file in [
            "Cargo.toml",
            "Cargo.lock",
            "clippy.toml",
            ".cargo/config.toml",
            ".github/workflows/ci.yml",
        ] {
            assert_eq!(owner(&root, Path::new(file)), Owner::Workspace, "{file}");
        }
    }

    #[test]
    fn files_the_app_embeds_check_the_app() {
        let root = repo();
        for file in [
            "whats-new/stable.md",
            "assets/fonts/x.ttf",
            "packaging/Info.plist",
            "theme-tokens.json",
            "scripts/check-data-rule.sh",
            "xtask/layers.allow",
        ] {
            assert_eq!(owner(&root, Path::new(file)), package("kimbo"), "{file}");
        }
    }

    #[test]
    fn docs_and_other_workspaces_check_nothing() {
        let root = repo();
        for file in [
            "README.md",
            "scripts/release.sh",
            "fuzz/fuzz_targets/feed.rs",
            "tools/vt-reference/src/lib.rs",
        ] {
            assert_eq!(owner(&root, Path::new(file)), Owner::Nothing, "{file}");
        }
    }

    #[test]
    fn a_crate_manifest_checks_its_crate() {
        let root = repo();
        assert_eq!(
            owner(&root, Path::new("crates/kimbo-config/Cargo.toml")),
            package("kimbo-config")
        );
    }

    #[test]
    fn scope_collects_packages_and_widens_to_all() {
        let root = repo();
        let some = scope_of(
            &root,
            [
                Path::new("src/a.rs"),
                Path::new("crates/kimbo-vt/src/b.rs"),
                Path::new("README.md"),
            ],
        );
        assert_eq!(
            some,
            Scope::Packages(["kimbo".to_owned(), "kimbo-vt".to_owned()].into())
        );
        assert!(some.includes_root());
        let all = scope_of(&root, [Path::new("src/a.rs"), Path::new("Cargo.lock")]);
        assert_eq!(all, Scope::All);
        assert!(scope_of(&root, [Path::new("README.md")]).is_empty());
    }
}
