//! Checking a downloaded artifact before anything is installed: sha256 when
//! the manifest has one, the minisign signature always, then the Apple code
//! signature. Any failure deletes the file.
//!
//! The types carry the state: [`super::download::download`] gives an
//! [`Unverified`] file (named `<file>.unverified`), and only [`verify`]
//! makes a [`Verified`] one, under the published name.

use super::manifest::{ArtifactKind, Release};
use super::{UpdateError, UPDATER_PUBKEY};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Deletes the file when dropped, unless disarmed.
struct FileGuard(Option<PathBuf>);

impl Drop for FileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// A downloaded artifact nothing has checked yet. Only the download makes
/// one; only [`verify`] consumes it.
#[derive(Debug, PartialEq, Eq)]
pub struct Unverified(PathBuf);

impl Unverified {
    pub(super) fn new(path: PathBuf) -> Unverified {
        Unverified(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// An artifact that passed every check, under its published name. Only
/// [`verify`] (and the tests' [`verify_with`]) makes one.
#[derive(Debug, PartialEq, Eq)]
pub struct Verified(PathBuf);

impl Verified {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Verify `file` against `release` with the release key
/// ([`UPDATER_PUBKEY`]) and the Developer ID check
/// ([`apple_check_production`]). Shells out: never on the UI thread.
///
/// A Tauri `.app.tar.gz` carries no code signature of its own (`codesign`
/// refuses any tarball: "code object is not signed at all"), so for one
/// the Apple check runs on the extracted app instead, in
/// `crossover::bundle_swap::stage`, before anything is swapped.
pub fn verify(file: Unverified, release: &Release) -> Result<Verified, UpdateError> {
    verify_with(file, release, UPDATER_PUBKEY, apple_check_for(release.kind))
}

/// The Apple check [`verify`] runs on the downloaded file itself:
/// [`apple_check_production`] for a DMG, none for a tarball (checked once
/// extracted).
pub fn apple_check_for(kind: ArtifactKind) -> fn(&Path) -> Result<(), String> {
    match kind {
        ArtifactKind::Dmg => apple_check_production,
        ArtifactKind::AppTarGz => checked_after_extracting,
    }
}

/// A tarball's Apple check happens on the extracted app.
fn checked_after_extracting(_: &Path) -> Result<(), String> {
    Ok(())
}

/// [`verify`] with the key and the Apple check given. For tests only (their
/// fixtures are signed with a test key and are not Apple signed); the app
/// calls [`verify`].
///
/// The file is read back from disk, so what is checked is what will be
/// installed. `pubkey_b64` is base64 of the minisign public key file. Every
/// check runs on the `.unverified` file; only when all pass is it renamed
/// to the release's file name. On any failure the file is deleted.
#[doc(hidden)]
pub fn verify_with(
    file: Unverified,
    release: &Release,
    pubkey_b64: &str,
    apple_check: fn(&Path) -> Result<(), String>,
) -> Result<Verified, UpdateError> {
    let path = file.0;
    let mut guard = FileGuard(Some(path.clone()));
    check_file(&path, release, pubkey_b64).map_err(UpdateError::Verify)?;
    apple_check(&path).map_err(UpdateError::Verify)?;
    let name = release
        .file_name()
        .ok_or_else(|| UpdateError::Manifest(format!("no file name in {:?}", release.url)))?;
    let done = path.with_file_name(name);
    std::fs::rename(&path, &done).map_err(|e| UpdateError::Disk(e.to_string()))?;
    guard.0 = None;
    Ok(Verified(done))
}

fn check_file(path: &Path, release: &Release, pubkey_b64: &str) -> Result<(), String> {
    let key_text = base64::engine::general_purpose::STANDARD
        .decode(pubkey_b64.trim())
        .map_err(|e| format!("public key is not base64: {e}"))?;
    let key_text = String::from_utf8(key_text).map_err(|_| "public key is not text")?;
    let key = minisign_verify::PublicKey::decode(&key_text)
        .map_err(|e| format!("bad public key: {e}"))?;
    let sig = minisign_verify::Signature::decode(&release.signature)
        .map_err(|e| format!("bad signature: {e}"))?;
    let mut verifier = key
        .verify_stream(&sig)
        .map_err(|e| format!("signature check failed: {e}"))?;

    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        verifier.update(&buf[..n]);
    }
    if let Some(want) = &release.sha256 {
        let got: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !got.eq_ignore_ascii_case(want) {
            return Err(format!("sha256 {got} does not match the manifest's {want}"));
        }
    }
    verifier
        .finalize()
        .map_err(|e| format!("signature check failed: {e}"))?;
    // Only now is the trusted comment trustworthy: finalize() checked the
    // global signature that covers it. A Kimbo Next DMG is signed under its
    // published name (`file:<name>`), so a genuine signature for another
    // release is refused. Tauri tarballs are signed before the release
    // script renames them, so their name is not checked (as the Tauri
    // updater does not).
    if release.kind == ArtifactKind::Dmg {
        let name = release.file_name().unwrap_or_default();
        let want = format!("file:{name}");
        if !sig.trusted_comment().split('\t').any(|f| f == want) {
            return Err(format!(
                "the signature is for another file, not {name} ({})",
                sig.trusted_comment()
            ));
        }
    }
    Ok(())
}

/// The running app's `.app` bundle, if it runs from one.
fn own_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

fn team_id_of(path: &Path) -> Option<String> {
    let out = std::process::Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let id = text
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))?
        .trim()
        .to_string();
    // Team IDs are 10 upper-case alphanumerics; "not set" means ad hoc. The
    // check also keeps anything odd out of the requirement string below.
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(id)
}

/// A Developer ID signature by `team`: Apple's root, the Developer ID
/// intermediate and a Developer ID Application leaf with the Team ID in the
/// leaf's OU (the markers Apple's own designated requirements use).
fn apple_requirement(team: &str) -> String {
    format!(
        "anchor apple generic \
         and certificate 1[field.1.2.840.113635.100.6.2.6] \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] \
         and certificate leaf[subject.OU] = \"{team}\""
    )
}

/// `codesign --verify --deep --strict` with the requirement that the Team ID
/// equals the running app's. For a DMG or an extracted `.app`; a tarball has
/// to be extracted first. Shells out: never call it on the UI thread.
pub fn apple_check_production(path: &Path) -> Result<(), String> {
    let team = own_app_bundle()
        .and_then(|app| team_id_of(&app))
        .ok_or_else(|| "this build is not signed with a Developer ID".to_string())?;
    let out = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(format!("-R={}", apple_requirement(&team)))
        .arg(path)
        .output()
        .map_err(|e| format!("couldn't run codesign: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "code signature check failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tarball's Apple check runs after extracting: on the tarball
    /// itself it would always fail, so no update from today's latest.json
    /// could ever install. A DMG is checked as downloaded.
    #[test]
    fn tarballs_are_apple_checked_after_extracting() {
        let dir = std::env::temp_dir().join(format!("kimbo-next-tgz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tgz = dir.join("Kimbo_2.0.1_aarch64.app.tar.gz");
        std::fs::write(&tgz, b"\x1f\x8b not signed").unwrap();
        assert_eq!(apple_check_for(ArtifactKind::AppTarGz)(&tgz), Ok(()));
        assert!(
            apple_check_for(ArtifactKind::Dmg)(&tgz).is_err(),
            "a DMG's check runs on the file itself"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/updater")
            .join(name)
    }

    fn release(sig_file: &str, sha: Option<&str>) -> Release {
        let b64 = std::fs::read_to_string(fixture(sig_file)).unwrap();
        let sig = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .unwrap();
        Release {
            version: "0.1.4".into(),
            build_id: None,
            url: "https://github.com/lucatescari/kimbo-terminal/releases/download/next/Kimbo-Next_0.1.4_aarch64.dmg".into(),
            size: None,
            sha256: sha.map(str::to_string),
            signature: String::from_utf8(sig).unwrap(),
            notes: None,
            kind: ArtifactKind::Dmg,
        }
    }

    fn copy_to_temp(tag: &str) -> Unverified {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-verify-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Kimbo-Next_0.1.4_aarch64.dmg.unverified");
        std::fs::copy(fixture("payload.bin"), &path).unwrap();
        Unverified::new(path)
    }

    fn pubkey() -> String {
        std::fs::read_to_string(fixture("test.key.pub")).unwrap()
    }

    const SHA: &str = "514e6fe771e0d52bd4cf993547ae46ec24d9804655b410161dd55a38eb03133e";

    #[test]
    fn good_file_verifies_and_gets_its_name() {
        let file = copy_to_temp("good");
        let unverified = file.path().to_path_buf();
        let r = verify_with(file, &release("payload.sig", Some(SHA)), &pubkey(), |_| {
            Ok(())
        });
        let verified = r.expect("verifies");
        assert_eq!(
            verified.path(),
            unverified.with_file_name("Kimbo-Next_0.1.4_aarch64.dmg")
        );
        assert!(verified.path().exists());
        assert!(!unverified.exists());
    }

    #[test]
    fn wrong_sha_deletes_even_with_a_good_signature() {
        let file = copy_to_temp("sha");
        let path = file.path().to_path_buf();
        let r = verify_with(
            file,
            &release("payload.sig", Some(&"0".repeat(64))),
            &pubkey(),
            |_| Ok(()),
        );
        assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
        assert!(!path.exists());
    }

    #[test]
    fn production_verify_uses_the_release_key() {
        // The production entry point: the release key refuses a test
        // signature (before the Apple check would run).
        let file = copy_to_temp("relkey");
        let path = file.path().to_path_buf();
        let r = verify(file, &release("payload.sig", None));
        assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
        assert!(!path.exists());
    }

    #[test]
    fn signature_for_another_name_is_refused() {
        let file = copy_to_temp("name");
        let path = file.path().to_path_buf();
        let mut rel = release("payload.sig", None);
        rel.url = rel.url.replace("0.1.4", "0.1.5");
        let r = verify_with(file, &rel, &pubkey(), |_| Ok(()));
        assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
        assert!(!path.exists());
    }
}
