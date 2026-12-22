//! Path resolution, its cache and the opener scope.
//!
//! Everything here touches the file system: call it off the UI thread.

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use kimbo_core::opening::{runs_when_opened, FileFacts, HEAD_LEN};

/// Folders in the home directory where a file named without its folder is
/// looked for after the working directory, in this order.
const USER_SEARCH_DIRS: [&str; 3] = ["Downloads", "Desktop", "Documents"];

/// Cap on cached resolutions; the oldest entry goes first.
pub const MAX_CACHE: usize = 5000;

/// How long a miss is believed. A file that appears later links within it.
pub const MISS_TTL: Duration = Duration::from_secs(2);

/// Roots outside the home directory a path may be opened or revealed under,
/// as the opener scope lists them.
const SCOPE_ROOTS: [&str; 5] = [
    "/Volumes",
    "/tmp",
    "/private/tmp",
    "/var/folders",
    "/private/var/folders",
];

/// `~` and `~/rest` against `home`; anything else unchanged.
fn expand_tilde(raw: &str, home: Option<&Path>) -> PathBuf {
    match home {
        Some(home) if raw == "~" => home.to_path_buf(),
        Some(home) => match raw.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(raw),
        },
        None => PathBuf::from(raw),
    }
}

/// Resolves a path token shown in the terminal to an absolute, existing,
/// canonical path, or `None` when it does not exist.
///
/// - `~` and `~/...` expand against `home`.
/// - A relative path joins `cwd` when one (absolute) is given; without one
///   it never resolves against the process's own folder.
/// - With `search_user_dirs`, a name with no folder that is not in `cwd` is
///   also looked for in `home`'s Downloads, Desktop and Documents, in that
///   order. The working directory always wins.
pub fn resolve_in(
    raw: &str,
    cwd: Option<&Path>,
    home: Option<&Path>,
    search_user_dirs: bool,
) -> Option<PathBuf> {
    let expanded = expand_tilde(raw, home);
    let found = |p: PathBuf| p.canonicalize().ok();

    if expanded.is_absolute() {
        return found(expanded);
    }

    // `~/x` with no home is relative to nothing.
    if raw == "~" || raw.starts_with("~/") {
        return None;
    }
    // Relative to the pane's folder only: never to wherever the app
    // process happens to run.
    if let Some(cwd) = cwd.filter(|c| c.is_absolute()) {
        if let Some(hit) = found(cwd.join(&expanded)) {
            return Some(hit);
        }
    }

    // Only a name with no folder falls back: "sub/b.txt" says where it is
    // relative to something, and guessing that something would link files
    // the text never meant.
    if !search_user_dirs || expanded.components().count() != 1 {
        return None;
    }
    let home = home?;
    USER_SEARCH_DIRS
        .iter()
        .find_map(|dir| found(home.join(dir).join(&expanded)))
}

/// Whether `path` may be opened or revealed: the opener scope
/// (`$HOME/**`, `/Volumes/**`, `/tmp/**`, `/private/tmp/**`,
/// `/var/folders/**`, `/private/var/folders/**`), checked on the canonical
/// path so a symlink or `..` cannot lead out of it. As with the glob `/**`,
/// a root itself is not inside its scope.
pub fn may_open(path: &Path, home: Option<&Path>) -> bool {
    // A path that exists is checked where it really is; one that does not
    // cannot be opened anyway, and is checked as written.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    let mut roots: Vec<PathBuf> = SCOPE_ROOTS.iter().map(PathBuf::from).collect();
    // A home of `/` would put everything in scope: it is no root then.
    let is_slash = |p: &Path| p.parent().is_none();
    if let Some(home) = home.filter(|h| h.is_absolute() && !is_slash(h)) {
        roots.push(home.to_path_buf());
        if let Some(real) = home.canonicalize().ok().filter(|r| !is_slash(r)) {
            roots.push(real);
        }
    }
    roots
        .iter()
        .any(|root| path != *root && path.starts_with(root))
}

/// Whether opening `path` (canonical) would run a program. A file that
/// cannot be read counts as one: nobody can tell what it is.
pub fn is_program(path: &Path) -> bool {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return true;
    };
    let mut head = Vec::new();
    let executable = meta.permissions().mode() & 0o111 != 0;
    if meta.is_file() && executable {
        let read = std::fs::File::open(path)
            .and_then(|file| file.take(HEAD_LEN as u64).read_to_end(&mut head));
        if read.is_err() {
            return true;
        }
    }
    runs_when_opened(&FileFacts {
        path,
        is_dir: meta.is_dir(),
        executable,
        head: &head,
    })
}

/// What a resolution is cached under: the same text can resolve differently
/// in another cwd or with the bare-name fallback.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PathKey {
    pub cwd: Option<PathBuf>,
    pub raw: String,
    pub bare: bool,
}

/// Resolution results, FIFO-capped at [`MAX_CACHE`]. Hits are kept; a miss
/// is forgotten after [`MISS_TTL`].
#[derive(Debug, Default)]
pub struct PathCache {
    entries: HashMap<PathKey, (Option<PathBuf>, Instant)>,
    order: VecDeque<PathKey>,
}

impl PathCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// `Some(result)` when cached and still believed, `None` otherwise.
    pub fn get(&mut self, key: &PathKey, now: Instant) -> Option<Option<PathBuf>> {
        let (value, at) = self.entries.get(key)?;
        if value.is_some() || now.saturating_duration_since(*at) < MISS_TTL {
            Some(value.clone())
        } else {
            None
        }
    }

    /// Stores a result. Putting a key again moves it to the back of the
    /// FIFO order, like a JavaScript `Map`.
    pub fn put(&mut self, key: PathKey, value: Option<PathBuf>, now: Instant) {
        if self.entries.remove(&key).is_some() {
            if let Some(i) = self.order.iter().position(|k| *k == key) {
                self.order.remove(i);
            }
        }
        if self.entries.len() >= MAX_CACHE {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, (value, now));
    }
}

#[cfg(test)]
pub(crate) mod testdir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh directory under the system temp dir, removed on drop.
    pub(crate) struct TempDir(PathBuf);
    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("kimbo-links-{}-{tag}-{n}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testdir::TempDir;
    use super::*;
    use std::fs;

    #[test]
    fn resolves_an_existing_absolute_path() {
        let dir = TempDir::new("abs");
        let file = dir.path().join("a.txt");
        fs::write(&file, "x").unwrap();
        let got = resolve_in(file.to_str().unwrap(), None, None, false);
        assert_eq!(got, Some(file.canonicalize().unwrap()));
    }

    #[test]
    fn resolves_a_relative_path_against_cwd() {
        let dir = TempDir::new("rel");
        fs::create_dir(dir.path().join("sub")).unwrap();
        let file = dir.path().join("sub").join("b.txt");
        fs::write(&file, "x").unwrap();
        let got = resolve_in("sub/b.txt", Some(dir.path()), None, false);
        assert_eq!(got, Some(file.canonicalize().unwrap()));
    }

    #[test]
    fn returns_none_for_a_missing_absolute_path() {
        assert_eq!(resolve_in("/no/such/path/xyzzy", None, None, false), None);
    }

    #[test]
    fn returns_none_for_a_missing_relative_path() {
        let dir = TempDir::new("missrel");
        assert_eq!(resolve_in("nope.txt", Some(dir.path()), None, false), None);
    }

    #[test]
    fn bare_name_falls_back_to_a_search_dir_when_cwd_has_no_such_file() {
        let cwd = TempDir::new("bare-cwd");
        let home = TempDir::new("bare-home");
        fs::create_dir(home.path().join("Downloads")).unwrap();
        let shot = home.path().join("Downloads").join("shot.png");
        fs::write(&shot, "x").unwrap();
        let got = resolve_in("shot.png", Some(cwd.path()), Some(home.path()), true);
        assert_eq!(got, Some(shot.canonicalize().unwrap()));
        // Without the flag, no fallback.
        assert_eq!(
            resolve_in("shot.png", Some(cwd.path()), Some(home.path()), false),
            None
        );
    }

    #[test]
    fn cwd_wins_over_a_search_dir_holding_the_same_name() {
        let cwd = TempDir::new("win-cwd");
        let home = TempDir::new("win-home");
        fs::create_dir(home.path().join("Downloads")).unwrap();
        fs::write(cwd.path().join("shot.png"), "x").unwrap();
        fs::write(home.path().join("Downloads").join("shot.png"), "x").unwrap();
        let got = resolve_in("shot.png", Some(cwd.path()), Some(home.path()), true);
        assert_eq!(
            got,
            Some(cwd.path().join("shot.png").canonicalize().unwrap())
        );
    }

    #[test]
    fn search_dirs_are_tried_in_order() {
        let home = TempDir::new("order-home");
        for d in ["Desktop", "Documents"] {
            fs::create_dir(home.path().join(d)).unwrap();
            fs::write(home.path().join(d).join("a.txt"), "x").unwrap();
        }
        let got = resolve_in("a.txt", None, Some(home.path()), true);
        assert_eq!(
            got,
            Some(home.path().join("Desktop/a.txt").canonicalize().unwrap())
        );
    }

    #[test]
    fn a_relative_path_with_a_slash_never_uses_the_search_dirs() {
        let cwd = TempDir::new("slash-cwd");
        let home = TempDir::new("slash-home");
        fs::create_dir_all(home.path().join("Downloads/sub")).unwrap();
        fs::write(home.path().join("Downloads/sub/b.txt"), "x").unwrap();
        let got = resolve_in("sub/b.txt", Some(cwd.path()), Some(home.path()), true);
        assert_eq!(got, None);
    }

    #[test]
    fn a_bare_name_found_nowhere_resolves_to_none() {
        let cwd = TempDir::new("nowhere-cwd");
        let home = TempDir::new("nowhere-home");
        fs::create_dir(home.path().join("Downloads")).unwrap();
        let got = resolve_in("nope.png", Some(cwd.path()), Some(home.path()), true);
        assert_eq!(got, None);
    }

    #[test]
    fn tilde_expands_against_the_given_home() {
        let home = TempDir::new("tilde-home");
        let x = home.path().join("x");
        fs::write(&x, "x").unwrap();
        assert_eq!(
            resolve_in("~/x", None, Some(home.path()), false),
            Some(x.canonicalize().unwrap())
        );
        assert_eq!(
            resolve_in("~", None, Some(home.path()), false),
            Some(home.path().canonicalize().unwrap())
        );
    }

    fn key(raw: &str) -> PathKey {
        PathKey {
            cwd: None,
            raw: raw.into(),
            bare: false,
        }
    }

    #[test]
    fn cache_forgets_misses_keeps_hits() {
        let mut cache = PathCache::new();
        let t0 = Instant::now();
        let k = key("missing");
        cache.put(k.clone(), None, t0);
        assert_eq!(cache.get(&k, t0 + Duration::from_secs(1)), Some(None));
        assert_eq!(cache.get(&k, t0 + Duration::from_millis(2100)), None);

        let h = key("hit");
        let p = PathBuf::from("/tmp/hit");
        cache.put(h.clone(), Some(p.clone()), t0);
        assert_eq!(cache.get(&h, t0 + Duration::from_secs(3600)), Some(Some(p)));
    }

    #[test]
    fn cache_is_fifo_at_5000() {
        let mut cache = PathCache::new();
        let t0 = Instant::now();
        for i in 0..=MAX_CACHE {
            cache.put(key(&i.to_string()), Some(PathBuf::from("/p")), t0);
        }
        assert_eq!(cache.get(&key("0"), t0), None);
        assert_eq!(cache.get(&key("1"), t0), Some(Some(PathBuf::from("/p"))));
        assert_eq!(
            cache.get(&key(&MAX_CACHE.to_string()), t0),
            Some(Some(PathBuf::from("/p")))
        );
    }

    #[test]
    fn a_relative_path_without_a_cwd_never_uses_the_process_cwd() {
        // The test process runs in the crate folder, which has Cargo.toml.
        assert!(Path::new("Cargo.toml").exists());
        assert_eq!(resolve_in("Cargo.toml", None, None, false), None);
        assert_eq!(resolve_in("./Cargo.toml", None, None, true), None);
        let home = TempDir::new("nocwd-home");
        assert_eq!(
            resolve_in("Cargo.toml", None, Some(home.path()), true),
            None
        );
        // `~/x` without a home is not a path relative to anything.
        assert_eq!(resolve_in("~/Cargo.toml", None, None, false), None);
    }

    #[test]
    fn a_home_of_slash_is_no_scope_root() {
        assert!(!may_open(Path::new("/etc/hosts"), Some(Path::new("/"))));
        assert!(!may_open(
            Path::new("/Applications/X.app"),
            Some(Path::new("/"))
        ));
        assert!(may_open(Path::new("/tmp/a"), Some(Path::new("/"))));
    }

    #[test]
    fn opener_scope_matches_today() {
        let home = Some(Path::new("/Users/me"));
        for ok in [
            "/Users/me/a",
            "/Volumes/x/y",
            "/tmp/a",
            "/private/tmp/a",
            "/var/folders/q/a",
            "/private/var/folders/q/a",
        ] {
            assert!(may_open(Path::new(ok), home), "{ok} should be allowed");
        }
        for no in [
            "/etc/hosts",
            "/Users/other/a",
            "/Applications/X.app",
            "/Users/meow/a",
            "/Users/me",
            "/tmp",
            "/Users/me/../other/a",
            "relative/a",
        ] {
            assert!(!may_open(Path::new(no), home), "{no} should be refused");
        }
        assert!(!may_open(Path::new("/Users/me/a"), None));
    }

    #[test]
    fn scope_is_checked_where_a_symlink_or_dotdot_really_leads() {
        let home = TempDir::new("scope-home");
        let inside = home.path().join("inside.txt");
        fs::write(&inside, "x").unwrap();
        // A link in the home pointing out of every root.
        let link = home.path().join("hosts-link");
        std::os::unix::fs::symlink("/etc/hosts", &link).unwrap();
        assert!(may_open(&inside, Some(home.path())));
        assert!(!may_open(&link, Some(home.path())));
        // `..` climbing out of the home to a real file.
        let climb = home.path().join("../../../../../../../../etc/hosts");
        assert!(!may_open(&climb, Some(home.path())));
    }
}
