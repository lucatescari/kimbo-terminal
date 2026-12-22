//! Where Kimbo keeps its data: one folder,
//! `~/Library/Application Support/kimbo`.
//!
//! The rule: reads go through [`DataPaths::read`] and writes only through
//! [`DataPaths::write`], which always lands inside the folder (a
//! symlinked subfolder that leads out of it is refused).
//! `scripts/check-data-rule.sh` fails the build on file writes anywhere
//! else (the listed exemptions aside). Never touch `~/.kimbo` or
//! `~/Library/WebKit/com.kimbo.terminal` from here. The files keep Kimbo
//! 1's formats, so Kimbo 1 can still read them after a rollback.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use kimbo_config::look::ThemeDirs;
use kimbo_config::AppConfig;
#[cfg(test)]
use kimbo_config::JsonTheme;

use kimbo_core::session::{self, SessionFile};

use crate::log_err::ResultExt as _;

pub const CONFIG_FILE: &str = "config.toml";
pub const SESSION_FILE: &str = "session.json";
pub const SESSION_BACKUP_FILE: &str = "session.json.bak";
pub const UI_PREFS_FILE: &str = "ui-prefs.json";
pub const THEMES_DIR: &str = "themes";

/// The largest theme file Kimbo reads for an import or an install.
pub const MAX_THEME_BYTES: u64 = 256 * 1024;

/// Why a theme file was not imported.
#[derive(Debug)]
pub enum ImportError {
    Io(io::Error),
    TooLarge,
    Parse(String),
    BadName,
    Builtin(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Io(e) => write!(f, "Could not read or save the theme: {e}"),
            ImportError::TooLarge => write!(
                f,
                "This file is too large for a theme (the limit is {} KB).",
                MAX_THEME_BYTES / 1024
            ),
            ImportError::Parse(e) => write!(f, "This file is not a Kimbo theme: {e}"),
            ImportError::BadName => write!(
                f,
                "The file name has no letters or digits to name the theme by."
            ),
            ImportError::Builtin(slug) => write!(f, "A built-in theme is already called {slug}."),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<io::Error> for ImportError {
    fn from(e: io::Error) -> Self {
        ImportError::Io(e)
    }
}

/// The slug rule for a theme file stem (Kimbo 1's): lower case; ASCII letters,
/// digits, `-` and `_` kept; anything else (dots, spaces, `/`) becomes
/// `-`; runs of `-` collapse to one; `-` trimmed from both ends. `None`
/// when nothing is left. The result never holds a path separator or `..`.
pub fn theme_slug(stem: &str) -> Option<String> {
    let mut slug = String::new();
    for c in stem.chars() {
        let c = c.to_ascii_lowercase();
        let c = if c.is_ascii_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        };
        if !(c == '-' && slug.ends_with('-')) {
            slug.push(c);
        }
    }
    let slug = slug.trim_matches('-');
    (!slug.is_empty()).then(|| slug.to_string())
}

/// Reads at most [`MAX_THEME_BYTES`] from `r`; one byte more is
/// [`ImportError::TooLarge`], and nothing past it is read.
fn read_capped(r: impl io::Read) -> Result<Vec<u8>, ImportError> {
    use io::Read as _;
    let mut bytes = Vec::new();
    r.take(MAX_THEME_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_THEME_BYTES {
        return Err(ImportError::TooLarge);
    }
    Ok(bytes)
}

#[cfg(test)]
thread_local! {
    /// Test hook: the next [`DataPaths::write`] on this thread fails after
    /// the temp file is written and before the rename.
    pub static FAIL_BEFORE_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Debug)]
pub struct DataPaths {
    dir: PathBuf,
}

fn valid_rel(rel: &str) -> bool {
    !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn invalid(rel: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("bad relative path {rel:?}"),
    )
}

/// `O_NONBLOCK` from `<fcntl.h>` (no `libc` dependency for one flag): a
/// FIFO opens without waiting for a writer.
#[cfg(target_vendor = "apple")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(target_vendor = "apple"))]
const O_NONBLOCK: i32 = 0o4000;

/// `path` if it is a regular file (a symlink only to one) of at most `cap`
/// bytes, read without blocking on a FIFO or reading past `cap`. `None`:
/// not there. A FIFO, device or folder is `InvalidInput`, a larger file
/// `InvalidData`.
fn read_regular_capped(path: &Path, cap: u64) -> io::Result<Option<Vec<u8>>> {
    use io::Read as _;
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let too_big = || io::Error::new(io::ErrorKind::InvalidData, format!("over {cap} bytes"));
    if meta.len() > cap {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    file.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(too_big());
    }
    Ok(Some(bytes))
}

/// Creates `dir` and the folders above it that are missing, each for the
/// user alone.
fn create_private_dirs(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// `path` as an empty file that only the user may read and write.
fn create_private(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // A file that was there keeps its mode through the open.
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

/// Takes the group's and everyone's rights off `path`, logged when it fails.
fn take_others_rights(path: &Path) {
    let taken = fs::metadata(path).and_then(|meta| {
        let mode = meta.permissions().mode();
        if mode & 0o077 == 0 {
            return Ok(());
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o700))
    });
    match taken {
        // A save may replace a file meanwhile.
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            log::warn!("{} is still open to other users: {e}", path.display());
        }
        _ => {}
    }
}

/// Canonical form of `p`, or of its nearest existing ancestor with the
/// missing tail re-appended.
fn canonical_or_ancestor(p: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut cur = p;
    loop {
        if let Ok(c) = fs::canonicalize(cur) {
            return tail.iter().rev().fold(c, |acc, t| acc.join(t));
        }
        match (cur.file_name(), cur.parent()) {
            (Some(n), Some(parent)) => {
                tail.push(n.to_owned());
                cur = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
}

impl DataPaths {
    /// The data folder `dir` (a temp folder in tests).
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Kimbo's data folder under `home`:
    /// `~/Library/Application Support/kimbo`.
    pub fn for_home(home: &Path) -> Self {
        Self::new(home.join("Library/Application Support/kimbo"))
    }

    /// Refuses `path` when it resolves outside the data folder.
    fn check_writable(&self, path: &Path, what: &str) -> Result<()> {
        if !canonical_or_ancestor(path).starts_with(canonical_or_ancestor(&self.dir)) {
            bail!("{what} resolves outside the data dir");
        }
        Ok(())
    }

    /// From `$HOME`; never from a platform config-dir lookup.
    pub fn from_env() -> Option<Self> {
        Self::from_home_var(std::env::var_os("HOME"))
    }

    /// [`DataPaths::for_home`] for a `HOME` value; `None` when it is unset
    /// or empty (an empty HOME would point at a folder relative to wherever
    /// the app was started).
    pub fn from_home_var(home: Option<std::ffi::OsString>) -> Option<Self> {
        let home = home.filter(|h| !h.is_empty())?;
        Some(Self::for_home(Path::new(&home)))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file `rel` in the data folder (`None`: not there).
    pub fn read(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        if !valid_rel(rel) {
            return Err(invalid(rel));
        }
        match fs::read(self.dir.join(rel)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// [`DataPaths::read`] for a file another program writes: only as a
    /// regular file of at most `cap` bytes (a FIFO does not block). A file
    /// that is too big or not a regular file is an error.
    pub fn read_capped(&self, rel: &str, cap: u64) -> io::Result<Option<Vec<u8>>> {
        if !valid_rel(rel) {
            return Err(invalid(rel));
        }
        read_regular_capped(&self.dir.join(rel), cap)
    }

    /// `dir/rel` as a path. Only inside the data folder: a name with
    /// `..`, a leading `/` or an empty part gives `None`. Callers that
    /// touch the file system through it also refuse symlinked folders on
    /// the way ([`DataPaths::list`], [`DataPaths::remove`]).
    pub fn path(&self, rel: &str) -> Option<PathBuf> {
        valid_rel(rel).then(|| self.dir.join(rel))
    }

    /// Where the look's theme files are: `dir/themes`.
    pub fn theme_dirs(&self) -> ThemeDirs {
        ThemeDirs {
            own: self.dir.join(THEMES_DIR),
            kimbo: None,
        }
    }

    /// Creates the data folder when it is missing (the settings watcher
    /// needs it to exist).
    pub fn ensure_dir(&self) -> Result<()> {
        create_private_dirs(&self.dir).context("could not create the data dir")
    }

    /// Takes the other users' rights off the data folder and everything in
    /// it: older versions saved files every user could read. Links are left
    /// alone. Blocks: call it once at launch, off the UI thread.
    pub fn make_private(&self) {
        let mut folders = vec![self.dir.clone()];
        while let Some(folder) = folders.pop() {
            let entries = match fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    log::warn!("could not list {}: {e}", folder.display());
                    continue;
                }
            };
            take_others_rights(&folder);
            for entry in entries.flatten() {
                match entry.file_type() {
                    Ok(t) if t.is_dir() => folders.push(entry.path()),
                    Ok(t) if t.is_file() => take_others_rights(&entry.path()),
                    _ => {}
                }
            }
        }
    }

    /// Writes `bytes` to `dir/rel` through a temp file and a rename. The
    /// file, and the folders made for it, are the user's alone: the session
    /// and its scrollback hold whatever the terminal showed.
    pub fn write(&self, rel: &str, bytes: &[u8]) -> Result<()> {
        if !valid_rel(rel) {
            bail!("bad relative path {rel:?}");
        }
        let dest = self.dir.join(rel);
        let dir = dest.parent().context("no parent dir")?;
        let name = dest
            .file_name()
            .context("no file name")?
            .to_string_lossy()
            .into_owned();
        // A subfolder may be a symlink that leads out of the data folder.
        // Check where the parent really is before creating anything, and
        // again once it exists.
        let what = format!("{rel:?}");
        self.check_writable(dir, &what)?;
        create_private_dirs(dir).context("could not create the data dir")?;
        self.check_writable(dir, &what)?;
        let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let result = (|| -> Result<()> {
            let mut f = create_private(&tmp).context("could not create the temp file")?;
            f.write_all(bytes)?;
            f.sync_all()?;
            drop(f);
            #[cfg(test)]
            if FAIL_BEFORE_RENAME.with(|c| c.replace(false)) {
                bail!("test hook: failed before the rename");
            }
            fs::rename(&tmp, &dest).with_context(|| format!("rename to {name}"))
        })();
        if result.is_err() {
            fs::remove_file(&tmp).ok();
        }
        result
    }

    /// Adds `bytes` at the end of `dir/rel`, readable by the user only. A
    /// file that would grow past `cap` becomes `rel.old` first, in place of
    /// the one before.
    pub fn append(&self, rel: &str, bytes: &[u8], cap: u64) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        if !valid_rel(rel) {
            bail!("bad relative path {rel:?}");
        }
        self.refuse_symlinked(rel, true)?;
        let path = self.dir.join(rel);
        create_private_dirs(&self.dir).context("could not create the data dir")?;
        let len = fs::metadata(&path).map_or(0, |meta| meta.len());
        if len > 0 && len + bytes.len() as u64 > cap {
            fs::rename(&path, self.dir.join(format!("{rel}.old")))?;
        }
        let mut file = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(O_NONBLOCK)
            .open(&path)?;
        file.write_all(bytes)?;
        Ok(())
    }

    /// Refuses when a folder on the way to `dir/rel` (the last part
    /// included when `include_last`) is a symlink, or resolves outside
    /// the data folder.
    fn refuse_symlinked(&self, rel: &str, include_last: bool) -> io::Result<()> {
        let parts: Vec<_> = Path::new(rel).components().collect();
        let upto = if include_last {
            parts.len()
        } else {
            parts.len().saturating_sub(1)
        };
        let mut cur = self.dir.clone();
        for c in &parts[..upto] {
            cur.push(c);
            match fs::symlink_metadata(&cur) {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("{rel:?} goes through a symlink"),
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(e),
            }
        }
        if !canonical_or_ancestor(&cur).starts_with(canonical_or_ancestor(&self.dir)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{rel:?} resolves outside the data dir"),
            ));
        }
        Ok(())
    }

    /// The file names (not folders) directly inside `dir/sub`; empty when
    /// the folder is not there.
    pub fn list(&self, sub: &str) -> io::Result<Vec<String>> {
        let path = self.path(sub).ok_or_else(|| invalid(sub))?;
        self.refuse_symlinked(sub, true)?;
        let entries = match fs::read_dir(path) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut names = Vec::new();
        for e in entries {
            let e = e?;
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                if let Ok(n) = e.file_name().into_string() {
                    names.push(n);
                }
            }
        }
        names.sort();
        Ok(names)
    }

    /// Deletes the file `dir/rel` (already gone is fine). Refused
    /// (`PermissionDenied`): an absolute `rel`, a `..` part, a symlinked
    /// folder on the way or a symlink as the file itself.
    pub fn remove(&self, rel: &str) -> io::Result<()> {
        let denied =
            |why: &str| io::Error::new(io::ErrorKind::PermissionDenied, format!("{rel:?}: {why}"));
        let path = self
            .path(rel)
            .ok_or_else(|| denied("not inside the data folder"))?;
        self.refuse_symlinked(rel, true)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Validates `src` as a theme and copies its bytes to
    /// `themes/<slug>.json`. The slug is the file stem through
    /// [`theme_slug`]. Reads at most [`MAX_THEME_BYTES`]; the file must
    /// parse as a theme in either format and must not take a built-in's
    /// slug. Returns the slug.
    pub fn import_theme(&self, src: &Path) -> Result<String, ImportError> {
        let raw = src.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let slug = theme_slug(raw).ok_or(ImportError::BadName)?;
        // A FIFO or a device would block or never end: regular files only
        // (a symlink the user picked is followed for reading only).
        let meta = fs::metadata(src)?;
        if !meta.is_file() {
            return Err(ImportError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            )));
        }
        if meta.len() > MAX_THEME_BYTES {
            return Err(ImportError::TooLarge);
        }
        let bytes = read_capped(fs::File::open(src)?)?;
        self.install_theme_bytes(&slug, &bytes)?;
        Ok(slug)
    }

    /// Writes `bytes` as the theme `slug` after the checks of
    /// [`DataPaths::import_theme`]. `slug` must already be a slug (what
    /// [`theme_slug`] gives back unchanged), else [`ImportError::BadName`].
    pub fn install_theme_bytes(&self, slug: &str, bytes: &[u8]) -> Result<(), ImportError> {
        if theme_slug(slug).as_deref() != Some(slug) {
            return Err(ImportError::BadName);
        }
        if kimbo_core::themes::is_builtin(slug) {
            return Err(ImportError::Builtin(slug.to_string()));
        }
        if bytes.len() as u64 > MAX_THEME_BYTES {
            return Err(ImportError::TooLarge);
        }
        kimbo_config::look::parse(bytes).map_err(|e| ImportError::Parse(e.to_string()))?;
        self.write(&format!("{THEMES_DIR}/{slug}.json"), bytes)
            .map_err(|e| ImportError::Io(io::Error::other(format!("{e:#}"))))
    }

    pub fn load_config(&self) -> AppConfig {
        let parsed = match self.read(CONFIG_FILE) {
            Ok(Some(b)) => String::from_utf8(b)
                .map_err(|e| e.to_string())
                .and_then(|s| toml::from_str::<AppConfig>(&s).map_err(|e| e.to_string())),
            Ok(None) => return AppConfig::default(),
            Err(e) => Err(e.to_string()),
        };
        parsed.unwrap_or_else(|e| {
            log::warn!("config.toml unreadable, using defaults: {e}");
            AppConfig::default()
        })
    }

    pub fn save_config(&self, config: &AppConfig) -> Result<()> {
        self.write(CONFIG_FILE, toml::to_string_pretty(config)?.as_bytes())
    }

    /// The saved session from `session.json`, sanitised
    /// ([`session::parse`]). Read on the UI thread at launch, so only a
    /// regular file of at most [`session::MAX_SESSION_JSON`] (what the
    /// parser takes), without blocking on a FIFO. One that does not parse is
    /// copied to [`SESSION_BACKUP_FILE`] before the next save replaces it.
    pub fn load_session(&self) -> Option<SessionFile> {
        let cap = session::MAX_SESSION_JSON as u64;
        let bytes = match read_regular_capped(&self.dir.join(SESSION_FILE), cap) {
            Ok(found) => found?,
            Err(error) => {
                log::warn!("could not read {SESSION_FILE}: {error}");
                return None;
            }
        };
        let parsed = session::parse(&bytes);
        if parsed.is_none() {
            log::warn!("{SESSION_FILE} is not a session, kept as {SESSION_BACKUP_FILE}");
            self.write(SESSION_BACKUP_FILE, &bytes).log_err();
        }
        parsed
    }

    pub fn save_session(&self, session: &SessionFile) -> Result<()> {
        self.write(SESSION_FILE, &session::to_bytes(session))
    }
}

/// Writes one file of the data folder off the UI thread, one write at a
/// time, newest wins: each write takes a number on the UI thread; a write
/// that finds a newer one already on disk is skipped, so a slow older write
/// never lands after a newer one, and two writes never share
/// [`DataPaths::write`]'s temp file.
#[derive(Clone)]
pub struct OrderedWriter {
    data: DataPaths,
    rel: &'static str,
    lock: Arc<parking_lot::Mutex<()>>,
    written: Arc<AtomicU64>,
    issued: Arc<AtomicU64>,
    /// The error of the last write that ran, until someone takes it.
    failed: Arc<parking_lot::Mutex<Option<String>>>,
    /// Writes that ran (not the ones skipped for a newer write).
    ran: Arc<AtomicU64>,
}

impl OrderedWriter {
    pub fn new(data: DataPaths, rel: &'static str) -> Self {
        OrderedWriter {
            data,
            rel,
            lock: Arc::default(),
            written: Arc::default(),
            issued: Arc::default(),
            failed: Arc::default(),
            ran: Arc::default(),
        }
    }

    pub fn data(&self) -> &DataPaths {
        &self.data
    }

    /// Takes a number for the next write (on the UI thread, in order).
    pub fn issue(&self) -> u64 {
        self.issued.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Writes `bytes` as write number `seq` unless a newer one is on disk.
    /// Returns how this write went (`None`: skipped for a newer one); the
    /// error is also kept for [`OrderedWriter::take_failed`].
    pub fn write(&self, seq: u64, bytes: &[u8]) -> Option<Result<(), String>> {
        let _one_at_a_time = self.lock.lock();
        if self.written.load(Ordering::SeqCst) >= seq {
            return None;
        }
        self.ran.fetch_add(1, Ordering::SeqCst);
        let outcome = self
            .data
            .write(self.rel, bytes)
            .map_err(|error| format!("{error:#}"));
        match &outcome {
            Ok(()) => *self.failed.lock() = None,
            Err(error) => {
                log::warn!("could not save {}: {error}", self.rel);
                *self.failed.lock() = Some(error.clone());
            }
        }
        // `written = seq` is set even after a failure on purpose: it only
        // orders writes (a slow older one must not land after a newer one)
        // and keeps `pending()` from reporting a write that already ran as
        // outstanding. Retrying a failed write is the caller's job: it
        // writes again under a new, higher seq.
        self.written.store(seq, Ordering::SeqCst);
        Some(outcome)
    }

    /// How many writes ran so far, failed ones included.
    pub fn writes_run(&self) -> u64 {
        self.ran.load(Ordering::SeqCst)
    }

    /// The error of the last write, once: the caller writes again instead
    /// of treating those bytes as saved.
    pub fn take_failed(&self) -> Option<String> {
        self.failed.lock().take()
    }

    /// Some issued write has not finished (or was skipped for a newer one
    /// still running).
    pub fn pending(&self) -> bool {
        self.written.load(Ordering::SeqCst) < self.issued.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }
    fn temp(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("kimbo-data-{}-{tag}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    /// A data folder `kimbo` (not created yet) inside a temp folder.
    fn setup(tag: &str) -> (TempDir, DataPaths, PathBuf) {
        let t = temp(tag);
        let dir = t.0.join("kimbo");
        let p = DataPaths::new(dir.clone());
        (t, p, dir)
    }
    fn theme_json(name: &str) -> String {
        let mut t = JsonTheme::builtin("kimbo-dark").unwrap();
        t.name = name.into();
        serde_json::to_string(&t).unwrap()
    }

    /// `session.json` is read at launch on the UI thread: a FIFO there
    /// must not block it, and a file over the parser's cap is not read
    /// whole (it is no session either way).
    #[test]
    fn load_session_skips_fifos_and_oversized_files() {
        let (_t, p, dir) = setup("session-cap");
        fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join(SESSION_FILE);
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        let (tx, rx) = std::sync::mpsc::channel();
        let q = p.clone();
        std::thread::spawn(move || {
            tx.send(q.load_session().is_none()).ok();
        });
        let answer = rx.recv_timeout(std::time::Duration::from_secs(3));
        if answer.is_err() {
            // Unblock the reader the old code left waiting.
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .custom_flags(O_NONBLOCK)
                .open(&fifo)
                .ok();
        }
        assert_eq!(
            answer,
            Ok(true),
            "a FIFO session.json returns at once, as none"
        );
        fs::remove_file(&fifo).unwrap();

        // Over the cap, valid JSON padded with spaces: not read, no session.
        let mut big = br#"{"version":2,"windows":[]}"#.to_vec();
        big.resize(session::MAX_SESSION_JSON + 1, b' ');
        fs::write(dir.join(SESSION_FILE), &big).unwrap();
        assert!(p.load_session().is_none());
        assert_eq!(
            read_regular_capped(&dir.join(SESSION_FILE), session::MAX_SESSION_JSON as u64)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        // A session within the cap still loads.
        fs::write(
            dir.join(SESSION_FILE),
            r#"{"version":2,"windows":[],"savedAt":0}"#,
        )
        .unwrap();
        assert!(p.load_session().is_some());
    }

    #[test]
    fn path_list_and_remove_stay_in_the_folder() {
        let (t, p, dir) = setup("api");
        fs::write(t.0.join("keep.txt"), "K").unwrap();
        for bad in ["", "../x", "/etc/x", "a/../b", "../keep.txt"] {
            assert!(p.path(bad).is_none(), "{bad:?}");
            assert!(p.remove(bad).is_err(), "{bad:?}");
            assert!(p.list(bad).is_err(), "{bad:?}");
        }
        assert_eq!(p.list("d").unwrap(), Vec::<String>::new());
        p.write("d/b.txt", b"1").unwrap();
        p.write("d/a.txt", b"2").unwrap();
        assert_eq!(p.list("d").unwrap(), vec!["a.txt", "b.txt"]);
        p.remove("d/a.txt").unwrap();
        p.remove("d/a.txt").unwrap();
        assert_eq!(p.list("d").unwrap(), vec!["b.txt"]);
        assert!(dir.join("d/b.txt").exists());
        assert_eq!(p.path("a.txt"), Some(dir.join("a.txt")));
        assert_eq!(fs::read(t.0.join("keep.txt")).unwrap(), b"K");
    }

    #[test]
    fn append_adds_and_starts_over_at_the_cap() {
        use std::os::unix::fs::PermissionsExt;
        let home = temp("append");
        let data = DataPaths::for_home(&home.0);
        let read = |rel| {
            data.read(rel)
                .unwrap()
                .map(|b| String::from_utf8(b).unwrap())
        };
        data.append("a.log", b"one\n", 10).unwrap();
        data.append("a.log", b"two\n", 10).unwrap();
        assert_eq!(read("a.log").as_deref(), Some("one\ntwo\n"));
        assert_eq!(read("a.log.old"), None);
        data.append("a.log", b"three\n", 10).unwrap();
        assert_eq!(read("a.log").as_deref(), Some("three\n"));
        assert_eq!(read("a.log.old").as_deref(), Some("one\ntwo\n"));
        let mode = fs::metadata(data.dir().join("a.log"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn append_never_follows_a_symlink() {
        let home = temp("append-link");
        let data = DataPaths::for_home(&home.0);
        data.ensure_dir().unwrap();
        let outside = home.0.join("outside.txt");
        fs::write(&outside, "mine").unwrap();
        std::os::unix::fs::symlink(&outside, data.dir().join("a.log")).unwrap();
        assert!(data.append("a.log", b"x", 10).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
    }

    #[test]
    fn list_and_remove_refuse_a_symlinked_folder() {
        let (t, p, dir) = setup("link");
        let outside = t.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("x.ksb"), "keep").unwrap();
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("sessions")).unwrap();
        assert!(p.list("sessions").is_err());
        assert!(p.remove("sessions/x.ksb").is_err());
        assert_eq!(fs::read(outside.join("x.ksb")).unwrap(), b"keep");
    }

    #[test]
    fn write_rejects_parent_and_absolute_paths() {
        let (t, p, dir) = setup("reject");
        for rel in ["", "../x", "/etc/x", "themes/../../x", "a/../../b"] {
            assert!(p.write(rel, b"x").is_err(), "{rel:?}");
        }
        assert!(!dir.exists());
        assert!(!t.0.join("x").exists());
    }

    #[test]
    fn write_goes_into_the_folder_atomically() {
        let (_t, p, dir) = setup("atomic");
        p.write("themes/a.json", b"{}").unwrap();
        assert_eq!(fs::read(dir.join("themes/a.json")).unwrap(), b"{}");
        for e in fs::read_dir(dir.join("themes")).unwrap() {
            assert!(!e.unwrap().file_name().to_string_lossy().ends_with(".tmp"));
        }
    }

    #[test]
    fn read_gives_the_file_or_none() {
        let (_t, p, dir) = setup("read");
        assert_eq!(p.read("config.toml").unwrap(), None);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), "C").unwrap();
        assert_eq!(p.read("config.toml").unwrap(), Some(b"C".to_vec()));
        assert_eq!(
            p.read("../x").unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert_eq!(
            p.read_capped("config.toml", 1).unwrap(),
            Some(b"C".to_vec())
        );
        assert_eq!(
            p.read_capped("config.toml", 0).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(p.read_capped("nope", 9).unwrap(), None);
    }

    #[test]
    fn corrupt_files_give_defaults_and_stay_untouched() {
        let (_t, p, dir) = setup("corrupt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), "not toml [[[").unwrap();
        fs::write(dir.join("session.json"), "{").unwrap();
        assert_eq!(p.load_config().theme.name, AppConfig::default().theme.name);
        assert!(p.load_session().is_none());
        assert_eq!(fs::read(dir.join("config.toml")).unwrap(), b"not toml [[[");
        assert_eq!(fs::read(dir.join("session.json")).unwrap(), b"{");
        assert_eq!(fs::read(dir.join("session.json.bak")).unwrap(), b"{");
    }

    #[test]
    fn save_config_round_trips() {
        let (_t, p, dir) = setup("saveconfig");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), "[theme]\nname = \"nord\"\n").unwrap();
        let mut cfg = p.load_config();
        assert_eq!(cfg.theme.name, "nord");
        cfg.theme.name = "kimbo-light".into();
        p.save_config(&cfg).unwrap();
        let parsed: AppConfig =
            toml::from_str(&fs::read_to_string(dir.join("config.toml")).unwrap()).unwrap();
        assert_eq!(parsed.theme.name, "kimbo-light");
        assert_eq!(p.load_config().theme.name, "kimbo-light");
    }

    /// Kimbo's one folder, its themes listed once.
    #[test]
    fn from_home_var_is_the_kimbo_folder() {
        let p =
            DataPaths::from_home_var(Some("/Users/someone".into())).expect("a HOME gives a folder");
        let kimbo = Path::new("/Users/someone/Library/Application Support/kimbo");
        assert_eq!(p.dir(), kimbo);
        let dirs = p.theme_dirs();
        assert_eq!(dirs.own, kimbo.join("themes"));
        assert_eq!(dirs.kimbo, None);
    }

    /// Writes, themes and removes land in the folder; a subfolder
    /// symlinked out of it is refused.
    #[test]
    fn writes_land_in_place_and_escapes_are_refused() {
        let (t, p, dir) = setup("escape");
        let outside = t.0.join("elsewhere");
        fs::create_dir_all(&outside).unwrap();
        p.ensure_dir().expect("the folder is usable");
        assert!(dir.is_dir());
        p.write("config.toml", b"[theme]\nname = \"nord\"\n")
            .expect("writes in the folder");
        assert_eq!(
            fs::read(dir.join("config.toml")).unwrap(),
            b"[theme]\nname = \"nord\"\n"
        );
        p.install_theme_bytes("mine", theme_json("Mine").as_bytes())
            .expect("a theme installs");
        assert!(dir.join("themes/mine.json").is_file());
        p.remove("themes/mine.json").expect("removes in place");
        assert!(!dir.join("themes/mine.json").exists());
        std::os::unix::fs::symlink(&outside, dir.join("out")).unwrap();
        assert!(
            p.write("out/x.json", b"{}").is_err(),
            "a link out is refused"
        );
        assert!(p.write("out/deeper/x.json", b"{}").is_err());
        assert!(!outside.join("x.json").exists());
        assert!(!outside.join("deeper").exists());
        assert!(p.write("../x.json", b"{}").is_err());
        // Ordinary writes beside the link still work.
        p.write("ok.txt", b"x").unwrap();
        assert_eq!(fs::read(dir.join("ok.txt")).unwrap(), b"x");
    }

    /// Without a HOME there is no folder to read, so the look is the
    /// built-in one; an empty HOME would otherwise point at a folder
    /// relative to wherever the app was started.
    #[test]
    fn no_home_means_no_folder() {
        assert!(DataPaths::from_home_var(None).is_none());
        assert!(DataPaths::from_home_var(Some("".into())).is_none());
    }

    #[test]
    fn save_session_round_trips() {
        let (_t, p, dir) = setup("session");
        let s = SessionFile {
            version: 2,
            windows: Vec::new(),
            saved_at: 0,
            focused: None,
        };
        p.save_session(&s).unwrap();
        assert!(dir.join("session.json").exists());
        assert_eq!(p.load_session(), Some(s));
    }

    #[test]
    fn import_theme_makes_a_slug_the_theme_loader_lists() {
        let (t, p, dir) = setup("dotdot");
        let src_dir = t.0.join("in");
        fs::create_dir_all(&src_dir).unwrap();
        let src = src_dir.join("my...theme..x.json");
        fs::write(&src, theme_json("Dots")).unwrap();
        let stem = p.import_theme(&src).unwrap();
        assert_eq!(stem, "my-theme-x");
        assert!(dir.join("themes/my-theme-x.json").exists());
        let dirs = p.theme_dirs();
        assert!(kimbo_config::look::list(&dirs)
            .iter()
            .any(|e| e.slug == stem));
        assert_eq!(kimbo_config::look::load(&stem, &dirs).name, "Dots");
    }

    const NEW_THEME: &str =
        r##"{"name":"Mine","base":"dark","tokens":{"bg":"#101010","fg":"#EEEEEE"}}"##;

    #[test]
    fn import_accepts_new_and_legacy_formats() {
        let (t, p, dir) = setup("both-formats");
        let src_dir = t.0.join("in");
        fs::create_dir_all(&src_dir).unwrap();
        let src = src_dir.join("My Theme!.json");
        fs::write(&src, NEW_THEME).unwrap();
        assert_eq!(p.import_theme(&src).unwrap(), "my-theme");
        assert_eq!(
            fs::read(dir.join("themes/my-theme.json")).unwrap(),
            NEW_THEME.as_bytes()
        );
        let old = src_dir.join("Classic.json");
        let body = theme_json("Classic");
        fs::write(&old, &body).unwrap();
        assert_eq!(p.import_theme(&old).unwrap(), "classic");
        assert_eq!(
            fs::read(dir.join("themes/classic.json")).unwrap(),
            body.as_bytes()
        );
        let bad = src_dir.join("bad.json");
        fs::write(&bad, "{nope").unwrap();
        assert!(p.import_theme(&bad).is_err());
        assert!(!dir.join("themes/bad.json").exists());
    }

    /// Counts the bytes taken from an endless source.
    struct Counting<R>(R, std::rc::Rc<std::cell::Cell<u64>>);
    impl<R: io::Read> io::Read for Counting<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.set(self.1.get() + n as u64);
            Ok(n)
        }
    }

    #[test]
    fn import_refuses_bad_files() {
        let (t, p, dir) = setup("bad-files");
        let src_dir = t.0.join("in");
        fs::create_dir_all(&src_dir).unwrap();
        // The cap: an endless reader is read one byte past it, no more.
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let endless = Counting(io::repeat(b' '), count.clone());
        assert!(matches!(read_capped(endless), Err(ImportError::TooLarge)));
        assert_eq!(count.get(), MAX_THEME_BYTES + 1);
        let big = src_dir.join("big.json");
        fs::write(&big, vec![b' '; 300 * 1024]).unwrap();
        assert!(matches!(p.import_theme(&big), Err(ImportError::TooLarge)));
        let broken = src_dir.join("broken.json");
        fs::write(&broken, "{").unwrap();
        assert!(matches!(
            p.import_theme(&broken),
            Err(ImportError::Parse(_))
        ));
        let neither = src_dir.join("neither.json");
        fs::write(&neither, r#"{"name":"x"}"#).unwrap();
        assert!(matches!(
            p.import_theme(&neither),
            Err(ImportError::Parse(_))
        ));
        let dark = src_dir.join("kimbo-dark.json");
        fs::write(&dark, NEW_THEME).unwrap();
        match p.import_theme(&dark) {
            Err(ImportError::Builtin(slug)) => assert_eq!(slug, "kimbo-dark"),
            other => panic!("{other:?}"),
        }
        let classic = src_dir.join("Kimbo Classic Light.json");
        fs::write(&classic, NEW_THEME).unwrap();
        assert!(matches!(
            p.import_theme(&classic),
            Err(ImportError::Builtin(_))
        ));
        let bang = src_dir.join("!!!.json");
        fs::write(&bang, NEW_THEME).unwrap();
        assert!(matches!(p.import_theme(&bang), Err(ImportError::BadName)));
        // A FIFO would block a read: refused before it is opened.
        let fifo = src_dir.join("fifo.json");
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        assert!(matches!(p.import_theme(&fifo), Err(ImportError::Io(_))));
        // A slug handed in (the gallery's) must already be one.
        for bad in ["../x", "a/b", "..", "", "X", "a.b"] {
            assert!(
                matches!(
                    p.install_theme_bytes(bad, NEW_THEME.as_bytes()),
                    Err(ImportError::BadName)
                ),
                "{bad:?}"
            );
        }
        assert!(!dir.exists());
        assert_eq!(
            ImportError::Builtin("kimbo-dark".into()).to_string(),
            "A built-in theme is already called kimbo-dark."
        );
        assert!(ImportError::Parse("not JSON".into())
            .to_string()
            .starts_with("This file is not a Kimbo theme: "));
    }

    #[test]
    fn theme_slug_is_todays_rule() {
        assert_eq!(theme_slug("My Theme!").as_deref(), Some("my-theme"));
        assert_eq!(theme_slug("../../evil").as_deref(), Some("evil"));
        assert_eq!(theme_slug("a__b--c").as_deref(), Some("a__b-c"));
        assert_eq!(theme_slug("!!!"), None);
        assert_eq!(theme_slug(".."), None);
    }

    #[test]
    fn remove_refuses_escapes() {
        let (t, p, dir) = setup("escapes");
        let other = t.0.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("x.json"), "O").unwrap();
        fs::create_dir_all(dir.join("themes")).unwrap();
        std::os::unix::fs::symlink(other.join("x.json"), dir.join("themes/x.json")).unwrap();
        let outside = t.0.join("hosts");
        fs::write(&outside, "H").unwrap();
        for rel in [
            "../x",
            "themes/../../other/x.json",
            outside.to_str().unwrap(),
        ] {
            let e = p.remove(rel).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{rel:?}");
        }
        let e = p.remove("themes/x.json").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(fs::symlink_metadata(dir.join("themes/x.json")).is_ok());
        assert_eq!(fs::read(other.join("x.json")).unwrap(), b"O");
        assert_eq!(fs::read(&outside).unwrap(), b"H");
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn what_is_written_is_the_users_alone() {
        let (_t, p, dir) = setup("private");
        p.write("sessions/a.ksb", b"x").unwrap();
        assert_eq!(mode(&dir.join("sessions/a.ksb")), 0o600);
        assert_eq!(mode(&dir.join("sessions")), 0o700);
        assert_eq!(mode(&dir), 0o700);
        // A temp file a crash left open to others does not pass that on.
        let left = dir.join(format!(".b.{}.tmp", std::process::id()));
        fs::write(&left, "old").unwrap();
        chmod(&left, 0o644);
        p.write("b", b"new").unwrap();
        assert_eq!(mode(&dir.join("b")), 0o600);
        assert_eq!(fs::read(dir.join("b")).unwrap(), b"new");
    }

    #[test]
    fn older_files_are_made_private_and_links_are_not_followed() {
        let (t, p, dir) = setup("tighten");
        p.make_private();
        assert!(!dir.exists(), "nothing is created");
        fs::create_dir_all(dir.join("sessions/deep")).unwrap();
        let outside = t.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        for file in [
            dir.join("session.json"),
            dir.join("sessions/deep/a.ksb"),
            dir.join("run.sh"),
            outside.join("theirs"),
        ] {
            fs::write(&file, "x").unwrap();
            chmod(&file, 0o644);
        }
        chmod(&dir.join("run.sh"), 0o755);
        for folder in [&dir, &dir.join("sessions"), &dir.join("sessions/deep")] {
            chmod(folder, 0o755);
        }
        chmod(&outside, 0o755);
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.join("theirs"), dir.join("file-link")).unwrap();
        p.make_private();
        for (path, want) in [
            ("", 0o700),
            ("session.json", 0o600),
            ("sessions", 0o700),
            ("sessions/deep", 0o700),
            ("sessions/deep/a.ksb", 0o600),
            ("run.sh", 0o700),
        ] {
            assert_eq!(mode(&dir.join(path)), want, "{path:?}");
        }
        assert_eq!(mode(&outside), 0o755);
        assert_eq!(mode(&outside.join("theirs")), 0o644);
    }
}
