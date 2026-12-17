//! The updater core: which manifest to read, parsing and validating it,
//! downloading the artifact into Kimbo's caches folder and verifying it
//! (sha256 when the manifest has one, minisign signature, Apple code
//! signature) before anything is installed; the shared state the About
//! page and the launch toast show, and installing ([`state`], with
//! [`bundle_swap`] replacing the running app).

pub mod bundle_swap;
pub mod download;
pub mod manifest;
pub mod state;
pub mod verify;

pub use state::{Seams, UpdateUi, UpdaterEnv, UpdaterState};

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

/// The updater's minisign public key, exactly as `plugins.updater.pubkey` in
/// today's `src-tauri/tauri.conf.json` (base64 of the key file). A unit test
/// compares the two.
pub const UPDATER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDFGMjJBQTJEMzQ5QzJCNjAKUldSZ0s1dzBMYW9pSDJVUFpxM1U2NU9SMkNqc3BON3F5ZzYrQ1k2Vk5jblpmT2tKdWtGSDF3d3oK";

pub const STABLE_MANIFEST: &str =
    "https://github.com/lucatescari/kimbo-terminal/releases/latest/download/latest.json";
pub const UNSTABLE_MANIFEST: &str =
    "https://github.com/lucatescari/kimbo-terminal/releases/download/unstable/latest.json";
pub const STABLE_PAGE: &str = "https://github.com/lucatescari/kimbo-terminal/releases/latest";
pub const UNSTABLE_PAGE: &str =
    "https://github.com/lucatescari/kimbo-terminal/releases/tag/unstable";

/// Hard cap on any download, with or without a size in the manifest.
pub const MAX_SIZE: u64 = 1_000_000_000;

/// Hosts a request may be redirected to (GitHub serves release assets from
/// its object storage).
pub const ALLOWED_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// The stable `latest.json`.
    Stable,
    /// The unstable `latest.json`.
    Unstable,
}

impl Channel {
    /// `config.updates.channel`. Unknown values fall back to stable, as
    /// Kimbo 1 did.
    pub fn from_config(value: &str) -> Channel {
        if value == "unstable" {
            Channel::Unstable
        } else {
            Channel::Stable
        }
    }

    pub fn manifest_url(self) -> &'static str {
        match self {
            Channel::Stable => STABLE_MANIFEST,
            Channel::Unstable => UNSTABLE_MANIFEST,
        }
    }

    /// The `CFBundleIdentifier` an app installed from this channel must
    /// have.
    pub fn bundle_id(self) -> &'static str {
        "com.kimbo.terminal"
    }

    pub fn page_url(self) -> &'static str {
        match self {
            Channel::Stable => STABLE_PAGE,
            Channel::Unstable => UNSTABLE_PAGE,
        }
    }
}

/// The channel the app updates from: `config.updates.channel` through
/// [`Channel::from_config`].
pub fn channel(cx: &gpui::App) -> Channel {
    Channel::from_config(&crate::settings::current(cx).config.updates.channel)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// The manifest could not be reached.
    Offline(String),
    /// The manifest was reached but is missing or invalid.
    Manifest(String),
    /// The download stopped or was refused (redirect, status, short body).
    Network(String),
    /// Size, sha256, signature or code signature check failed.
    Verify(String),
    /// Writing to the caches folder failed.
    Disk(String),
    /// Opening or putting the verified update in place failed.
    Install(String),
    Cancelled,
}

impl UpdateError {
    /// The sentence the user reads.
    pub fn user_text(&self) -> String {
        match self {
            UpdateError::Offline(_) | UpdateError::Manifest(_) => {
                "Couldn't check (offline?)".to_string()
            }
            UpdateError::Network(_) => {
                "The download stopped. Check your connection and try again.".to_string()
            }
            UpdateError::Verify(_) => {
                "The download didn't pass its safety check, so Kimbo deleted it. Try again later."
                    .to_string()
            }
            UpdateError::Disk(reason) => format!("Couldn't save the download: {reason}."),
            UpdateError::Install(reason) => format!("Couldn't install the update: {reason}."),
            UpdateError::Cancelled => "The download was cancelled.".to_string(),
        }
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Offline(d) => write!(f, "offline: {d}"),
            UpdateError::Manifest(d) => write!(f, "manifest: {d}"),
            UpdateError::Network(d) => write!(f, "network: {d}"),
            UpdateError::Verify(d) => write!(f, "verify: {d}"),
            UpdateError::Disk(d) => write!(f, "disk: {d}"),
            UpdateError::Install(d) => write!(f, "install: {d}"),
            UpdateError::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for UpdateError {}

/// `<home>/Library/Caches/com.kimbo.terminal/updates` (a download removes
/// the older files in its folder).
pub fn cache_dir_in(home: &Path) -> PathBuf {
    home.join("Library/Caches/com.kimbo.terminal/updates")
}

/// [`cache_dir_in`] for `$HOME`; `None` when it is unset or empty.
pub fn cache_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(cache_dir_in(Path::new(&home)))
}
