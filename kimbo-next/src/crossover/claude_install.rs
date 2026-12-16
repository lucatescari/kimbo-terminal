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
    let v: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return HookStatus::Unknown,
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

/// Today's planner. Text that does not parse plans `InstallSilently`, as
/// today; [`ClaudeInstaller::install_statusline`] refuses such a file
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
    match v.pointer("/statusLine/command").and_then(|x| x.as_str()) {
        None => StatusLineAction::InstallSilently,
        Some(c) if c == our_wrapper => StatusLineAction::AlreadyOurs,
        Some(c) => StatusLineAction::AskFirst(c.to_string()),
    }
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
    let written = (|| -> io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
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

/// Installs and removes Kimbo's hooks and statusLine in a Claude home.
#[derive(Clone, Debug)]
pub struct ClaudeInstaller {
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
            home,
            own: data.own().to_path_buf(),
            legacy: data.legacy().to_path_buf(),
            sidecars: sidecars.into(),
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

    /// Writes `new` over the settings unless it equals `current`.
    fn write_settings(&self, current: Option<&str>, new: &str) -> anyhow::Result<()> {
        if current == Some(new) {
            return Ok(());
        }
        let path = self.settings_path();
        let target =
            write_target(&path).with_context(|| format!("resolving {}", path.display()))?;
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        write_atomic(&target, new.as_bytes(), NEW_SETTINGS_MODE, false)
            .with_context(|| format!("writing {}", path.display()))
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
        let current = self.read_settings()?;
        let wrapper = self.notify_wrapper_path();
        let wrapper_s = Self::wrapper_str(&wrapper);
        let was = compute_status(current.as_deref(), &wrapper_s) == HookStatus::Installed;
        self.write_wrapper(&wrapper, &self.notify_body())?;
        let new =
            install_hooks_into_settings(current.as_deref(), &wrapper_s).map_err(|e| anyhow!(e))?;
        self.write_settings(current.as_deref(), &new)?;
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
        if let Some(current) = current.as_deref() {
            let new = uninstall_hooks_from_settings(Some(current), &Self::wrapper_str(&wrapper))
                .map_err(|e| anyhow!(e))?;
            self.write_settings(Some(current), &new)?;
        }
        remove_if_there(&wrapper)
    }

    /// Today's statusLine install. Without `force`, the user's own
    /// statusLine is kept and `AskFirst(command)` returned (nothing is
    /// written). With `force` it is saved to the backup first, then
    /// replaced, and `AskFirst(command)` is returned for what was
    /// replaced. `AlreadyOurs` writes nothing, as today.
    pub fn install_statusline(&self, force: bool) -> anyhow::Result<StatusLineAction> {
        let current = self.read_settings()?;
        let wrapper = self.statusline_wrapper_path();
        let wrapper_s = Self::wrapper_str(&wrapper);
        let action = decide_statusline_action(current.as_deref(), &wrapper_s);
        match &action {
            StatusLineAction::AlreadyOurs => return Ok(action),
            StatusLineAction::AskFirst(_) if !force => return Ok(action),
            StatusLineAction::AskFirst(_) => {
                self.require_sidecar(STATUSLINE_SIDECAR)?;
                let prior = current
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .and_then(|v| v.get("statusLine").cloned());
                if let Some(prior) = prior {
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
        self.write_wrapper(&wrapper, &self.statusline_body())?;
        let new = install_statusline_into_settings(current.as_deref(), &wrapper_s)
            .map_err(|e| anyhow!(e))?;
        self.write_settings(current.as_deref(), &new)?;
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
        let ours = decide_statusline_action(current.as_deref(), &Self::wrapper_str(&wrapper))
            == StatusLineAction::AlreadyOurs;
        if ours {
            let backup = self.read_backup();
            let new = uninstall_statusline_from_settings(current.as_deref(), backup.as_ref())
                .map_err(|e| anyhow!(e))?;
            self.write_settings(current.as_deref(), &new)?;
        }
        remove_if_there(&wrapper)?;
        remove_if_there(&self.backup_path())
    }

    /// At launch (today's `rewrite_wrapper`): each wrapper that exists is
    /// rewritten to point at this app's helpers. Nothing is created.
    pub fn rewrite_wrappers_if_present(&self) -> anyhow::Result<()> {
        let notify = self.notify_wrapper_path();
        if std::fs::symlink_metadata(&notify).is_ok() {
            self.write_wrapper(&notify, &self.notify_body())?;
        }
        let status = self.statusline_wrapper_path();
        if std::fs::symlink_metadata(&status).is_ok() {
            self.write_wrapper(&status, &self.statusline_body())?;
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
    let at_launch = installer.clone();
    cx.background_executor()
        .spawn(async move {
            if let Err(e) = at_launch.rewrite_wrappers_if_present() {
                log::warn!("Claude wrappers not rewritten: {e:#}");
            }
        })
        .detach();
    cx.set_global(AutoInstall {
        installer,
        rate_attempted: false,
        notify_attempted: false,
    });
    ClaudeMonitor::subscribe(cx, |event, cx| {
        let MonitorEvent::SessionSeen { .. } = event;
        on_session_seen(cx);
    });
}

fn on_session_seen(cx: &mut App) {
    let prefs = settings::current(cx).prefs.clone();
    let Some(state) = cx.try_global::<AutoInstall>() else {
        return;
    };
    let do_rate = !state.rate_attempted && prefs.claude_rate_limits_enabled == Tri::Unset;
    let do_notify = !state.notify_attempted
        && prefs.notify_on_stop == Tri::Unset
        && prefs.notify_on_permission == Tri::Unset;
    let installer = state.installer.clone();
    let state = cx.global_mut::<AutoInstall>();
    state.rate_attempted = true;
    state.notify_attempted = true;
    if !do_rate && !do_notify {
        return;
    }
    let job = cx.background_executor().spawn(async move {
        let rate = do_rate.then(|| installer.install_statusline(false));
        let notify = do_notify.then(|| installer.install_hooks());
        (rate, notify)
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
            settings::update(cx, |s| s.prefs.claude_rate_limits_enabled = Tri::On);
            toast::show(
                cx,
                Toast::success("Kimbo enabled rate-limit display in Claude.")
                    .detail("Disable in Settings → Claude Code → HUD."),
            );
        }
        Ok(StatusLineAction::AskFirst(existing)) => {
            toast::show(
                cx,
                Toast::info("Enable rate-limit display in Claude?").detail(format!(
                    "Your current statusLine ({existing}) would be replaced. Toggle in Settings → Claude Code → HUD if you'd like to enable it."
                )),
            );
            settings::update(cx, |s| s.prefs.claude_rate_limits_enabled = Tri::Dismissed);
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

fn apply_notify(cx: &mut App, result: anyhow::Result<HooksOutcome>) {
    match result {
        Ok(_) => {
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
}
