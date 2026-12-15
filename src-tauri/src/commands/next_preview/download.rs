//! Fetching the manifest and downloading, verifying and quarantining the DMG.

use super::manifest::{
    parse_manifest, redirect_allowed, Manifest, DMG_PREFIX, MANIFEST_URL, MAX_SIZE,
};
use super::{FailKind, Failure, NextPreviewEvent};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the manifest and DMG come from. Tests point this at a local server.
#[derive(Clone, Debug)]
pub struct Source {
    pub manifest_url: String,
    pub dmg_prefix: String,
    pub extra_redirect_hosts: Vec<String>,
    pub allow_http: bool,
}

impl Source {
    pub fn github() -> Source {
        Source {
            manifest_url: MANIFEST_URL.to_string(),
            dmg_prefix: DMG_PREFIX.to_string(),
            extra_redirect_hosts: Vec::new(),
            allow_http: false,
        }
    }
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A stalled transfer (no bytes for this long) counts as a network failure.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 10;
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const PROGRESS_STEP: u64 = 64 * 1024;

fn client(source: &Source) -> Result<reqwest::Client, String> {
    // reqwest is built with `rustls-no-provider`, like tauri-plugin-updater
    // (updater.rs:578): install ring once if nobody has yet.
    // rustls 0.23.48 deprecates the ring provider (no post-quantum key
    // exchange); the brief and the updater use it, and ring is already built.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let extra = source.extra_redirect_hosts.clone();
    let allow_http = source.allow_http;
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else if redirect_allowed(attempt.url(), &extra, allow_http) {
            attempt.follow()
        } else {
            let to = attempt.url().host_str().unwrap_or("?").to_string();
            attempt.error(format!("redirect to {to} is not allowed"))
        }
    });
    reqwest::Client::builder()
        .user_agent(concat!("Kimbo/", env!("CARGO_PKG_VERSION")))
        .https_only(!allow_http)
        .redirect(policy)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()
        .map_err(|e| format!("couldn't set up the connection: {e}"))
}

/// `Ok(None)` when no preview is published (404) or the manifest is invalid
/// (logged); `Err` on a network error or the 10 s timeout.
pub async fn fetch_manifest(source: &Source) -> Result<Option<Manifest>, String> {
    let client = client(source)?;
    let mut resp = client
        .get(&source.manifest_url)
        .timeout(MANIFEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| error_chain(&e))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("the server answered {}", resp.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| error_chain(&e))? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_MANIFEST_BYTES {
            log::warn!("next_preview: next.json is larger than {MAX_MANIFEST_BYTES} bytes");
            return Ok(None);
        }
    }
    match parse_manifest(&body, &source.dmg_prefix) {
        Ok(m) => Ok(Some(m)),
        Err(e) => {
            log::warn!("next_preview: ignoring invalid next.json: {e}");
            Ok(None)
        }
    }
}

/// reqwest's Display hides the cause ("error sending request"); include it.
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(cause) = src {
        s.push_str(": ");
        s.push_str(&cause.to_string());
        src = cause.source();
    }
    s
}

/// Deletes the file it points at when dropped, unless disarmed. This is what
/// removes a partial or unverified file on every failure path, and on cancel
/// (aborting the task drops the future, and with it this guard).
struct FileGuard(Option<PathBuf>);

impl FileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for FileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn disk(e: std::io::Error) -> Failure {
    Failure::new(FailKind::Disk, e.to_string())
}

fn network(detail: impl Into<String>) -> Failure {
    Failure::new(FailKind::Network, detail)
}

fn verify(detail: impl Into<String>) -> Failure {
    Failure::new(FailKind::Verify, detail)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Download `manifest.url` into `dir`, verify it and mark it quarantined.
/// On success the file is `dir/<file_name>`; on any failure nothing is left.
/// Emits `Progress` while streaming and `Verifying` before the checks.
pub async fn download_verified(
    source: &Source,
    manifest: &Manifest,
    dir: &Path,
    pubkey_b64: &str,
    apple_check: fn(&Path) -> Result<(), String>,
    on_event: &mut (dyn FnMut(NextPreviewEvent) + Send),
) -> Result<PathBuf, Failure> {
    let file_name = manifest.file_name();
    // Re-check what fetch_manifest checked, in case a caller built the
    // manifest some other way.
    if manifest.url.strip_prefix(&source.dmg_prefix) != Some(file_name.as_str()) {
        return Err(verify(format!(
            "{} is not this release's DMG",
            manifest.url
        )));
    }
    let cap = manifest.size.unwrap_or(MAX_SIZE).min(MAX_SIZE);

    let prepare_dir = dir.to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&prepare_dir)?;
        clean_old_dmgs(&prepare_dir);
        clean_stale(&prepare_dir);
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|e| disk(std::io::Error::other(e.to_string())))?
    .map_err(disk)?;
    let part = dir.join(format!("{file_name}.part"));
    let dmg = dir.join(&file_name);

    let client = client(source).map_err(network)?;
    let mut resp = client
        .get(&manifest.url)
        .send()
        .await
        .map_err(|e| network(error_chain(&e)))?;
    if !resp.status().is_success() {
        return Err(network(format!("the server answered {}", resp.status())));
    }
    let too_big = || {
        verify(format!(
            "The download is larger than the expected {cap} bytes."
        ))
    };
    if resp.content_length().is_some_and(|n| n > cap) {
        return Err(too_big());
    }
    let total = manifest.size.or(resp.content_length());

    let mut guard = FileGuard(None);
    let mut file = std::fs::File::create(&part).map_err(disk)?;
    guard.0 = Some(part.clone());
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut reported: u64 = 0;
    while let Some(chunk) = resp.chunk().await.map_err(|e| network(error_chain(&e)))? {
        downloaded += chunk.len() as u64;
        if downloaded > cap {
            return Err(too_big());
        }
        file.write_all(&chunk).map_err(disk)?;
        hasher.update(&chunk);
        if downloaded - reported >= PROGRESS_STEP {
            reported = downloaded;
            on_event(NextPreviewEvent::Progress { downloaded, total });
        }
    }
    if let Some(expected) = manifest.size {
        if downloaded != expected {
            return Err(network(format!(
                "The download ended after {downloaded} of {expected} bytes."
            )));
        }
    }
    if reported != downloaded {
        on_event(NextPreviewEvent::Progress { downloaded, total });
    }
    file.sync_all().map_err(disk)?;
    drop(file);

    on_event(NextPreviewEvent::Verifying);
    let got = hex(&hasher.finalize());
    if got != manifest.sha256.to_ascii_lowercase() {
        return Err(verify(format!(
            "sha256 {got} does not match the manifest's {}",
            manifest.sha256
        )));
    }
    {
        let (path, sig, key, name) = (
            part.clone(),
            manifest.signature.clone(),
            pubkey_b64.to_string(),
            file_name.clone(),
        );
        tauri::async_runtime::spawn_blocking(move || verify_minisign(&path, &sig, &key, &name))
            .await
            .map_err(|e| verify(e.to_string()))?
            .map_err(verify)?;
    }
    // codesign identifies a disk image by name, so the Apple check runs on
    // the final .dmg name; the guard still deletes it if the check fails.
    std::fs::rename(&part, &dmg).map_err(disk)?;
    guard.0 = Some(dmg.clone());
    {
        let path = dmg.clone();
        tauri::async_runtime::spawn_blocking(move || apple_check(&path))
            .await
            .map_err(|e| verify(e.to_string()))?
            .map_err(verify)?;
    }
    set_quarantine(&dmg).map_err(disk)?;
    guard.disarm();
    Ok(dmg)
}

/// Set `com.apple.quarantine` as a browser would, so Gatekeeper runs its
/// full first-launch check on the app copied out of this DMG.
fn set_quarantine(path: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let value = format!("0081;{secs:x};Kimbo;");
    let p = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let name = c"com.apple.quarantine";
    // SAFETY: both strings are NUL-terminated and outlive the call; value
    // points at `value.len()` readable bytes.
    let rc = unsafe {
        libc::setxattr(
            p.as_ptr(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Check `path` against a minisign signature and public key, both base64 as
/// in `tauri.conf.json` and `tauri signer sign` output. The file is read
/// back from disk, so what is verified is what will be opened. The signed
/// trusted comment must name `file_name` (`tauri signer` writes
/// `file:<name>`), so a genuine signature for another release (an older
/// preview, say) is refused.
pub fn verify_minisign(
    path: &Path,
    signature_b64: &str,
    pubkey_b64: &str,
    file_name: &str,
) -> Result<(), String> {
    let decode = |what: &str, s: &str| -> Result<String, String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(s.trim())
            .map_err(|e| format!("{what} is not base64: {e}"))?;
        String::from_utf8(bytes).map_err(|_| format!("{what} is not text"))
    };
    let key = minisign_verify::PublicKey::decode(&decode("public key", pubkey_b64)?)
        .map_err(|e| format!("bad public key: {e}"))?;
    let sig = minisign_verify::Signature::decode(&decode("signature", signature_b64)?)
        .map_err(|e| format!("bad signature: {e}"))?;
    let mut verifier = key
        .verify_stream(&sig)
        .map_err(|e| format!("signature check failed: {e}"))?;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        verifier.update(&buf[..n]);
    }
    verifier
        .finalize()
        .map_err(|e| format!("signature check failed: {e}"))?;
    // Only now is the trusted comment trustworthy: finalize() checked the
    // global signature that covers it.
    let want = format!("file:{file_name}");
    if sig.trusted_comment().split('\t').any(|field| field == want) {
        Ok(())
    } else {
        Err(format!(
            "the signature is for another file, not {file_name} ({})",
            sig.trusted_comment()
        ))
    }
}

fn remove_matching(dir: &Path, pred: impl Fn(&str) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if pred(&name.to_string_lossy()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Removes leftover `*.part` files only. Safe to run on every check (while
/// no download runs): it never touches a DMG the user may still be dragging
/// from (ruling F6).
pub fn clean_stale(dir: &Path) {
    remove_matching(dir, |n| n.ends_with(".part"));
}

/// Removes older `Kimbo-Next_*.dmg` files. Runs when a new download starts.
pub fn clean_old_dmgs(dir: &Path) {
    remove_matching(dir, |n| n.starts_with("Kimbo-Next_") && n.ends_with(".dmg"));
}

/// The running Kimbo's `.app` bundle, if it runs from one.
fn own_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

fn team_id_of(app: &Path) -> Option<String> {
    let out = std::process::Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(app)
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

/// Code requirement for a Developer ID signature by `team`: Apple's root,
/// the Developer ID intermediate (6.2.6) and a Developer ID Application
/// leaf (6.1.13), with the Team ID in the leaf's OU. The same markers
/// Apple's own designated requirements use for Developer ID.
fn apple_requirement(team: &str) -> String {
    format!(
        "anchor apple generic \
         and certificate 1[field.1.2.840.113635.100.6.2.6] \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] \
         and certificate leaf[subject.OU] = \"{team}\""
    )
}

/// The running Kimbo's Team ID, or None for an unsigned or ad hoc build.
pub fn own_team_id() -> Option<String> {
    own_app_bundle().and_then(|app| team_id_of(&app))
}

/// The DMG must carry a valid Developer ID signature from the same Team as
/// the running Kimbo.
pub fn apple_check_production(dmg: &Path) -> Result<(), String> {
    let team = own_team_id().ok_or_else(|| "this Kimbo build is not signed".to_string())?;
    let out = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(format!("-R={}", apple_requirement(&team)))
        .arg(dmg)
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

/// `~/Library/Caches/com.kimbo.terminal/kimbo-next`.
pub fn cache_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("com.kimbo.terminal").join("kimbo-next"))
}

/// A local HTTP/1.1 server for tests. No real network is ever used.
#[cfg(test)]
pub(crate) mod testkit {
    use super::super::manifest::Manifest;
    use super::Source;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::time::Duration;

    pub const PAYLOAD_LEN: u64 = 262_144;
    pub const DMG: &str = "Kimbo-Next_0.1.4_aarch64.dmg";

    #[derive(Clone, Copy, Debug)]
    pub enum Mode {
        Good,
        Tamper,
        Disconnect,
        Extra,
        /// 302 to the same payload on `localhost`: reachable, but not in
        /// the test source's allowlist (which has only 127.0.0.1).
        RedirectLocal,
        Slow,
    }

    pub fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/next-preview")
            .join(name)
    }

    fn read_fixture(name: &str) -> String {
        std::fs::read_to_string(fixture(name))
            .unwrap()
            .trim()
            .to_string()
    }

    pub fn payload() -> Vec<u8> {
        std::fs::read(fixture("payload.bin")).unwrap()
    }

    pub fn pubkey() -> String {
        read_fixture("test.pub")
    }

    pub fn other_signature() -> String {
        read_fixture("other.bin.sig")
    }

    /// The genuine payload, correctly signed, but as Kimbo-Next_0.1.3.
    pub fn misnamed_signature() -> String {
        read_fixture("misnamed.sig")
    }

    pub struct Server {
        pub port: u16,
    }

    impl Server {
        pub fn start(mode: Mode) -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    std::thread::spawn(move || handle(stream, mode, port));
                }
            });
            Server { port }
        }

        pub fn base(&self) -> String {
            format!("http://127.0.0.1:{}/", self.port)
        }

        pub fn source(&self) -> Source {
            Source {
                manifest_url: format!("{}next.json", self.base()),
                dmg_prefix: self.base(),
                extra_redirect_hosts: vec!["127.0.0.1".into()],
                allow_http: true,
            }
        }

        pub fn source_for(&self, manifest_path: &str) -> Source {
            Source {
                manifest_url: format!("{}{manifest_path}", self.base()),
                ..self.source()
            }
        }

        pub fn manifest(&self) -> Manifest {
            manifest_for(port_base(self.port))
        }
    }

    fn port_base(port: u16) -> String {
        format!("http://127.0.0.1:{port}/")
    }

    fn manifest_for(base: String) -> Manifest {
        let sha: String = Sha256::digest(payload())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Manifest {
            version: "0.1.4".into(),
            build_id: "abc1234".into(),
            pub_date: "2026-12-15T10:00:00Z".into(),
            url: format!("{base}{DMG}"),
            size: Some(PAYLOAD_LEN),
            sha256: sha,
            signature: read_fixture("payload.bin.sig"),
            min_macos: "13.0".into(),
        }
    }

    fn manifest_json(m: &Manifest) -> String {
        serde_json::json!({
            "version": m.version, "build_id": m.build_id, "pub_date": m.pub_date,
            "url": m.url, "size": m.size, "sha256": m.sha256,
            "signature": m.signature, "min_macos": m.min_macos,
        })
        .to_string()
    }

    fn respond(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    }

    fn handle(mut stream: TcpStream, mode: Mode, port: u16) {
        let mut req = Vec::new();
        let mut buf = [0u8; 1024];
        while !req.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => req.extend_from_slice(&buf[..n]),
            }
        }
        let text = String::from_utf8_lossy(&req);
        let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
        let manifest = manifest_for(port_base(port));
        match path.as_str() {
            "/next.json" => respond(
                &mut stream,
                "200 OK",
                "",
                manifest_json(&manifest).as_bytes(),
            ),
            "/bad.json" => {
                let mut bad = manifest.clone();
                bad.sha256 = "not-hex".into();
                respond(&mut stream, "200 OK", "", manifest_json(&bad).as_bytes())
            }
            p if p == format!("/{DMG}") => serve_dmg(&mut stream, mode, port),
            "/real.dmg" => serve_dmg(&mut stream, Mode::Good, port),
            _ => respond(&mut stream, "404 Not Found", "", b"not found"),
        }
    }

    fn serve_dmg(stream: &mut TcpStream, mode: Mode, port: u16) {
        let mut body = payload();
        match mode {
            Mode::Good => respond(stream, "200 OK", "", &body),
            Mode::Tamper => {
                body[1000] ^= 0xff;
                respond(stream, "200 OK", "", &body)
            }
            Mode::Extra => {
                body.push(0);
                respond(stream, "200 OK", "", &body)
            }
            Mode::Disconnect => {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body[..100_000]);
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            Mode::RedirectLocal => respond(
                stream,
                "302 Found",
                &format!("Location: http://localhost:{port}/real.dmg\r\n"),
                b"",
            ),
            Mode::Slow => {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if stream.write_all(head.as_bytes()).is_err() {
                    return;
                }
                for chunk in body.chunks(16 * 1024) {
                    if stream.write_all(chunk).is_err() || stream.flush().is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::*;
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn ok_check(_: &Path) -> Result<(), String> {
        Ok(())
    }

    fn team_check(_: &Path) -> Result<(), String> {
        Err("team".into())
    }

    fn run(
        server: &Server,
        manifest: &Manifest,
        dir: &Path,
        check: fn(&Path) -> Result<(), String>,
    ) -> (Result<PathBuf, Failure>, Vec<NextPreviewEvent>) {
        let mut events = Vec::new();
        let mut on_event = |e: NextPreviewEvent| events.push(e);
        let r = tauri::async_runtime::block_on(download_verified(
            &server.source(),
            manifest,
            dir,
            &pubkey(),
            check,
            &mut on_event,
        ));
        (r, events)
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    fn has_quarantine(path: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let p = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let name = std::ffi::CString::new("com.apple.quarantine").unwrap();
        let n = unsafe { libc::getxattr(p.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0, 0, 0) };
        n > 0
    }

    #[test]
    fn good_download_returns_verified_dmg_with_quarantine() {
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        // An older preview's DMG goes when a new download starts (ruling F6).
        std::fs::write(tmp.path().join("Kimbo-Next_0.1.1_aarch64.dmg"), b"old").unwrap();
        let (r, events) = run(&server, &server.manifest(), tmp.path(), ok_check);
        let path = r.expect("download should succeed");
        assert_eq!(path, tmp.path().join(DMG));
        assert_eq!(std::fs::read(&path).unwrap(), payload());
        assert_eq!(files_in(tmp.path()), vec![DMG.to_string()]);
        assert!(
            has_quarantine(&path),
            "the DMG must carry com.apple.quarantine"
        );

        let progress: Vec<(u64, Option<u64>)> = events
            .iter()
            .filter_map(|e| match e {
                NextPreviewEvent::Progress { downloaded, total } => Some((*downloaded, *total)),
                _ => None,
            })
            .collect();
        assert!(progress.len() >= 2, "events: {events:?}");
        assert!(progress.windows(2).all(|w| w[0].0 < w[1].0), "{progress:?}");
        assert_eq!(*progress.last().unwrap(), (PAYLOAD_LEN, Some(PAYLOAD_LEN)));
        assert_eq!(events.last(), Some(&NextPreviewEvent::Verifying));
    }

    fn assert_fails(kind: FailKind, r: &Result<PathBuf, Failure>, dir: &Path) {
        match r {
            Err(f) => assert_eq!(f.kind, kind, "failure: {f:?}"),
            Ok(p) => panic!("expected {kind:?} failure, got Ok({})", p.display()),
        }
        assert_eq!(files_in(dir), Vec::<String>::new(), "files left behind");
    }

    #[test]
    fn tampered_byte_fails_verify_and_leaves_no_file() {
        let server = Server::start(Mode::Tamper);
        let tmp = tempfile::tempdir().unwrap();
        let (r, _) = run(&server, &server.manifest(), tmp.path(), ok_check);
        assert_fails(FailKind::Verify, &r, tmp.path());
    }

    #[test]
    fn bad_signature_fails_verify_and_leaves_no_file() {
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let mut m = server.manifest();
        m.signature = other_signature();
        let (r, _) = run(&server, &m, tmp.path(), ok_check);
        assert_fails(FailKind::Verify, &r, tmp.path());
    }

    #[test]
    fn signature_for_another_file_name_fails_verify() {
        // Same bytes, same key, but signed as another release: a replaced
        // manifest must not be able to pass off an older preview.
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let mut m = server.manifest();
        m.signature = misnamed_signature();
        let (r, _) = run(&server, &m, tmp.path(), ok_check);
        assert_fails(FailKind::Verify, &r, tmp.path());
        assert!(r
            .unwrap_err()
            .detail
            .contains("Kimbo-Next_0.1.4_aarch64.dmg"));
    }

    #[test]
    fn apple_check_failure_fails_verify_and_leaves_no_file() {
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let (r, _) = run(&server, &server.manifest(), tmp.path(), team_check);
        assert_fails(FailKind::Verify, &r, tmp.path());
        assert!(r.unwrap_err().detail.contains("team"));
    }

    #[test]
    fn early_disconnect_is_network_failure_and_no_part() {
        let server = Server::start(Mode::Disconnect);
        let tmp = tempfile::tempdir().unwrap();
        let (r, _) = run(&server, &server.manifest(), tmp.path(), ok_check);
        assert_fails(FailKind::Network, &r, tmp.path());
    }

    #[test]
    fn more_bytes_than_manifest_size_aborts() {
        let server = Server::start(Mode::Extra);
        let tmp = tempfile::tempdir().unwrap();
        let (r, _) = run(&server, &server.manifest(), tmp.path(), ok_check);
        assert_fails(FailKind::Verify, &r, tmp.path());
        assert!(r.unwrap_err().detail.contains("262144"));
    }

    #[test]
    fn more_bytes_than_size_aborts_without_content_length_check() {
        // Same as above, but the manifest claims fewer bytes than the
        // payload, so the stream itself must be cut off at the cap.
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let mut m = server.manifest();
        m.size = Some(PAYLOAD_LEN - 1);
        let (r, _) = run(&server, &m, tmp.path(), ok_check);
        assert_fails(FailKind::Verify, &r, tmp.path());
    }

    #[test]
    fn redirect_to_other_host_is_network_failure() {
        // localhost serves the genuine payload, so without the redirect
        // policy this download would succeed.
        let server = Server::start(Mode::RedirectLocal);
        let tmp = tempfile::tempdir().unwrap();
        let (r, _) = run(&server, &server.manifest(), tmp.path(), ok_check);
        assert_fails(FailKind::Network, &r, tmp.path());
        let detail = r.unwrap_err().detail;
        assert!(
            detail.contains("redirect to localhost is not allowed"),
            "detail: {detail}"
        );
    }

    #[test]
    fn url_outside_the_source_prefix_is_refused() {
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let mut m = server.manifest();
        m.url = format!("http://localhost:{}/{DMG}", server.port);
        let (r, _) = run(&server, &m, tmp.path(), ok_check);
        assert_fails(FailKind::Verify, &r, tmp.path());
    }

    #[test]
    fn unwritable_dir_is_disk_failure() {
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ro");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let (r, _) = run(&server, &server.manifest(), &dir, ok_check);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let f = r.expect_err("must fail");
        assert_eq!(f.kind, FailKind::Disk, "{f:?}");
        assert!(!f.detail.is_empty());
        assert_eq!(files_in(&dir), Vec::<String>::new());
    }

    #[test]
    fn clean_stale_removes_part_only() {
        let tmp = tempfile::tempdir().unwrap();
        for f in ["a.part", "Kimbo-Next_0.1.1_aarch64.dmg", "unrelated.txt"] {
            std::fs::write(tmp.path().join(f), b"x").unwrap();
        }
        clean_stale(tmp.path());
        assert_eq!(
            files_in(tmp.path()),
            vec![
                "Kimbo-Next_0.1.1_aarch64.dmg".to_string(),
                "unrelated.txt".to_string()
            ]
        );
        clean_old_dmgs(tmp.path());
        assert_eq!(files_in(tmp.path()), vec!["unrelated.txt".to_string()]);
        // A missing folder is not an error.
        clean_stale(&tmp.path().join("missing"));
        clean_old_dmgs(&tmp.path().join("missing"));
    }

    #[test]
    fn fetch_manifest_404_is_none_and_invalid_is_none() {
        let server = Server::start(Mode::Good);
        let rt = tauri::async_runtime::block_on;
        let (good, missing, bad) = (
            server.source(),
            server.source_for("missing.json"),
            server.source_for("bad.json"),
        );
        assert_eq!(rt(fetch_manifest(&good)), Ok(Some(server.manifest())));
        assert_eq!(rt(fetch_manifest(&missing)), Ok(None));
        assert_eq!(rt(fetch_manifest(&bad)), Ok(None));

        let refused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = refused.local_addr().unwrap().port();
        drop(refused);
        let mut src = server.source();
        src.manifest_url = format!("http://127.0.0.1:{port}/next.json");
        assert!(rt(fetch_manifest(&src)).is_err());
    }

    #[test]
    fn verify_minisign_accepts_fixture_and_rejects_other() {
        let sig = std::fs::read_to_string(fixture("payload.bin.sig")).unwrap();
        let payload = fixture("payload.bin");
        assert_eq!(verify_minisign(&payload, &sig, &pubkey(), DMG), Ok(()));
        assert!(verify_minisign(&payload, &other_signature(), &pubkey(), DMG).is_err());
        assert!(verify_minisign(&payload, "!!", &pubkey(), DMG).is_err());
        // Genuine bytes and key, wrong name.
        assert!(verify_minisign(&payload, &misnamed_signature(), &pubkey(), DMG).is_err());
        assert_eq!(
            verify_minisign(
                &payload,
                &misnamed_signature(),
                &pubkey(),
                "Kimbo-Next_0.1.3_aarch64.dmg"
            ),
            Ok(())
        );
        // A name that only starts like the wanted one is not it.
        assert!(verify_minisign(&payload, &sig, &pubkey(), "Kimbo-Next_0.1.4_aarch64").is_err());
    }

    #[test]
    fn apple_requirement_pins_developer_id_and_team() {
        assert_eq!(
            apple_requirement("ABCDE12345"),
            "anchor apple generic \
             and certificate 1[field.1.2.840.113635.100.6.2.6] \
             and certificate leaf[field.1.2.840.113635.100.6.1.13] \
             and certificate leaf[subject.OU] = \"ABCDE12345\""
        );
    }

    #[test]
    fn cache_dir_is_under_the_kimbo_caches_folder() {
        let d = cache_dir().unwrap();
        assert!(
            d.ends_with("com.kimbo.terminal/kimbo-next"),
            "{}",
            d.display()
        );
    }
}
