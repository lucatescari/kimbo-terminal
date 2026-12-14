//! JSON bridge: UI prefs and session copies that the webview also keeps in
//! localStorage, written to `ui-prefs.json` and `session.json` so a future
//! Kimbo can read them. Writes are atomic (temp file in the same dir, then
//! rename) and window writes merge under a process-wide lock.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

/// Payloads larger than this (1 MiB) are rejected.
pub const MAX_PAYLOAD_BYTES: usize = 1_048_576;

const FORMAT_VERSION: u32 = 1;
const UI_PREFS_FILE: &str = "ui-prefs.json";
const SESSION_FILE: &str = "session.json";

// The lock is per process: two Kimbo processes sharing the dir can still interleave.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabSession {
    /// The webview stores `null` for a tab with no known directory; read as "".
    #[serde(default, deserialize_with = "null_as_empty")]
    pub cwd: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSession {
    pub tabs: Vec<TabSession>,
    pub active_index: usize,
    pub saved_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeSession {
    pub version: u32,
    pub windows: BTreeMap<String, WindowSession>,
}

fn null_as_empty<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

fn check_size(payload: &str) -> Result<()> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        bail!(
            "payload is {} bytes, limit is {MAX_PAYLOAD_BYTES}",
            payload.len()
        );
    }
    Ok(())
}

/// Writes `bytes` to `dir/name` via a temp file in `dir` and a rename. On any
/// failure the previous file is untouched and the temp file is removed.
fn atomic_write(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(dir).context("could not create the config dir")?;
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp).context("could not create the temp file")?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, dir.join(name)).with_context(|| format!("rename to {name}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Writes `ui-prefs.json` as `{"version":1,"prefs":<prefs_json>}`.
pub fn write_ui_prefs(dir: &Path, prefs_json: &str) -> Result<()> {
    check_size(prefs_json)?;
    let prefs: serde_json::Value =
        serde_json::from_str(prefs_json).context("prefs are not valid JSON")?;
    let doc = serde_json::json!({ "version": FORMAT_VERSION, "prefs": prefs });
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    atomic_write(dir, UI_PREFS_FILE, &serde_json::to_vec_pretty(&doc)?)
}

/// Replaces window `label` in `session.json`, keeping every other window.
pub fn write_session_window(dir: &Path, label: &str, snapshot_json: &str) -> Result<()> {
    check_size(snapshot_json)?;
    if label.is_empty() {
        bail!("window label is empty");
    }
    let snapshot: serde_json::Value =
        serde_json::from_str(snapshot_json).context("snapshot is not valid JSON")?;
    // Must fit the typed contract, or the reader could not load the file.
    serde_json::from_value::<WindowSession>(snapshot.clone())
        .map_err(|_| anyhow!("snapshot is not a session window"))?;

    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir.join(SESSION_FILE);
    let mut windows: serde_json::Map<String, serde_json::Value> = match fs::read_to_string(&path) {
        Ok(text) => {
            let parsed = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("windows").and_then(|w| w.as_object().cloned()));
            if parsed.is_none() {
                log::warn!("{SESSION_FILE} could not be parsed; replacing it");
            }
            parsed.unwrap_or_default()
        }
        Err(_) => Default::default(),
    };
    windows.insert(label.to_string(), snapshot);
    let doc = serde_json::json!({ "version": FORMAT_VERSION, "windows": windows });
    atomic_write(dir, SESSION_FILE, &serde_json::to_vec_pretty(&doc)?)
}

/// Reads `session.json`; `None` if it does not exist.
pub fn read_session(dir: &Path) -> Result<Option<BridgeSession>> {
    let path = dir.join(SESSION_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => {
            Ok(Some(serde_json::from_str(&text).with_context(|| {
                format!("could not parse {}", SESSION_FILE)
            })?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("could not read {}", SESSION_FILE)),
    }
}

/// Reads the prefs object out of `ui-prefs.json`; `None` if it does not exist.
pub fn read_ui_prefs(dir: &Path) -> Result<Option<serde_json::Value>> {
    let path = dir.join(UI_PREFS_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => {
            let mut doc: serde_json::Value = serde_json::from_str(&text)
                .with_context(|| format!("could not parse {}", UI_PREFS_FILE))?;
            Ok(Some(
                doc.get_mut("prefs")
                    .map(serde_json::Value::take)
                    .ok_or_else(|| anyhow!("{UI_PREFS_FILE} has no \"prefs\""))?,
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("could not read {}", UI_PREFS_FILE)),
    }
}
