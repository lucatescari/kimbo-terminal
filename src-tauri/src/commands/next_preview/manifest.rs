//! The Kimbo Next manifest (`next.json`, written by `scripts/release-next.sh`)
//! and the checks every value in it must pass before Kimbo acts on it.

use serde::Deserialize;

/// Where the rolling `next` pre-release publishes its manifest. Compiled in.
pub const MANIFEST_URL: &str =
    "https://github.com/lucatescari/kimbo-terminal/releases/download/next/next.json";

/// Every DMG URL in the manifest must start with this.
pub const DMG_PREFIX: &str =
    "https://github.com/lucatescari/kimbo-terminal/releases/download/next/";

/// Hard cap on the DMG size, with or without a size in the manifest.
pub const MAX_SIZE: u64 = 1_000_000_000;

/// Hosts a download may be redirected to (GitHub serves release assets from
/// its object storage).
pub const ALLOWED_REDIRECT_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub build_id: String,
    pub pub_date: String,
    pub url: String,
    pub size: Option<u64>,
    pub sha256: String,
    pub signature: String,
    pub min_macos: String,
}

impl Manifest {
    /// The DMG file name this manifest's version must be published under.
    pub fn file_name(&self) -> String {
        format!("Kimbo-Next_{}_aarch64.dmg", self.version)
    }
}

/// Parse and validate `next.json`. `dmg_prefix` is [`DMG_PREFIX`] outside tests.
pub fn parse_manifest(json: &[u8], dmg_prefix: &str) -> Result<Manifest, String> {
    let mut m: Manifest =
        serde_json::from_slice(json).map_err(|e| format!("next.json is not valid: {e}"))?;
    if parse_version(&m.version).is_none() {
        return Err(format!("bad version {:?}", m.version));
    }
    // The prefix pins scheme, host, repo and tag; the rest must be exactly
    // the file name for this version (no other path, query or fragment).
    match m.url.strip_prefix(dmg_prefix) {
        Some(rest) if rest == m.file_name() => {}
        _ => return Err(format!("url {:?} is not this release's DMG", m.url)),
    }
    if m.sha256.len() != 64 || !m.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("sha256 is not 64 hex digits".into());
    }
    m.sha256 = m.sha256.to_ascii_lowercase();
    if let Some(size) = m.size {
        if size == 0 || size >= MAX_SIZE {
            return Err(format!("size {size} is out of range"));
        }
    }
    m.signature = m.signature.trim().to_string();
    if m.signature.is_empty() {
        return Err("signature is missing".into());
    }
    Ok(m)
}

/// Dot-separated non-negative integers, nothing else ("0.1.4" yes, "v0.1.4",
/// "0.1.4-beta" and "" no).
pub fn parse_version(v: &str) -> Option<Vec<u64>> {
    v.split('.')
        .map(|seg| {
            if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                seg.parse().ok()
            }
        })
        .collect()
}

/// True only when both versions parse and `remote` is strictly greater.
/// Missing segments compare as 0.
pub fn is_newer(remote: &str, installed: &str) -> bool {
    let (Some(r), Some(i)) = (parse_version(remote), parse_version(installed)) else {
        return false;
    };
    for k in 0..r.len().max(i.len()) {
        let a = r.get(k).copied().unwrap_or(0);
        let b = i.get(k).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    false
}

/// Whether a download may follow a redirect to `url`.
pub fn redirect_allowed(url: &reqwest::Url, extra_hosts: &[String], allow_http: bool) -> bool {
    let scheme_ok = url.scheme() == "https" || (allow_http && url.scheme() == "http");
    let Some(host) = url.host_str() else {
        return false;
    };
    scheme_ok && (ALLOWED_REDIRECT_HOSTS.contains(&host) || extra_hosts.iter().any(|h| h == host))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn json(version: &str, url: &str, sha: &str, size: u64) -> Vec<u8> {
        serde_json::json!({
            "version": version,
            "build_id": "abc1234",
            "pub_date": "2026-12-15T10:00:00Z",
            "url": url,
            "size": size,
            "sha256": sha,
            "signature": "c2lnbmF0dXJl\n",
            "min_macos": "13.0",
        })
        .to_string()
        .into_bytes()
    }

    fn good_url() -> String {
        format!("{DMG_PREFIX}Kimbo-Next_0.1.4_aarch64.dmg")
    }

    fn rejects_url(url: &str) {
        let r = parse_manifest(&json("0.1.4", url, SHA, 43125760), DMG_PREFIX);
        assert!(r.is_err(), "accepted url {url}");
    }

    #[test]
    fn accepts_good_manifest() {
        let m = parse_manifest(&json("0.1.4", &good_url(), SHA, 43125760), DMG_PREFIX).unwrap();
        assert_eq!(m.version, "0.1.4");
        assert_eq!(m.url, good_url());
        assert_eq!(m.size, Some(43125760));
        assert_eq!(m.sha256, SHA);
        assert_eq!(m.build_id, "abc1234");
        assert_eq!(m.min_macos, "13.0");
        // release-next.sh's $(cat) trims, but a hand-edited file may not.
        assert_eq!(m.signature, "c2lnbmF0dXJl");
        assert_eq!(m.file_name(), "Kimbo-Next_0.1.4_aarch64.dmg");
    }

    #[test]
    fn accepts_manifest_without_size() {
        let mut v: serde_json::Value =
            serde_json::from_slice(&json("0.1.4", &good_url(), SHA, 1)).unwrap();
        v.as_object_mut().unwrap().remove("size");
        let m = parse_manifest(v.to_string().as_bytes(), DMG_PREFIX).unwrap();
        assert_eq!(m.size, None);
    }

    #[test]
    fn rejects_http_url() {
        rejects_url(
            "http://github.com/lucatescari/kimbo-terminal/releases/download/next/Kimbo-Next_0.1.4_aarch64.dmg",
        );
    }

    #[test]
    fn rejects_other_repo() {
        rejects_url(
            "https://github.com/someone/kimbo-terminal/releases/download/next/Kimbo-Next_0.1.4_aarch64.dmg",
        );
    }

    #[test]
    fn rejects_other_tag() {
        rejects_url(
            "https://github.com/lucatescari/kimbo-terminal/releases/download/unstable/Kimbo-Next_0.1.4_aarch64.dmg",
        );
        rejects_url(
            "https://github.com/lucatescari/kimbo-terminal/releases/download/next2/Kimbo-Next_0.1.4_aarch64.dmg",
        );
    }

    #[test]
    fn rejects_file_name_not_matching_version() {
        rejects_url(&format!("{DMG_PREFIX}Kimbo-Next_0.1.5_aarch64.dmg"));
        rejects_url(&format!("{DMG_PREFIX}../x.dmg"));
        rejects_url(&format!("{DMG_PREFIX}a/b.dmg"));
        rejects_url(&format!("{DMG_PREFIX}Kimbo-Next_0.1.4_aarch64.dmg?x=1"));
    }

    #[test]
    fn rejects_bad_sha_hex() {
        let short = &SHA[..63];
        let with_g = format!("{}g", &SHA[..63]);
        for sha in [short, with_g.as_str(), ""] {
            let r = parse_manifest(&json("0.1.4", &good_url(), sha, 43125760), DMG_PREFIX);
            assert!(r.is_err(), "accepted sha {sha:?}");
        }
    }

    #[test]
    fn rejects_oversize() {
        let r = parse_manifest(&json("0.1.4", &good_url(), SHA, 1_000_000_000), DMG_PREFIX);
        assert!(r.is_err());
        let r = parse_manifest(&json("0.1.4", &good_url(), SHA, 0), DMG_PREFIX);
        assert!(r.is_err(), "a zero size is not a real DMG");
    }

    #[test]
    fn rejects_non_numeric_version() {
        for v in ["0.1.4-beta", "v0.1.4", "", "0..4", "0.1.4."] {
            let url = format!("{DMG_PREFIX}Kimbo-Next_{v}_aarch64.dmg");
            let r = parse_manifest(&json(v, &url, SHA, 43125760), DMG_PREFIX);
            assert!(r.is_err(), "accepted version {v:?}");
            assert_eq!(parse_version(v), None, "parsed {v:?}");
        }
        assert_eq!(parse_version("0.1.4"), Some(vec![0, 1, 4]));
    }

    #[test]
    fn rejects_missing_signature() {
        let mut v: serde_json::Value =
            serde_json::from_slice(&json("0.1.4", &good_url(), SHA, 1)).unwrap();
        v["signature"] = serde_json::Value::String("  \n".into());
        assert!(parse_manifest(v.to_string().as_bytes(), DMG_PREFIX).is_err());
        assert!(parse_manifest(b"not json", DMG_PREFIX).is_err());
    }

    #[test]
    fn is_newer_compares_numerically() {
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(!is_newer("0.1.4", "0.1.4"));
        assert!(!is_newer("0.1", "0.1.0"));
        assert!(!is_newer("0.1.3", "0.1.4"));
        assert!(is_newer("0.1.0.1", "0.1"));
    }

    #[test]
    fn is_newer_is_false_for_unparseable() {
        assert!(!is_newer("0.1.5", "weird"));
        assert!(!is_newer("x", "0.1.4"));
    }

    #[test]
    fn redirect_allowlist() {
        let ok = |s: &str| redirect_allowed(&reqwest::Url::parse(s).unwrap(), &[], false);
        assert!(ok("https://github.com/x"));
        assert!(ok("https://objects.githubusercontent.com/x"));
        assert!(ok("https://release-assets.githubusercontent.com/x"));
        assert!(!ok("http://github.com/x"));
        assert!(!ok("https://evil.com/x"));
        assert!(!ok("https://github.com.evil.com/x"));
        assert!(!ok("https://evilgithub.com/x"));

        let local = reqwest::Url::parse("http://127.0.0.1:8080/x").unwrap();
        assert!(!redirect_allowed(&local, &[], true));
        assert!(!redirect_allowed(&local, &["127.0.0.1".into()], false));
        assert!(redirect_allowed(&local, &["127.0.0.1".into()], true));
    }
}
