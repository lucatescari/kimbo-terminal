use super::manifest::{
    is_newer, is_newer_allow_downgrade, parse_next_json, parse_tauri_latest, ArtifactKind,
};
use super::*;
use base64::Engine;

const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const NEXT_DMG: &str = "https://github.com/lucatescari/kimbo-terminal/releases/download/next/Kimbo-Next_0.1.4_aarch64.dmg";

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s)
}

const SIG_TEXT: &str =
    "untrusted comment: signature\nRUQ=\ntrusted comment: timestamp:1\tfile:x\nAA==\n";

fn next_json(url: &str, sha: &str, size: u64) -> Vec<u8> {
    serde_json::json!({
        "version": "0.1.4",
        "build_id": "abc1234",
        "pub_date": "2026-12-15T10:00:00Z",
        "url": url,
        "size": size,
        "sha256": sha,
        "signature": b64(SIG_TEXT),
        "min_macos": "13.0",
    })
    .to_string()
    .into_bytes()
}

fn tauri_json(version: &str, platform: &str, url: &str) -> Vec<u8> {
    serde_json::json!({
        "version": version,
        "notes": "Fixes things.",
        "pub_date": "2026-12-15T10:00:00Z",
        "platforms": { platform: { "signature": b64(SIG_TEXT), "url": url } },
    })
    .to_string()
    .into_bytes()
}

#[test]
fn pubkey_matches_todays_app() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src-tauri/tauri.conf.json");
    let conf: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let key = conf["plugins"]["updater"]["pubkey"].as_str().unwrap();
    assert_eq!(key, UPDATER_PUBKEY);
}

#[test]
fn manifests_parse_and_validate() {
    let r = parse_next_json(&next_json(NEXT_DMG, SHA, 43_125_760)).unwrap();
    assert_eq!(r.version, "0.1.4");
    assert_eq!(r.build_id.as_deref(), Some("abc1234"));
    assert_eq!(r.url, NEXT_DMG);
    assert_eq!(r.size, Some(43_125_760));
    assert_eq!(r.sha256.as_deref(), Some(SHA));
    assert_eq!(r.signature, SIG_TEXT, "the .sig text, decoded");
    assert_eq!(r.kind, ArtifactKind::Dmg);

    for bad_url in [
        "http://github.com/lucatescari/kimbo-terminal/releases/download/next/Kimbo-Next_0.1.4_aarch64.dmg",
        "https://github.com/someone/kimbo-terminal/releases/download/next/Kimbo-Next_0.1.4_aarch64.dmg",
        "https://github.com/lucatescari/kimbo-terminal/releases/download/unstable/Kimbo-Next_0.1.4_aarch64.dmg",
        "https://github.com/lucatescari/kimbo-terminal/releases/download/next/Kimbo-Next_0.1.4_aarch64.zip",
        "https://github.com/lucatescari/kimbo-terminal/releases/download/next/../x/Kimbo-Next_0.1.4_aarch64.dmg",
    ] {
        assert!(
            parse_next_json(&next_json(bad_url, SHA, 1000)).is_err(),
            "accepted {bad_url}"
        );
    }
    assert!(
        parse_next_json(&next_json(NEXT_DMG, "xyz", 1000)).is_err(),
        "bad hex"
    );
    let not_hex = "g".repeat(64);
    assert!(parse_next_json(&next_json(NEXT_DMG, &not_hex, 1000)).is_err());
    assert!(
        parse_next_json(&next_json(NEXT_DMG, SHA, 1_000_000_000)).is_err(),
        "oversize"
    );
    assert!(parse_next_json(b"not json").is_err());

    let url = "https://github.com/lucatescari/kimbo-terminal/releases/download/v1.3.0/Kimbo_1.3.0_aarch64.app.tar.gz";
    let r = parse_tauri_latest(
        &tauri_json("v1.3.0", "darwin-aarch64", url),
        "darwin-aarch64",
    )
    .unwrap();
    assert_eq!(r.version, "1.3.0");
    assert_eq!(r.kind, ArtifactKind::AppTarGz);
    assert_eq!(r.url, url);
    assert_eq!(r.signature, SIG_TEXT);
    assert_eq!(r.notes.as_deref(), Some("Fixes things."));
    assert_eq!(r.sha256, None);
    assert!(
        parse_tauri_latest(&tauri_json("1.3.0", "darwin-x86_64", url), "darwin-aarch64").is_err(),
        "missing platform"
    );
    let other = "https://example.com/lucatescari/kimbo-terminal/releases/Kimbo.app.tar.gz";
    assert!(parse_tauri_latest(
        &tauri_json("1.3.0", "darwin-aarch64", other),
        "darwin-aarch64"
    )
    .is_err());
    let unstable = "https://github.com/lucatescari/kimbo-terminal/releases/download/unstable/Kimbo_1.3.0-unstable.4_aarch64.app.tar.gz";
    let r = parse_tauri_latest(
        &tauri_json("1.3.0-unstable.4", "darwin-aarch64", unstable),
        "darwin-aarch64",
    )
    .unwrap();
    assert_eq!(r.version, "1.3.0-unstable.4");
}

#[test]
fn version_order() {
    assert!(is_newer("0.1.10", "0.1.9"));
    assert!(!is_newer("0.1.9", "0.1.10"));
    assert!(is_newer("1.3.0", "1.3.0-unstable.4"));
    assert!(!is_newer("1.3.0-unstable.4", "1.3.0"));
    assert!(is_newer("1.3.0-unstable.1", "1.2.9"));
    assert!(is_newer("1.2.9-unstable.2", "1.2.9-unstable.1"));
    assert!(is_newer("1.2.9-unstable.10", "1.2.9-unstable.9"));
    assert!(!is_newer("1.2.9", "1.2.9"));
    assert!(!is_newer("garbage", "1.2.9"));
    // Reinstall: anything different is offered, the same version is not.
    assert!(is_newer_allow_downgrade("1.2.8", "1.2.9"));
    assert!(!is_newer_allow_downgrade("1.2.9", "1.2.9"));
}

#[test]
fn channels_and_copy() {
    assert_eq!(Channel::from_config("unstable"), Channel::Unstable);
    assert_eq!(Channel::from_config("stable"), Channel::Stable);
    assert_eq!(Channel::from_config("nightly"), Channel::Stable);
    assert_eq!(Channel::Next.manifest_url(), NEXT_MANIFEST);
    assert_eq!(Channel::Stable.manifest_url(), STABLE_MANIFEST);
    assert_eq!(Channel::Unstable.page_url(), UNSTABLE_PAGE);
    assert_eq!(
        UpdateError::Network("reset".into()).user_text(),
        "The download stopped. Check your connection and try again."
    );
    assert_eq!(
        UpdateError::Verify("sha".into()).user_text(),
        "The download didn't pass its safety check, so Kimbo deleted it. Try again later."
    );
    assert_eq!(
        UpdateError::Disk("disk full".into()).user_text(),
        "Couldn't save the download: disk full."
    );
    let bundle = if cfg!(feature = "crossover") {
        "com.kimbo.terminal"
    } else {
        "com.kimbo.terminal.next"
    };
    assert_eq!(
        cache_dir_in(std::path::Path::new("/Users/x")),
        std::path::PathBuf::from(format!("/Users/x/Library/Caches/{bundle}/updates"))
    );
}
