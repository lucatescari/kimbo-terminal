//! The Claude account: who is logged in (`claude auth status`), and the
//! cheap signal that says when to ask again (the account email in
//! `~/.claude.json`).
//!
//! [`fetch_account_info`] runs a login shell and Claude's own command, so
//! it blocks for up to [`ACCOUNT_BUDGET`]: callers run it on a background
//! executor, never on the UI thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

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
/// home as `HOME`, killed after [`ACCOUNT_BUDGET`]. `None` (no answer)
/// when there is no home, the command fails or times out, or its output
/// does not parse.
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

/// How long to wait before `claude auth status` runs again after the
/// first, second and every later failure in a row (a timeout, a failed
/// command, output that does not parse).
pub const RETRY_BACKOFF: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(30),
    Duration::from_secs(60),
];

/// The last `claude auth status` answer and the account signal it was
/// fetched under, so the command runs again only when the account may
/// have changed (today's issue #9 fix). A failed fetch is no answer: the
/// account stays unknown and the fetch is tried again after
/// [`RETRY_BACKOFF`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountCache {
    /// The last answer (`logged_in` false when Claude says so); `None`
    /// while the account is unknown.
    info: Option<AccountInfo>,
    /// [`AccountCache::signal`] when `info` was fetched, or when the last
    /// fetch failed.
    signal: Option<String>,
    /// Whether `info` is an answer for `signal`.
    fetched: bool,
    /// Failed fetches in a row since the last answer or signal change.
    failures: u32,
    /// When a fetch may run again after a failure.
    retry_at: Option<Instant>,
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
    /// never ran, when the account signal differs from the one it last
    /// ran under (a login switch, or a logout: `Some` to `None`), or when
    /// the last fetch failed and its backoff has passed by `now`.
    pub fn should_refetch(&self, signal: Option<&str>, force: bool, now: Instant) -> bool {
        if force || self.signal.as_deref() != signal {
            return true;
        }
        if self.fetched {
            return false;
        }
        self.retry_at.is_none_or(|at| now >= at)
    }

    /// Records a fetch's answer and the signal it ran under.
    pub fn store(&mut self, info: AccountInfo, signal: Option<String>) {
        self.info = Some(info);
        self.signal = signal;
        self.fetched = true;
        self.failures = 0;
        self.retry_at = None;
    }

    /// Records a fetch that gave no answer (timed out, failed, or output
    /// that does not parse) under `signal`, at `now`: the account is
    /// unknown until a later fetch answers.
    pub fn store_failure(&mut self, signal: Option<String>, now: Instant) {
        if self.signal != signal {
            self.failures = 0;
        }
        let backoff = RETRY_BACKOFF[(self.failures as usize).min(RETRY_BACKOFF.len() - 1)];
        self.info = None;
        self.signal = signal;
        self.fetched = false;
        self.failures = self.failures.saturating_add(1);
        self.retry_at = Some(now + backoff);
    }

    /// Whether the account is known: the last fetch answered, for the
    /// signal it ran under.
    pub fn known(&self) -> bool {
        self.fetched
    }

    /// The last answer; `None` while the account is unknown (before the
    /// first answer, after a failed fetch).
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

/// What identifies one version of `.claude.json` without reading it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    path: PathBuf,
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
}

impl FileStamp {
    /// `path`'s stamp (a symlink followed), `None` when it is not a
    /// regular file.
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        let meta = std::fs::metadata(path).ok()?;
        meta.is_file().then(|| FileStamp {
            path: path.to_path_buf(),
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
        })
    }
}

/// [`AccountCache::signal`], parsed again only when `.claude.json`
/// changed (its mtime, size or inode). The file holds every project's
/// history and Claude rewrites it often, but the HUD asks for the signal
/// every tick. Shared between ticks; blocking file I/O.
#[derive(Debug, Default)]
pub struct SignalReader {
    last: Mutex<Option<(FileStamp, Option<String>)>>,
    parses: AtomicU32,
}

impl SignalReader {
    /// The account signal in `home`'s `.claude.json` now.
    pub fn read(&self, home: &ClaudeHome) -> Option<String> {
        let path = home.claude_json();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        // Stamped before the read: a write in between moves the stamp, so
        // the next call reads again.
        let Some(stamp) = FileStamp::of(&path) else {
            *last = None;
            return None;
        };
        if let Some((seen, signal)) = last.as_ref() {
            if *seen == stamp {
                return signal.clone();
            }
        }
        self.parses.fetch_add(1, Ordering::Relaxed);
        let signal = AccountCache::signal(home);
        *last = Some((stamp, signal.clone()));
        signal
    }

    /// How many times the file was read and parsed (test seam).
    pub fn parses(&self) -> u32 {
        self.parses.load(Ordering::Relaxed)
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
        let now = Instant::now();
        let mut cache = AccountCache::default();
        // Never fetched.
        assert!(cache.should_refetch(Some("a@x"), false, now));
        assert!(cache.should_refetch(None, false, now));
        cache.store(info("a@x"), Some("a@x".into()));
        // Same signal.
        assert!(!cache.should_refetch(Some("a@x"), false, now));
        // Changed (the login switch).
        assert!(cache.should_refetch(Some("b@x"), false, now));
        // Forced.
        assert!(cache.should_refetch(Some("a@x"), true, now));
        // Some to None (logout).
        assert!(cache.should_refetch(None, false, now));
        // An answer that says logged out counts as fetched.
        let out = AccountInfo {
            logged_in: false,
            email: None,
            subscription_type: None,
        };
        cache.store(out.clone(), None);
        assert!(!cache.should_refetch(None, false, now));
        assert_eq!(cache.info(), Some(&out));
    }

    /// A failed fetch is no answer: the account is unknown, and the fetch
    /// runs again only after 10 s, 30 s, then every 60 s; a new signal or
    /// Refresh runs it at once.
    #[test]
    fn a_failed_fetch_backs_off_and_is_not_an_answer() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let mut cache = AccountCache::default();
        cache.store(info("a@x"), Some("a@x".into()));
        cache.store_failure(Some("b@x".into()), s(0));
        assert!(!cache.known());
        assert_eq!(cache.info(), None, "the old account is not kept");
        assert!(!cache.should_refetch(Some("b@x"), false, s(9)));
        assert!(cache.should_refetch(Some("b@x"), false, s(10)));
        cache.store_failure(Some("b@x".into()), s(10));
        assert!(!cache.should_refetch(Some("b@x"), false, s(39)));
        assert!(cache.should_refetch(Some("b@x"), false, s(40)));
        cache.store_failure(Some("b@x".into()), s(40));
        assert!(!cache.should_refetch(Some("b@x"), false, s(99)));
        assert!(cache.should_refetch(Some("b@x"), false, s(100)));
        cache.store_failure(Some("b@x".into()), s(100));
        assert!(!cache.should_refetch(Some("b@x"), false, s(159)));
        assert!(
            cache.should_refetch(Some("b@x"), false, s(160)),
            "capped at 60 s"
        );
        // A new signal, or Refresh: at once.
        assert!(cache.should_refetch(Some("c@x"), false, s(101)));
        assert!(cache.should_refetch(Some("b@x"), true, s(101)));
        // An answer clears the backoff.
        cache.store(info("b@x"), Some("b@x".into()));
        assert!(cache.known());
        assert!(!cache.should_refetch(Some("b@x"), false, s(101)));
        // A failure under a new signal starts again at 10 s.
        cache.store_failure(Some("c@x".into()), s(200));
        assert!(cache.should_refetch(Some("c@x"), false, s(210)));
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

    /// `.claude.json` is parsed again only when it changed: the same
    /// mtime and size give the last answer without reading it (a swap of
    /// bytes behind an unchanged mtime and size is not seen), and a write
    /// that moves either is seen at once.
    #[test]
    fn signal_is_reread_only_when_the_file_changes() {
        use std::time::SystemTime;
        let tmp = Tmp::new();
        let home = ClaudeHome::new(&tmp.0);
        let reader = SignalReader::default();
        let a = r#"{"projects":{},"oauthAccount":{"emailAddress":"a@x"}}"#;
        let b = r#"{"projects":{},"oauthAccount":{"emailAddress":"b@x"}}"#;
        let set_mtime = |t: SystemTime| {
            std::fs::File::options()
                .write(true)
                .open(home.claude_json())
                .unwrap()
                .set_modified(t)
                .unwrap();
        };
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        std::fs::write(home.claude_json(), a).unwrap();
        set_mtime(t0);
        assert_eq!(reader.read(&home).as_deref(), Some("a@x"));
        assert_eq!(reader.parses(), 1);
        // Same bytes count, same mtime: not read again.
        std::fs::write(home.claude_json(), b).unwrap();
        set_mtime(t0);
        assert_eq!(reader.read(&home).as_deref(), Some("a@x"), "re-read");
        assert_eq!(reader.parses(), 1);
        // A new mtime: read again.
        set_mtime(t0 + Duration::from_secs(1));
        assert_eq!(reader.read(&home).as_deref(), Some("b@x"));
        assert_eq!(reader.parses(), 2);
        // A new size under the same mtime: read again.
        std::fs::write(home.claude_json(), r#"{"oauthAccount":{}}"#).unwrap();
        set_mtime(t0 + Duration::from_secs(1));
        assert_eq!(reader.read(&home), None);
        assert_eq!(reader.parses(), 3);
        // Gone: none, and a file written back is read.
        std::fs::remove_file(home.claude_json()).unwrap();
        assert_eq!(reader.read(&home), None);
        std::fs::write(home.claude_json(), a).unwrap();
        assert_eq!(reader.read(&home).as_deref(), Some("a@x"));
        // A folder where the file should be is not read.
        std::fs::remove_file(home.claude_json()).unwrap();
        std::fs::create_dir(home.claude_json()).unwrap();
        assert_eq!(reader.read(&home), None);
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
