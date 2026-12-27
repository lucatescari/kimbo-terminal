//! Signs Kimbo's update tarball the way the updaters expect, and makes
//! throwaway keys for dry runs. The files match Kimbo 1's `tauri signer`:
//! minisign's key and signature, each base64-encoded as one line.
//!
//! sign-update sign <key> <file> <version>   (password in KIMBO_UPDATER_KEY_PASSWORD)
//! sign-update generate <key-out> <password>  (writes <key-out> and <key-out>.pub)
//! sign-update verify <pubkey> <file>        (checks <file>.sig, as the app does)
//!
//! `sign` writes `<file>.sig`. Its trusted comment binds the file name and
//! the version, `timestamp:<secs>\tfile:<name>\tversion:<version>`, which
//! the updaters check against the manifest's version.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use minisign::{KeyAlgorithm, KeyPair, SecretKeyBox};

const UNTRUSTED: &str = "signature from tauri secret key";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["sign", key, file, version] => sign(Path::new(key), Path::new(file), version),
        ["generate", out, password] => generate(Path::new(out), password),
        ["verify", pubkey, file] => verify(Path::new(pubkey), Path::new(file)),
        _ => Err("usage: sign-update sign <key> <file> <version> | generate <key-out> <password> | verify <pubkey> <file>".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("sign-update: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Decodes a base64 line (a key or a signature) to its text.
fn decode_key(raw: &str) -> Result<String, String> {
    let bytes = STANDARD
        .decode(raw.trim())
        .map_err(|e| format!("the key is not base64: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "the key is not text".into())
}

fn sign(key: &Path, file: &Path, version: &str) -> Result<(), String> {
    let password = std::env::var("KIMBO_UPDATER_KEY_PASSWORD")
        .map_err(|_| "KIMBO_UPDATER_KEY_PASSWORD is not set")?;
    let raw = fs::read_to_string(key).map_err(|e| format!("{}: {e}", key.display()))?;
    let sk = SecretKeyBox::from_string(&decode_key(&raw)?)
        .and_then(|b| b.into_secret_key(Some(password)))
        .map_err(|e| format!("cannot open the key: {e}"))?;
    let data = fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the file has no name")?;
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let trusted = format!("timestamp:{secs}\tfile:{name}\tversion:{version}");
    let signature = minisign::sign(
        None,
        &sk,
        Cursor::new(data),
        Some(&trusted),
        Some(UNTRUSTED),
    )
    .map_err(|e| format!("signing failed: {e}"))?;
    let out = format!("{}.sig", file.display());
    fs::write(&out, STANDARD.encode(signature.to_string())).map_err(|e| format!("{out}: {e}"))
}

fn generate(out: &Path, password: &str) -> Result<(), String> {
    // Not the default: the updaters only read Ed25519 keys and signatures.
    let kp = KeyPair::generate_encrypted_keypair(KeyAlgorithm::Ed25519, Some(password.to_string()))
        .map_err(|e| format!("cannot make a key: {e}"))?;
    let sk = kp.sk.to_box(None).map_err(|e| e.to_string())?.to_string();
    let pk = kp.pk.to_box().map_err(|e| e.to_string())?.to_string();
    fs::write(out, STANDARD.encode(sk)).map_err(|e| format!("{}: {e}", out.display()))?;
    let pub_path = format!("{}.pub", out.display());
    fs::write(&pub_path, STANDARD.encode(pk)).map_err(|e| format!("{pub_path}: {e}"))
}

/// Checks `<file>.sig` with the public key in `pubkey` (a file holding the
/// base64 line), with minisign-verify, the crate the app's updater uses,
/// and prints the trusted comment.
fn verify(pubkey: &Path, file: &Path) -> Result<(), String> {
    let raw = fs::read_to_string(pubkey).map_err(|e| format!("{}: {e}", pubkey.display()))?;
    let pk = minisign_verify::PublicKey::decode(&decode_key(&raw)?)
        .map_err(|e| format!("cannot read the public key: {e}"))?;
    let sig_path = format!("{}.sig", file.display());
    let sig_raw = fs::read_to_string(&sig_path).map_err(|e| format!("{sig_path}: {e}"))?;
    let sig = minisign_verify::Signature::decode(&decode_key(&sig_raw)?)
        .map_err(|e| format!("cannot read the signature: {e}"))?;
    let data = fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    pk.verify(&data, &sig, false)
        .map_err(|e| format!("the signature does not verify: {e}"))?;
    println!("{}", sig.trusted_comment());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key made by `generate` signs a file that `verify` accepts, with
    /// the file name and version in the trusted comment, and a changed
    /// file or another key fails.
    #[test]
    fn sign_then_verify_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("k.key");
        generate(&key, "pw").unwrap();
        let file = dir.path().join("Kimbo.app.tar.gz");
        fs::write(&file, b"kimbo bytes").unwrap();
        std::env::set_var("KIMBO_UPDATER_KEY_PASSWORD", "pw");
        sign(&key, &file, "2.0.0").unwrap();
        let pubkey = dir.path().join("k.key.pub");
        verify(&pubkey, &file).unwrap();
        let sig = decode_key(&fs::read_to_string(dir.path().join("Kimbo.app.tar.gz.sig")).unwrap())
            .unwrap();
        assert!(
            sig.starts_with(&format!("untrusted comment: {UNTRUSTED}\n")),
            "{sig}"
        );
        assert!(
            sig.contains("\tfile:Kimbo.app.tar.gz\tversion:2.0.0\n"),
            "{sig}"
        );

        fs::write(&file, b"kimbo bytes, changed").unwrap();
        assert!(verify(&pubkey, &file).is_err(), "a changed file verifies");

        fs::write(&file, b"kimbo bytes").unwrap();
        let other = dir.path().join("other.key");
        generate(&other, "pw").unwrap();
        assert!(
            verify(&dir.path().join("other.key.pub"), &file).is_err(),
            "another key verifies"
        );
    }

    /// The release key in packaging/updater.pub reads as a public key.
    #[test]
    fn the_release_pubkey_decodes() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/updater.pub");
        let text = decode_key(&fs::read_to_string(path).unwrap()).unwrap();
        minisign_verify::PublicKey::decode(&text).unwrap();
    }
}
