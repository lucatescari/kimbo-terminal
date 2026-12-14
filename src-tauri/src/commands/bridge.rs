//! Writes the webview-only UI prefs and session to JSON files in the config
//! dir (see `kimbo_config::bridge`). Async: file I/O must not run on the
//! macOS UI thread.

use kimbo_config::{bridge, AppConfig};

#[tauri::command(async)]
pub fn bridge_write_ui_prefs(prefs: String) -> Result<(), String> {
    bridge::write_ui_prefs(&AppConfig::config_dir(), &prefs).map_err(|e| format!("{e:#}"))
}

#[tauri::command(async)]
pub fn bridge_write_session(label: String, snapshot: String) -> Result<(), String> {
    bridge::write_session_window(&AppConfig::config_dir(), &label, &snapshot)
        .map_err(|e| format!("{e:#}"))
}
