//! Checking a downloaded artifact before anything is installed: sha256 when
//! the manifest has one, the minisign signature always, then the Apple code
//! signature. Any failure deletes the file.

use super::manifest::{ArtifactKind, Release};
use super::UpdateError;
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

/// Verify `path` against `release`. The file is read back from disk, so
/// what is checked is what will be installed. `pubkey_b64` is base64 of the
/// minisign public key file ([`super::UPDATER_PUBKEY`] in production).
/// `apple_check` is [`apple_check_production`] in the app; tests pass their
/// own. On any failure the file is deleted.
pub fn verify(
    path: &Path,
    release: &Release,
    pubkey_b64: &str,
    apple_check: fn(&Path) -> Result<(), String>,
) -> Result<(), UpdateError> {
    let mut guard = FileGuard(Some(path.to_path_buf()));
    check_file(path, release, pubkey_b64).map_err(UpdateError::Verify)?;
    apple_check(path).map_err(UpdateError::Verify)?;
    guard.0 = None;
    Ok(())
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

    fn copy_to_temp(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-verify-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Kimbo-Next_0.1.4_aarch64.dmg");
        std::fs::copy(fixture("payload.bin"), &path).unwrap();
        path
    }

    fn pubkey() -> String {
        std::fs::read_to_string(fixture("test.key.pub")).unwrap()
    }

    const SHA: &str = "514e6fe771e0d52bd4cf993547ae46ec24d9804655b410161dd55a38eb03133e";

    #[test]
    fn good_file_verifies_and_stays() {
        let path = copy_to_temp("good");
        let r = verify(&path, &release("payload.sig", Some(SHA)), &pubkey(), |_| {
            Ok(())
        });
        assert_eq!(r, Ok(()));
        assert!(path.exists());
    }

    #[test]
    fn wrong_sha_deletes_even_with_a_good_signature() {
        let path = copy_to_temp("sha");
        let r = verify(
            &path,
            &release("payload.sig", Some(&"0".repeat(64))),
            &pubkey(),
            |_| Ok(()),
        );
        assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
        assert!(!path.exists());
    }

    #[test]
    fn release_key_does_not_verify_test_signatures() {
        let path = copy_to_temp("relkey");
        let r = verify(
            &path,
            &release("payload.sig", None),
            super::super::UPDATER_PUBKEY,
            |_| Ok(()),
        );
        assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
        assert!(!path.exists());
    }

    #[test]
    fn signature_for_another_name_is_refused() {
        let path = copy_to_temp("name");
        let mut rel = release("payload.sig", None);
        rel.url = rel.url.replace("0.1.4", "0.1.5");
        let r = verify(&path, &rel, &pubkey(), |_| Ok(()));
        assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
        assert!(!path.exists());
    }
}
