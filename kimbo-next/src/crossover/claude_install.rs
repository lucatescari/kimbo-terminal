//! Claude's hooks and statusLine for Kimbo (crossover build only), ported
//! from today's `claude_notifications.rs` and `claude_rate_limits.rs`:
//! - the `Stop` and `Notification` hooks in `~/.claude/settings.json`
//!   run `~/.claude/kimbo-notify.sh`, which execs the bundled
//!   `kimbo-claude-notify`;
//! - the `statusLine` runs `~/.claude/kimbo-statusline.sh`, which execs
//!   the bundled `kimbo-claude-statusline` with `KIMBO_APP_DATA` set to
//!   Kimbo Next's own folder (where it writes the rate-limit cache);
//! - both wrappers are rewritten at launch when present, so the paths in
//!   Claude's settings survive an update that moves the app;
//! - on the first Claude session of a run, both are installed once
//!   unless the user decided already ([`start`]).
//!
//! Every path comes from a [`ClaudeHome`] (a temp folder in tests) and
//! [`DataPaths`]. Writing Claude's settings is guarded more than today:
//! - a file that does not parse, or whose root is not an object, is never
//!   written: the install fails and says so (today treated it as empty
//!   and wrote over it);
//! - writes go to a temp file in the same folder, are synced, then renamed
//!   over the file, keeping its mode; an unchanged file is not written;
//!   the rename replaces the inode, so a hard link to the old file, its
//!   extended attributes and another user's ownership are not kept
//!   (parked in the Task 10 review);
//! - the file is read again just before the rename, and an edit Claude
//!   made meanwhile is merged again rather than lost; any statusLine
//!   that is not Kimbo's is backed up before it is replaced. A write that
//!   lands between that last read and the rename (a window of
//!   microseconds) is still replaced: there is no lock Claude honours,
//!   so this is as close as a rename gets (parked in the final review);
//! - the auto-install turns a setting on only while it is still
//!   undecided, so a toggle the user made during the install wins;
//! - installer jobs (the auto-install, Settings' switches and buttons,
//!   the launch rewrite) run one at a time ([`ClaudeInstaller::exclusive`])
//!   and read the prefs when they run, so quick toggles end with the
//!   hooks matching the last one;
//! - a symlinked `settings.json` is followed, as today's app does (it
//!   wrote through the link): the link stays and its target is replaced,
//!   in the target's folder;
//! - removing the statusLine touches it only while it is Kimbo's, so a
//!   statusLine the user set since is never dropped;
//! - nothing is installed when the bundled helper is missing, so no hook
//!   points at a file that is not there.
//!
//! Nothing here runs anything from Claude's folder.

use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context as _};
use gpui::{App, AsyncApp, Global};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::claude::monitor::{ClaudeMonitor, MonitorEvent};
use crate::claude::ClaudeHome;
use crate::data::DataPaths;
use crate::settings::{self, model::Tri};
use crate::toast::{self, Toast};

/// The hook events Kimbo listens to.
const HOOK_EVENTS: &[&str] = &["Stop", "Notification"];
/// Claude's settings, in `~/.claude`.
const SETTINGS_FILE: &str = "settings.json";
/// The hook wrapper, in `~/.claude`.
const NOTIFY_WRAPPER: &str = "kimbo-notify.sh";
/// The statusLine wrapper, in `~/.claude`.
const STATUSLINE_WRAPPER: &str = "kimbo-statusline.sh";
/// The user's statusLine before Kimbo replaced it, in the own folder.
const STATUSLINE_BACKUP_FILE: &str = "claude-statusline-backup.json";
/// The bundled helpers, in `Contents/MacOS`.
pub const NOTIFY_SIDECAR: &str = "kimbo-claude-notify";
pub const STATUSLINE_SIDECAR: &str = "kimbo-claude-statusline";
/// The wrappers' mode, as today.
const WRAPPER_MODE: u32 = 0o755;
/// A new `settings.json`'s mode.
const NEW_SETTINGS_MODE: u32 = 0o644;
/// The largest `settings.json` (or backup) read; a larger one is refused.
const SETTINGS_CAP: u64 = 4 * 1024 * 1024;
/// How many times a settings edit is made again when the file changed
/// under it.
const SETTINGS_RETRIES: usize = 2;

// ---------------------------------------------------------------------
// Pure functions, today's, over the settings text.

/// The settings as a JSON object: absent or blank is `{}`; text that does
/// not parse, or whose root is not an object, is an error (never treated
/// as empty, so it is never written over).
fn parse_settings(current: Option<&str>) -> Result<Value, String> {
    let v = match current {
        Some(s) if !s.trim().is_empty() => serde_json::from_str::<Value>(s)
            .map_err(|e| format!("settings.json is not valid JSON ({e}); left unchanged"))?,
        _ => serde_json::json!({}),
    };
    if !v.is_object() {
        return Err("settings.json root is not an object; left unchanged".into());
    }
    Ok(v)
}

fn entry_points_to(entry: &Value, wrapper_path: &str) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|inner| {
            inner
                .iter()
                .any(|h| h.get("command").and_then(|c| c.as_str()) == Some(wrapper_path))
        })
        .unwrap_or(false)
}

/// Adds a hook entry running `wrapper_path` to `hooks.Stop` and
/// `hooks.Notification` (today's). Idempotent: an entry already pointing
/// at the path is not added again. Other entries, other events and other
/// keys stay as they are, in order.
pub fn install_hooks_into_settings(
    current: Option<&str>,
    wrapper_path: &str,
) -> Result<String, String> {
    let mut v = parse_settings(current)?;
    let map = v.as_object_mut().expect("checked object");
    let hooks = map
        .entry("hooks".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let hooks = hooks
        .as_object_mut()
        .ok_or_else(|| "settings.json `hooks` is not an object".to_string())?;
    for &event in HOOK_EVENTS {
        let arr = hooks
            .entry(event.to_string())
            .or_insert_with(|| serde_json::json!([]));
        let arr = arr
            .as_array_mut()
            .ok_or_else(|| format!("settings.json `hooks.{event}` is not an array"))?;
        if arr.iter().any(|entry| entry_points_to(entry, wrapper_path)) {
            continue;
        }
        arr.push(serde_json::json!({
            "hooks": [
                { "type": "command", "command": wrapper_path }
            ]
        }));
    }
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// Removes only the entries running `wrapper_path` (today's); an event
/// left empty goes, and so does a `hooks` left empty.
pub fn uninstall_hooks_from_settings(
    current: Option<&str>,
    wrapper_path: &str,
) -> Result<String, String> {
    let mut v = parse_settings(current)?;
    let map = v.as_object_mut().expect("checked object");
    if let Some(hooks) = map.get_mut("hooks").and_then(Value::as_object_mut) {
        for &event in HOOK_EVENTS {
            if let Some(arr) = hooks.get_mut(event).and_then(|a| a.as_array_mut()) {
                arr.retain(|entry| !entry_points_to(entry, wrapper_path));
                if arr.is_empty() {
                    hooks.remove(event);
                }
            }
        }
        if hooks.is_empty() {
            map.remove("hooks");
        }
    }
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// Whether Kimbo's hooks are in Claude's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookStatus {
    Installed,
    /// The events that lack the hook.
    Partial(Vec<String>),
    NotInstalled,
    /// The settings could not be read or parsed.
    Unknown,
}

/// Today's classification: the hook in both events, one, or none.
pub fn compute_status(current: Option<&str>, wrapper_path: &str) -> HookStatus {
    let raw = match current {
        Some(s) if !s.trim().is_empty() => s,
        _ => return HookStatus::NotInstalled,
    };
    let v: Value = match serde_json::from_str::<Value>(raw) {
        Ok(v) if v.is_object() => v,
        _ => return HookStatus::Unknown,
    };
    let missing: Vec<String> = HOOK_EVENTS
        .iter()
        .filter(|event| {
            !v.pointer(&format!("/hooks/{event}"))
                .and_then(|a| a.as_array())
                .is_some_and(|arr| arr.iter().any(|e| entry_points_to(e, wrapper_path)))
        })
        .map(|e| e.to_string())
        .collect();
    match missing.len() {
        0 => HookStatus::Installed,
        n if n == HOOK_EVENTS.len() => HookStatus::NotInstalled,
        _ => HookStatus::Partial(missing),
    }
}

/// `s` inside a double-quoted `sh` word: `"`, `$`, `` ` `` and `\`
/// escaped (a plain path comes out unchanged, as today's).
fn sh_double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '"' | '$' | '`' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The hook wrapper (today's text, without the dash in its comment).
pub fn render_notify_wrapper(sidecar: &str) -> String {
    format!(
        "#!/bin/sh\n# Kimbo Claude notify wrapper, auto-generated, do not edit.\n# Rewritten by kimbo on every launch with the current sidecar path.\nexec \"{}\" \"$@\"\n",
        sh_double_quoted(sidecar)
    )
}

/// The statusLine wrapper (today's text, without the dash in its
/// comment): the helper runs with `KIMBO_APP_DATA` = `app_data`.
pub fn render_statusline_wrapper(sidecar: &str, app_data: &str) -> String {
    format!(
        "#!/bin/sh\n# Kimbo Claude statusline wrapper, auto-generated, do not edit.\n# Rewritten by kimbo on every launch with the current sidecar path.\nKIMBO_APP_DATA=\"{}\" \\\n    exec \"{}\" \"$@\"\n",
        sh_double_quoted(app_data),
        sh_double_quoted(sidecar)
    )
}

/// What installing the statusLine does (today's planner).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusLineAction {
    /// No statusLine yet: Kimbo's goes in.
    InstallSilently,
    /// Kimbo's is there already.
    AlreadyOurs,
    /// The user's own statusLine (its command) is there: replaced only
    /// when asked.
    AskFirst(String),
}

/// Today's planner, except that a statusLine without a string command is
/// the user's too (`AskFirst` with its JSON). Text that does not parse
/// plans `InstallSilently`, as today; [`ClaudeInstaller::install_statusline`] refuses such a file
/// before it gets here.
pub fn decide_statusline_action(
    settings_json: Option<&str>,
    our_wrapper: &str,
) -> StatusLineAction {
    let Some(raw) = settings_json else {
        return StatusLineAction::InstallSilently;
    };
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return StatusLineAction::InstallSilently;
    };
    match v.get("statusLine") {
        None | Some(Value::Null) => StatusLineAction::InstallSilently,
        Some(line) => match line.get("command").and_then(Value::as_str) {
            Some(c) if c == our_wrapper => StatusLineAction::AlreadyOurs,
            Some(c) => StatusLineAction::AskFirst(c.to_string()),
            // Any other statusLine is the user's too: never replaced
            // without a backup (stricter than today, which replaced it).
            None => StatusLineAction::AskFirst(line.to_string()),
        },
    }
}

/// The `statusLine` value of settings text (`None`: absent, or text that
/// does not parse).
fn status_line_of(settings_json: Option<&str>) -> Option<Value> {
    serde_json::from_str::<Value>(settings_json?)
        .ok()?
        .get("statusLine")
        .cloned()
}

/// The user's statusLine Kimbo replaced (today's file format).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusLineBackup {
    pub saved_at_ms: u64,
    pub original_status_line: Value,
}

/// Sets `statusLine` to run `wrapper_path` (today's); every other key
/// stays.
pub fn install_statusline_into_settings(
    current: Option<&str>,
    wrapper_path: &str,
) -> Result<String, String> {
    let mut v = parse_settings(current)?;
    v.as_object_mut().expect("checked object").insert(
        "statusLine".to_string(),
        serde_json::json!({ "type": "command", "command": wrapper_path }),
    );
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// Removes `statusLine`, or puts the backup's back (today's).
pub fn uninstall_statusline_from_settings(
    current: Option<&str>,
    backup: Option<&StatusLineBackup>,
) -> Result<String, String> {
    let mut v = parse_settings(current)?;
    let map = v.as_object_mut().expect("checked object");
    match backup {
        Some(b) => {
            map.insert("statusLine".to_string(), b.original_status_line.clone());
        }
        None => {
            map.remove("statusLine");
        }
    }
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------
// Files.

/// `O_NONBLOCK` and `O_NOFOLLOW` from `<fcntl.h>`.
#[cfg(target_vendor = "apple")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(target_vendor = "apple"))]
const O_NONBLOCK: i32 = 0o4000;

/// `path` (a symlink followed) as text when it is a regular file of at
/// most [`SETTINGS_CAP`] bytes; `None` when it is not there. A FIFO does
/// not block; a folder, device or larger file is an error.
fn read_capped(path: &Path) -> io::Result<Option<String>> {
    let file = match std::fs::OpenOptions::new()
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
            format!("{} is not a regular file", path.display()),
        ));
    }
    let mut bytes = Vec::new();
    file.take(SETTINGS_CAP + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > SETTINGS_CAP {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is over {SETTINGS_CAP} bytes", path.display()),
        ));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not UTF-8"))
}

/// Where a write to `path` lands: the file itself, or a symlink's final
/// target (today's app wrote through the link). A dangling link is an
/// error.
fn write_target(path: &Path) -> io::Result<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(path),
        _ => Ok(path.to_path_buf()),
    }
}

/// Replaces `path` with `bytes` atomically: a new temp file in the same
/// folder, synced, renamed over `path`, the folder synced. The mode is
/// the replaced file's, else `new_mode`; `force_mode` sets it always. A
/// symlink at `path` itself is replaced (callers that follow links pass
/// [`write_target`]'s result).
fn write_atomic(path: &Path, bytes: &[u8], new_mode: u32, force_mode: bool) -> io::Result<()> {
    write_atomic_checked(path, bytes, new_mode, force_mode, &mut || Ok(true)).map(|_| ())
}

/// [`write_atomic`], with `proceed` asked just before the rename: false
/// removes the temp file and leaves `path` as it is (gives false).
fn write_atomic_checked(
    path: &Path,
    bytes: &[u8],
    new_mode: u32,
    force_mode: bool,
    proceed: &mut dyn FnMut() -> io::Result<bool>,
) -> io::Result<bool> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no folder"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let existing = std::fs::symlink_metadata(path).ok();
    if let Some(m) = &existing {
        if !(m.is_file() || m.file_type().is_symlink()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a regular file", path.display()),
            ));
        }
    }
    let mode = match (&existing, force_mode) {
        (Some(m), false) if m.is_file() => m.mode() & 0o7777,
        _ => new_mode,
    };
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{}.kimbo-{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let written = (|| -> io::Result<bool> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        drop(f);
        if !proceed()? {
            return Ok(false);
        }
        std::fs::rename(&tmp, path)?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(true)
    })();
    if !matches!(written, Ok(true)) {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
thread_local! {
    /// Test seam: runs just before the settings file is read again and
    /// renamed over.
    static BEFORE_RENAME: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn set_before_rename(hook: Option<Box<dyn FnMut()>>) {
    BEFORE_RENAME.with(|h| *h.borrow_mut() = hook);
}

#[cfg(test)]
fn before_rename() {
    BEFORE_RENAME.with(|h| {
        if let Some(f) = h.borrow_mut().as_mut() {
            f()
        }
    });
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Whether hooks were added now or were there already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HooksOutcome {
    Installed,
    NoOp,
}

/// The prefs an installer job acts on, as the UI thread last saw them
/// ([`ClaudeInstaller::note_prefs`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaudePrefs {
    pub rate_limits: Tri,
    pub notify_on_stop: Tri,
    pub notify_on_permission: Tri,
}

impl ClaudePrefs {
    pub fn of(prefs: &settings::model::UiPrefs) -> Self {
        Self {
            rate_limits: prefs.claude_rate_limits_enabled,
            notify_on_stop: prefs.notify_on_stop,
            notify_on_permission: prefs.notify_on_permission,
        }
    }

    /// Today's `syncHookInstall` rule: the hooks belong in while either
    /// notification is on.
    pub fn wants_hooks(&self) -> bool {
        self.notify_on_stop == Tri::On || self.notify_on_permission == Tri::On
    }

    /// Both notification settings still undecided (the auto-install's
    /// condition).
    fn hooks_undecided(&self) -> bool {
        self.notify_on_stop == Tri::Unset && self.notify_on_permission == Tri::Unset
    }
}

impl Default for ClaudePrefs {
    fn default() -> Self {
        Self {
            rate_limits: Tri::Unset,
            notify_on_stop: Tri::Unset,
            notify_on_permission: Tri::Unset,
        }
    }
}

/// What every clone of an installer shares: one job at a time, and the
/// latest prefs.
#[derive(Debug, Default)]
struct Jobs {
    /// Held for a whole job; the count of jobs run so far.
    running: parking_lot::Mutex<u64>,
    prefs: parking_lot::Mutex<ClaudePrefs>,
}

/// Installs and removes Kimbo's hooks and statusLine in a Claude home.
#[derive(Clone, Debug)]
pub struct ClaudeInstaller {
    /// Jobs run one at a time ([`ClaudeInstaller::exclusive`]).
    jobs: Arc<Jobs>,
    home: ClaudeHome,
    /// Kimbo Next's own folder: the backup, `KIMBO_APP_DATA`.
    own: PathBuf,
    /// Today's Kimbo folder: a backup there (today's app replaced the
    /// statusLine) is read, never written or removed.
    legacy: PathBuf,
    /// The folder holding the bundled helpers.
    sidecars: PathBuf,
}

impl ClaudeInstaller {
    pub fn new(home: ClaudeHome, data: &DataPaths, sidecars: impl Into<PathBuf>) -> Self {
        Self {
            jobs: Arc::default(),
            home,
            own: data.own().to_path_buf(),
            legacy: data.legacy().to_path_buf(),
            sidecars: sidecars.into(),
        }
    }

    /// Records the prefs as the UI thread sees them now; a job reads them
    /// when it runs, so it acts on the latest choice.
    pub fn note_prefs(&self, prefs: ClaudePrefs) {
        *self.jobs.prefs.lock() = prefs;
    }

    /// The prefs last noted.
    pub fn latest_prefs(&self) -> ClaudePrefs {
        *self.jobs.prefs.lock()
    }

    /// Runs `job` with no other installer job running (the auto-install,
    /// the Settings switches and buttons all go through here, so a write
    /// never races another). Gives the job's sequence number (later jobs
    /// get larger ones) with its result. Blocks: call it off the UI
    /// thread.
    pub fn exclusive<R>(&self, job: impl FnOnce(&Self) -> R) -> (u64, R) {
        let mut running = self.jobs.running.lock();
        *running += 1;
        let seq = *running;
        (seq, job(self))
    }

    /// Today's `syncHookInstall`, from the prefs as they are when it runs:
    /// the hooks go in when either notification is on and they are not
    /// installed, and come out when both are off and they are there. Run
    /// it inside [`Self::exclusive`].
    pub fn sync_hooks(&self) -> Result<(), (&'static str, anyhow::Error)> {
        let wants = self.latest_prefs().wants_hooks();
        let status = self.hooks_status();
        if wants && status != HookStatus::Installed {
            self.install_hooks().map(|_| ()).map_err(|e| ("install", e))
        } else if !wants && status != HookStatus::NotInstalled {
            self.uninstall_hooks().map_err(|e| ("uninstall", e))
        } else {
            Ok(())
        }
    }

    pub fn settings_path(&self) -> PathBuf {
        self.home.claude_dir().join(SETTINGS_FILE)
    }

    pub fn notify_wrapper_path(&self) -> PathBuf {
        self.home.claude_dir().join(NOTIFY_WRAPPER)
    }

    pub fn statusline_wrapper_path(&self) -> PathBuf {
        self.home.claude_dir().join(STATUSLINE_WRAPPER)
    }

    pub fn backup_path(&self) -> PathBuf {
        self.own.join(STATUSLINE_BACKUP_FILE)
    }

    fn sidecar(&self, name: &str) -> PathBuf {
        self.sidecars.join(name)
    }

    fn notify_body(&self) -> String {
        render_notify_wrapper(&self.sidecar(NOTIFY_SIDECAR).to_string_lossy())
    }

    fn statusline_body(&self) -> String {
        render_statusline_wrapper(
            &self.sidecar(STATUSLINE_SIDECAR).to_string_lossy(),
            &self.own.to_string_lossy(),
        )
    }

    /// The helper `name` must be a file in the bundle before a hook points
    /// at it.
    fn require_sidecar(&self, name: &str) -> anyhow::Result<()> {
        let p = self.sidecar(name);
        if !p.is_file() {
            bail!("the bundled {name} is missing ({})", p.display());
        }
        Ok(())
    }

    /// The settings text, refused unless it parses as an object.
    fn read_settings(&self) -> anyhow::Result<Option<String>> {
        let path = self.settings_path();
        let current = read_capped(&path).with_context(|| format!("reading {}", path.display()))?;
        parse_settings(current.as_deref()).map_err(|e| anyhow!(e))?;
        Ok(current)
    }

    /// The settings, refused unless they parse as an object and a write
    /// could land (a dangling or looping link is refused). Writes nothing.
    fn check_settings(&self) -> anyhow::Result<Option<String>> {
        let current = self.read_settings()?;
        let path = self.settings_path();
        write_target(&path).with_context(|| format!("resolving {}", path.display()))?;
        Ok(current)
    }

    /// Writes `edit(current)` over the settings (`None`, or the same
    /// text: nothing is written). The file is read again just before the
    /// rename: when Claude (or anyone) changed it since `current` was
    /// read, the edit is made again on the fresh text, at most
    /// [`SETTINGS_RETRIES`] times; a file still changing is left alone
    /// and it is an error.
    fn edit_settings(
        &self,
        mut current: Option<String>,
        edit: impl Fn(Option<&str>) -> anyhow::Result<Option<String>>,
    ) -> anyhow::Result<()> {
        let path = self.settings_path();
        for _ in 0..=SETTINGS_RETRIES {
            let Some(new) = edit(current.as_deref())? else {
                return Ok(());
            };
            if current.as_deref() == Some(new.as_str()) {
                return Ok(());
            }
            let target =
                write_target(&path).with_context(|| format!("resolving {}", path.display()))?;
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
            }
            let mut fresh = None;
            let read_as = current.clone();
            let committed = write_atomic_checked(
                &target,
                new.as_bytes(),
                NEW_SETTINGS_MODE,
                false,
                &mut || {
                    #[cfg(test)]
                    before_rename();
                    let now = read_capped(&path)?;
                    if now == read_as {
                        return Ok(true);
                    }
                    fresh = Some(now);
                    Ok(false)
                },
            )
            .with_context(|| format!("writing {}", path.display()))?;
            if committed {
                return Ok(());
            }
            let now = fresh.flatten();
            parse_settings(now.as_deref()).map_err(|e| anyhow!(e))?;
            current = now;
        }
        bail!(
            "{} kept changing while Kimbo wrote it; left unchanged",
            path.display()
        )
    }

    /// Writes a wrapper (mode 0755) unless it already holds `body`.
    fn write_wrapper(&self, path: &Path, body: &str) -> anyhow::Result<()> {
        let unchanged = std::fs::symlink_metadata(path).is_ok_and(|m| {
            m.is_file()
                && m.mode() & 0o7777 == WRAPPER_MODE
                && read_capped(path).ok().flatten().as_deref() == Some(body)
        });
        if unchanged {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        write_atomic(path, body.as_bytes(), WRAPPER_MODE, true)
            .with_context(|| format!("writing {}", path.display()))
    }

    fn wrapper_str(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    pub fn hooks_status(&self) -> HookStatus {
        match read_capped(&self.settings_path()) {
            Ok(current) => compute_status(
                current.as_deref(),
                &Self::wrapper_str(&self.notify_wrapper_path()),
            ),
            Err(_) => HookStatus::Unknown,
        }
    }

    /// Today's install: the wrapper, then both hooks.
    pub fn install_hooks(&self) -> anyhow::Result<HooksOutcome> {
        self.require_sidecar(NOTIFY_SIDECAR)?;
        self.check_settings()?;
        let wrapper = self.notify_wrapper_path();
        let wrapper_s = Self::wrapper_str(&wrapper);
        // The wrapper first, so the settings are read as late as possible.
        self.write_wrapper(&wrapper, &self.notify_body())?;
        let current = self.read_settings()?;
        let was = compute_status(current.as_deref(), &wrapper_s) == HookStatus::Installed;
        self.edit_settings(current, |cur| {
            install_hooks_into_settings(cur, &wrapper_s)
                .map(Some)
                .map_err(|e| anyhow!(e))
        })?;
        Ok(if was {
            HooksOutcome::NoOp
        } else {
            HooksOutcome::Installed
        })
    }

    /// Today's uninstall: only Kimbo's hook entries go, then the wrapper.
    /// A settings file that does not parse is left alone and the wrapper
    /// kept (hooks may still point at it).
    pub fn uninstall_hooks(&self) -> anyhow::Result<()> {
        let current = self.read_settings()?;
        let wrapper = self.notify_wrapper_path();
        let wrapper_s = Self::wrapper_str(&wrapper);
        self.edit_settings(current, |cur| match cur {
            // No file: nothing to remove, nothing written.
            None => Ok(None),
            Some(cur) => uninstall_hooks_from_settings(Some(cur), &wrapper_s)
                .map(Some)
                .map_err(|e| anyhow!(e)),
        })?;
        remove_if_there(&wrapper)
    }

    /// Today's statusLine install. Without `force`, the user's own
    /// statusLine is kept and `AskFirst(command)` returned (nothing is
    /// written). With `force` it is saved to the backup first, then
    /// replaced, and `AskFirst(command)` is returned for what was
    /// replaced. `AlreadyOurs` writes nothing, as today.
    pub fn install_statusline(&self, force: bool) -> anyhow::Result<StatusLineAction> {
        let current = self.check_settings()?;
        let wrapper = self.statusline_wrapper_path();
        let wrapper_s = Self::wrapper_str(&wrapper);
        let action = decide_statusline_action(current.as_deref(), &wrapper_s);
        let planned = status_line_of(current.as_deref());
        let mut wrote_backup = false;
        match &action {
            StatusLineAction::AlreadyOurs => return Ok(action),
            StatusLineAction::AskFirst(_) if !force => return Ok(action),
            StatusLineAction::AskFirst(_) => {
                self.require_sidecar(STATUSLINE_SIDECAR)?;
                if let Some(prior) = planned.clone() {
                    wrote_backup = true;
                    let backup = StatusLineBackup {
                        saved_at_ms: now_ms(),
                        original_status_line: prior,
                    };
                    std::fs::create_dir_all(&self.own)
                        .with_context(|| format!("creating {}", self.own.display()))?;
                    let bytes = serde_json::to_vec_pretty(&backup)?;
                    write_atomic(&self.backup_path(), &bytes, 0o600, false)
                        .with_context(|| format!("writing {}", self.backup_path().display()))?;
                }
            }
            StatusLineAction::InstallSilently => self.require_sidecar(STATUSLINE_SIDECAR)?,
        }
        let installed = (|| {
            self.write_wrapper(&wrapper, &self.statusline_body())?;
            let current = self.read_settings()?;
            self.edit_settings(current, |cur| {
                // A statusLine set since the plan (and not Kimbo's) is the
                // user's new choice: never replaced unasked.
                if status_line_of(cur) != planned
                    && decide_statusline_action(cur, &wrapper_s) != StatusLineAction::AlreadyOurs
                {
                    bail!("the statusLine changed while Kimbo installed its own; left unchanged");
                }
                install_statusline_into_settings(cur, &wrapper_s)
                    .map(Some)
                    .map_err(|e| anyhow!(e))
            })
        })();
        if let Err(e) = installed {
            // Nothing was replaced: a backup kept now would put back a
            // statusLine Kimbo never took.
            if wrote_backup {
                if let Err(rm) = remove_if_there(&self.backup_path()) {
                    log::warn!("stale statusLine backup kept: {rm:#}");
                }
            }
            return Err(e);
        }
        if action == StatusLineAction::InstallSilently {
            // There was no statusLine: an older backup is stale, and
            // removing Kimbo's later must leave none.
            remove_if_there(&self.backup_path())?;
        }
        Ok(action)
    }

    /// The saved statusLine: own folder first, then today's (read only).
    fn read_backup(&self) -> Option<StatusLineBackup> {
        [self.backup_path(), self.legacy.join(STATUSLINE_BACKUP_FILE)]
            .iter()
            .find_map(|p| {
                read_capped(p)
                    .ok()
                    .flatten()
                    .and_then(|s| serde_json::from_str(&s).ok())
            })
    }

    /// Today's statusLine removal, guarded: while the statusLine is
    /// Kimbo's, the backup's goes back (or none is left); a statusLine the
    /// user set since stays. Then the wrapper and the own backup go.
    pub fn uninstall_statusline(&self) -> anyhow::Result<()> {
        let current = self.read_settings()?;
        let wrapper = self.statusline_wrapper_path();
        let wrapper_s = Self::wrapper_str(&wrapper);
        let backup = self.read_backup();
        self.edit_settings(current, |cur| {
            if decide_statusline_action(cur, &wrapper_s) != StatusLineAction::AlreadyOurs {
                return Ok(None);
            }
            uninstall_statusline_from_settings(cur, backup.as_ref())
                .map(Some)
                .map_err(|e| anyhow!(e))
        })?;
        remove_if_there(&wrapper)?;
        remove_if_there(&self.backup_path())
    }

    /// At launch (today's `rewrite_wrapper`): each wrapper that exists is
    /// rewritten to point at this app's helpers. Nothing is created. A
    /// wrapper whose helper is missing from this bundle is left as it is
    /// (logged), so it never points at a file that is not there.
    pub fn rewrite_wrappers_if_present(&self) -> anyhow::Result<()> {
        let wrappers = [
            (
                self.notify_wrapper_path(),
                NOTIFY_SIDECAR,
                self.notify_body(),
            ),
            (
                self.statusline_wrapper_path(),
                STATUSLINE_SIDECAR,
                self.statusline_body(),
            ),
        ];
        for (path, sidecar, body) in wrappers {
            if std::fs::symlink_metadata(&path).is_err() {
                continue;
            }
            if let Err(e) = self.require_sidecar(sidecar) {
                log::warn!("{} not rewritten: {e:#}", path.display());
                continue;
            }
            self.write_wrapper(&path, &body)?;
        }
        Ok(())
    }
}

/// Removes the file (or link) at `path`; nothing there is fine.
fn remove_if_there(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::Error::from(e).context(format!("removing {}", path.display()))),
    }
}

// ---------------------------------------------------------------------
// Auto-install on the first Claude session of a run.

/// The app's installer and what this run tried already.
struct AutoInstall {
    installer: Arc<ClaudeInstaller>,
    /// The statusLine is tried once a run, as today.
    rate_attempted: bool,
    /// The hooks are tried again on the next session after a failure, as
    /// today.
    notify_attempted: bool,
}

impl Global for AutoInstall {}

/// The folder of the bundled helpers: `Contents/MacOS` of the running
/// bundle, else the executable's folder (a dev build, as today).
pub fn sidecar_dir(cx: &App) -> Option<PathBuf> {
    cx.path_for_auxiliary_executable(NOTIFY_SIDECAR)
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        })
}

/// The app's installer, once [`start`] ran (Settings' Claude Code page
/// writes through it).
pub fn installer(cx: &App) -> Option<Arc<ClaudeInstaller>> {
    cx.try_global::<AutoInstall>().map(|a| a.installer.clone())
}

/// [`start`] with the running bundle's helpers ([`sidecar_dir`]).
pub fn start_from_bundle(cx: &mut App) {
    if let Some(dir) = sidecar_dir(cx) {
        start(cx, dir);
    }
}

/// Rewrites the wrappers that exist (off the UI thread), then installs on
/// the first Claude session the monitor sees, by today's rules:
/// - the statusLine while "rate-limit display" is undecided: installed
///   (or already Kimbo's) turns it on with a success toast; the user's
///   own statusLine is kept, the setting becomes dismissed and an info
///   toast says how to enable it; an error shows a toast and leaves it
///   undecided (tried again next run);
/// - the hooks while both notification settings are undecided: success
///   turns both on with a toast; an error shows a toast and leaves them
///   undecided, tried again on the next session.
///
/// macOS asks for notification permission at the first real
/// notification. Without a Claude home or a data folder nothing happens.
pub fn start(cx: &mut App, sidecars: PathBuf) {
    let Some(home) = crate::claude::env(cx).home.clone() else {
        return;
    };
    let Some(data) = settings::data(cx).cloned() else {
        return;
    };
    let installer = Arc::new(ClaudeInstaller::new(home, &data, sidecars));
    installer.note_prefs(ClaudePrefs::of(&settings::current(cx).prefs));
    let at_launch = installer.clone();
    cx.background_executor()
        .spawn(async move {
            let (_, rewritten) = at_launch.exclusive(|i| i.rewrite_wrappers_if_present());
            if let Err(e) = rewritten {
                log::warn!("Claude wrappers not rewritten: {e:#}");
            }
        })
        .detach();
    // Every change of the prefs (a switch, another window, a hot reload)
    // reaches the jobs.
    let noted = installer.clone();
    cx.observe_global::<settings::store::SettingsStore>(move |cx| {
        noted.note_prefs(ClaudePrefs::of(&settings::current(cx).prefs));
    })
    .detach();
    cx.set_global(AutoInstall {
        installer,
        rate_attempted: false,
        notify_attempted: false,
    });
    ClaudeMonitor::subscribe(cx, |event, cx| {
        if let MonitorEvent::SessionSeen { .. } = event {
            on_session_seen(cx);
        }
    });
}

fn on_session_seen(cx: &mut App) {
    let prefs = ClaudePrefs::of(&settings::current(cx).prefs);
    let Some(state) = cx.try_global::<AutoInstall>() else {
        return;
    };
    let do_rate = !state.rate_attempted && prefs.rate_limits == Tri::Unset;
    let do_notify = !state.notify_attempted && prefs.hooks_undecided();
    let installer = state.installer.clone();
    let state = cx.global_mut::<AutoInstall>();
    state.rate_attempted = true;
    state.notify_attempted = true;
    if !do_rate && !do_notify {
        return;
    }
    installer.note_prefs(prefs);
    // Behind any Settings job, and on the prefs as they are then: a
    // choice the user made meanwhile is left alone.
    let job = cx.background_executor().spawn(async move {
        let (_, done) = installer.exclusive(|i| {
            let now = i.latest_prefs();
            let rate =
                (do_rate && now.rate_limits == Tri::Unset).then(|| i.install_statusline(false));
            let notify = (do_notify && now.hooks_undecided()).then(|| i.install_hooks());
            (rate, notify)
        });
        done
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let (rate, notify) = job.await;
        cx.update(|cx| {
            if let Some(rate) = rate {
                apply_rate(cx, rate);
            }
            if let Some(notify) = notify {
                apply_notify(cx, notify);
            }
        });
    })
    .detach();
}

fn apply_rate(cx: &mut App, result: anyhow::Result<StatusLineAction>) {
    match result {
        Ok(StatusLineAction::InstallSilently | StatusLineAction::AlreadyOurs) => {
            if !set_rate_if_unset(cx, Tri::On) {
                return;
            }
            toast::show(
                cx,
                Toast::success("Kimbo enabled rate-limit display in Claude.")
                    .detail("Disable in Settings → Claude Code → HUD."),
            );
        }
        Ok(StatusLineAction::AskFirst(existing)) => {
            if !set_rate_if_unset(cx, Tri::Dismissed) {
                return;
            }
            toast::show(
                cx,
                Toast::info("Enable rate-limit display in Claude?").detail(format!(
                    "Your current statusLine ({existing}) would be replaced. Toggle in Settings → Claude Code → HUD if you'd like to enable it."
                )),
            );
        }
        Err(e) => {
            log::warn!("rate-limit display not enabled: {e:#}");
            toast::show(
                cx,
                Toast::error("Couldn't enable rate-limit display").detail(format!("{e:#}")),
            );
        }
    }
}

/// Sets rate-limit display to `to` only while it is still undecided (a
/// choice the user made while the install ran wins). Whether it did.
fn set_rate_if_unset(cx: &mut App, to: Tri) -> bool {
    if settings::current(cx).prefs.claude_rate_limits_enabled != Tri::Unset {
        return false;
    }
    settings::update(cx, |s| s.prefs.claude_rate_limits_enabled = to);
    true
}

fn apply_notify(cx: &mut App, result: anyhow::Result<HooksOutcome>) {
    match result {
        Ok(_) => {
            // A choice the user made while the install ran wins.
            let p = &settings::current(cx).prefs;
            if p.notify_on_stop != Tri::Unset || p.notify_on_permission != Tri::Unset {
                return;
            }
            settings::update(cx, |s| {
                s.prefs.notify_on_stop = Tri::On;
                s.prefs.notify_on_permission = Tri::On;
            });
            toast::show(
                cx,
                Toast::success("Kimbo enabled Claude notifications.")
                    .detail("Disable in Settings → Claude Code → Notifications."),
            );
        }
        Err(e) => {
            log::warn!("Claude notifications not enabled: {e:#}");
            if cx.has_global::<AutoInstall>() {
                cx.global_mut::<AutoInstall>().notify_attempted = false;
            }
            toast::show(
                cx,
                Toast::error("Couldn't enable Claude notifications").detail(format!("{e:#}")),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Today's claude_notifications.rs install_tests.

    #[test]
    fn install_into_empty_settings_creates_both_hook_arrays() {
        let out = install_hooks_into_settings(None, "/x/notify.sh").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        let stop = v.pointer("/hooks/Stop").unwrap().as_array().unwrap();
        assert_eq!(stop.len(), 1);
        assert_eq!(
            stop[0].pointer("/hooks/0/command").and_then(|c| c.as_str()),
            Some("/x/notify.sh")
        );
        let notif = v
            .pointer("/hooks/Notification")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(notif.len(), 1);
    }

    #[test]
    fn install_is_idempotent() {
        let once = install_hooks_into_settings(None, "/x/notify.sh").unwrap();
        let twice = install_hooks_into_settings(Some(&once), "/x/notify.sh").unwrap();
        let v: Value = serde_json::from_str(&twice).unwrap();
        let stop = v.pointer("/hooks/Stop").unwrap().as_array().unwrap();
        assert_eq!(stop.len(), 1, "second install must not duplicate the entry");
        assert_eq!(once, twice, "the same file both times");
    }

    #[test]
    fn install_preserves_other_user_entries() {
        let original = r#"{
            "theme": "dark",
            "hooks": {
                "Stop": [
                    { "hooks": [{ "type": "command", "command": "/usr/local/bin/their-tool" }] }
                ],
                "PreToolUse": [
                    { "hooks": [{ "type": "command", "command": "/x/other" }] }
                ]
            }
        }"#;
        let out = install_hooks_into_settings(Some(original), "/x/notify.sh").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v.get("theme").and_then(|x| x.as_str()), Some("dark"));
        let stop = v.pointer("/hooks/Stop").unwrap().as_array().unwrap();
        assert_eq!(stop.len(), 2, "their entry + ours");
        assert!(
            v.pointer("/hooks/PreToolUse").is_some(),
            "unrelated event survives"
        );
    }

    #[test]
    fn uninstall_removes_only_our_entries() {
        let after_install = install_hooks_into_settings(
            Some(r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"/usr/local/bin/their-tool"}]}]}}"#),
            "/x/notify.sh",
        )
        .unwrap();
        let out = uninstall_hooks_from_settings(Some(&after_install), "/x/notify.sh").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        let stop = v.pointer("/hooks/Stop").unwrap().as_array().unwrap();
        assert_eq!(stop.len(), 1);
        assert_eq!(
            stop[0].pointer("/hooks/0/command").and_then(|c| c.as_str()),
            Some("/usr/local/bin/their-tool")
        );
        assert!(v.pointer("/hooks/Notification").is_none());
    }

    #[test]
    fn uninstall_drops_empty_hooks_block_entirely() {
        let after_install = install_hooks_into_settings(None, "/x/notify.sh").unwrap();
        let out = uninstall_hooks_from_settings(Some(&after_install), "/x/notify.sh").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(v.get("hooks").is_none(), "hooks key removed when empty");
    }

    #[test]
    fn install_uninstall_roundtrip_returns_to_original() {
        let original = r#"{"theme":"dark"}"#;
        let installed = install_hooks_into_settings(Some(original), "/x/notify.sh").unwrap();
        let restored = uninstall_hooks_from_settings(Some(&installed), "/x/notify.sh").unwrap();
        let restored_v: Value = serde_json::from_str(&restored).unwrap();
        let original_v: Value = serde_json::from_str(original).unwrap();
        assert_eq!(restored_v, original_v);
    }

    /// Today treated text that does not parse as `{}` and wrote over it;
    /// here it is refused (the controller's rule: never write a file that
    /// fails to parse).
    #[test]
    fn malformed_settings_are_refused() {
        assert!(install_hooks_into_settings(Some("not json"), "/x/notify.sh").is_err());
        assert!(uninstall_hooks_from_settings(Some("not json"), "/x/notify.sh").is_err());
        assert!(install_statusline_into_settings(Some("not json"), "/x/w.sh").is_err());
        assert!(uninstall_statusline_from_settings(Some("{"), None).is_err());
        assert!(install_hooks_into_settings(Some("[1]"), "/x/notify.sh").is_err());
    }

    #[test]
    fn key_order_is_kept() {
        let original = r#"{"zeta":1,"alpha":{"b":2,"a":1},"mid":[3,2,1]}"#;
        let out = install_hooks_into_settings(Some(original), "/x/notify.sh").unwrap();
        let map: serde_json::Map<String, Value> = serde_json::from_str(&out).unwrap();
        let keys: Vec<&str> = map.keys().map(String::as_str).collect();
        assert_eq!(keys, ["zeta", "alpha", "mid", "hooks"]);
        assert!(out.find("\"b\"").unwrap() < out.find("\"a\"").unwrap());
    }

    // Today's status_tests.

    #[test]
    fn missing_settings_is_not_installed() {
        assert_eq!(
            compute_status(None, "/x/notify.sh"),
            HookStatus::NotInstalled
        );
        assert_eq!(
            compute_status(Some(""), "/x/notify.sh"),
            HookStatus::NotInstalled
        );
        assert_eq!(
            compute_status(Some("{}"), "/x/notify.sh"),
            HookStatus::NotInstalled
        );
    }

    #[test]
    fn malformed_settings_is_unknown() {
        assert_eq!(
            compute_status(Some("not json"), "/x/notify.sh"),
            HookStatus::Unknown
        );
    }

    #[test]
    fn both_hooks_present_is_installed() {
        let installed = install_hooks_into_settings(None, "/x/notify.sh").unwrap();
        assert_eq!(
            compute_status(Some(&installed), "/x/notify.sh"),
            HookStatus::Installed
        );
    }

    #[test]
    fn only_one_hook_present_is_partial() {
        let s = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"/x/notify.sh"}]}]}}"#;
        assert_eq!(
            compute_status(Some(s), "/x/notify.sh"),
            HookStatus::Partial(vec!["Notification".to_string()])
        );
    }

    // Today's wrapper tests.

    #[test]
    fn render_wrapper_script_is_executable_sh_with_exec() {
        let s = render_notify_wrapper("/Apps/Kimbo.app/Contents/MacOS/kimbo-claude-notify");
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(s.contains("exec \"/Apps/Kimbo.app/Contents/MacOS/kimbo-claude-notify\""));
        assert!(s.contains("\"$@\""));
    }

    #[test]
    fn render_wrapper_script_is_executable_sh_with_env_and_exec() {
        let s = render_statusline_wrapper(
            "/Apps/Kimbo.app/Contents/MacOS/kimbo-claude-statusline",
            "/Users/u/Library/Application Support/kimbo",
        );
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(s.contains("KIMBO_APP_DATA=\"/Users/u/Library/Application Support/kimbo\""));
        assert!(s.contains("exec \"/Apps/Kimbo.app/Contents/MacOS/kimbo-claude-statusline\""));
        assert!(s.contains("\"$@\""));
    }

    #[test]
    fn wrapper_paths_are_quoted_for_sh() {
        let s = render_notify_wrapper("/A/$(touch x)`y`\"z\\.app/n");
        assert!(
            s.contains(r#"exec "/A/\$(touch x)\`y\`\"z\\.app/n" "$@""#),
            "{s}"
        );
    }

    // Today's claude_rate_limits.rs planner_tests.

    #[test]
    fn no_settings_file_means_install_silently() {
        assert_eq!(
            decide_statusline_action(None, "/x/wrapper.sh"),
            StatusLineAction::InstallSilently
        );
    }

    #[test]
    fn empty_settings_means_install_silently() {
        assert_eq!(
            decide_statusline_action(Some("{}"), "/x/wrapper.sh"),
            StatusLineAction::InstallSilently
        );
    }

    #[test]
    fn no_status_line_key_means_install_silently() {
        assert_eq!(
            decide_statusline_action(Some(r#"{"theme":"dark"}"#), "/x/wrapper.sh"),
            StatusLineAction::InstallSilently
        );
    }

    #[test]
    fn existing_command_matching_our_path_is_already_ours() {
        let s = r#"{"statusLine":{"type":"command","command":"/x/wrapper.sh"}}"#;
        assert_eq!(
            decide_statusline_action(Some(s), "/x/wrapper.sh"),
            StatusLineAction::AlreadyOurs
        );
    }

    #[test]
    fn different_existing_command_returns_ask_first() {
        let s = r#"{"statusLine":{"type":"command","command":"/usr/local/bin/my-bar"}}"#;
        assert_eq!(
            decide_statusline_action(Some(s), "/x/wrapper.sh"),
            StatusLineAction::AskFirst("/usr/local/bin/my-bar".into())
        );
    }

    #[test]
    fn malformed_settings_plan_install_silently() {
        // Today's planner; the installer refuses the file before writing.
        assert_eq!(
            decide_statusline_action(Some("not json"), "/x/wrapper.sh"),
            StatusLineAction::InstallSilently
        );
    }

    // Today's claude_rate_limits.rs install_tests.

    #[test]
    fn install_into_empty_settings_creates_status_line() {
        let out = install_statusline_into_settings(None, "/x/wrapper.sh").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v.pointer("/statusLine/type").and_then(|x| x.as_str()),
            Some("command")
        );
        assert_eq!(
            v.pointer("/statusLine/command").and_then(|x| x.as_str()),
            Some("/x/wrapper.sh")
        );
    }

    #[test]
    fn install_preserves_other_settings() {
        let original = r#"{"theme":"dark","apiKey":"xyz"}"#;
        let out = install_statusline_into_settings(Some(original), "/x/wrapper.sh").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v.get("theme").and_then(|x| x.as_str()), Some("dark"));
        assert_eq!(v.get("apiKey").and_then(|x| x.as_str()), Some("xyz"));
    }

    #[test]
    fn uninstall_without_backup_removes_status_line() {
        let original =
            r#"{"theme":"dark","statusLine":{"type":"command","command":"/x/wrapper.sh"}}"#;
        let out = uninstall_statusline_from_settings(Some(original), None).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(v.get("statusLine").is_none());
        assert_eq!(v.get("theme").and_then(|x| x.as_str()), Some("dark"));
    }

    #[test]
    fn uninstall_with_backup_restores_original_status_line() {
        let original = r#"{"statusLine":{"type":"command","command":"/x/wrapper.sh"}}"#;
        let backup = StatusLineBackup {
            saved_at_ms: 0,
            original_status_line: serde_json::json!({"type":"command","command":"/usr/local/bin/my-bar"}),
        };
        let out = uninstall_statusline_from_settings(Some(original), Some(&backup)).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v.pointer("/statusLine/command").and_then(|x| x.as_str()),
            Some("/usr/local/bin/my-bar")
        );
    }

    #[test]
    fn install_uninstall_roundtrip_with_backup_returns_to_start() {
        let original = r#"{"statusLine":{"type":"command","command":"/usr/local/bin/my-bar"}}"#;
        let installed = install_statusline_into_settings(Some(original), "/x/wrapper.sh").unwrap();
        let original_value: Value = serde_json::from_str(original).unwrap();
        let backup = StatusLineBackup {
            saved_at_ms: 0,
            original_status_line: original_value.get("statusLine").cloned().unwrap(),
        };
        let restored = uninstall_statusline_from_settings(Some(&installed), Some(&backup)).unwrap();
        let restored_v: Value = serde_json::from_str(&restored).unwrap();
        let original_v: Value = serde_json::from_str(original).unwrap();
        assert_eq!(restored_v.get("statusLine"), original_v.get("statusLine"));
    }

    // T10 review fixes.

    #[test]
    fn a_statusline_without_a_string_command_asks_first() {
        for s in [
            r#"{"statusLine":{"type":"static","text":"hi"}}"#,
            r#"{"statusLine":"my-bar"}"#,
            r#"{"statusLine":{"command":42}}"#,
        ] {
            assert!(
                matches!(
                    decide_statusline_action(Some(s), "/x/wrapper.sh"),
                    StatusLineAction::AskFirst(_)
                ),
                "{s}"
            );
        }
    }

    #[test]
    fn a_non_object_root_status_is_unknown() {
        for s in ["[1, 2]", "\"text\"", "3"] {
            assert_eq!(
                compute_status(Some(s), "/x/notify.sh"),
                HookStatus::Unknown,
                "{s}"
            );
        }
    }

    /// A temp Claude home with stand-in helpers, removed on drop.
    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kci-unit-{}-{}",
                std::process::id(),
                N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join(".claude")).unwrap();
            std::fs::create_dir_all(dir.join("sidecars")).unwrap();
            for name in [NOTIFY_SIDECAR, STATUSLINE_SIDECAR] {
                std::fs::write(dir.join("sidecars").join(name), "stand-in").unwrap();
            }
            Home(dir)
        }

        fn installer(&self) -> ClaudeInstaller {
            ClaudeInstaller::new(
                ClaudeHome::new(&self.0),
                &DataPaths::from_home(&self.0),
                self.0.join("sidecars"),
            )
        }

        fn settings(&self) -> PathBuf {
            self.0.join(".claude/settings.json")
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
            set_before_rename(None);
        }
    }

    #[test]
    fn a_change_before_the_rename_keeps_both_edits() {
        let home = Home::new();
        std::fs::write(home.settings(), r#"{"theme":"dark"}"#).unwrap();
        let path = home.settings();
        let mut fired = false;
        set_before_rename(Some(Box::new(move || {
            if !fired {
                fired = true;
                std::fs::write(&path, r#"{"theme":"dark","model":"opus"}"#).unwrap();
            }
        })));
        home.installer().install_hooks().unwrap();
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(home.settings()).unwrap()).unwrap();
        assert_eq!(v.get("model").and_then(Value::as_str), Some("opus"), "{v}");
        assert_eq!(v.get("theme").and_then(Value::as_str), Some("dark"), "{v}");
        assert!(v.pointer("/hooks/Stop/0").is_some(), "{v}");
        assert!(v.pointer("/hooks/Notification/0").is_some(), "{v}");
    }

    #[test]
    fn a_file_that_keeps_changing_is_left_to_its_writer() {
        let home = Home::new();
        std::fs::write(home.settings(), "{}").unwrap();
        let path = home.settings();
        let mut n = 0;
        set_before_rename(Some(Box::new(move || {
            n += 1;
            std::fs::write(&path, format!(r#"{{"n":{n}}}"#)).unwrap();
        })));
        assert!(home.installer().install_hooks().is_err());
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(home.settings()).unwrap()).unwrap();
        assert!(v.get("hooks").is_none(), "{v}");
        assert_eq!(v.get("n").and_then(Value::as_u64), Some(3), "{v}");
    }

    #[test]
    fn a_statusline_set_during_the_install_is_not_replaced() {
        let home = Home::new();
        std::fs::write(home.settings(), "{}").unwrap();
        let path = home.settings();
        let theirs = r#"{"statusLine":{"type":"command","command":"/u/bar.sh"}}"#;
        let mut fired = false;
        set_before_rename(Some(Box::new(move || {
            if !fired {
                fired = true;
                std::fs::write(&path, theirs).unwrap();
            }
        })));
        assert!(home.installer().install_statusline(true).is_err());
        assert_eq!(std::fs::read_to_string(home.settings()).unwrap(), theirs);
    }

    /// A forced install whose settings edit fails leaves no backup: a
    /// later removal must not put back a statusLine Kimbo never replaced.
    #[test]
    fn a_failed_forced_install_leaves_no_backup() {
        let home = Home::new();
        let first = r#"{"statusLine":{"type":"command","command":"/u/one.sh"}}"#;
        std::fs::write(home.settings(), first).unwrap();
        let path = home.settings();
        let second = r#"{"statusLine":{"type":"command","command":"/u/two.sh"}}"#;
        let mut fired = false;
        set_before_rename(Some(Box::new(move || {
            if !fired {
                fired = true;
                std::fs::write(&path, second).unwrap();
            }
        })));
        let inst = home.installer();
        assert!(inst.install_statusline(true).is_err());
        assert_eq!(std::fs::read_to_string(home.settings()).unwrap(), second);
        assert!(
            !inst.backup_path().exists(),
            "a stale backup of /u/one.sh stayed"
        );
    }

    /// Installing over no statusLine drops an old backup, so removing
    /// Kimbo's later leaves none rather than an old one.
    #[test]
    fn a_silent_install_drops_an_old_backup() {
        let home = Home::new();
        std::fs::write(home.settings(), "{}").unwrap();
        let inst = home.installer();
        std::fs::create_dir_all(inst.backup_path().parent().unwrap()).unwrap();
        std::fs::write(
            inst.backup_path(),
            r#"{"saved_at_ms":1,"original_status_line":{"type":"command","command":"/u/old.sh"}}"#,
        )
        .unwrap();
        assert_eq!(
            inst.install_statusline(false).unwrap(),
            StatusLineAction::InstallSilently
        );
        assert!(!inst.backup_path().exists());
        inst.uninstall_statusline().unwrap();
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(home.settings()).unwrap()).unwrap();
        assert!(v.get("statusLine").is_none(), "{v}");
    }

    /// Settings over a temp home, with notification prefs `stop` and
    /// `permission`.
    fn prefs_app(
        cx: &mut gpui::TestAppContext,
        home: &Home,
        stop: Tri,
        permission: Tri,
        rate: Tri,
    ) {
        let data = DataPaths::from_home(&home.0);
        cx.update(|cx| {
            settings::store::install(cx, Some(data));
            settings::update(cx, |s| {
                s.prefs.notify_on_stop = stop;
                s.prefs.notify_on_permission = permission;
                s.prefs.claude_rate_limits_enabled = rate;
            });
        });
    }

    #[gpui::test]
    fn a_toggle_made_during_the_install_wins(cx: &mut gpui::TestAppContext) {
        let home = Home::new();
        // The user turned notifications off while the install ran.
        prefs_app(cx, &home, Tri::Off, Tri::Unset, Tri::Off);
        cx.update(|cx| {
            apply_notify(cx, Ok(HooksOutcome::Installed));
            apply_rate(cx, Ok(StatusLineAction::InstallSilently));
            let p = &settings::current(cx).prefs;
            assert_eq!(p.notify_on_stop, Tri::Off);
            assert_eq!(p.notify_on_permission, Tri::Unset);
            assert_eq!(p.claude_rate_limits_enabled, Tri::Off);
        });
        // Still undecided: the install turns them on.
        prefs_app(cx, &home, Tri::Unset, Tri::Unset, Tri::Unset);
        cx.update(|cx| {
            apply_notify(cx, Ok(HooksOutcome::Installed));
            apply_rate(cx, Ok(StatusLineAction::AskFirst("/u/bar.sh".into())));
            let p = &settings::current(cx).prefs;
            assert_eq!(p.notify_on_stop, Tri::On);
            assert_eq!(p.notify_on_permission, Tri::On);
            assert_eq!(p.claude_rate_limits_enabled, Tri::Dismissed);
        });
    }
}
