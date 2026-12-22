//! The manifest: the `latest.json` the release script writes (the Tauri
//! updater format, which Kimbo 1 also reads), and
//! the checks every value must pass before the updater acts on it.

use super::{Channel, UpdateError};
use base64::Engine;
use serde_json::Value;

/// Every updater artifact URL starts with this.
pub const RELEASES_PREFIX: &str = "https://github.com/lucatescari/kimbo-terminal/releases/";

/// The oldest version a reinstall puts in place. Kimbo 1 is signed with
/// the same key, so its old releases would pass every other check.
pub const OLDEST_REINSTALL: &str = "2.0.0";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub build_id: Option<String>,
    pub url: String,
    pub size: Option<u64>,
    /// Lower-case hex.
    pub sha256: Option<String>,
    /// The minisign `.sig` text (already base64-decoded).
    pub signature: String,
    pub notes: Option<String>,
}

impl Release {
    /// The last path segment of the URL: the name the download is saved
    /// under. `None` when it is empty or could name another folder.
    pub fn file_name(&self) -> Option<&str> {
        let name = self.url.rsplit('/').next()?;
        let ok = !name.is_empty()
            && !name.starts_with('.')
            && !name.contains(['\\', '?', '#', '%'])
            && name.is_ascii();
        ok.then_some(name)
    }
}

fn bad(detail: impl Into<String>) -> UpdateError {
    UpdateError::Manifest(detail.into())
}

fn decode_sig(b64: &str) -> Result<String, UpdateError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| bad(format!("signature is not base64: {e}")))?;
    let text = String::from_utf8(bytes).map_err(|_| bad("signature is not text"))?;
    if text.trim().is_empty() {
        return Err(bad("signature is missing"));
    }
    Ok(text)
}

fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str, UpdateError> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| bad(format!("{key} is missing")))
}

/// Parse the `latest.json` for `platform` (`darwin-aarch64`):
/// `platforms[platform].{url, signature}`, `version` with a leading `v`
/// stripped, `notes`. The URL must be a `.tar.gz` under [`RELEASES_PREFIX`].
pub fn parse_tauri_latest(bytes: &[u8], platform: &str) -> Result<Release, UpdateError> {
    let v: Value =
        serde_json::from_slice(bytes).map_err(|e| bad(format!("latest.json is not valid: {e}")))?;
    let raw = str_field(&v, "version")?;
    let version = raw.strip_prefix('v').unwrap_or(raw).to_string();
    if parse_version(&version).is_none() {
        return Err(bad(format!("bad version {raw:?}")));
    }
    let entry = v
        .get("platforms")
        .and_then(|p| p.get(platform))
        .ok_or_else(|| bad(format!("no {platform} build")))?;
    let url = str_field(entry, "url")?.to_string();
    let ok_url = url
        .strip_prefix(RELEASES_PREFIX)
        .is_some_and(|rest| !rest.contains("..") && !rest.contains(['?', '#']))
        && url.ends_with(".tar.gz");
    if !ok_url {
        return Err(bad(format!("url {url:?} is not a Kimbo release")));
    }
    Ok(Release {
        version,
        build_id: None,
        url,
        size: None,
        sha256: None,
        signature: decode_sig(str_field(entry, "signature")?)?,
        notes: v.get("notes").and_then(Value::as_str).map(str::to_string),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Ident {
    Num(u64),
    Text(String),
}

#[derive(Debug, PartialEq, Eq)]
struct Version {
    nums: Vec<u64>,
    pre: Vec<Ident>,
}

/// `1.2.3`, `1.3.0-unstable.4`; build metadata after `+` is ignored, as in
/// semver.
fn parse_version(v: &str) -> Option<Version> {
    let v = v.split('+').next()?;
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let nums = core
        .split('.')
        .map(|seg| {
            (!seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()))
                .then(|| seg.parse().ok())
                .flatten()
        })
        .collect::<Option<Vec<u64>>>()?;
    let pre = match pre {
        None => Vec::new(),
        Some(p) => p
            .split('.')
            .map(|id| {
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    None
                } else if id.bytes().all(|b| b.is_ascii_digit()) {
                    id.parse().ok().map(Ident::Num)
                } else {
                    Some(Ident::Text(id.to_string()))
                }
            })
            .collect::<Option<Vec<_>>>()?,
    };
    Some(Version { nums, pre })
}

fn compare(a: &Version, b: &Version) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    for k in 0..a.nums.len().max(b.nums.len()) {
        let x = a.nums.get(k).copied().unwrap_or(0);
        let y = b.nums.get(k).copied().unwrap_or(0);
        if x != y {
            return x.cmp(&y);
        }
    }
    // Semver: a release sorts after its pre-releases.
    match (a.pre.is_empty(), b.pre.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    for (x, y) in a.pre.iter().zip(&b.pre) {
        let o = match (x, y) {
            (Ident::Num(x), Ident::Num(y)) => x.cmp(y),
            (Ident::Num(_), Ident::Text(_)) => Ordering::Less,
            (Ident::Text(_), Ident::Num(_)) => Ordering::Greater,
            (Ident::Text(x), Ident::Text(y)) => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    a.pre.len().cmp(&b.pre.len())
}

/// True only when both versions parse and `remote` is strictly greater
/// (numeric dot segments, `-unstable.N` before its base release, as the
/// Tauri updater's semver comparator).
pub fn is_newer(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => compare(&r, &c) == std::cmp::Ordering::Greater,
        _ => false,
    }
}

/// Whether `v` is a `MAJOR.MINOR.PATCH` version, with an optional
/// pre-release, as [`is_newer`] reads it.
pub fn is_version(v: &str) -> bool {
    parse_version(v).is_some_and(|v| v.nums.len() == 3)
}

/// True only when both versions parse and are the same version.
pub fn same_version(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(a), Some(b)) => compare(&a, &b) == std::cmp::Ordering::Equal,
        _ => false,
    }
}

/// Why `version` may not come from `channel`, however well it is signed: a
/// pre-release on the stable channel, or a `reinstall` of a version before
/// [`OLDEST_REINSTALL`]. `None` when it may.
pub fn refusal(version: &str, channel: Channel, reinstall: bool) -> Option<String> {
    let Some(v) = parse_version(version) else {
        return Some(format!("bad version {version:?}"));
    };
    if channel == Channel::Stable && !v.pre.is_empty() {
        return Some(format!("version {version} is not a stable release"));
    }
    if reinstall && is_newer(OLDEST_REINSTALL, version) {
        return Some(format!(
            "version {version} is older than {OLDEST_REINSTALL}"
        ));
    }
    None
}

/// The reinstall comparator (`remote != current`): any
/// other version is offered, older ones included.
pub fn is_newer_allow_downgrade(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => compare(&r, &c) != std::cmp::Ordering::Equal,
        _ => false,
    }
}
