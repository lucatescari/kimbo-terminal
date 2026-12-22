//! Kimbo's shell integration scripts (zsh, bash, fish), embedded, and
//! written to the data folder's `shell/` when the user turns the
//! integration on.

use std::path::{Path, PathBuf};

use crate::data::DataPaths;

/// The folder under the data folder that holds the scripts.
pub const DIR: &str = "shell";

pub const SCRIPTS: [(&str, &str); 3] = [
    (
        "kimbo-init.zsh",
        include_str!("../../assets/shell/kimbo-init.zsh"),
    ),
    (
        "kimbo-init.bash",
        include_str!("../../assets/shell/kimbo-init.bash"),
    ),
    (
        "kimbo-init.fish",
        include_str!("../../assets/shell/kimbo-init.fish"),
    ),
];

/// Writes the three scripts to `shell/` in the data folder and returns
/// that folder.
/// Running it again rewrites the same bytes. Calls run one at a time (on,
/// off, on quickly starts two), so two never share a file's temp file.
pub fn write_scripts(data: &DataPaths) -> anyhow::Result<PathBuf> {
    static ONE_AT_A_TIME: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _one = ONE_AT_A_TIME.lock();
    for (name, text) in SCRIPTS {
        data.write(&format!("{DIR}/{name}"), text.as_bytes())?;
    }
    Ok(data.dir().join(DIR))
}

/// SHA-256 of the scripts earlier versions wrote. [`refresh_installed`]
/// replaces only these, so a script the user edited stays theirs. Add the
/// old hash when a script changes.
const SHIPPED: [&str; 2] = [
    "3daf94dc6ebaf89fc07ba9921587914f2ac9d3f1e395c3c17c422d021e180d4e",
    "225bdbea398bedfd6f071b65719859dbc1048d0f3fd978e5d5c2313a55e6c9fe",
];

/// No script comes near this size.
const MAX_SCRIPT_BYTES: u64 = 64 * 1024;

/// Brings the scripts an earlier version wrote up to date: the user's rc
/// file sources them, and nothing else would ever replace them. Installs
/// nothing new.
pub fn refresh_installed(data: &DataPaths) -> anyhow::Result<()> {
    refresh_shipped(data, &SHIPPED)
}

fn refresh_shipped(data: &DataPaths, shipped: &[&str]) -> anyhow::Result<()> {
    for (name, text) in SCRIPTS {
        let rel = format!("{DIR}/{name}");
        let Some(installed) = data.read_capped(&rel, MAX_SCRIPT_BYTES)? else {
            continue;
        };
        if shipped.contains(&sha256(&installed).as_str()) {
            data.write(&rel, text.as_bytes())?;
        }
    }
    Ok(())
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The script for the shell at `shell_path`: a path ending in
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
/// (the data folder lies under "Application Support", and nothing in a
/// home folder's name may be expanded); a `'` in it becomes `'\''`.
pub fn source_line(dir: &Path, shell_path: &str) -> String {
    let path = dir.join(script_for(shell_path)).display().to_string();
    format!("source '{}'", path.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("kimbo-shell-{}-{tag}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        std::fs::create_dir_all(&home).unwrap();
        home
    }

    #[test]
    fn scripts_land_in_the_data_folder() {
        let home = temp_home("own");
        let data = DataPaths::for_home(&home);
        let dir = write_scripts(&data).expect("scripts written");
        assert_eq!(dir, data.dir().join("shell"));
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/shell");
        for ext in ["zsh", "bash", "fish"] {
            let name = format!("kimbo-init.{ext}");
            assert_eq!(
                std::fs::read(dir.join(&name)).unwrap(),
                std::fs::read(source.join(&name)).unwrap(),
                "{name}"
            );
        }
        // Idempotent.
        assert_eq!(write_scripts(&data).unwrap(), dir);
        std::fs::remove_dir_all(&home).ok();
    }

    /// An old script of ours is replaced, one the user edited is not, and
    /// a script that was never installed is not added.
    #[test]
    fn only_our_own_old_scripts_are_refreshed() {
        let home = temp_home("refresh");
        let data = DataPaths::for_home(&home);
        refresh_shipped(&data, &[]).expect("nothing installed");
        assert!(!data.dir().join(DIR).exists(), "nothing was installed");

        data.write("shell/kimbo-init.zsh", b"abc").unwrap();
        data.write("shell/kimbo-init.bash", b"abc # mine").unwrap();
        // SHA-256 of "abc", from FIPS 180-2.
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        refresh_shipped(&data, &[abc]).expect("refreshed");

        let read = |name: &str| data.read(&format!("shell/{name}")).unwrap();
        assert_eq!(
            read("kimbo-init.zsh").as_deref(),
            Some(SCRIPTS[0].1.as_bytes())
        );
        assert_eq!(read("kimbo-init.bash").as_deref(), Some(&b"abc # mine"[..]));
        assert_eq!(read("kimbo-init.fish"), None);
        std::fs::remove_dir_all(&home).ok();
    }

    /// On, off, on quickly runs two writes at once (each off the UI
    /// thread). They must not share a temp file and report a false error.
    #[test]
    fn concurrent_writes_all_succeed() {
        let home = temp_home("concurrent");
        let data = DataPaths::for_home(&home);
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
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn source_line_quotes_and_picks_the_shell() {
        let dir = Path::new("/x/Application Support/kimbo/shell");
        assert_eq!(
            source_line(dir, "/opt/homebrew/bin/fish"),
            "source '/x/Application Support/kimbo/shell/kimbo-init.fish'"
        );
        assert_eq!(
            source_line(dir, "/bin/bash"),
            "source '/x/Application Support/kimbo/shell/kimbo-init.bash'"
        );
        assert_eq!(
            source_line(dir, "/bin/zsh"),
            "source '/x/Application Support/kimbo/shell/kimbo-init.zsh'"
        );
        assert_eq!(
            source_line(dir, ""),
            "source '/x/Application Support/kimbo/shell/kimbo-init.zsh'"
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
        std::fs::remove_dir_all(&home).ok();
    }
}
