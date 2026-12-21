//! `cargo xtask verify`: every check in one command, one summary line each.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::cmd;
use crate::packages::{self, Scope, ROOT_PACKAGE};
use crate::targets;

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    changed: bool,
    base: Option<String>,
    fast: bool,
    gui: bool,
}

fn parse(args: &[String]) -> anyhow::Result<Options> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--changed" => options.changed = true,
            "--base" => {
                let rev = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("verify: --base needs a commit"))?;
                options.base = Some(rev.clone());
            }
            "--fast" => options.fast = true,
            "--gui" => options.gui = true,
            other => anyhow::bail!("verify: unknown option `{other}`"),
        }
    }
    if options.gui && std::env::var("KIMBO_GUI_OK").as_deref() != Ok("1") {
        anyhow::bail!(
            "verify --gui opens real windows that catch typing; run it only with nobody \
             at the machine, as KIMBO_GUI_OK=1 cargo xtask verify --gui"
        );
    }
    if options.base.is_some() && !options.changed {
        anyhow::bail!("verify: --base goes with --changed");
    }
    Ok(options)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    pub name: String,
    pub argv: Vec<String>,
    pub env: Vec<(&'static str, &'static str)>,
}

impl Step {
    fn new(name: impl Into<String>, argv: Vec<String>) -> Self {
        Self {
            name: name.into(),
            argv,
            env: Vec::new(),
        }
    }
}

const ENGINE_PACKAGE: &str = "kimbo-vt";

fn package_args(scope: &Scope) -> Vec<String> {
    match scope {
        Scope::All => vec!["--workspace".into()],
        Scope::Packages(set) => set
            .iter()
            .flat_map(|p| ["-p".to_owned(), p.clone()])
            .collect(),
    }
}

/// The steps for `scope`, in order. `test_targets` are the root package's
/// `tests/*.rs` names.
fn steps(scope: &Scope, options: &Options, test_targets: &[String], deny: bool) -> Vec<Step> {
    let mut steps = vec![Step::new(
        "fmt",
        cmd::strings(&["cargo", "fmt", "--all", "--check"]),
    )];
    let mut clippy = cmd::strings(&["cargo", "clippy"]);
    clippy.extend(package_args(scope));
    clippy.extend(cmd::strings(&["--all-targets", "--", "-D", "warnings"]));
    steps.push(Step::new("clippy", clippy));
    steps.push(Step::new(
        "comments",
        cmd::strings(&["cargo", "xtask", "comments"]),
    ));
    if scope.includes_root() {
        steps.push(Step::new(
            "data-rule",
            cmd::strings(&["./scripts/check-data-rule.sh"]),
        ));
        steps.push(Step::new(
            "data-rule-test",
            cmd::strings(&["./scripts/check-data-rule-test.sh"]),
        ));
        let mut layers = cmd::strings(&["cargo", "xtask", "layers"]);
        if let Some(base) = &options.base {
            layers.extend(["--base".to_owned(), base.clone()]);
        }
        steps.push(Step::new("layers", layers));
    }
    if options.fast {
        return steps;
    }
    if scope.includes_root() {
        let mut test = cmd::strings(&[
            "cargo",
            "test",
            "--no-fail-fast",
            "-p",
            ROOT_PACKAGE,
            "--lib",
        ]);
        for target in test_targets.iter().filter(|t| !targets::opens_windows(t)) {
            test.extend(["--test".to_owned(), target.clone()]);
        }
        steps.push(Step::new("tests: kimbo (headless)", test));
    }
    let others: Vec<String> = match scope {
        Scope::All => vec![
            "--workspace".into(),
            "--exclude".into(),
            ROOT_PACKAGE.into(),
        ],
        Scope::Packages(set) => set
            .iter()
            .filter(|p| *p != ROOT_PACKAGE)
            .flat_map(|p| ["-p".to_owned(), p.clone()])
            .collect(),
    };
    if !others.is_empty() {
        let mut test = cmd::strings(&["cargo", "test", "--no-fail-fast"]);
        test.extend(others);
        steps.push(Step::new("tests: crates and tools", test));
    }
    // fuzz/ is a workspace of its own on kimbo-vt's public API, so nothing
    // above builds it. The check needs no Zig: only the ghostty feature does.
    let engine_changed = match scope {
        Scope::All => true,
        Scope::Packages(set) => set.contains(ENGINE_PACKAGE),
    };
    if engine_changed {
        steps.push(Step::new(
            "fuzz targets compile",
            cmd::strings(&[
                "cargo",
                "check",
                "--manifest-path",
                "fuzz/Cargo.toml",
                "--all-targets",
            ]),
        ));
    }
    if deny && *scope == Scope::All {
        steps.push(Step::new(
            "cargo deny",
            cmd::strings(&["cargo", "deny", "check"]),
        ));
    }
    if options.gui && scope.includes_root() {
        for target in test_targets.iter().filter(|t| targets::opens_windows(t)) {
            let mut step = Step::new(
                format!("gui: {target}"),
                cmd::strings(&["cargo", "test", "--test", target]),
            );
            step.env.push(("KIMBO_GUI_OK", "1"));
            steps.push(step);
        }
    }
    steps
}

fn deny_available(root: &Path) -> bool {
    let probe = cmd::run(
        &cmd::strings(&["cargo", "deny", "--version"]),
        root,
        &[],
        None,
    );
    matches!(probe, Ok(out) if out.success)
}

pub fn run(root: &Path, args: &[String]) -> anyhow::Result<bool> {
    let options = parse(args)?;
    let scope = if options.changed {
        let files = packages::changed_files(root, options.base.as_deref())?;
        packages::scope_of(root, files.iter().map(Path::new))
    } else {
        Scope::All
    };
    if scope.is_empty() {
        println!("verify: no package changed, nothing to check");
        return Ok(true);
    }
    let wants_deny = !options.fast && scope == Scope::All && root.join("deny.toml").exists();
    let deny = wants_deny && deny_available(root);
    if wants_deny && !deny {
        if std::env::var_os("CI").is_some() {
            anyhow::bail!("cargo deny is not installed (cargo install --locked cargo-deny)");
        }
        println!(
            "verify: cargo deny is not installed, skipping it (cargo install --locked cargo-deny)"
        );
    }
    let steps = steps(&scope, &options, &targets::all(root)?, deny);
    let logs = root.join("target").join("xtask-logs");
    let mut summary = Vec::new();
    let mut ok = true;
    for step in &steps {
        let started = Instant::now();
        println!("verify: {} ...", step.name);
        let out = cmd::run(&step.argv, root, &step.env, None)?;
        let secs = started.elapsed().as_secs();
        if out.success {
            summary.push(format!("PASS  {} ({secs} s)", step.name));
        } else {
            ok = false;
            if out.timed_out {
                println!("verify: {} timed out", step.name);
            }
            let log = write_log(&logs, &step.name, &out.output);
            println!("{}", cmd::tail(&out.output, 40));
            summary.push(format!(
                "FAIL  {} ({secs} s)  log: {}",
                step.name,
                log.display()
            ));
        }
    }
    println!("\nverify summary");
    for line in &summary {
        println!("  {line}");
    }
    println!(
        "{}",
        if ok {
            "All checks passed."
        } else {
            "Some checks failed."
        }
    );
    Ok(ok)
}

fn write_log(dir: &Path, name: &str, output: &str) -> PathBuf {
    let file: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{file}.log"));
    if let Err(err) = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, output)) {
        eprintln!("verify: could not write {}: {err}", path.display());
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(steps: &[Step]) -> Vec<&str> {
        steps.iter().map(|s| s.name.as_str()).collect()
    }

    fn targets() -> Vec<String> {
        cmd::strings(&["pixels", "tabs", "keys_appkit", "theme_pixels"])
    }

    #[test]
    fn full_run_tests_only_headless_targets() {
        let steps = steps(&Scope::All, &Options::default(), &targets(), true);
        assert_eq!(
            names(&steps),
            [
                "fmt",
                "clippy",
                "comments",
                "data-rule",
                "data-rule-test",
                "layers",
                "tests: kimbo (headless)",
                "tests: crates and tools",
                "fuzz targets compile",
                "cargo deny"
            ]
        );
        let test = &steps[6].argv.join(" ");
        assert_eq!(
            test,
            "cargo test --no-fail-fast -p kimbo --lib --test tabs --test theme_pixels"
        );
        assert_eq!(
            steps[7].argv.join(" "),
            "cargo test --no-fail-fast --workspace --exclude kimbo"
        );
    }

    #[test]
    fn fast_stops_after_the_lints() {
        let options = Options {
            fast: true,
            ..Options::default()
        };
        let steps = steps(&Scope::All, &options, &targets(), true);
        assert_eq!(
            names(&steps),
            [
                "fmt",
                "clippy",
                "comments",
                "data-rule",
                "data-rule-test",
                "layers"
            ]
        );
    }

    #[test]
    fn a_crate_scope_skips_the_root_checks() {
        let scope = Scope::Packages(["kimbo-vt".to_owned()].into());
        let steps = steps(&scope, &Options::default(), &targets(), true);
        assert_eq!(
            names(&steps),
            [
                "fmt",
                "clippy",
                "comments",
                "tests: crates and tools",
                "fuzz targets compile"
            ]
        );
        assert_eq!(
            steps[1].argv.join(" "),
            "cargo clippy -p kimbo-vt --all-targets -- -D warnings"
        );
        assert_eq!(steps[2].argv.join(" "), "cargo xtask comments");
        assert_eq!(
            steps[3].argv.join(" "),
            "cargo test --no-fail-fast -p kimbo-vt"
        );
        assert_eq!(
            steps[4].argv.join(" "),
            "cargo check --manifest-path fuzz/Cargo.toml --all-targets"
        );
    }

    #[test]
    fn the_fuzz_check_runs_only_when_the_engine_changed() {
        let scope = Scope::Packages(["kimbo-config".to_owned()].into());
        let steps = steps(&scope, &Options::default(), &targets(), true);
        assert!(!names(&steps).contains(&"fuzz targets compile"));
    }

    #[test]
    fn gui_adds_each_window_target_alone() {
        let options = Options {
            gui: true,
            ..Options::default()
        };
        let steps = steps(&Scope::All, &options, &targets(), false);
        let gui: Vec<&Step> = steps
            .iter()
            .filter(|s| s.name.starts_with("gui: "))
            .collect();
        assert_eq!(gui.len(), 2);
        assert_eq!(gui[0].argv.join(" "), "cargo test --test pixels");
        assert_eq!(gui[1].argv.join(" "), "cargo test --test keys_appkit");
        assert!(gui.iter().all(|s| s.env == [("KIMBO_GUI_OK", "1")]));
    }

    #[test]
    fn rejects_unknown_options() {
        assert!(parse(&cmd::strings(&["--fats"])).is_err());
        assert_eq!(
            parse(&cmd::strings(&["--changed", "--fast"])).expect("valid"),
            Options {
                changed: true,
                fast: true,
                ..Options::default()
            }
        );
        assert_eq!(
            parse(&cmd::strings(&["--changed", "--base", "abc123"]))
                .expect("valid")
                .base
                .as_deref(),
            Some("abc123")
        );
        assert!(parse(&cmd::strings(&["--changed", "--base"])).is_err());
        assert!(parse(&cmd::strings(&["--base", "abc123"])).is_err());
    }
}
