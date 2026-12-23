//! Claude Code integration: where Claude's files are, what Kimbo reads
//! there and what it writes.
//!
//! Every read of Claude's folder goes through a [`ClaudeHome`], which tests
//! point at a temp folder: no code here names the user's real home. The app
//! builds one from `$HOME` ([`ClaudeHome::from_env`]), so a test that
//! installs no [`ClaudeEnv`] reads nothing of Claude's.
//!
//! Kimbo reads `~/.claude/sessions`, `~/.claude/projects`,
//! `~/.claude/jobs` and `~/.claude.json`. Writing Claude's settings and
//! its hook scripts lives in [`claude_install`], binding the notify socket
//! in [`notify_socket`]; `scripts/check-data-rule.sh` keeps them there.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use gpui::{App, Global};

pub mod account;
pub mod activity;
pub mod claude_install;
mod helper_location;
mod hook_button;
mod hook_command;
pub mod hud;
pub mod limits;
pub mod lineage;
pub mod monitor;
pub mod notify;
pub mod notify_socket;
pub use kimbo_claude::pricing;
pub mod probe;
pub mod resume;
pub mod show;
mod transcript;
pub use kimbo_claude::title;

/// The home folder Claude's files are read from: the user's in the app, a
/// temp folder in tests. Gives read paths only: no method names Claude's
/// settings, and nothing here writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeHome {
    home: PathBuf,
}

impl ClaudeHome {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// The user's home from `$HOME`; `None` when it is unset or empty.
    pub fn from_env() -> Option<Self> {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(Self::new)
    }

    /// `<home>/.claude`. Crate-private: outside code gets the read
    /// folders below, never the whole of Claude's folder.
    ///
    /// ```compile_fail,E0624
    /// let _ = kimbo::claude::ClaudeHome::new("/t").claude_dir();
    /// ```
    pub(crate) fn claude_dir(&self) -> PathBuf {
        self.home.join(".claude")
    }

    /// `<home>/.claude.json`: the account and the projects' last sessions.
    pub fn claude_json(&self) -> PathBuf {
        self.home.join(".claude.json")
    }

    /// `<home>/.claude/sessions`: one file per running session.
    pub fn sessions_dir(&self) -> PathBuf {
        self.claude_dir().join("sessions")
    }

    /// `<home>/.claude/projects`: the transcripts.
    pub fn projects_dir(&self) -> PathBuf {
        self.claude_dir().join("projects")
    }

    /// `<home>/.claude/jobs`: background sessions.
    pub fn jobs_dir(&self) -> PathBuf {
        self.claude_dir().join("jobs")
    }

    pub fn home(&self) -> &Path {
        &self.home
    }
}

/// Where Claude lives for this app: its home (`None`: read nothing), the
/// `PATH` for `claude` subprocesses and the user's shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeEnv {
    pub home: Option<ClaudeHome>,
    /// `PATH` given to `claude` subprocesses.
    pub path: OsString,
    /// `$SHELL`, else `/bin/zsh`.
    pub shell: String,
}

impl Default for ClaudeEnv {
    fn default() -> Self {
        Self {
            home: None,
            path: OsString::new(),
            shell: "/bin/zsh".into(),
        }
    }
}

impl Global for ClaudeEnv {}

pub fn install(cx: &mut App, env: ClaudeEnv) {
    cx.set_global(env);
}

/// The app's Claude environment; the default (no home, so nothing is
/// read) when none was installed.
pub fn env(cx: &App) -> &ClaudeEnv {
    static NONE: LazyLock<ClaudeEnv> = LazyLock::new(ClaudeEnv::default);
    cx.try_global::<ClaudeEnv>().unwrap_or(&NONE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn home_paths_are_under_the_given_home() {
        let home = ClaudeHome::new("/t");
        assert_eq!(home.claude_dir(), Path::new("/t/.claude"));
        assert_eq!(home.claude_json(), Path::new("/t/.claude.json"));
        assert_eq!(home.sessions_dir(), Path::new("/t/.claude/sessions"));
        assert_eq!(home.projects_dir(), Path::new("/t/.claude/projects"));
        assert_eq!(home.jobs_dir(), Path::new("/t/.claude/jobs"));
    }

    #[gpui::test]
    fn nothing_installed_means_no_claude_home(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            assert_eq!(env(cx).home, None);
            install(
                cx,
                ClaudeEnv {
                    home: Some(ClaudeHome::new("/t")),
                    path: "/t/bin".into(),
                    shell: "/bin/sh".into(),
                },
            );
            assert_eq!(env(cx).home, Some(ClaudeHome::new("/t")));
            assert_eq!(env(cx).path, std::ffi::OsString::from("/t/bin"));
        });
    }
}
