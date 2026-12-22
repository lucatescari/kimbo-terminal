//! `cargo xtask verify`: every check in one command, one summary line each.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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
    /// Commands run once `argv` succeeded, several at a time.
    pub side_by_side: Vec<Vec<String>>,
    /// Commands run after those, one at a time with nothing beside them.
    pub alone: Vec<Vec<String>>,
}

impl Step {
    fn new(name: impl Into<String>, argv: Vec<String>) -> Self {
        Self {
            name: name.into(),
            argv,
            env: Vec::new(),
            side_by_side: Vec::new(),
            alone: Vec::new(),
        }
    }

    /// Runs the step. The output of its failed commands comes last, so the
    /// end of the log says what went wrong.
    fn run(&self, root: &Path) -> io::Result<cmd::Outcome> {
        let mut all = cmd::run(&self.argv, root, &self.env, None)?;
        if !all.success {
            return Ok(all);
        }
        let mut outcomes = run_side_by_side(&self.side_by_side, lanes(), |argv| {
            cmd::run(argv, root, &self.env, None)
        })?;
        for argv in &self.alone {
            outcomes.push(cmd::run(argv, root, &self.env, None)?);
        }
        outcomes.sort_by_key(|out| !out.success);
        for out in outcomes {
            all.success &= out.success;
            all.timed_out |= out.timed_out;
            all.output.push_str(&out.output);
        }
        Ok(all)
    }
}

/// How many test programs run at once. Each has threads of its own, so a
/// third of the cores: a small CI machine runs them one by one.
fn lanes() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    (cores / 3).clamp(1, 4)
}

/// Runs every command, at most `lanes` at a time; the results are in the
/// order of `commands`.
fn run_side_by_side<T: Send>(
    commands: &[Vec<String>],
    lanes: usize,
    run: impl Fn(&[String]) -> io::Result<T> + Sync,
) -> io::Result<Vec<T>> {
    let queue = Mutex::new(commands.iter().enumerate());
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..lanes {
            scope.spawn(|| loop {
                let next = queue.lock().expect("no lane panics").next();
                let Some((ix, argv)) = next else {
                    return;
                };
                let result = run(argv);
                done.lock().expect("no lane panics").push((ix, result));
            });
        }
    });
    let mut done = done.into_inner().expect("no lane panics");
    done.sort_by_key(|(ix, _)| *ix);
    done.into_iter().map(|(_, result)| result).collect()
}

const ENGINE_PACKAGE: &str = "kimbo-vt";

/// Headless targets that measure time under load: another test program
/// beside them would be measured too.
const TIMED_TARGETS: &[&str] = &["pane"];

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
    steps.push(Step::new(
        "structure",
        cmd::strings(&["cargo", "xtask", "structure"]),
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
        steps.push(Step::new(
            "layers",
            cmd::strings(&["cargo", "xtask", "layers"]),
        ));
    }
    if options.fast {
        return steps;
    }
    if scope.includes_root() {
        let one = cmd::strings(&["cargo", "test", "-p", ROOT_PACKAGE]);
        let mut build = one.clone();
        build.extend(cmd::strings(&["--no-run", "--lib"]));
        let mut lib = one.clone();
        lib.push("--lib".to_owned());
        let mut side_by_side = vec![lib];
        let mut alone = Vec::new();
        for target in test_targets.iter().filter(|t| !targets::opens_windows(t)) {
            let select = ["--test".to_owned(), target.clone()];
            build.extend(select.clone());
            let mut test = one.clone();
            test.extend(select);
            if TIMED_TARGETS.contains(&target.as_str()) {
                alone.push(test);
            } else {
                side_by_side.push(test);
            }
        }
        let mut step = Step::new("tests: kimbo (headless)", build);
        step.side_by_side = side_by_side;
        step.alone = alone;
        steps.push(step);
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
        let out = step.run(root)?;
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
        cmd::strings(&["pixels", "tabs", "keys_appkit", "pane", "theme_pixels"])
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
                "structure",
                "data-rule",
                "data-rule-test",
                "layers",
                "tests: kimbo (headless)",
                "tests: crates and tools",
                "fuzz targets compile",
                "cargo deny"
            ]
        );
        assert_eq!(
            steps[7].argv.join(" "),
            "cargo test -p kimbo --no-run --lib --test tabs --test pane --test theme_pixels"
        );
        let joined = |c: &[Vec<String>]| c.iter().map(|a| a.join(" ")).collect::<Vec<_>>();
        assert_eq!(
            joined(&steps[7].side_by_side),
            [
                "cargo test -p kimbo --lib",
                "cargo test -p kimbo --test tabs",
                "cargo test -p kimbo --test theme_pixels"
            ]
        );
        assert_eq!(
            joined(&steps[7].alone),
            ["cargo test -p kimbo --test pane"],
            "the timed target has the machine to itself"
        );
        assert_eq!(
            steps[8].argv.join(" "),
            "cargo test --no-fail-fast --workspace --exclude kimbo"
        );
    }

    #[test]
    fn one_failed_command_fails_the_step_and_ends_its_log() {
        let sh = |script: &str| cmd::strings(&["sh", "-c", script]);
        let mut step = Step::new("probe", sh("echo built"));
        step.side_by_side = vec![sh("echo broken; exit 1"), sh("echo fine")];
        step.alone = vec![sh("echo last")];
        let out = step.run(Path::new(".")).expect("sh runs");
        assert!(!out.success);
        assert_eq!(out.output, "built\nfine\nlast\nbroken\n");

        step.side_by_side.remove(0);
        assert!(step.run(Path::new(".")).expect("sh runs").success);

        step.argv = sh("echo no build; exit 1");
        let out = step.run(Path::new(".")).expect("sh runs");
        assert!(!out.success);
        assert_eq!(out.output, "no build\n", "nothing runs without a build");
    }

    #[test]
    fn every_command_runs_once_within_the_lanes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let commands: Vec<_> = (0..9).map(|i| vec![i.to_string()]).collect();
        let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let ran = run_side_by_side(&commands, 3, |argv| {
            most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(10));
            now.fetch_sub(1, Ordering::SeqCst);
            Ok(argv[0].clone())
        })
        .expect("all run");
        assert_eq!(ran, ["0", "1", "2", "3", "4", "5", "6", "7", "8"]);
        assert!((2..=3).contains(&most.load(Ordering::SeqCst)));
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
                "structure",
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
                "structure",
                "tests: crates and tools",
                "fuzz targets compile"
            ]
        );
        assert_eq!(
            steps[1].argv.join(" "),
            "cargo clippy -p kimbo-vt --all-targets -- -D warnings"
        );
        assert_eq!(steps[2].argv.join(" "), "cargo xtask comments");
        assert_eq!(steps[3].argv.join(" "), "cargo xtask structure");
        assert_eq!(
            steps[4].argv.join(" "),
            "cargo test --no-fail-fast -p kimbo-vt"
        );
        assert_eq!(
            steps[5].argv.join(" "),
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
