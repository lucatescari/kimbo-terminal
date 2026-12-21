//! `cargo xtask install-hooks`: a pre-commit and a pre-push git hook, each
//! one line that calls back into xtask, so the checks they run change with
//! the code and never need installing again. Both run only the fast
//! checks: git opens the connection to the remote before pre-push starts, and
//! GitHub closes an SSH connection that stays quiet for long, so a pre-push
//! that ran the test suites would make the push fail. pre-push still matters:
//! a rebase or a merge makes commits without running pre-commit.

use std::path::{Path, PathBuf};

const MARK: &str = "# Installed by cargo xtask install-hooks.";

pub const HOOKS: &[(&str, &str)] = &[
    ("pre-commit", "cargo xtask verify --changed --fast"),
    ("pre-push", "cargo xtask verify --changed --fast"),
];

pub fn script(command: &str) -> String {
    format!("#!/bin/sh\n{MARK}\nexec {command}\n")
}

/// Writes the hooks into `dir`. A hook that is there already and was not
/// written by this task is left alone unless `force`.
pub fn install(dir: &Path, force: bool) -> anyhow::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let mut written = Vec::new();
    for (name, command) in HOOKS {
        let path = dir.join(name);
        if let Ok(existing) = std::fs::read_to_string(&path) {
            if !existing.contains(MARK) && !force {
                anyhow::bail!(
                    "{} exists and is not ours; move it away or pass --force",
                    path.display()
                );
            }
        }
        std::fs::write(&path, script(command))?;
        set_executable(&path)?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(unix)]
fn set_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

pub fn run(root: &Path, args: &[String]) -> anyhow::Result<bool> {
    let force = match args {
        [] => false,
        [flag] if flag == "--force" => true,
        _ => anyhow::bail!("install-hooks takes only --force"),
    };
    let dir = crate::packages::git(root, &["rev-parse", "--git-path", "hooks"])
        .map(|d| root.join(d.trim()))
        .ok_or_else(|| anyhow::anyhow!("not a git checkout"))?;
    for path in install(&dir, force)? {
        println!("installed {}", path.display());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kimbo-git-hooks-{}-{name}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("old dir removed");
        }
        dir
    }

    #[test]
    fn writes_executable_hooks_that_call_verify() {
        let dir = temp("fresh");
        let written = install(&dir, false).expect("installed");
        assert_eq!(written.len(), 2);
        let pre_commit = std::fs::read_to_string(dir.join("pre-commit")).expect("pre-commit");
        assert_eq!(
            pre_commit,
            "#!/bin/sh\n# Installed by cargo xtask install-hooks.\nexec cargo xtask verify --changed --fast\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("pre-push")).expect("pre-push"),
            "#!/bin/sh\n# Installed by cargo xtask install-hooks.\nexec cargo xtask verify --changed --fast\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("pre-push"))
                .expect("pre-push")
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
        }
        assert!(
            install(&dir, false).is_ok(),
            "reinstalling over our own hooks"
        );
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn keeps_someone_elses_hook_unless_forced() {
        let dir = temp("foreign");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("pre-commit"), "#!/bin/sh\nmy-own-check\n").expect("foreign");
        assert!(install(&dir, false).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("pre-commit")).expect("kept"),
            "#!/bin/sh\nmy-own-check\n"
        );
        install(&dir, true).expect("forced");
        assert!(std::fs::read_to_string(dir.join("pre-commit"))
            .expect("ours")
            .contains(MARK));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
