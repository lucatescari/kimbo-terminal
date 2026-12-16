//! Where Kimbo Next keeps its data.
//!
//! Kimbo Next reads the files today's Kimbo wrote (the `legacy` folder, the
//! Tauri app's config dir) and writes only to its own folder (`own`).
//!
//! The rule: reads go through [`DataPaths::read`], which prefers `own` and
//! falls back to `legacy`. Writes go only through [`DataPaths::write`], which
//! always lands under `own`. There is no API that writes to `legacy`, and
//! `scripts/check-data-rule.sh` fails the build on the calls that would
//! (the shipping app's own config save and install helpers, the notify
//! socket, the Claude settings hooks). Never touch `~/.kimbo`, `~/.claude`
//! or `~/Library/WebKit/com.kimbo.terminal` from here.
//!
//! The crossover build ("Kimbo", `--features crossover`) replaces today's
//! app, so it takes today's folder over: [`DataPaths::for_home`] gives it
//! one shared folder that is both `own` and `legacy`
//! ([`DataPaths::shared`]). There every write still lands inside that
//! folder (a symlinked subfolder that leads out of it is refused), and the
//! files keep today's formats so today's app can read them after a
//! rollback.

use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use kimbo_config::look::ThemeDirs;
use kimbo_config::AppConfig;
#[cfg(test)]
use kimbo_config::JsonTheme;

use crate::session::{self, SessionFile};

pub const CONFIG_FILE: &str = "config.toml";
pub const SESSION_FILE: &str = "session.json";
pub const UI_PREFS_FILE: &str = "ui-prefs.json";
pub const THEMES_DIR: &str = "themes";

/// The largest theme file Kimbo Next reads for an import or an install.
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

/// Today's slug rule for a theme file stem: lower case; ASCII letters,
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

/// Which folder a file was read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Own,
    Legacy,
}

#[cfg(test)]
thread_local! {
    /// Test hook: the next [`DataPaths::write`] on this thread fails after
    /// the temp file is written and before the rename.
    pub static FAIL_BEFORE_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Debug)]
pub struct DataPaths {
    legacy: PathBuf,
    own: PathBuf,
    /// One folder for both (the crossover build's takeover of today's
    /// folder): the "resolves into legacy" refusals do not apply, and
    /// writes must resolve inside `own` instead.
    shared: bool,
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
    use std::os::unix::fs::OpenOptionsExt;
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

/// `root/rel` (`None`: not there).
fn read_in(root: &Path, rel: &str) -> io::Result<Option<Vec<u8>>> {
    if !valid_rel(rel) {
        return Err(invalid(rel));
    }
    match fs::read(root.join(rel)) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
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
    pub fn new(legacy: PathBuf, own: PathBuf) -> Self {
        Self {
            legacy,
            own,
            shared: false,
        }
    }

    /// One folder that is both `own` and `legacy`: the crossover build's
    /// takeover of today's folder.
    pub fn shared(dir: PathBuf) -> Self {
        Self {
            legacy: dir.clone(),
            own: dir,
            shared: true,
        }
    }

    /// The preview's two folders: today's (`kimbo`, read only) and its own
    /// (`kimbo-next`).
    pub fn from_home(home: &Path) -> Self {
        let base = home.join("Library/Application Support");
        Self::new(base.join("kimbo"), base.join("kimbo-next"))
    }

    /// This build's folders: [`DataPaths::from_home`] for the preview,
    /// today's folder shared ([`DataPaths::shared`]) for the crossover
    /// build, which replaces today's app.
    pub fn for_home(home: &Path) -> Self {
        if cfg!(feature = "crossover") {
            Self::shared(home.join("Library/Application Support/kimbo"))
        } else {
            Self::from_home(home)
        }
    }

    /// Whether `own` and `legacy` are one folder ([`DataPaths::shared`]).
    pub fn is_shared(&self) -> bool {
        self.shared
    }

    /// Refuses `path` when it resolves where this build may not write:
    /// into `legacy` (two folders), or outside `own` (shared).
    fn check_writable(&self, path: &Path, what: &str) -> Result<()> {
        let real = canonical_or_ancestor(path);
        if self.shared {
            if !real.starts_with(canonical_or_ancestor(&self.own)) {
                bail!("{what} resolves outside the data dir");
            }
        } else if real.starts_with(canonical_or_ancestor(&self.legacy)) {
            bail!("{what} resolves into the legacy data dir");
        }
        Ok(())
    }

    /// From `$HOME`; never from a platform config-dir lookup.
    pub fn from_env() -> Option<Self> {
        Self::from_home_var(std::env::var_os("HOME"))
    }

    /// [`DataPaths::for_home`] for a `HOME` value; `None` when it is unset
    /// or empty (an empty HOME would point at folders relative to wherever
    /// the app was started).
    pub fn from_home_var(home: Option<std::ffi::OsString>) -> Option<Self> {
        let home = home.filter(|h| !h.is_empty())?;
        Some(Self::for_home(Path::new(&home)))
    }

    pub fn legacy(&self) -> &Path {
        &self.legacy
    }

    pub fn own(&self) -> &Path {
        &self.own
    }

    /// The file from `own` if it exists, else from `legacy`, else `None`.
    pub fn read(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.read_with_source(rel)?.map(|(b, _)| b))
    }

    /// [`DataPaths::read`], also naming the folder the bytes came from.
    pub fn read_with_source(&self, rel: &str) -> io::Result<Option<(Vec<u8>, Source)>> {
        if let Some(b) = self.read_own(rel)? {
            return Ok(Some((b, Source::Own)));
        }
        if self.shared {
            return Ok(None);
        }
        Ok(self.read_legacy(rel)?.map(|b| (b, Source::Legacy)))
    }

    /// [`DataPaths::read`] for a file another program writes: the file
    /// from `own` if it is there, else from `legacy`, only as a regular
    /// file of at most `cap` bytes (a FIFO does not block). An own file
    /// that is too big or not a regular file is an error, never a reason
    /// to read `legacy`.
    pub fn read_capped(&self, rel: &str, cap: u64) -> io::Result<Option<Vec<u8>>> {
        if !valid_rel(rel) {
            return Err(invalid(rel));
        }
        if let Some(b) = read_regular_capped(&self.own.join(rel), cap)? {
            return Ok(Some(b));
        }
        if self.shared {
            return Ok(None);
        }
        read_regular_capped(&self.legacy.join(rel), cap)
    }

    /// `own/rel` as a path. Only inside Kimbo Next's own folder: a name
    /// with `..`, a leading `/` or an empty part gives `None`. Never
    /// legacy. Callers that touch the file system through it also refuse
    /// symlinked folders on the way ([`DataPaths::list_own`],
    /// [`DataPaths::remove_own`]).
    pub fn own_path(&self, rel: &str) -> Option<PathBuf> {
        valid_rel(rel).then(|| self.own.join(rel))
    }

    /// The file from `own` only (`None`: not there). For settings that
    /// layer the two folders key by key.
    pub fn read_own(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        read_in(&self.own, rel)
    }

    /// The file from `legacy` only (`None`: not there). Read only.
    pub fn read_legacy(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        read_in(&self.legacy, rel)
    }

    /// Where the look's theme files are: `own/themes` first, then
    /// `legacy/themes` (read only).
    pub fn theme_dirs(&self) -> ThemeDirs {
        ThemeDirs {
            own: self.own.join(THEMES_DIR),
            // Shared: one folder, listed once.
            kimbo: (!self.shared).then(|| self.legacy.join(THEMES_DIR)),
        }
    }

    /// Creates the own folder when it is missing (the settings watcher
    /// needs it to exist), with [`DataPaths::write`]'s check that it does
    /// not resolve into `legacy`.
    pub fn ensure_own_dir(&self) -> Result<()> {
        self.check_writable(&self.own, "own data dir")?;
        fs::create_dir_all(&self.own).context("could not create the data dir")?;
        self.check_writable(&self.own, "own data dir")?;
        Ok(())
    }

    /// Writes `bytes` to `own/rel` through a temp file and a rename.
    pub fn write(&self, rel: &str, bytes: &[u8]) -> Result<()> {
        if !valid_rel(rel) {
            bail!("bad relative path {rel:?}");
        }
        self.check_writable(&self.own, "own data dir")?;
        let dest = self.own.join(rel);
        let dir = dest.parent().context("no parent dir")?;
        let name = dest
            .file_name()
            .context("no file name")?
            .to_string_lossy()
            .into_owned();
        // A subfolder of `own` may be a symlink into `legacy` (for example
        // own/themes pointing at legacy/themes). Check where the parent
        // really is before creating anything, and again once it exists.
        let what = format!("{rel:?}");
        self.check_writable(dir, &what)?;
        fs::create_dir_all(dir).context("could not create the data dir")?;
        self.check_writable(dir, &what)?;
        let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let result = (|| -> Result<()> {
            let mut f = fs::File::create(&tmp).context("could not create the temp file")?;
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
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Refuses when a folder on the way to `own/rel` (the last part
    /// included when `include_last`) is a symlink, or resolves outside
    /// the own folder.
    fn refuse_symlinked(&self, rel: &str, include_last: bool) -> io::Result<()> {
        let parts: Vec<_> = Path::new(rel).components().collect();
        let upto = if include_last {
            parts.len()
        } else {
            parts.len().saturating_sub(1)
        };
        let mut cur = self.own.clone();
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
        if !canonical_or_ancestor(&cur).starts_with(canonical_or_ancestor(&self.own)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{rel:?} resolves outside the own data dir"),
            ));
        }
        Ok(())
    }

    /// The file names (not folders) directly inside `own/dir`; empty when
    /// the folder is not there. Own folder only.
    pub fn list_own(&self, dir: &str) -> io::Result<Vec<String>> {
        let path = self.own_path(dir).ok_or_else(|| invalid(dir))?;
        self.refuse_symlinked(dir, true)?;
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

    /// Deletes the file `own/rel` (already gone is fine). Own folder only;
    /// today's folder is never touched. Refused (`PermissionDenied`): an
    /// absolute `rel`, a `..` part, a symlinked folder on the way or a
    /// symlink as the file itself, and anything that resolves into the
    /// legacy folder.
    pub fn remove_own(&self, rel: &str) -> io::Result<()> {
        let denied =
            |why: &str| io::Error::new(io::ErrorKind::PermissionDenied, format!("{rel:?}: {why}"));
        let path = self
            .own_path(rel)
            .ok_or_else(|| denied("not inside the own folder"))?;
        self.refuse_symlinked(rel, true)?;
        if !self.shared
            && canonical_or_ancestor(&path).starts_with(canonical_or_ancestor(&self.legacy))
        {
            return Err(denied("resolves into the legacy data dir"));
        }
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Validates `src` as a theme and copies its bytes to
    /// `own/themes/<slug>.json`. The slug is the file stem through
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

    /// Writes `bytes` as the own theme `slug` after the checks of
    /// [`DataPaths::import_theme`]. `slug` must already be a slug (what
    /// [`theme_slug`] gives back unchanged), else [`ImportError::BadName`].
    pub fn install_theme_bytes(&self, slug: &str, bytes: &[u8]) -> Result<(), ImportError> {
        if theme_slug(slug).as_deref() != Some(slug) {
            return Err(ImportError::BadName);
        }
        if crate::themes::builtin::is_builtin(slug) {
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

    /// The saved session: own `session.json`, else today's (v1, read
    /// only), sanitised ([`session::parse`]). Which folder it came from is
    /// logged, so a restore from today's file is visible. Read on the UI
    /// thread at launch, so only a regular file of at most
    /// [`session::MAX_SESSION_JSON`] (what the parser takes), without
    /// blocking on a FIFO.
    pub fn load_session(&self) -> Option<SessionFile> {
        let cap = session::MAX_SESSION_JSON as u64;
        let read = read_regular_capped(&self.own.join(SESSION_FILE), cap)
            .map(|b| b.map(|b| (b, Source::Own)))
            .and_then(|own| match own {
                Some(found) => Ok(Some(found)),
                None if self.shared => Ok(None),
                None => read_regular_capped(&self.legacy.join(SESSION_FILE), cap)
                    .map(|b| b.map(|b| (b, Source::Legacy))),
            });
        let (bytes, source) = match read {
            Ok(found) => found?,
            Err(error) => {
                log::warn!("could not read {SESSION_FILE}: {error}");
                return None;
            }
        };
        let parsed = session::parse(&bytes);
        match (&parsed, source) {
            (Some(_), Source::Legacy) => log::info!("session restored from today's Kimbo"),
            (None, _) => log::warn!("{source:?} {SESSION_FILE} is not a session, ignored"),
            _ => {}
        }
        parsed
    }

    /// Writes the session to own `session.json` only.
    pub fn save_session(&self, session: &SessionFile) -> Result<()> {
        self.write(SESSION_FILE, &session::to_bytes(session))
    }
}

/// Writes one file of the own folder off the UI thread, one write at a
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
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn temp(tag: &str) -> TempDir {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-data-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    fn setup(tag: &str) -> (TempDir, DataPaths, PathBuf, PathBuf) {
        let t = temp(tag);
        let legacy = t.0.join("legacy");
        let own = t.0.join("own");
        fs::create_dir_all(&legacy).unwrap();
        let p = DataPaths::new(legacy.clone(), own.clone());
        (t, p, legacy, own)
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
        let (_t, p, legacy, own) = setup("session-cap");
        fs::create_dir_all(&own).unwrap();
        let fifo = own.join(SESSION_FILE);
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        let (tx, rx) = std::sync::mpsc::channel();
        let q = p.clone();
        std::thread::spawn(move || {
            let _ = tx.send(q.load_session().is_none());
        });
        let answer = rx.recv_timeout(std::time::Duration::from_secs(3));
        if answer.is_err() {
            // Unblock the reader the old code left waiting.
            use std::os::unix::fs::OpenOptionsExt;
            let _ = fs::OpenOptions::new()
                .write(true)
                .custom_flags(O_NONBLOCK)
                .open(&fifo);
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
        fs::write(legacy.join(SESSION_FILE), &big).unwrap();
        assert!(p.load_session().is_none());
        assert_eq!(
            read_regular_capped(&legacy.join(SESSION_FILE), session::MAX_SESSION_JSON as u64)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        // A session within the cap still loads, from today's folder too.
        fs::write(
            legacy.join(SESSION_FILE),
            r#"{"version":2,"windows":[],"savedAt":0}"#,
        )
        .unwrap();
        assert!(p.load_session().is_some());
    }

    #[test]
    fn own_path_list_and_remove_stay_in_own() {
        let (_t, p, legacy, own) = setup("ownapi");
        fs::write(legacy.join("keep.txt"), "L").unwrap();
        for bad in ["", "../x", "/etc/x", "a/../b"] {
            assert!(p.own_path(bad).is_none(), "{bad:?}");
            assert!(p.remove_own(bad).is_err(), "{bad:?}");
            assert!(p.list_own(bad).is_err(), "{bad:?}");
        }
        assert_eq!(p.list_own("d").unwrap(), Vec::<String>::new());
        p.write("d/b.txt", b"1").unwrap();
        p.write("d/a.txt", b"2").unwrap();
        assert_eq!(p.list_own("d").unwrap(), vec!["a.txt", "b.txt"]);
        p.remove_own("d/a.txt").unwrap();
        p.remove_own("d/a.txt").unwrap();
        assert_eq!(p.list_own("d").unwrap(), vec!["b.txt"]);
        assert!(own.join("d/b.txt").exists());
        assert_eq!(fs::read(legacy.join("keep.txt")).unwrap(), b"L");
    }

    #[test]
    fn list_and_remove_refuse_a_symlinked_folder() {
        let (t, p, _l, own) = setup("ownlink");
        let outside = t.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("x.ksb"), "keep").unwrap();
        fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(&outside, own.join("sessions")).unwrap();
        assert!(p.list_own("sessions").is_err());
        assert!(p.remove_own("sessions/x.ksb").is_err());
        assert_eq!(fs::read(outside.join("x.ksb")).unwrap(), b"keep");
    }

    #[test]
    fn read_with_source_names_the_folder() {
        let (_t, p, legacy, own) = setup("source");
        assert!(p.read_with_source("a.txt").unwrap().is_none());
        fs::write(legacy.join("a.txt"), b"L").unwrap();
        assert_eq!(
            p.read_with_source("a.txt").unwrap(),
            Some((b"L".to_vec(), Source::Legacy))
        );
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("a.txt"), b"O").unwrap();
        assert_eq!(
            p.read_with_source("a.txt").unwrap(),
            Some((b"O".to_vec(), Source::Own))
        );
        let e = p.read_with_source("../x").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(p.own_path("a.txt"), Some(own.join("a.txt")));
        assert_eq!(p.own_path("../x"), None);
    }

    #[test]
    fn write_rejects_parent_and_absolute_paths() {
        let (_t, p, legacy, own) = setup("reject");
        for rel in ["", "../x", "/etc/x", "themes/../../x", "a/../../b"] {
            assert!(p.write(rel, b"x").is_err(), "{rel:?}");
        }
        assert_eq!(fs::read_dir(&legacy).unwrap().count(), 0);
        assert!(!own.exists());
    }

    #[test]
    fn write_goes_under_own_atomically() {
        let (_t, p, _l, own) = setup("atomic");
        p.write("themes/a.json", b"{}").unwrap();
        assert_eq!(fs::read(own.join("themes/a.json")).unwrap(), b"{}");
        for e in fs::read_dir(own.join("themes")).unwrap() {
            assert!(!e.unwrap().file_name().to_string_lossy().ends_with(".tmp"));
        }
    }

    #[test]
    fn read_prefers_own_then_legacy() {
        let (_t, p, legacy, own) = setup("read");
        fs::write(legacy.join("config.toml"), "L").unwrap();
        assert_eq!(p.read("config.toml").unwrap(), Some(b"L".to_vec()));
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("config.toml"), "O").unwrap();
        assert_eq!(p.read("config.toml").unwrap(), Some(b"O".to_vec()));
        assert_eq!(p.read("nope.json").unwrap(), None);
        assert_eq!(
            p.read("../x").unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn corrupt_legacy_files_give_defaults_and_stay_untouched() {
        let (_t, p, legacy, own) = setup("corrupt");
        fs::write(legacy.join("config.toml"), "not toml [[[").unwrap();
        fs::write(legacy.join("session.json"), "{").unwrap();
        assert_eq!(p.load_config().theme.name, AppConfig::default().theme.name);
        assert!(p.load_session().is_none());
        assert_eq!(
            fs::read(legacy.join("config.toml")).unwrap(),
            b"not toml [[["
        );
        assert_eq!(fs::read(legacy.join("session.json")).unwrap(), b"{");
        assert!(!own.exists());
    }

    #[test]
    fn save_config_writes_only_own() {
        let (_t, p, legacy, own) = setup("saveconfig");
        let orig = "[theme]\nname = \"legacy-theme\"\n";
        fs::write(legacy.join("config.toml"), orig).unwrap();
        let mut cfg = p.load_config();
        assert_eq!(cfg.theme.name, "legacy-theme");
        cfg.theme.name = "kimbo-light".into();
        p.save_config(&cfg).unwrap();
        let parsed: AppConfig =
            toml::from_str(&fs::read_to_string(own.join("config.toml")).unwrap()).unwrap();
        assert_eq!(parsed.theme.name, "kimbo-light");
        assert_eq!(
            fs::read_to_string(legacy.join("config.toml")).unwrap(),
            orig
        );
        assert_eq!(p.load_config().theme.name, "kimbo-light");
    }

    #[test]
    #[cfg(not(feature = "crossover"))]
    fn from_home_var_is_the_two_application_support_folders() {
        let p =
            DataPaths::from_home_var(Some("/Users/someone".into())).expect("a HOME gives folders");
        assert_eq!(
            p.own(),
            Path::new("/Users/someone/Library/Application Support/kimbo-next")
        );
        assert_eq!(
            p.legacy(),
            Path::new("/Users/someone/Library/Application Support/kimbo")
        );
        let dirs = p.theme_dirs();
        assert_eq!(dirs.own, p.own().join("themes"));
        assert_eq!(dirs.kimbo, Some(p.legacy().join("themes")));
    }

    /// The crossover build takes today's folder over: one folder, both
    /// own and legacy, its themes listed once.
    #[test]
    #[cfg(feature = "crossover")]
    fn from_home_var_is_todays_folder_in_the_crossover_build() {
        let p =
            DataPaths::from_home_var(Some("/Users/someone".into())).expect("a HOME gives folders");
        let todays = Path::new("/Users/someone/Library/Application Support/kimbo");
        assert!(p.is_shared());
        assert_eq!((p.own(), p.legacy()), (todays, todays));
        let dirs = p.theme_dirs();
        assert_eq!(dirs.own, todays.join("themes"));
        assert_eq!(dirs.kimbo, None);
    }

    /// Shared mode (the crossover build): writes, settings, sessions and
    /// themes land in the one folder; a subfolder symlinked out of it is
    /// refused; removing works there.
    #[test]
    fn shared_folder_writes_in_place_and_refuses_escapes() {
        let t = temp("shared");
        let dir = t.0.join("kimbo");
        let outside = t.0.join("elsewhere");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let p = DataPaths::shared(dir.clone());
        p.ensure_own_dir().expect("the shared folder is usable");
        p.write("config.toml", b"[theme]\nname = \"nord\"\n")
            .expect("writes in the shared folder");
        assert_eq!(
            fs::read(dir.join("config.toml")).unwrap(),
            b"[theme]\nname = \"nord\"\n"
        );
        assert_eq!(
            p.read_with_source("config.toml").unwrap().map(|(_, s)| s),
            Some(Source::Own)
        );
        p.install_theme_bytes("mine", theme_json("Mine").as_bytes())
            .expect("a theme installs");
        assert!(dir.join("themes/mine.json").is_file());
        p.remove_own("themes/mine.json").expect("removes in place");
        assert!(!dir.join("themes/mine.json").exists());
        std::os::unix::fs::symlink(&outside, dir.join("out")).unwrap();
        assert!(
            p.write("out/x.json", b"{}").is_err(),
            "a link out is refused"
        );
        assert!(!outside.join("x.json").exists());
        assert!(p.write("../x.json", b"{}").is_err());
    }

    /// Without a HOME there are no folders to read, so the look is the
    /// built-in one; an empty HOME would otherwise point at folders
    /// relative to wherever the app was started.
    #[test]
    fn no_home_means_no_folders() {
        assert!(DataPaths::from_home_var(None).is_none());
        assert!(DataPaths::from_home_var(Some("".into())).is_none());
    }

    #[test]
    fn save_session_round_trips_under_own() {
        let (_t, p, legacy, own) = setup("session");
        let s = SessionFile {
            version: 2,
            windows: Vec::new(),
            saved_at: 0,
            focused: None,
        };
        p.save_session(&s).unwrap();
        assert!(own.join("session.json").exists());
        assert_eq!(p.load_session(), Some(s));
        assert_eq!(fs::read_dir(&legacy).unwrap().count(), 0);
    }

    #[test]
    fn write_refuses_when_own_resolves_into_legacy() {
        let (t, _p, legacy, _o) = setup("symlink");
        let link = t.0.join("link");
        std::os::unix::fs::symlink(&legacy, &link).unwrap();
        let p = DataPaths::new(legacy.clone(), link);
        assert!(p.write("config.toml", b"x").is_err());
        assert!(!legacy.join("config.toml").exists());
    }

    #[test]
    fn ensure_own_dir_creates_own_only() {
        let (t, p, legacy, own) = setup("ensure");
        assert!(!own.exists());
        p.ensure_own_dir().unwrap();
        assert!(own.is_dir());
        assert_eq!(fs::read_dir(&legacy).unwrap().count(), 0);
        let inside = DataPaths::new(legacy.clone(), legacy.join("next"));
        assert!(inside.ensure_own_dir().is_err());
        assert!(!legacy.join("next").exists());
        drop(t);
    }

    #[test]
    fn write_refuses_a_subfolder_symlinked_into_legacy() {
        let (_t, p, legacy, own) = setup("subsymlink");
        fs::create_dir_all(legacy.join("themes")).unwrap();
        fs::write(legacy.join("themes/a.json"), "legacy").unwrap();
        fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(legacy.join("themes"), own.join("themes")).unwrap();
        assert!(p.write("themes/a.json", b"own").is_err());
        assert!(p.write("themes/new.json", b"own").is_err());
        assert!(p.write("themes/deeper/b.json", b"own").is_err());
        assert_eq!(fs::read(legacy.join("themes/a.json")).unwrap(), b"legacy");
        let left: Vec<_> = fs::read_dir(legacy.join("themes"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("a.json")]);
        // Ordinary writes beside the link still work.
        p.write("config.toml", b"x").unwrap();
        assert_eq!(fs::read(own.join("config.toml")).unwrap(), b"x");
    }

    #[test]
    fn import_theme_makes_a_slug_the_theme_loader_lists() {
        let (t, p, _l, own) = setup("dotdot");
        let dir = t.0.join("in");
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("my...theme..x.json");
        fs::write(&src, theme_json("Dots")).unwrap();
        let stem = p.import_theme(&src).unwrap();
        assert_eq!(stem, "my-theme-x");
        assert!(own.join("themes/my-theme-x.json").exists());
        let dirs = p.theme_dirs();
        assert!(kimbo_config::look::list(&dirs)
            .iter()
            .any(|e| e.slug == stem));
        assert_eq!(kimbo_config::look::load(&stem, &dirs).name, "Dots");
    }

    #[test]
    fn import_theme_copies_into_own_themes() {
        let (t, p, _l, own) = setup("import");
        let dir = t.0.join("in");
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("My Theme.json");
        let body = theme_json("Mine");
        fs::write(&src, &body).unwrap();
        let stem = p.import_theme(&src).unwrap();
        assert_eq!(stem, "my-theme");
        assert_eq!(
            fs::read(own.join("themes/my-theme.json")).unwrap(),
            body.as_bytes()
        );
        let bad = dir.join("bad.json");
        fs::write(&bad, "{nope").unwrap();
        assert!(p.import_theme(&bad).is_err());
        assert!(!own.join("themes/bad.json").exists());
    }

    const NEW_THEME: &str =
        r##"{"name":"Mine","base":"dark","tokens":{"bg":"#101010","fg":"#EEEEEE"}}"##;

    fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd {
                let p = e.unwrap().path();
                if p.is_dir() {
                    out.extend(snapshot(&p));
                } else {
                    out.push((p.clone(), fs::read(&p).unwrap_or_default()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn import_accepts_new_and_legacy_formats() {
        let (t, p, legacy, own) = setup("both-formats");
        fs::create_dir_all(legacy.join("themes")).unwrap();
        fs::write(legacy.join("themes/old.json"), theme_json("Old")).unwrap();
        let before = snapshot(&legacy);
        let dir = t.0.join("in");
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("My Theme!.json");
        fs::write(&src, NEW_THEME).unwrap();
        assert_eq!(p.import_theme(&src).unwrap(), "my-theme");
        assert_eq!(
            fs::read(own.join("themes/my-theme.json")).unwrap(),
            NEW_THEME.as_bytes()
        );
        let old = dir.join("Classic.json");
        fs::write(&old, theme_json("Classic")).unwrap();
        assert_eq!(p.import_theme(&old).unwrap(), "classic");
        assert!(own.join("themes/classic.json").exists());
        assert_eq!(snapshot(&legacy), before);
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
        let (t, p, legacy, own) = setup("bad-files");
        let dir = t.0.join("in");
        fs::create_dir_all(&dir).unwrap();
        // The cap: an endless reader is read one byte past it, no more.
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let endless = Counting(io::repeat(b' '), count.clone());
        assert!(matches!(read_capped(endless), Err(ImportError::TooLarge)));
        assert_eq!(count.get(), MAX_THEME_BYTES + 1);
        let big = dir.join("big.json");
        fs::write(&big, vec![b' '; 300 * 1024]).unwrap();
        assert!(matches!(p.import_theme(&big), Err(ImportError::TooLarge)));
        let broken = dir.join("broken.json");
        fs::write(&broken, "{").unwrap();
        assert!(matches!(
            p.import_theme(&broken),
            Err(ImportError::Parse(_))
        ));
        let neither = dir.join("neither.json");
        fs::write(&neither, r#"{"name":"x"}"#).unwrap();
        assert!(matches!(
            p.import_theme(&neither),
            Err(ImportError::Parse(_))
        ));
        let dark = dir.join("kimbo-dark.json");
        fs::write(&dark, NEW_THEME).unwrap();
        match p.import_theme(&dark) {
            Err(ImportError::Builtin(slug)) => assert_eq!(slug, "kimbo-dark"),
            other => panic!("{other:?}"),
        }
        let classic = dir.join("Kimbo Classic Light.json");
        fs::write(&classic, NEW_THEME).unwrap();
        assert!(matches!(
            p.import_theme(&classic),
            Err(ImportError::Builtin(_))
        ));
        let bang = dir.join("!!!.json");
        fs::write(&bang, NEW_THEME).unwrap();
        assert!(matches!(p.import_theme(&bang), Err(ImportError::BadName)));
        // A FIFO would block a read: refused before it is opened.
        let fifo = dir.join("fifo.json");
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
        assert!(!own.exists());
        assert_eq!(fs::read_dir(&legacy).unwrap().count(), 0);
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
    fn remove_own_refuses_escapes() {
        let (t, p, legacy, own) = setup("escapes");
        fs::create_dir_all(legacy.join("themes")).unwrap();
        fs::write(legacy.join("themes/x.json"), "L").unwrap();
        fs::create_dir_all(own.join("themes")).unwrap();
        std::os::unix::fs::symlink(legacy.join("themes/x.json"), own.join("themes/x.json"))
            .unwrap();
        let outside = t.0.join("hosts");
        fs::write(&outside, "H").unwrap();
        for rel in [
            "../x",
            "themes/../../legacy/themes/x.json",
            outside.to_str().unwrap(),
        ] {
            let e = p.remove_own(rel).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{rel:?}");
        }
        let e = p.remove_own("themes/x.json").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(fs::symlink_metadata(own.join("themes/x.json")).is_ok());
        assert_eq!(fs::read(legacy.join("themes/x.json")).unwrap(), b"L");
        assert_eq!(fs::read(&outside).unwrap(), b"H");
        // An own folder that resolves into today's folder: nothing removed.
        let inside = DataPaths::new(legacy.clone(), legacy.clone());
        let e = inside.remove_own("themes/x.json").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(legacy.join("themes/x.json")).unwrap(), b"L");
    }
}
