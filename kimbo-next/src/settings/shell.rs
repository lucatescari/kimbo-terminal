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
/// Running it again rewrites the same bytes.
pub fn write_scripts(data: &DataPaths) -> anyhow::Result<PathBuf> {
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

/// The line to add to the shell's rc file. The path is quoted (the own
/// folder lies under "Application Support").
pub fn source_line(dir: &Path, shell_path: &str) -> String {
    format!("source \"{}\"", dir.join(script_for(shell_path)).display())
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

    #[test]
    fn source_line_quotes_and_picks_the_shell() {
        let dir = Path::new("/x/Application Support/kimbo-next/shell");
        assert_eq!(
            source_line(dir, "/opt/homebrew/bin/fish"),
            "source \"/x/Application Support/kimbo-next/shell/kimbo-init.fish\""
        );
        assert_eq!(
            source_line(dir, "/bin/bash"),
            "source \"/x/Application Support/kimbo-next/shell/kimbo-init.bash\""
        );
        assert_eq!(
            source_line(dir, "/bin/zsh"),
            "source \"/x/Application Support/kimbo-next/shell/kimbo-init.zsh\""
        );
        assert_eq!(
            source_line(dir, ""),
            "source \"/x/Application Support/kimbo-next/shell/kimbo-init.zsh\""
        );
    }
}
