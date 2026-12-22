use super::manifest::{is_newer, is_newer_allow_downgrade, parse_tauri_latest, refusal};
use super::*;
use base64::Engine;

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s)
}

const SIG_TEXT: &str =
    "untrusted comment: signature\nRUQ=\ntrusted comment: timestamp:1\tfile:x\nAA==\n";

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

/// The key file is one base64 line with nothing around it, and it decodes
/// to the minisign key the releases so far were signed with (Kimbo 1 and
/// every Kimbo 2 build check updates against this one key).
#[test]
fn pubkey_is_the_release_key() {
    assert_eq!(
        UPDATER_PUBKEY.trim(),
        UPDATER_PUBKEY,
        "no newline or spaces"
    );
    let text = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(UPDATER_PUBKEY)
            .unwrap(),
    )
    .unwrap();
    assert!(
        text.contains("minisign public key: 1F22AA2D349C2B60"),
        "{text}"
    );
    minisign_verify::PublicKey::decode(&text).expect("a minisign key");
}

#[test]
fn manifests_parse_and_validate() {
    let url = "https://github.com/lucatescari/kimbo-terminal/releases/download/v1.3.0/Kimbo_1.3.0_aarch64.app.tar.gz";
    let r = parse_tauri_latest(
        &tauri_json("v1.3.0", "darwin-aarch64", url),
        "darwin-aarch64",
    )
    .unwrap();
    assert_eq!(r.version, "1.3.0");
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
fn what_a_channel_may_not_bring() {
    use Channel::{Stable, Unstable};
    let refused = |v: &str, channel, reinstall| refusal(v, channel, reinstall).is_some();
    assert!(!refused("2.1.2", Stable, false));
    assert!(refused("2.1.2-unstable.1", Stable, false));
    assert!(!refused("2.1.2-unstable.1", Unstable, false));
    assert!(!refused("2.1.2", Unstable, false));
    assert!(!refused("2.0.0", Stable, true));
    assert!(refused("1.9.9", Stable, true));
    assert!(refused("2.0.0-unstable.9", Stable, true));
    assert!(refused("garbage", Unstable, false));
}

#[test]
fn channels_and_copy() {
    assert_eq!(Channel::from_config("unstable"), Channel::Unstable);
    assert_eq!(Channel::from_config("stable"), Channel::Stable);
    assert_eq!(Channel::from_config("nightly"), Channel::Stable);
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
    assert_eq!(Channel::Stable.bundle_id(), "com.kimbo.terminal");
    assert_eq!(Channel::Unstable.bundle_id(), "com.kimbo.terminal");
    assert_eq!(
        cache_dir_in(std::path::Path::new("/Users/x")),
        std::path::PathBuf::from("/Users/x/Library/Caches/com.kimbo.terminal/updates")
    );
}
