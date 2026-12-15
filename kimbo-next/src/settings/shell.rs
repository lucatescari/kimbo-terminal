//! Kimbo's shell integration scripts: today's three files, embedded, and
//! written to the own data folder's `shell/` when the user turns the
//! integration on.

use std::path::{Path, PathBuf};

use crate::data::DataPaths;

/// The folder under the own data folder that holds the scripts.
pub const DIR: &str = "shell";

/// File name and bytes of today's scripts.
pub const SCRIPTS: [(&str, &str); 3] = [
    (
        "kimbo-init.zsh",
        include_str!("../../../src-tauri/resources/shell/kimbo-init.zsh"),
    ),
    (
        "kimbo-init.bash",
        include_str!("../../../src-tauri/resources/shell/kimbo-init.bash"),
    ),
    (
        "kimbo-init.fish",
        include_str!("../../../src-tauri/resources/shell/kimbo-init.fish"),
    ),
];

/// Writes the three scripts to `own/shell/` and returns that folder.
/// Running it again rewrites the same bytes. Calls run one at a time (on,
/// off, on quickly starts two), so two never share a file's temp file.
pub fn write_scripts(data: &DataPaths) -> anyhow::Result<PathBuf> {
    static ONE_AT_A_TIME: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _one = ONE_AT_A_TIME.lock();
    for (name, text) in SCRIPTS {
        data.write(&format!("{DIR}/{name}"), text.as_bytes())?;
    }
    Ok(data.own().join(DIR))
}

/// The script for the shell at `shell_path`, as today: a path ending in
/// `fish` or `bash` picks that one, anything else zsh.
pub fn script_for(shell_path: &str) -> &'static str {
    if shell_path.ends_with("fish") {
        SCRIPTS[2].0
    } else if shell_path.ends_with("bash") {
        SCRIPTS[1].0
    } else {
        SCRIPTS[0].0
    }
}

/// The line to add to the shell's rc file. The path is in single quotes
/// (the own folder lies under "Application Support", and nothing in a
/// home folder's name may be expanded); a `'` in it becomes `'\''`.
pub fn source_line(dir: &Path, shell_path: &str) -> String {
    let path = dir.join(script_for(shell_path)).display().to_string();
    format!("source '{}'", path.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let home =
            std::env::temp_dir().join(format!("kimbo-next-shell-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        home
    }

    #[test]
    fn scripts_land_in_the_own_folder_only() {
        let home = temp_home("own");
        let data = DataPaths::from_home(&home);
        let dir = write_scripts(&data).expect("scripts written");
        assert_eq!(dir, data.own().join("shell"));
        let today = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src-tauri/resources/shell");
        for ext in ["zsh", "bash", "fish"] {
            let name = format!("kimbo-init.{ext}");
            assert_eq!(
                std::fs::read(dir.join(&name)).unwrap(),
                std::fs::read(today.join(&name)).unwrap(),
                "{name}"
            );
        }
        // Idempotent.
        assert_eq!(write_scripts(&data).unwrap(), dir);
        assert!(!data.legacy().join("shell").exists(), "legacy untouched");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// On, off, on quickly runs two writes at once (each off the UI
    /// thread). They must not share a temp file and report a false error.
    #[test]
    fn concurrent_writes_all_succeed() {
        let home = temp_home("concurrent");
        let data = DataPaths::from_home(&home);
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let data = data.clone();
                std::thread::spawn(move || {
                    (0..40)
                        .map(|_| {
                            write_scripts(&data)
                                .map(|_| ())
                                .map_err(|e| format!("{e:#}"))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let errors: Vec<String> = threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .filter_map(Result::err)
            .collect();
        assert!(
            errors.is_empty(),
            "{} failed: {:?}",
            errors.len(),
            errors.first()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn source_line_quotes_and_picks_the_shell() {
        let dir = Path::new("/x/Application Support/kimbo-next/shell");
        assert_eq!(
            source_line(dir, "/opt/homebrew/bin/fish"),
            "source '/x/Application Support/kimbo-next/shell/kimbo-init.fish'"
        );
        assert_eq!(
            source_line(dir, "/bin/bash"),
            "source '/x/Application Support/kimbo-next/shell/kimbo-init.bash'"
        );
        assert_eq!(
            source_line(dir, "/bin/zsh"),
            "source '/x/Application Support/kimbo-next/shell/kimbo-init.zsh'"
        );
        assert_eq!(
            source_line(dir, ""),
            "source '/x/Application Support/kimbo-next/shell/kimbo-init.zsh'"
        );
        // A home folder with `$`, a backquote, `"` and `'` in it: nothing
        // is expanded, and the quote is closed, escaped and reopened.
        let odd = Path::new("/Users/o'n $x `y` \"z\"/shell");
        assert_eq!(
            source_line(odd, "/bin/zsh"),
            "source '/Users/o'\\''n $x `y` \"z\"/shell/kimbo-init.zsh'"
        );
    }

    /// The line runs in a real shell: `sh` sources the file at the odd
    /// path, so the quoting holds.
    #[test]
    fn source_line_runs_in_sh() {
        let home = temp_home("quote");
        let dir = home.join("o'n $HOME `x` \"q\"");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kimbo-init.zsh"), "echo sourced-ok\n").unwrap();
        let line = source_line(&dir, "/bin/sh").replacen("source", ".", 1);
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(&line)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "sourced-ok\n",
            "{line}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
