//! `cargo xtask <task>`: the checks Claude, contributors, the git hooks and
//! CI all run. See `cargo xtask help`.

mod cmd;
#[cfg(test)]
mod lints;
mod packages;
mod targets;
mod verify;

use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
cargo xtask <task>

  verify [--changed] [--fast] [--gui]
      fmt, clippy, the data rule, the tests and cargo deny.
      --changed  only the packages touched since main
      --fast     no tests and no cargo deny (the pre-commit hook)
      --gui      also the test targets that open windows, one at a time;
                 needs KIMBO_GUI_OK=1 and nobody at the machine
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
