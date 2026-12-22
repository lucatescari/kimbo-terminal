//! `cargo xtask <task>`: the checks Claude, contributors, the git hooks and
//! CI all run. See `cargo xtask help`.

mod cmd;
mod comments;
mod git_hooks;
mod hook;
mod layers;
mod licences;
mod lints;
mod packages;
mod structure;
mod targets;
mod verify;

use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
cargo xtask <task>

  verify [--changed [--base <commit>]] [--fast] [--gui]
      fmt, clippy, the data rule, the tests and cargo deny.
      --changed  only the packages touched since main
      --base     since this commit instead of main (CI: the pull request's base)
      --fast     no tests and no cargo deny (the pre-commit hook)
      --gui      also the test targets that open windows, one at a time;
                 needs KIMBO_GUI_OK=1 and nobody at the machine
  install-hooks [--force]
      git hooks: pre-commit and pre-push run `verify --changed --fast`
  comments
      the comment rules (AGENTS.md) on every tracked Rust file
  layers
      the app's module layers (AGENTS.md): no import goes up or between views
  structure
      which crate builds on which, how long a file may get, and what drawing
      code leaves to the layers below (AGENTS.md)
  licences <file>
      the licence texts of the crates in the app, for the app bundle
  hook <pre-edit|post-edit|stop|bash-guard>
      a Claude Code hook (.claude/settings.json); reads the event JSON on
      stdin, exit 2 blocks. KIMBO_HOOKS=off turns them all off.
";

fn root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().map(PathBuf::from).unwrap_or(manifest)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = root();
    let result = match args.first().map(String::as_str) {
        Some("verify") => verify::run(&root, &args[1..]),
        Some("install-hooks") => git_hooks::run(&root, &args[1..]),
        Some("comments") => comments::run(&root),
        Some("layers") => layers::run(&root, &args[1..]),
        Some("structure") => structure::run(&root, &args[1..]),
        Some("licences") => licences::run(&root, &args[1..]),
        Some("hook") => return ExitCode::from(hook::run(&root, args.get(1).map(String::as_str))),
        Some("help") | None => {
            print!("{HELP}");
            Ok(true)
        }
        Some(other) => Err(anyhow::anyhow!(
            "unknown task `{other}`, see `cargo xtask help`"
        )),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("xtask: {err:#}");
            ExitCode::FAILURE
        }
    }
}
