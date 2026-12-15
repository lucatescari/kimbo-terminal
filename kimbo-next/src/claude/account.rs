//! The Claude account: who is logged in (`claude auth status`), and the
//! cheap signal that says when to ask again (the account email in
//! `~/.claude.json`).
//!
//! [`fetch_account_info`] runs a login shell and Claude's own command, so
//! it blocks for up to [`ACCOUNT_BUDGET`]: callers run it on a background
//! executor, never on the UI thread.

use std::time::Duration;

use kimbo_terminal::run_shell_with_deadline;
use serde::Deserialize;

use super::probe::read_capped;
use super::{ClaudeEnv, ClaudeHome};

/// Longest `claude auth status` may take, login shell included, before it
/// is killed. Today's app had no deadline.
pub const ACCOUNT_BUDGET: Duration = Duration::from_secs(5);
/// Most bytes of `claude auth status` output parsed.
pub(crate) const AUTH_STATUS_CAP: usize = 64 * 1024;
/// Largest `~/.claude.json` read for the account signal. The file also
/// holds every project's history, so it can run to megabytes.
const CLAUDE_JSON_CAP: u64 = 32 * 1024 * 1024;

/// Who is logged in to Claude Code.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountInfo {
    pub logged_in: bool,
    pub email: Option<String>,
    pub subscription_type: Option<String>,
}

#[derive(Deserialize)]
struct AuthStatusRaw {
    #[serde(rename = "loggedIn")]
    logged_in: bool,
    email: Option<String>,
    #[serde(rename = "subscriptionType")]
    subscription_type: Option<String>,
}

/// The account in `claude auth status` JSON output; `None` for output that
/// is not that JSON, or longer than 64 KiB.
pub fn parse_auth_status(stdout: &str) -> Option<AccountInfo> {
    if stdout.len() > AUTH_STATUS_CAP {
        return None;
    }
    let raw: AuthStatusRaw = serde_json::from_str(stdout.trim()).ok()?;
    Some(AccountInfo {
        logged_in: raw.logged_in,
        email: raw.email,
        subscription_type: raw.subscription_type,
    })
}

/// Runs `<shell> -ilc "claude auth status"` (a login shell, so `claude`
/// is found as in Terminal) starting from `env`'s `PATH` and with its
/// home as `HOME`, killed after [`ACCOUNT_BUDGET`]. `None` when there is
/// no home, the command fails or times out, or its output does not parse.
/// Blocks: call it off the UI thread.
pub fn fetch_account_info(env: &ClaudeEnv) -> Option<AccountInfo> {
    let home = env.home.as_ref()?.home().to_str()?;
    let path = env.path.to_str()?;
    let path = format!("PATH={path}");
    let home = format!("HOME={home}");
    let out = run_shell_with_deadline(
        "/usr/bin/env",
        &[&path, &home, &env.shell, "-ilc"],
        "claude auth status",
        ACCOUNT_BUDGET,
    )?;
    parse_auth_status(&out)
}

/// The last `claude auth status` answer and the account signal it was
/// fetched under, so the command runs again only when the account may
/// have changed (today's issue #9 fix).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountCache {
    /// `None` after a fetch: logged out, or `claude` not there.
    info: Option<AccountInfo>,
    /// [`AccountCache::signal`] when `info` was fetched.
    signal: Option<String>,
    fetched: bool,
}

#[derive(Deserialize)]
struct ClaudeJson {
    #[serde(rename = "oauthAccount")]
    oauth_account: Option<OauthAccount>,
}

#[derive(Deserialize)]
struct OauthAccount {
    #[serde(rename = "emailAddress")]
    email_address: Option<String>,
}

impl AccountCache {
    /// Whether to run `claude auth status` again: when forced, when it
    /// never ran, or when the account signal differs from the one it ran
    /// under (a login switch, or a logout: `Some` to `None`).
    pub fn should_refetch(&self, signal: Option<&str>, force: bool) -> bool {
        force || !self.fetched || self.signal.as_deref() != signal
    }

    /// Records a fetch's answer and the signal it ran under.
    pub fn store(&mut self, info: Option<AccountInfo>, signal: Option<String>) {
        self.info = info;
        self.signal = signal;
        self.fetched = true;
    }

    /// The last answer; `None` before the first fetch too.
    pub fn info(&self) -> Option<&AccountInfo> {
        self.info.as_ref()
    }

    /// `oauthAccount.emailAddress` of `home`'s `.claude.json`: the account
    /// Claude is logged in as, read without running anything. `None` when
    /// the file is missing, not a regular file, over 32 MiB, does not
    /// parse or has no email. Blocking file I/O.
    pub fn signal(home: &ClaudeHome) -> Option<String> {
        let body = read_capped(&home.claude_json(), CLAUDE_JSON_CAP)?;
        let parsed: ClaudeJson = serde_json::from_slice(&body).ok()?;
        parsed.oauth_account?.email_address
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::{ClaudeEnv, ClaudeHome};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A temp folder, removed on drop. Never the user's home.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kimbo-next-account-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Tmp(dir)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn info(email: &str) -> AccountInfo {
        AccountInfo {
            logged_in: true,
            email: Some(email.into()),
            subscription_type: None,
        }
    }

    #[test]
    fn refetch_rules_match_today() {
        let mut cache = AccountCache::default();
        // Never fetched.
        assert!(cache.should_refetch(Some("a@x"), false));
        assert!(cache.should_refetch(None, false));
        cache.store(Some(info("a@x")), Some("a@x".into()));
        // Same signal.
        assert!(!cache.should_refetch(Some("a@x"), false));
        // Changed (the login switch).
        assert!(cache.should_refetch(Some("b@x"), false));
        // Forced.
        assert!(cache.should_refetch(Some("a@x"), true));
        // Some to None (logout).
        assert!(cache.should_refetch(None, false));
        // A fetch that found nobody still counts as fetched.
        cache.store(None, None);
        assert!(!cache.should_refetch(None, false));
        assert_eq!(cache.info(), None);
    }

    #[test]
    fn parses_auth_status_json() {
        assert_eq!(
            parse_auth_status(r#"{"loggedIn":true,"email":"a@x","subscriptionType":"max"}"#),
            Some(AccountInfo {
                logged_in: true,
                email: Some("a@x".into()),
                subscription_type: Some("max".into()),
            })
        );
        assert_eq!(
            parse_auth_status("{\"loggedIn\":false}\n"),
            Some(AccountInfo {
                logged_in: false,
                email: None,
                subscription_type: None,
            })
        );
        for junk in ["", "not json", "{", r#"{"email":"a@x"}"#, "[]"] {
            assert_eq!(parse_auth_status(junk), None, "{junk:?}");
        }
        // Oversized output is refused, not parsed.
        let big = format!(
            r#"{{"loggedIn":true,"email":"a@x","pad":"{}"}}"#,
            "x".repeat(AUTH_STATUS_CAP)
        );
        assert_eq!(parse_auth_status(&big), None);
    }

    #[test]
    fn signal_reads_claude_json() {
        let tmp = Tmp::new();
        let home = ClaudeHome::new(&tmp.0);
        assert_eq!(AccountCache::signal(&home), None);
        std::fs::write(
            home.claude_json(),
            r#"{"projects":{},"oauthAccount":{"emailAddress":"a@x"}}"#,
        )
        .unwrap();
        assert_eq!(AccountCache::signal(&home).as_deref(), Some("a@x"));
        std::fs::write(home.claude_json(), r#"{"oauthAccount":{}}"#).unwrap();
        assert_eq!(AccountCache::signal(&home), None);
        std::fs::write(home.claude_json(), "{ torn").unwrap();
        assert_eq!(AccountCache::signal(&home), None);
        // A folder where the file should be is not read.
        std::fs::remove_file(home.claude_json()).unwrap();
        std::fs::create_dir(home.claude_json()).unwrap();
        assert_eq!(AccountCache::signal(&home), None);
    }

    #[test]
    fn fetch_uses_the_given_path_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = Tmp::new();
        let bin = tmp.0.join("bin");
        let empty = tmp.0.join("empty");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        let claude = bin.join("claude");
        std::fs::write(
            &claude,
            "#!/bin/sh\n[ \"$1 $2\" = \"auth status\" ] || exit 3\n\
             echo '{\"loggedIn\":true,\"email\":\"a@x\",\"subscriptionType\":\"pro\"}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = |path: &PathBuf| ClaudeEnv {
            home: Some(ClaudeHome::new(&tmp.0)),
            // `sh` itself and `env` live in /bin and /usr/bin; the PATH
            // the shell starts with is only the given folder.
            path: path.clone().into_os_string(),
            shell: "/bin/sh".into(),
        };
        assert_eq!(
            fetch_account_info(&env(&bin)),
            Some(AccountInfo {
                logged_in: true,
                email: Some("a@x".into()),
                subscription_type: Some("pro".into()),
            })
        );
        assert_eq!(fetch_account_info(&env(&empty)), None);
        // No home: nothing is run.
        let mut no_home = env(&bin);
        no_home.home = None;
        assert_eq!(fetch_account_info(&no_home), None);
    }
}
