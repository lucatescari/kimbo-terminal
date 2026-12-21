//! PreToolUse on Bash: blocks skipping the checks (`--no-verify`, a hooks
//! path override, `[skip ci]`), pushing to `main`, and starting what opens
//! real windows (test targets that do, `cargo run` of the app) without
//! `KIMBO_GUI_OK=1`. Merging pull requests stays allowed. A speed bump, not
//! a lock: GitHub's branch rules are the real gate.

use std::path::{Path, PathBuf};

use super::shell::{self, assigned, inner, runs};
use super::{Event, Verdict};
use crate::packages::{self, ROOT_PACKAGE};
use crate::targets;

const PROTECTED: &[&str] = &["main", "master"];
const GUI_OK: &str = "KIMBO_GUI_OK";

pub fn check(root: &Path, event: &Event) -> Verdict {
    let Some(command) = &event.command else {
        return Verdict::Allow;
    };
    let cwd = if event.cwd.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        event.cwd.clone()
    };
    let gui_ok = std::env::var(GUI_OK).as_deref() == Ok("1");
    match reason(root, command, &cwd, gui_ok, 0) {
        Some(why) => Verdict::Block(format!(
            "kimbo hooks: {why} If it is still needed, tell the person what you would run and why."
        )),
        None => Verdict::Allow,
    }
}

fn reason(root: &Path, command: &str, start: &Path, gui_ok: bool, depth: u8) -> Option<String> {
    let mut cwd = start.to_path_buf();
    for words in shell::commands(command) {
        if let Some(at) = runs(&words, "cd") {
            cwd = words
                .get(at + 1)
                .map_or(cwd.clone(), |dir| cwd.join(expand_home(dir)));
            continue;
        }
        if depth < 3 {
            if let Some(inner) = inner(&words) {
                if let Some(why) = reason(root, &inner, &cwd, gui_ok, depth + 1) {
                    return Some(why);
                }
            }
        }
        let gui_ok = gui_ok || assigned(&words, GUI_OK) == Some("1");
        let why =
            git_reason(&words, command, &cwd).or_else(|| cargo_reason(root, &words, &cwd, gui_ok));
        if why.is_some() {
            return why;
        }
    }
    None
}

fn expand_home(dir: &str) -> PathBuf {
    match (dir.strip_prefix('~'), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest.trim_start_matches('/')),
        _ => PathBuf::from(dir),
    }
}

/// Git's global options before the subcommand, the working folder they set
/// and whether they override the hooks path.
struct Git<'a> {
    sub: &'a str,
    args: &'a [String],
    dir: PathBuf,
    hooks_off: bool,
}

fn git<'a>(words: &'a [String], cwd: &Path) -> Option<Git<'a>> {
    let at = runs(words, "git")?;
    let mut dir = cwd.to_path_buf();
    let mut hooks_off = false;
    let mut i = at + 1;
    while let Some(word) = words.get(i) {
        match word.as_str() {
            "-C" => {
                if let Some(d) = words.get(i + 1) {
                    dir = dir.join(d);
                }
                i += 2;
            }
            "-c" => {
                let value = words.get(i + 1).map(|v| v.to_ascii_lowercase());
                hooks_off |= value.is_some_and(|v| v.starts_with("core.hookspath="));
                i += 2;
            }
            "--git-dir" | "--work-tree" | "--namespace" => i += 2,
            w if w.starts_with('-') => i += 1,
            _ => break,
        }
    }
    let sub = words.get(i)?;
    Some(Git {
        sub,
        args: &words[i + 1..],
        dir,
        hooks_off,
    })
}

fn git_reason(words: &[String], whole: &str, cwd: &Path) -> Option<String> {
    let git = git(words, cwd)?;
    if !matches!(git.sub, "commit" | "push") {
        return None;
    }
    if git.hooks_off || shell::assigned(words, "LEFTHOOK") == Some("0") {
        return Some("overriding core.hooksPath skips the project's git hooks.".into());
    }
    if git.sub == "commit" {
        if skips_verify(git.args) {
            return Some("git commit with --no-verify or -n skips the project's checks.".into());
        }
        if has_skip_marker(whole) {
            return Some(
                "a commit message with [skip ci] or a skip-checks trailer skips CI.".into(),
            );
        }
        return None;
    }
    push_reason(git.args, &git.dir)
}

fn skips_verify(args: &[String]) -> bool {
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        if arg == "--" {
            return false;
        }
        if let Some(long) = arg.strip_prefix("--") {
            if long.len() > 3 && "no-verify".starts_with(long) {
                return true;
            }
            if [
                "message",
                "file",
                "reuse-message",
                "reedit-message",
                "template",
                "author",
                "trailer",
            ]
            .contains(&long)
            {
                i += 1;
            }
        } else if let Some(shorts) = arg.strip_prefix('-') {
            for (n, c) in shorts.char_indices() {
                if c == 'n' {
                    return true;
                }
                if "mFCct".contains(c) {
                    if n + c.len_utf8() == shorts.len() {
                        i += 1;
                    }
                    break;
                }
                if "Su".contains(c) {
                    break;
                }
            }
        }
        i += 1;
    }
    false
}

fn has_skip_marker(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "[skip ci]",
        "[ci skip]",
        "[no ci]",
        "[skip actions]",
        "[actions skip]",
        "skip-checks: true",
        "skip-checks:true",
    ]
    .iter()
    .any(|m| lower.contains(m))
}

fn push_reason(args: &[String], dir: &Path) -> Option<String> {
    let mut positional = Vec::new();
    let mut deleting = false;
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        match arg.as_str() {
            "--all" | "--mirror" => return Some(format!("git push {arg} pushes main too.")),
            "-o" | "--push-option" => {
                if args.get(i + 1).is_some_and(|v| v == "ci.skip") {
                    return Some("git push -o ci.skip skips CI.".into());
                }
                i += 1;
            }
            "--delete" | "-d" => deleting = true,
            "--repo" | "--receive-pack" | "--exec" => i += 1,
            a if a.starts_with('-') => {}
            _ => positional.push(arg.as_str()),
        }
        i += 1;
    }
    let current = packages::git(dir, &["branch", "--show-current"]).map(|b| b.trim().to_owned());
    let targets: Vec<String> = if positional.len() <= 1 {
        current.into_iter().collect()
    } else {
        positional[1..]
            .iter()
            .map(|spec| {
                let dest = spec
                    .trim_start_matches('+')
                    .rsplit(':')
                    .next()
                    .unwrap_or(spec);
                if dest == "HEAD" {
                    current.clone().unwrap_or_default()
                } else {
                    dest.trim_start_matches("refs/heads/").to_owned()
                }
            })
            .collect()
    };
    let hit = targets.iter().find(|t| PROTECTED.contains(&t.as_str()))?;
    Some(if deleting {
        format!("git push --delete {hit} deletes a main branch.")
    } else {
        format!("git push to {hit} skips the pull request.")
    })
}

/// The cargo subcommand and its arguments up to `--`.
fn cargo(words: &[String]) -> Option<(&str, &[String])> {
    let at = runs(words, "cargo")?;
    let rest = &words[at + 1..];
    let sub = rest
        .iter()
        .position(|w| !w.starts_with('-') && !w.starts_with('+'))?;
    let args = &rest[sub + 1..];
    let end = args.iter().position(|w| w == "--").unwrap_or(args.len());
    Some((rest[sub].as_str(), &args[..end]))
}

/// What a cargo invocation selects in the root package.
#[derive(Debug, Default)]
struct Selection {
    packages: Vec<String>,
    workspace: bool,
    other_manifest: bool,
    any_target: bool,
    all_tests: bool,
    tests: Vec<String>,
}

/// The value of `flag` at `args[*i]`: `--flag value`, `--flag=value`, or
/// for `-p` also `-pvalue`. Moves `i` past a separate value.
fn flag_value(args: &[String], i: &mut usize, flag: &str) -> Option<String> {
    let arg = &args[*i];
    if arg == flag {
        *i += 1;
        return args.get(*i).cloned();
    }
    let rest = arg.strip_prefix(flag)?;
    if let Some(value) = rest.strip_prefix('=') {
        return Some(value.to_owned());
    }
    (flag == "-p" && !rest.is_empty()).then(|| rest.to_owned())
}

fn select(args: &[String]) -> Selection {
    let mut sel = Selection::default();
    let mut i = 0;
    while i < args.len() {
        if let Some(p) =
            flag_value(args, &mut i, "-p").or_else(|| flag_value(args, &mut i, "--package"))
        {
            sel.packages.push(p);
        } else if let Some(t) = flag_value(args, &mut i, "--test") {
            sel.any_target = true;
            sel.tests.push(t);
        } else if let Some(m) = flag_value(args, &mut i, "--manifest-path") {
            sel.other_manifest = m.trim_start_matches("./") != "Cargo.toml";
        } else {
            match args[i].as_str() {
                "--workspace" | "--all" => sel.workspace = true,
                "--tests" | "--all-targets" => {
                    sel.any_target = true;
                    sel.all_tests = true;
                }
                "--lib" | "--doc" | "--bins" | "--examples" | "--benches" => sel.any_target = true,
                "--bin" | "--example" | "--bench" => {
                    sel.any_target = true;
                    i += 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    sel
}

/// Whether the root package is what cargo works on from `cwd`.
fn root_in_scope(root: &Path, sel: &Selection, cwd: &Path) -> bool {
    if sel.other_manifest {
        return false;
    }
    if sel.workspace {
        return true;
    }
    if !sel.packages.is_empty() {
        return sel.packages.iter().any(|p| p == ROOT_PACKAGE);
    }
    match super::relative(root, cwd) {
        Some(rel) => !["crates", "tools", "xtask", "fuzz"]
            .iter()
            .any(|dir| rel.starts_with(dir)),
        None => false,
    }
}

fn cargo_reason(root: &Path, words: &[String], cwd: &Path, gui_ok: bool) -> Option<String> {
    if gui_ok {
        return None;
    }
    let (sub, args) = cargo(words)?;
    let sel = select(args);
    if !root_in_scope(root, &sel, cwd) {
        return None;
    }
    match sub {
        "test" | "t" => {
            let window: Vec<&String> = sel
                .tests
                .iter()
                .filter(|t| targets::opens_windows(t) || t.contains('*'))
                .collect();
            if !sel.any_target || sel.all_tests {
                Some(format!(
                    "this cargo test runs every test target, the ones that open real windows and catch typing included. \
                     Name the targets (--lib, --test <name>) or use `cargo xtask verify`; with nobody at the machine, \
                     prefix {GUI_OK}=1."
                ))
            } else if !window.is_empty() {
                let names: Vec<&str> = window.iter().map(|t| t.as_str()).collect();
                Some(format!(
                    "{} open real windows that catch typing. Run them only with nobody at the machine, prefixed {GUI_OK}=1.",
                    names.join(", ")
                ))
            } else {
                None
            }
        }
        "run" | "r" => Some(format!(
            "cargo run starts the app with the real HOME, so it reads and overwrites the person's settings and tabs. \
             Use a test, or a second instance with HOME and CFFIXED_USER_HOME in a temporary folder, prefixed {GUI_OK}=1."
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .canonicalize()
            .expect("repo root")
    }

    fn why(command: &str) -> Option<String> {
        let root = root();
        reason(&root, command, &root, false, 0)
    }

    fn blocked(command: &str) {
        assert!(why(command).is_some(), "should block: {command}");
    }

    fn allowed(command: &str) {
        assert_eq!(why(command), None, "should allow: {command}");
    }

    #[test]
    fn blocks_skipping_the_git_hooks() {
        blocked("git commit --no-verify -m x");
        blocked("git commit --no-ver -m x");
        blocked("git commit -nm x");
        blocked("git commit -am x -n");
        blocked("git -c core.hooksPath=/dev/null commit -m x");
        blocked("cd /tmp && git commit -m 'x [skip ci]'");
        blocked("git commit -F - <<'EOF'\nfix\n\nskip-checks: true\nEOF");
    }

    #[test]
    fn allows_ordinary_commits() {
        allowed("git commit -m 'no -n here'");
        allowed("git commit -am 'Add the n flag docs'");
        allowed("git commit --amend --no-edit");
        allowed("echo git commit --no-verify");
    }

    #[test]
    fn blocks_pushing_to_main() {
        blocked("git push origin main");
        blocked("git push origin HEAD:main");
        blocked("git push origin +feature:refs/heads/main");
        blocked("git push --all");
        blocked("git push -o ci.skip origin feature");
        blocked("git push --delete origin master");
        blocked(r#"bash -c "git push origin main""#);
    }

    #[test]
    fn allows_pushing_a_branch() {
        allowed("git push -u origin chore/xtask");
        allowed("git push origin feature:feature");
        allowed("gh pr merge 12 --squash");
    }

    #[test]
    fn blocks_tests_that_open_windows() {
        blocked("cargo test");
        blocked("cargo test --workspace");
        blocked("cargo test --tests");
        blocked("cargo test --test pixels");
        blocked("cargo test --test keys_appkit -- --nocapture");
        blocked("cargo test --lib --test=lifecycle");
        blocked("cargo test -p kimbo --all-targets");
        blocked("cd crates/kimbo-vt && cd ../.. && cargo test");
    }

    #[test]
    fn allows_headless_tests() {
        allowed("cargo test --lib");
        allowed("cargo test --test theme_pixels --test tabs");
        allowed("cargo test -p kimbo-vt");
        allowed("cargo test -pkimbo-config --tests");
        allowed("cd crates/kimbo-vt && cargo test");
        allowed("cargo test --manifest-path tools/vt-reference/Cargo.toml");
        allowed("cargo xtask verify");
        allowed("cargo clippy --workspace --all-targets -- -D warnings");
    }

    #[test]
    fn gui_ok_lets_window_targets_and_run_through() {
        allowed("KIMBO_GUI_OK=1 cargo test --test pixels");
        allowed("KIMBO_GUI_OK=1 cargo run");
        let root = root();
        assert_eq!(reason(&root, "cargo test", &root, true, 0), None);
    }

    #[test]
    fn blocks_running_the_app() {
        blocked("cargo run");
        blocked("cargo run --release -- --version");
        allowed("cargo run -p sign-update -- --help");
        allowed("cargo xtask help");
    }

    #[test]
    fn verdict_names_the_way_out() {
        let event = Event {
            command: Some("git push origin main".into()),
            ..Event::default()
        };
        match check(&root(), &event) {
            Verdict::Block(message) => assert!(message.contains("skips the pull request")),
            Verdict::Allow => panic!("push to main allowed"),
        }
    }
}
