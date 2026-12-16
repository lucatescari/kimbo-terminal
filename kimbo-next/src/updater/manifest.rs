//! The two manifest shapes: Kimbo Next's `next.json` (written by
//! `scripts/release-next.sh`) and today's Tauri `latest.json`, and the checks
//! every value must pass before the updater acts on it.

use super::{UpdateError, MAX_SIZE};
use base64::Engine;
use serde_json::Value;

/// Every Kimbo Next DMG URL starts with this.
pub const NEXT_DMG_PREFIX: &str =
    "https://github.com/lucatescari/kimbo-terminal/releases/download/next/";

/// Every Tauri updater artifact URL starts with this.
pub const RELEASES_PREFIX: &str = "https://github.com/lucatescari/kimbo-terminal/releases/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactKind {
    Dmg,
    AppTarGz,
}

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
    pub kind: ArtifactKind,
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

/// Parse and validate `next.json` (try-kimbo-next's rules): the URL is this
/// version's DMG under [`NEXT_DMG_PREFIX`], `sha256` is 64 hex digits,
/// `size` is under 1 GB.
pub fn parse_next_json(bytes: &[u8]) -> Result<Release, UpdateError> {
    let v: Value =
        serde_json::from_slice(bytes).map_err(|e| bad(format!("next.json is not valid: {e}")))?;
    let version = str_field(&v, "version")?.to_string();
    if parse_version(&version).is_none_or(|p| !p.pre.is_empty()) {
        return Err(bad(format!("bad version {version:?}")));
    }
    let url = str_field(&v, "url")?.to_string();
    // The prefix pins scheme, host, repo and tag; the rest must be exactly
    // this version's file name (no other path, query or fragment).
    let want = format!("Kimbo-Next_{version}_aarch64.dmg");
    if url.strip_prefix(NEXT_DMG_PREFIX) != Some(want.as_str()) {
        return Err(bad(format!("url {url:?} is not this release's DMG")));
    }
    let sha = str_field(&v, "sha256")?;
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("sha256 is not 64 hex digits"));
    }
    let size = match v.get("size") {
        None | Some(Value::Null) => None,
        Some(s) => {
            let n = s.as_u64().ok_or_else(|| bad("size is not a number"))?;
            if n == 0 || n >= MAX_SIZE {
                return Err(bad(format!("size {n} is out of range")));
            }
            Some(n)
        }
    };
    Ok(Release {
        version,
        build_id: v
            .get("build_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        url,
        size,
        sha256: Some(sha.to_ascii_lowercase()),
        signature: decode_sig(str_field(&v, "signature")?)?,
        notes: v.get("notes").and_then(Value::as_str).map(str::to_string),
        kind: ArtifactKind::Dmg,
    })
}

/// Parse today's Tauri `latest.json` for `platform` (`darwin-aarch64`):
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
        kind: ArtifactKind::AppTarGz,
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

/// The reinstall comparator (today's `remote.version != current`): any
/// other version is offered, older ones included.
pub fn is_newer_allow_downgrade(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => compare(&r, &c) != std::cmp::Ordering::Equal,
        _ => false,
    }
}
