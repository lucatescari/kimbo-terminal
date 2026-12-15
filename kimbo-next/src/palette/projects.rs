//! The projects the palette's Projects mode lists: today's `list_projects`
//! (src-tauri/src/commands/workspace.rs), with `~` expanded against the
//! given home instead of the platform's home lookup.
//!
//! The scan reads folders on disk, so the palette runs it on the
//! background executor, never on the UI thread.

use std::path::{Path, PathBuf};

use kimbo_config::AppConfig;
use kimbo_workspace::scan_directory;

use super::model::Project;
use crate::data::DataPaths;

/// How deep each folder is scanned, as today.
const SCAN_DEPTH: usize = 2;

/// The folders under home scanned when `auto_detect` is on, as today.
const HOME_SUBDIRS: [&str; 4] = ["src", "dev", "repos", "code"];

/// Where Projects mode finds its projects: the home `~` stands for and
/// the data folders the config is read from. Without this global (tests
/// that do not install one, `--bench`) Projects mode lists nothing.
#[derive(Clone, Debug)]
pub struct ProjectSource {
    pub home: PathBuf,
    pub paths: DataPaths,
}

impl gpui::Global for ProjectSource {}

impl ProjectSource {
    /// From `$HOME`; `None` when it is unset or empty.
    pub fn from_env() -> Option<ProjectSource> {
        let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
        let home = PathBuf::from(home);
        Some(ProjectSource {
            paths: DataPaths::from_home(&home),
            home,
        })
    }

    /// Loads the config and scans. Reads the disk: call it off the UI
    /// thread.
    pub fn scan(&self) -> Vec<Project> {
        list_projects(&self.paths.load_config(), &self.home)
    }

    /// Scans with `config` (the settings store's, so a change not yet
    /// saved counts), else with the config on disk ([`Self::scan`]).
    /// Reads the disk: call it off the UI thread.
    pub fn scan_with(&self, config: Option<&AppConfig>) -> Vec<Project> {
        match config {
            Some(config) => list_projects(config, &self.home),
            None => self.scan(),
        }
    }

    /// The config to scan with: the settings store's when one is
    /// installed (read on the UI thread, passed to [`Self::scan_with`]).
    pub fn config_from(cx: &gpui::App) -> Option<AppConfig> {
        crate::settings::store::is_installed(cx)
            .then(|| crate::settings::current(cx).config.clone())
    }
}

/// `path` with a leading `~` (alone or followed by `/`) replaced by `home`.
fn expand_tilde(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        return home.to_path_buf();
    }
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    }
}

/// Today's project list: every `config.workspace.scan_dirs` entry (`~`
/// against `home`) scanned two levels deep, in order; then, when
/// `auto_detect` is on, `home/{src,dev,repos,code}` where they exist,
/// skipping projects already listed. Missing or unreadable folders add
/// nothing.
pub fn list_projects(config: &AppConfig, home: &Path) -> Vec<Project> {
    let mut projects: Vec<Project> = Vec::new();
    for dir in &config.workspace.scan_dirs {
        let dir = expand_tilde(dir, home);
        projects.extend(
            scan_directory(&dir, SCAN_DEPTH)
                .into_iter()
                .map(|p| Project {
                    name: p.name,
                    path: p.path,
                }),
        );
    }
    if config.workspace.auto_detect {
        for sub in HOME_SUBDIRS {
            let dir = home.join(sub);
            if !dir.exists() {
                continue;
            }
            for p in scan_directory(&dir, SCAN_DEPTH) {
                if !projects.iter().any(|e| e.path == p.path) {
                    projects.push(Project {
                        name: p.name,
                        path: p.path,
                    });
                }
            }
        }
    }
    projects
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    struct TempHome(PathBuf);
    impl Drop for TempHome {
        fn drop(&mut self) {
            // A folder left at mode 000 cannot be removed: open it first.
            if let Ok(entries) = fs::read_dir(&self.0) {
                for e in entries.flatten() {
                    let _ = fs::set_permissions(e.path(), fs::Permissions::from_mode(0o755));
                }
            }
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// home/Projects/{alpha/.git, beta/Cargo.toml}, home/src/gamma/.git.
    fn home(tag: &str) -> TempHome {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-projects-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Projects/alpha/.git")).unwrap();
        fs::create_dir_all(dir.join("Projects/beta")).unwrap();
        fs::write(dir.join("Projects/beta/Cargo.toml"), "[package]\n").unwrap();
        fs::create_dir_all(dir.join("src/gamma/.git")).unwrap();
        TempHome(dir)
    }

    fn config(scan_dirs: &[&str], auto_detect: bool) -> AppConfig {
        let mut c = AppConfig::default();
        c.workspace.scan_dirs = scan_dirs.iter().map(|s| s.to_string()).collect();
        c.workspace.auto_detect = auto_detect;
        c
    }

    fn names(projects: &[Project]) -> Vec<String> {
        projects.iter().map(|p| p.name.clone()).collect()
    }

    /// The first `n` names in any order (one folder's scan is sorted by
    /// modification time, which ties in a fresh temp dir).
    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    #[test]
    fn lists_scan_dirs_then_home_subdirs() {
        let h = home("order");
        let found = list_projects(&config(&["~/Projects"], true), &h.0);
        let n = names(&found);
        assert_eq!(n.len(), 3, "{n:?}");
        assert_eq!(sorted(n[..2].to_vec()), ["alpha", "beta"]);
        assert_eq!(n[2], "gamma");
        assert_eq!(found[2].path, h.0.join("src/gamma"));

        let found = list_projects(&config(&["~/Projects"], false), &h.0);
        assert_eq!(sorted(names(&found)), ["alpha", "beta"]);
    }

    #[test]
    fn home_subdir_already_scanned_is_not_listed_twice() {
        let h = home("twice");
        let found = list_projects(&config(&["~/src"], true), &h.0);
        assert_eq!(names(&found), ["gamma"]);
    }

    #[test]
    fn unreadable_and_missing_dirs_are_skipped() {
        let h = home("skip");
        let locked = h.0.join("locked");
        fs::create_dir_all(locked.join("delta/.git")).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let found = list_projects(&config(&["~/nope", "~/locked", "~/Projects"], false), &h.0);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(sorted(names(&found)), ["alpha", "beta"]);
    }
}
