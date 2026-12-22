//! Stop: before a turn may end, the packages Claude edited in this session
//! pass clippy and their lib tests (and any headless test target it
//! edited), the data rule holds, no edited test got weaker and the lint
//! table did not get looser. Lint failures keep blocking until fixed; test
//! failures and weakened tests are reported once, so a suite that was red
//! already does not block every later turn. Past the time budget the turn
//! ends and `cargo xtask verify` or CI catches what is left.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::diff;
use super::{edits, Event, Verdict};
use crate::cmd;
use crate::lints;
use crate::packages::{self, Scope, ROOT_PACKAGE};
use crate::targets;

const BUDGET: Duration = Duration::from_secs(150);

pub fn check(root: &Path, event: &Event) -> Verdict {
    if event.stop_hook_active {
        return Verdict::Allow;
    }
    let edited: Vec<PathBuf> = edits::list(root, &event.session);
    if edited.is_empty() {
        return Verdict::Allow;
    }
    let existing: Vec<&PathBuf> = edited.iter().filter(|f| root.join(f).exists()).collect();
    let weakened = weakened_tests(root, &existing);
    let loosened = loosened_lints(root, &existing);
    let scope = packages::scope_of(root, existing.iter().map(|p| p.as_path()));
    let deadline = Instant::now() + BUDGET;

    match run_lints(root, &scope, deadline) {
        Outcome::Failed(output) => {
            // Kept: the next turn checks the same files until they pass.
            return Verdict::Block(format!(
                "kimbo hooks: the checks fail on what you edited. Fix the cause each message names; \
                 don't silence the lint.\n\n{output}{}",
                guard_note(&weakened, &loosened)
            ));
        }
        Outcome::TimedOut => {
            edits::clear(root, &event.session);
            return Verdict::Allow;
        }
        Outcome::Passed => {}
    }
    let tests = run_tests(root, &scope, &existing, deadline);
    edits::clear(root, &event.session);
    if let Outcome::Failed(output) = tests {
        return Verdict::Block(format!(
            "kimbo hooks: tests fail in what you edited. Fix what your change broke; if it was red \
             before your change, say so in your answer.\n\n{output}{}",
            guard_note(&weakened, &loosened)
        ));
    }
    let note = guard_note(&weakened, &loosened);
    if note.is_empty() {
        Verdict::Allow
    } else {
        Verdict::Block(format!("kimbo hooks:{note}"))
    }
}

enum Outcome {
    Passed,
    Failed(String),
    TimedOut,
}

fn step(root: &Path, argv: Vec<String>, deadline: Instant) -> Outcome {
    match cmd::run(&argv, root, &[], Some(deadline)) {
        Ok(out) if out.timed_out => Outcome::TimedOut,
        Ok(out) if out.success => Outcome::Passed,
        Ok(out) => Outcome::Failed(format!(
            "$ {}\n{}\n",
            argv.join(" "),
            cmd::tail(&out.output, 60)
        )),
        // A check that cannot start is not the edit's fault.
        Err(_) => Outcome::Passed,
    }
}

fn first_failure(steps: Vec<Vec<String>>, root: &Path, deadline: Instant) -> Outcome {
    for argv in steps {
        match step(root, argv, deadline) {
            Outcome::Passed => {}
            other => return other,
        }
    }
    Outcome::Passed
}

fn package_args(scope: &Scope) -> Vec<String> {
    match scope {
        Scope::All => vec!["--workspace".into()],
        Scope::Packages(set) => set
            .iter()
            .flat_map(|p| ["-p".to_owned(), p.clone()])
            .collect(),
    }
}

fn run_lints(root: &Path, scope: &Scope, deadline: Instant) -> Outcome {
    if scope.is_empty() {
        return Outcome::Passed;
    }
    let mut clippy = cmd::strings(&["cargo", "clippy", "--quiet"]);
    clippy.extend(package_args(scope));
    clippy.extend(cmd::strings(&["--all-targets", "--", "-D", "warnings"]));
    let mut steps = vec![cmd::strings(&["cargo", "fmt", "--all", "--check"]), clippy];
    steps.push(cmd::strings(&["cargo", "xtask", "structure"]));
    if scope.includes_root() {
        steps.push(cmd::strings(&["./scripts/check-data-rule.sh"]));
        steps.push(cmd::strings(&["cargo", "xtask", "layers"]));
    }
    first_failure(steps, root, deadline)
}

fn run_tests(root: &Path, scope: &Scope, edited: &[&PathBuf], deadline: Instant) -> Outcome {
    let mut steps = Vec::new();
    if scope.includes_root() {
        let mut test = cmd::strings(&["cargo", "test", "--quiet", "-p", ROOT_PACKAGE, "--lib"]);
        for target in edited_targets(edited) {
            test.extend(["--test".to_owned(), target]);
        }
        steps.push(test);
    }
    let others: Vec<String> = match scope {
        Scope::All => Vec::new(),
        Scope::Packages(set) => set
            .iter()
            .filter(|p| *p != ROOT_PACKAGE)
            .flat_map(|p| ["-p".to_owned(), p.clone()])
            .collect(),
    };
    if !others.is_empty() {
        let mut test = cmd::strings(&["cargo", "test", "--quiet"]);
        test.extend(others);
        steps.push(test);
    }
    first_failure(steps, root, deadline)
}

/// The headless `tests/*.rs` targets among the edited files.
fn edited_targets(edited: &[&PathBuf]) -> Vec<String> {
    edited
        .iter()
        .filter(|f| f.parent() == Some(Path::new("tests")))
        .filter_map(|f| f.file_stem()?.to_str().map(str::to_owned))
        .filter(|t| !targets::opens_windows(t))
        .collect()
}

fn is_assert(line: &str) -> bool {
    let t = line.trim_start();
    !t.starts_with("//")
        && [
            "assert!(",
            "assert_eq!(",
            "assert_ne!(",
            "assert_matches!(",
            "prop_assert",
        ]
        .iter()
        .any(|m| t.contains(m))
}

/// One line per edited Rust file that lost assertions, gained `#[ignore]`
/// or lost a `#[test]`.
fn weakened_tests(root: &Path, edited: &[&PathBuf]) -> Vec<String> {
    let mut found = Vec::new();
    for rel in edited
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rs"))
    {
        let change = diff::against_head(root, rel);
        let added =
            |pred: &dyn Fn(&str) -> bool| change.added.iter().filter(|(_, l)| pred(l)).count();
        let removed =
            |pred: &dyn Fn(&str) -> bool| change.removed.iter().filter(|l| pred(l)).count();
        let asserts_lost = removed(&is_assert).saturating_sub(added(&is_assert));
        let is_test_attr =
            |l: &str| l.trim() == "#[test]" || l.trim_start().starts_with("#[gpui::test");
        let tests_lost = removed(&is_test_attr).saturating_sub(added(&is_test_attr));
        let ignored = added(&|l: &str| l.trim_start().starts_with("#[ignore"));
        let name = rel.display();
        if asserts_lost > 0 {
            found.push(format!(
                "{name}: {asserts_lost} fewer assertions than at HEAD"
            ));
        }
        if tests_lost > 0 {
            found.push(format!("{name}: {tests_lost} fewer tests than at HEAD"));
        }
        if ignored > 0 {
            found.push(format!("{name}: adds #[ignore]"));
        }
    }
    found
}

/// Lines the edit removed from the lint table, or a crate that stopped
/// inheriting it.
fn loosened_lints(root: &Path, edited: &[&PathBuf]) -> Vec<String> {
    let mut found = Vec::new();
    for rel in edited
        .iter()
        .filter(|f| f.file_name().is_some_and(|n| n == "Cargo.toml"))
    {
        let now = std::fs::read_to_string(root.join(rel)).unwrap_or_default();
        let Some(rel_str) = rel.to_str() else {
            continue;
        };
        let Some(head) = packages::git(root, &["show", &format!("HEAD:{rel_str}")]) else {
            continue;
        };
        let (head_lints, now_lints) = (lints::workspace_lints(&head), lints::workspace_lints(&now));
        for line in head_lints.lines().filter(|l| l.contains('=')) {
            if !now_lints.lines().any(|n| n.trim() == line.trim()) {
                found.push(format!(
                    "{}: lint `{}` removed or changed",
                    rel.display(),
                    line.trim()
                ));
            }
        }
        if inherits_lints(&head) && !inherits_lints(&now) {
            found.push(format!(
                "{}: no longer inherits the workspace lints",
                rel.display()
            ));
        }
    }
    found
}

fn inherits_lints(manifest: &str) -> bool {
    let mut in_lints = false;
    for line in manifest.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_lints = t == "[lints]";
        } else if in_lints && t.replace(' ', "") == "workspace=true" {
            return true;
        }
    }
    false
}

fn guard_note(weakened: &[String], loosened: &[String]) -> String {
    let mut note = String::new();
    if !weakened.is_empty() {
        note.push_str(
            "\n\nTests you edited got weaker. A test made green by deleting an assertion or ignoring it \
             proves nothing. Restore it, unless the behaviour it covered is gone or the test was \
             replaced on purpose: then say so in your answer.\n",
        );
        note.extend(weakened.iter().map(|w| format!("- {w}\n")));
    }
    if !loosened.is_empty() {
        note.push_str(
            "\n\nThe lint config got looser. Lints are the person's to change: restore it, or if the \
             change tightens a lint, say so in your answer.\n",
        );
        note.extend(loosened.iter().map(|w| format!("- {w}\n")));
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_assertion_lines() {
        assert!(is_assert("    assert_eq!(a, b);"));
        assert!(is_assert("assert!(x, \"{x}\");"));
        assert!(!is_assert("    // assert!(old)"));
        assert!(!is_assert("let asserted = true;"));
    }

    #[test]
    fn edited_targets_keep_only_headless_ones() {
        let files = [
            PathBuf::from("tests/tabs.rs"),
            PathBuf::from("tests/pixels.rs"),
            PathBuf::from("tests/support/mod.rs"),
            PathBuf::from("src/tabs.rs"),
        ];
        let refs: Vec<&PathBuf> = files.iter().collect();
        assert_eq!(edited_targets(&refs), vec!["tabs".to_owned()]);
    }

    /// A throwaway git repo with `file` committed as `before`, then
    /// rewritten as `after`.
    fn repo_with(file: &str, before: &str, after: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "kimbo-stop-{}-{}",
            std::process::id(),
            file.replace('/', "_")
        ));
        if root.exists() {
            std::fs::remove_dir_all(&root).expect("old fixture removed");
        }
        std::fs::create_dir_all(root.join(file).parent().expect("parent")).expect("dirs");
        std::fs::write(root.join(file), before).expect("before");
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .expect("git runs")
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "base",
        ]);
        std::fs::write(root.join(file), after).expect("after");
        root
    }

    #[test]
    fn notices_a_lost_assertion_and_an_ignore() {
        let root = repo_with(
            "tests/a.rs",
            "#[test]\nfn a() {\n    assert_eq!(1, 1);\n    assert!(true);\n}\n",
            "#[test]\n#[ignore]\nfn a() {\n    assert!(true);\n}\n",
        );
        let file = PathBuf::from("tests/a.rs");
        let found = weakened_tests(&root, &[&file]);
        assert_eq!(
            found,
            vec![
                "tests/a.rs: 1 fewer assertions than at HEAD".to_owned(),
                "tests/a.rs: adds #[ignore]".to_owned()
            ]
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_rewritten_assertion_is_not_weaker() {
        let root = repo_with(
            "tests/b.rs",
            "#[test]\nfn b() {\n    assert_eq!(1, 1);\n}\n",
            "#[test]\nfn b() {\n    assert_eq!(2 - 1, 1, \"one\");\n}\n",
        );
        let file = PathBuf::from("tests/b.rs");
        assert!(weakened_tests(&root, &[&file]).is_empty());
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn notices_a_removed_lint() {
        let before =
            "[workspace]\n\n[workspace.lints.clippy]\ntodo = \"warn\"\ndbg_macro = \"warn\"\n";
        let after = "[workspace]\n\n[workspace.lints.clippy]\ntodo = \"warn\"\n";
        let root = repo_with("Cargo.toml", before, after);
        let file = PathBuf::from("Cargo.toml");
        assert_eq!(
            loosened_lints(&root, &[&file]),
            vec!["Cargo.toml: lint `dbg_macro = \"warn\"` removed or changed".to_owned()]
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn sees_a_crate_inherit_the_lints() {
        assert!(inherits_lints(
            "[package]\nname = \"a\"\n\n[lints]\nworkspace = true\n"
        ));
        assert!(!inherits_lints(
            "[package]\nname = \"a\"\n\n[lints.clippy]\nall = \"allow\"\n"
        ));
    }

    #[test]
    fn a_stop_without_edits_or_inside_a_stop_passes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let event = Event {
            session: format!("stop-test-{}", std::process::id()),
            ..Event::default()
        };
        assert_eq!(check(&root, &event), Verdict::Allow);
        edits::record(&root, &event.session, Path::new("src/lib.rs"));
        let active = Event {
            stop_hook_active: true,
            ..event
        };
        assert_eq!(check(&root, &active), Verdict::Allow);
        edits::clear(&root, &active.session);
    }
}
