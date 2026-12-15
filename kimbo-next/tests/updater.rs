//! The updater's download and verification against an in-process HTTP
//! server on 127.0.0.1. No real network is used. Fixtures are signed with
//! the checked-in TEST key (tests/fixtures/updater/README.md), never the
//! release key, and `verify` is called with the test public key.

use kimbo_next::updater::download::{download_with, fetch_manifest_with, Net, Progress};
use kimbo_next::updater::manifest::{ArtifactKind, Release};
use kimbo_next::updater::verify::{verify_with, Verified};
use kimbo_next::updater::UpdateError;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const DMG: &str = "Kimbo-Next_0.1.4_aarch64.dmg";
const UNVERIFIED: &str = "Kimbo-Next_0.1.4_aarch64.dmg.unverified";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/updater")
        .join(name)
}

fn payload() -> Vec<u8> {
    std::fs::read(fixture("payload.bin")).unwrap()
}

/// Base64 of the `.sig` text, as in a manifest; decoded to the text.
fn sig_text(name: &str) -> String {
    use base64::Engine;
    let b64 = std::fs::read_to_string(fixture(name)).unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

fn test_pubkey() -> String {
    std::fs::read_to_string(fixture("test.key.pub"))
        .unwrap()
        .trim()
        .to_string()
}

fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Clone, Copy)]
enum Mode {
    Good,
    /// One byte of the payload flipped.
    Tamper,
    /// Content-Length is the full size, the connection closes at 50 %.
    Truncate,
    /// One byte more than the manifest's size.
    Extra,
    /// 302 to the same payload on `localhost`, a host outside the allowlist.
    RedirectOutside,
    /// No Content-Length, and the body runs past the manifest's size.
    NoLengthExtra,
}

struct Server {
    port: u16,
}

impl Server {
    fn start(mode: Mode) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || handle(stream, mode, port));
            }
        });
        Server { port }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    fn release(&self) -> Release {
        let body = payload();
        Release {
            version: "0.1.4".into(),
            build_id: Some("abc1234".into()),
            url: self.url(&format!("next/{DMG}")),
            size: Some(body.len() as u64),
            sha256: Some(sha_hex(&body)),
            signature: sig_text("payload.sig"),
            notes: None,
            kind: ArtifactKind::Dmg,
        }
    }
}

/// The test server's own host is allowed, over plain http.
fn local_net() -> Net {
    Net {
        allow_http: true,
        extra_hosts: vec!["127.0.0.1".into()],
    }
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
    if path == "/next.json" {
        return respond(&mut stream, "200 OK", "", b"{\"version\":\"0.1.4\"}");
    }
    if path == "/away.json" {
        return respond(
            &mut stream,
            "302 Found",
            &format!("Location: http://localhost:{port}/next.json\r\n"),
            b"",
        );
    }
    if path == "/real.dmg" {
        return respond(&mut stream, "200 OK", "", &payload());
    }
    if path != format!("/next/{DMG}") {
        return respond(&mut stream, "404 Not Found", "", b"not found");
    }
    let mut body = payload();
    match mode {
        Mode::Good => respond(&mut stream, "200 OK", "", &body),
        Mode::Tamper => {
            body[1000] ^= 0x01;
            respond(&mut stream, "200 OK", "", &body)
        }
        Mode::Extra => {
            body.push(0);
            respond(&mut stream, "200 OK", "", &body)
        }
        Mode::Truncate => {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body[..body.len() / 2]);
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        Mode::NoLengthExtra => {
            body.extend_from_slice(&[0u8; 100_000]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(&body);
        }
        Mode::RedirectOutside => respond(
            &mut stream,
            "302 Found",
            &format!("Location: http://localhost:{port}/real.dmg\r\n"),
            b"",
        ),
    }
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

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kimbo-next-updater-{tag}-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ok_check(_: &Path) -> Result<(), String> {
    Ok(())
}

/// Download then verify, the order the updater uses before installing.
fn fetch_and_verify(
    release: &Release,
    dir: &Path,
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<Verified, UpdateError> {
    let file = download_with(release, dir, progress, cancel, &local_net())?;
    verify_with(file, release, &test_pubkey(), ok_check)
}

#[test]
fn good_download_verifies() {
    let server = Server::start(Mode::Good);
    let dir = temp_dir("good");
    // An older download in the folder goes when a new one starts.
    std::fs::write(dir.join("Kimbo-Next_0.1.3_aarch64.dmg"), b"old").unwrap();
    let release = server.release();
    let mut events: Vec<Progress> = Vec::new();
    let cancel = AtomicBool::new(false);
    let file = download_with(
        &release,
        &dir,
        &mut |p| events.push(p),
        &cancel,
        &local_net(),
    )
    .expect("a good download");
    // Until verified it sits under a name nothing would install.
    assert_eq!(file.path(), dir.join(UNVERIFIED));
    assert_eq!(files_in(&dir), vec![UNVERIFIED.to_string()]);
    let verified = verify_with(file, &release, &test_pubkey(), ok_check).expect("it verifies");
    let path = verified.path().to_path_buf();
    assert_eq!(path, dir.join(DMG));
    assert_eq!(std::fs::read(&path).unwrap(), payload(), "bytes on disk");
    assert_eq!(files_in(&dir), vec![DMG.to_string()]);

    let size = payload().len() as u64;
    assert!(events.len() >= 2, "several progress events: {events:?}");
    for w in events.windows(2) {
        assert!(w[0].downloaded <= w[1].downloaded, "monotonic: {events:?}");
    }
    let last = events.last().unwrap();
    assert_eq!(last.downloaded, size);
    assert!(events.iter().all(|p| p.total == Some(size)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tampered_and_truncated_downloads_never_install() {
    let cancel = AtomicBool::new(false);

    // One flipped byte: Verify, nothing left.
    let server = Server::start(Mode::Tamper);
    let dir = temp_dir("tamper");
    let r = fetch_and_verify(&server.release(), &dir, &mut |_| {}, &cancel);
    assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
    assert_eq!(files_in(&dir), Vec::<String>::new());

    // The same flipped byte with no sha256 in the manifest: the signature
    // alone catches it.
    let mut release = server.release();
    release.sha256 = None;
    let r = fetch_and_verify(&release, &dir, &mut |_| {}, &cancel);
    assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
    assert_eq!(files_in(&dir), Vec::<String>::new());

    // Server closes at 50 %: Network, no .part.
    let server = Server::start(Mode::Truncate);
    let r = fetch_and_verify(&server.release(), &dir, &mut |_| {}, &cancel);
    assert!(matches!(r, Err(UpdateError::Network(_))), "{r:?}");
    assert_eq!(files_in(&dir), Vec::<String>::new());

    // Good bytes, a signature over other bytes: Verify, nothing left.
    let server = Server::start(Mode::Good);
    let mut release = server.release();
    release.signature = sig_text("other.sig");
    let r = fetch_and_verify(&release, &dir, &mut |_| {}, &cancel);
    assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
    assert_eq!(files_in(&dir), Vec::<String>::new());

    // A body larger than the manifest's size: aborted, nothing left.
    let server = Server::start(Mode::Extra);
    let r = fetch_and_verify(&server.release(), &dir, &mut |_| {}, &cancel);
    assert!(r.is_err(), "{r:?}");
    assert_eq!(files_in(&dir), Vec::<String>::new());

    // The Apple check failing deletes the verified file too.
    let server = Server::start(Mode::Good);
    let release = server.release();
    let file = download_with(&release, &dir, &mut |_| {}, &cancel, &local_net()).unwrap();
    let r = verify_with(file, &release, &test_pubkey(), |_| Err("team".into()));
    assert!(matches!(r, Err(UpdateError::Verify(_))), "{r:?}");
    assert_eq!(files_in(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_removes_the_part() {
    let server = Server::start(Mode::Good);
    let dir = temp_dir("cancel");
    let cancel = AtomicBool::new(false);
    let mut seen = 0;
    let r = download_with(
        &server.release(),
        &dir,
        &mut |_| {
            seen += 1;
            cancel.store(true, Ordering::SeqCst);
        },
        &cancel,
        &local_net(),
    );
    assert!(matches!(r, Err(UpdateError::Cancelled)), "{r:?}");
    assert!(seen >= 1);
    assert_eq!(files_in(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn redirect_outside_allowlist_is_refused() {
    let server = Server::start(Mode::RedirectOutside);
    let dir = temp_dir("redirect");
    let cancel = AtomicBool::new(false);
    let r = download_with(&server.release(), &dir, &mut |_| {}, &cancel, &local_net());
    assert!(matches!(r, Err(UpdateError::Network(_))), "{r:?}");
    assert_eq!(files_in(&dir), Vec::<String>::new());

    // The manifest fetch follows the same rule.
    let r = fetch_manifest_with(&server.url("away.json"), &local_net());
    assert!(r.is_err(), "{r:?}");
    // A same-host manifest is fetched.
    let body = fetch_manifest_with(&server.url("next.json"), &local_net()).unwrap();
    assert_eq!(body, b"{\"version\":\"0.1.4\"}");
    // Production settings refuse plain http before connecting.
    let r = fetch_manifest_with(&server.url("next.json"), &Net::github());
    assert!(r.is_err(), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A body past the manifest's size with no Content-Length is cut off while
/// streaming, with the size error, and leaves nothing behind.
#[test]
fn streaming_size_cap_stops_a_body_with_no_length() {
    let server = Server::start(Mode::NoLengthExtra);
    let dir = temp_dir("nolength");
    let cancel = AtomicBool::new(false);
    let release = server.release();
    let size = release.size.unwrap();
    let r = download_with(&release, &dir, &mut |_| {}, &cancel, &local_net()).map(|_| ());
    assert_eq!(
        r,
        Err(UpdateError::Verify(format!(
            "the download is larger than {size} bytes"
        )))
    );
    assert_eq!(files_in(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A symlink planted at the partial file's path is replaced, never followed:
/// the file it points at keeps its bytes.
#[test]
fn planted_part_symlink_is_not_followed() {
    let server = Server::start(Mode::Good);
    let dir = temp_dir("symlink");
    let outside = temp_dir("symlink-victim");
    let victim = outside.join("victim");
    std::fs::write(&victim, b"keep me").unwrap();
    std::os::unix::fs::symlink(&victim, dir.join(format!("{DMG}.part"))).unwrap();
    let cancel = AtomicBool::new(false);
    let release = server.release();
    let verified = fetch_and_verify(&release, &dir, &mut |_| {}, &cancel).expect("downloads");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    let meta = std::fs::symlink_metadata(verified.path()).unwrap();
    assert!(meta.file_type().is_file(), "a real file, not a link");
    assert_eq!(std::fs::read(verified.path()).unwrap(), payload());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}
