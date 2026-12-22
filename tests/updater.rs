//! The updater's download and verification against an in-process HTTP
//! server on 127.0.0.1. No real network is used. Fixtures are signed with
//! the checked-in TEST key (tests/fixtures/updater/README.md), never the
//! release key, and `verify` is called with the test public key.

use kimbo::updater::download::{download_with, fetch_manifest_with, Net, Progress};
use kimbo::updater::manifest::Release;
use kimbo::updater::verify::{verify_with, Verified};
use kimbo::updater::UpdateError;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const TARBALL: &str = "Kimbo_0.1.4_aarch64.app.tar.gz";
const UNVERIFIED: &str = "Kimbo_0.1.4_aarch64.app.tar.gz.unverified";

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
            url: self.url(&format!("v0.1.4/{TARBALL}")),
            size: Some(body.len() as u64),
            sha256: Some(sha_hex(&body)),
            signature: sig_text("payload.sig"),
            notes: None,
        }
    }
}

/// The test server's own host is allowed, over plain http.
fn local_net() -> Net {
    Net {
        allow_http: true,
        extra_hosts: vec!["127.0.0.1".into()],
        ..Net::default()
    }
}

fn respond(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).ok();
    stream.write_all(body).ok();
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
    if path == "/latest.json" {
        return respond(&mut stream, "200 OK", "", b"{\"version\":\"0.1.4\"}");
    }
    if path == "/away.json" {
        return respond(
            &mut stream,
            "302 Found",
            &format!("Location: http://localhost:{port}/latest.json\r\n"),
            b"",
        );
    }
    if path == "/real.tar.gz" {
        return respond(&mut stream, "200 OK", "", &payload());
    }
    if path != format!("/v0.1.4/{TARBALL}") {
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
            stream.write_all(head.as_bytes()).ok();
            stream.write_all(&body[..body.len() / 2]).ok();
            stream.shutdown(std::net::Shutdown::Both).ok();
        }
        Mode::NoLengthExtra => {
            body.extend_from_slice(&[0u8; 100_000]);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                .ok();
            stream.write_all(&body).ok();
        }
        Mode::RedirectOutside => respond(
            &mut stream,
            "302 Found",
            &format!("Location: http://localhost:{port}/real.tar.gz\r\n"),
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
        "kimbo-updater-{tag}-{}-{:?}",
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
    std::fs::write(dir.join("Kimbo_0.1.3_aarch64.app.tar.gz"), b"old").unwrap();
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
    assert_eq!(path, dir.join(TARBALL));
    assert_eq!(std::fs::read(&path).unwrap(), payload(), "bytes on disk");
    assert_eq!(files_in(&dir), vec![TARBALL.to_string()]);

    let size = payload().len() as u64;
    assert!(events.len() >= 2, "several progress events: {events:?}");
    for w in events.windows(2) {
        assert!(w[0].downloaded <= w[1].downloaded, "monotonic: {events:?}");
    }
    let last = events.last().unwrap();
    assert_eq!(last.downloaded, size);
    assert!(events.iter().all(|p| p.total == Some(size)));
    std::fs::remove_dir_all(&dir).ok();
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
    std::fs::remove_dir_all(&dir).ok();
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
    std::fs::remove_dir_all(&dir).ok();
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
    let body = fetch_manifest_with(&server.url("latest.json"), &local_net()).unwrap();
    assert_eq!(body, b"{\"version\":\"0.1.4\"}");
    // Production settings refuse plain http before connecting.
    let r = fetch_manifest_with(&server.url("latest.json"), &Net::github());
    assert!(r.is_err(), "{r:?}");
    std::fs::remove_dir_all(&dir).ok();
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
    std::fs::remove_dir_all(&dir).ok();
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
    std::os::unix::fs::symlink(&victim, dir.join(format!("{TARBALL}.part"))).unwrap();
    let cancel = AtomicBool::new(false);
    let release = server.release();
    let verified = fetch_and_verify(&release, &dir, &mut |_| {}, &cancel).expect("downloads");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    let meta = std::fs::symlink_metadata(verified.path()).unwrap();
    assert!(meta.file_type().is_file(), "a real file, not a link");
    assert_eq!(std::fs::read(verified.path()).unwrap(), payload());
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&outside).ok();
}

#[path = "support/update_server.rs"]
mod update_server;

/// The update flow as the user sees it: the launch toast, the About
/// page's status line, a failed safety check and an offline check, over
/// `latest.json` and the tarball fixture. tests/system_writes.rs covers
/// the install itself (staging, the swap, the restart).
mod ui {
    use super::*;

    use super::update_server as us;
    use gpui::{TestAppContext, VisualTestContext, WindowHandle};
    use kimbo::settings_ui::SettingsPage;
    use kimbo::updater::UpdateUi;
    use kimbo::KimboWindow;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicU64;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    /// `latest.json` for `version`'s tarball, signed with `sig`.
    fn latest_json_for(version: &str, sig: &str) -> Vec<u8> {
        serde_json::json!({
            "version": format!("v{version}"),
            "notes": "notes",
            "pub_date": "2026-12-15T10:00:00Z",
            "platforms": {
                "darwin-aarch64": {
                    "signature": us::sig_b64(sig),
                    "url": format!(
                        "https://github.com/lucatescari/kimbo-terminal/releases/download/v{version}/Kimbo.app.tar.gz"
                    ),
                }
            }
        })
        .to_string()
        .into_bytes()
    }

    /// The tarball route for `version`, as the test server serves it.
    fn tarball_route(version: &str) -> String {
        format!("v{version}/Kimbo.app.tar.gz")
    }

    /// A stand-in running app at `<tmp>/Kimbo.app`, so an install gets
    /// past its first check and downloads.
    fn running_bundle() -> PathBuf {
        let app = us::temp_dir("bundle").join("Kimbo.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            "<plist><key>CFBundleShortVersionString</key><string>1.2.0</string></plist>",
        )
        .unwrap();
        let exe = app.join("Contents/MacOS/kimbo");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        app
    }

    fn open_about(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) {
        handle
            .update(vcx, |root, window, cx| {
                root.open_settings(Some(SettingsPage::About), window, cx)
            })
            .unwrap();
        us::draw(vcx);
    }

    /// The Updates row's status line as the page last drew it.
    fn updates_line(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> String {
        us::draw(vcx);
        handle
            .update(vcx, |root, _, cx| {
                let view = root.settings_view().expect("Settings is open").read(cx);
                view.rows_shown()
                    .iter()
                    .find(|(t, _)| t == "Updates")
                    .and_then(|(_, d)| d.as_ref().map(|d| d.to_string()))
                    .expect("the Updates row has a status line")
            })
            .unwrap()
    }

    fn toasts(
        vcx: &mut VisualTestContext,
        handle: WindowHandle<KimboWindow>,
    ) -> Vec<kimbo::toast::ToastInfo> {
        handle.update(vcx, |root, _, _| root.toasts()).unwrap()
    }

    /// A newer latest.json: one sticky toast "Update available: v1.3.0" in
    /// one of two windows, still there later; a click opens Settings at
    /// About.
    #[gpui::test]
    async fn launch_check_toasts_once(cx: &mut TestAppContext) {
        let server = us::UpServer::start(vec![(
            "latest.json",
            us::Route::Body(latest_json_for("1.3.0", "app-1.3.0.tar.gz.sig")),
        )]);
        let base = server.base();
        us::install_app(cx, |home| us::env_for(&base, home, "1.2.0"));
        let (a, mut vcx_a) = us::open(cx).await;
        let (b, mut vcx_b) = us::open(cx).await;
        assert_eq!(server.hits("latest.json"), 0, "no check before the delay");
        vcx_a
            .executor()
            .advance_clock(std::time::Duration::from_secs(5));
        let all = |vcx_a: &mut VisualTestContext, vcx_b: &mut VisualTestContext| {
            let mut v = toasts(vcx_a, a);
            v.extend(toasts(vcx_b, b));
            v
        };
        us::wait_until(&mut vcx_a, "the check", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        us::draw(&mut vcx_b);
        let shown = all(&mut vcx_a, &mut vcx_b);
        assert_eq!(shown.len(), 1, "one toast for the app: {shown:?}");
        assert_eq!(shown[0].message, "Update available: v1.3.0");
        assert_eq!(shown[0].detail.as_deref(), Some("Click to install"));
        assert_eq!(server.hits("latest.json"), 1, "one check");
        // Sticky; a later check (cached) does not toast again.
        vcx_a
            .executor()
            .advance_clock(std::time::Duration::from_secs(60));
        vcx_a.update(|_, cx| kimbo::updater::state::check(cx, false));
        us::draw(&mut vcx_a);
        assert_eq!(all(&mut vcx_a, &mut vcx_b).len(), 1);
        assert_eq!(server.hits("latest.json"), 1, "the result is kept");

        // The toast is in the window in front (B, opened last).
        assert_eq!(toasts(&mut vcx_b, b).len(), 1, "in the active window");
        let id = shown[0].id;
        us::click_on(&mut vcx_b, &format!("toast-{}", id.0));
        let page = b
            .update(&mut vcx_b, |root, _, cx| {
                root.settings_view().map(|v| v.read(cx).page())
            })
            .unwrap();
        assert_eq!(page, Some(SettingsPage::About), "the click opens About");
        assert_eq!(updates_line(&mut vcx_b, b), "v1.3.0 is available.");
    }

    /// A wall clock of its own for each test that lets days pass.
    macro_rules! wall_clock {
        ($secs:ident, $now:ident) => {
            static $secs: AtomicU64 = AtomicU64::new(1_800_000_000);
            fn $now() -> SystemTime {
                SystemTime::UNIX_EPOCH + Duration::from_secs($secs.load(Ordering::SeqCst))
            }
        };
    }

    const DAY: u64 = 24 * 60 * 60;

    /// Five minutes of running time, however long the wall clock says it
    /// was: a Mac that slept has a clock ahead of its timers.
    fn five_minutes(vcx: &mut VisualTestContext) {
        vcx.executor().advance_clock(Duration::from_secs(5 * 60));
        us::draw(vcx);
    }

    /// Lets an answer that changes nothing arrive.
    fn settle(vcx: &mut VisualTestContext) {
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(20));
            us::draw(vcx);
        }
    }

    fn messages(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<String> {
        toasts(vcx, handle)
            .into_iter()
            .map(|t| t.message.to_string())
            .collect()
    }

    /// The check after launch fails (the Mac is offline): Kimbo looks again
    /// some minutes later, not before, and then says what it found.
    #[gpui::test]
    async fn a_failed_launch_check_runs_again(cx: &mut TestAppContext) {
        wall_clock!(SECS, now);
        let feed = Arc::new(Mutex::new(None));
        let server = us::UpServer::start(vec![("latest.json", us::Route::Live(feed.clone()))]);
        let base = server.base();
        us::install_app(cx, |home| {
            let mut env = us::env_for(&base, home, "1.2.0");
            env.now = now;
            env
        });
        let (a, mut vcx) = us::open(cx).await;
        vcx.executor().advance_clock(Duration::from_secs(5));
        us::wait_until(&mut vcx, "the failure", |vcx| {
            matches!(us::status(vcx), UpdateUi::Failed(_))
        });
        assert_eq!(server.hits("latest.json"), 1);

        *feed.lock().unwrap() = Some(latest_json_for("1.3.0", "app-1.3.0.tar.gz.sig"));
        SECS.fetch_add(5 * 60, Ordering::SeqCst);
        five_minutes(&mut vcx);
        settle(&mut vcx);
        assert_eq!(server.hits("latest.json"), 1, "not at once");
        assert!(messages(&mut vcx, a).is_empty(), "a failure is no toast");

        SECS.fetch_add(10 * 60, Ordering::SeqCst);
        five_minutes(&mut vcx);
        us::wait_until(&mut vcx, "the second check", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        assert_eq!(messages(&mut vcx, a), ["Update available: v1.3.0"]);
    }

    /// An app left open for days: it looks once a day, says each version
    /// once, keeps offering a release when a later check fails, and stops
    /// when automatic checks are turned off.
    #[gpui::test]
    async fn an_open_app_looks_every_day_and_says_each_version_once(cx: &mut TestAppContext) {
        wall_clock!(SECS, now);
        let release = |v: &str| Some(latest_json_for(v, "app-1.3.0.tar.gz.sig"));
        let feed = Arc::new(Mutex::new(release("1.3.0")));
        let server = us::UpServer::start(vec![("latest.json", us::Route::Live(feed.clone()))]);
        let base = server.base();
        us::install_app(cx, |home| {
            let mut env = us::env_for(&base, home, "1.2.0");
            env.now = now;
            env
        });
        let (a, mut vcx) = us::open(cx).await;
        vcx.executor().advance_clock(Duration::from_secs(5));
        us::wait_until(&mut vcx, "the launch check", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        open_about(&mut vcx, a);
        let next_day = |vcx: &mut VisualTestContext, hits: usize| {
            SECS.fetch_add(DAY, Ordering::SeqCst);
            five_minutes(vcx);
            us::wait_until(vcx, "the daily check", |_| {
                server.hits("latest.json") == hits
            });
            settle(vcx);
        };

        SECS.fetch_add(DAY / 2, Ordering::SeqCst);
        five_minutes(&mut vcx);
        settle(&mut vcx);
        assert_eq!(server.hits("latest.json"), 1, "half a day is too early");

        next_day(&mut vcx, 2);
        assert_eq!(messages(&mut vcx, a), ["Update available: v1.3.0"]);

        *feed.lock().unwrap() = release("1.4.0");
        next_day(&mut vcx, 3);
        assert_eq!(
            messages(&mut vcx, a),
            ["Update available: v1.3.0", "Update available: v1.4.0"]
        );
        assert_eq!(updates_line(&mut vcx, a), "v1.4.0 is available.");

        *feed.lock().unwrap() = None;
        next_day(&mut vcx, 4);
        assert_eq!(
            updates_line(&mut vcx, a),
            "v1.4.0 is available.",
            "a failed check hides nothing"
        );

        vcx.update(|_, cx| kimbo::settings::update(cx, |s| s.config.updates.auto_check = false));
        SECS.fetch_add(DAY, Ordering::SeqCst);
        five_minutes(&mut vcx);
        settle(&mut vcx);
        assert_eq!(server.hits("latest.json"), 4, "turned off");
    }

    /// The daily check never gets in the way: About goes on offering the
    /// release while it runs, a download started meanwhile keeps running
    /// when the answer comes, and no check starts during a download.
    #[gpui::test]
    async fn a_daily_check_leaves_a_download_alone(cx: &mut TestAppContext) {
        wall_clock!(SECS, now);
        let feed_gate = Arc::new(AtomicBool::new(true));
        let tar_gate = Arc::new(AtomicBool::new(false));
        let route = tarball_route("1.3.0");
        let server = us::UpServer::start(vec![
            (
                "latest.json",
                us::Route::Gated(
                    latest_json_for("1.3.0", "app-1.3.0.tar.gz.sig"),
                    feed_gate.clone(),
                ),
            ),
            (
                route.as_str(),
                us::Route::Gated(us::read_fixture("app-1.3.0.tar.gz"), tar_gate.clone()),
            ),
        ]);
        let base = server.base();
        let bundle = running_bundle();
        us::install_app(cx, move |home| {
            let mut env = us::env_for(&base, home, "1.2.0");
            env.bundle = Some(bundle);
            env.now = now;
            env
        });
        let (a, mut vcx) = us::open(cx).await;
        vcx.executor().advance_clock(Duration::from_secs(5));
        us::wait_until(&mut vcx, "the launch check", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        open_about(&mut vcx, a);

        feed_gate.store(false, Ordering::SeqCst);
        SECS.fetch_add(DAY, Ordering::SeqCst);
        five_minutes(&mut vcx);
        us::wait_until(&mut vcx, "the daily check", |_| {
            server.hits("latest.json") == 2
        });
        assert_eq!(updates_line(&mut vcx, a), "v1.3.0 is available.");
        us::click_on(&mut vcx, "button:Download & install");
        us::wait_until(&mut vcx, "the download", |vcx| {
            matches!(us::status(vcx), UpdateUi::Downloading(_))
        });
        feed_gate.store(true, Ordering::SeqCst);
        settle(&mut vcx);
        assert!(matches!(us::status(&mut vcx), UpdateUi::Downloading(_)));

        SECS.fetch_add(DAY, Ordering::SeqCst);
        five_minutes(&mut vcx);
        settle(&mut vcx);
        assert_eq!(
            server.hits("latest.json"),
            2,
            "no check during the download"
        );
        assert!(matches!(us::status(&mut vcx), UpdateUi::Downloading(_)));

        vcx.update(|_, cx| kimbo::updater::state::cancel(cx));
        tar_gate.store(true, Ordering::SeqCst);
        us::wait_until(&mut vcx, "the cancel", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        five_minutes(&mut vcx);
        us::wait_until(&mut vcx, "the check that waited", |_| {
            server.hits("latest.json") == 3
        });
    }

    /// Kimbo > Check for Updates… opens About and looks right away. Picked
    /// again while the download runs, it leaves the download alone.
    #[gpui::test]
    async fn the_menu_checks_and_shows_the_result_in_about(cx: &mut TestAppContext) {
        let gate = std::sync::Arc::new(AtomicBool::new(false));
        let route = tarball_route("1.3.0");
        let server = us::UpServer::start(vec![
            (
                "latest.json",
                us::Route::Body(latest_json_for("1.3.0", "app-1.3.0.tar.gz.sig")),
            ),
            (
                route.as_str(),
                us::Route::Gated(us::read_fixture("app-1.3.0.tar.gz"), gate.clone()),
            ),
        ]);
        let base = server.base();
        let bundle = running_bundle();
        us::install_app(cx, move |home| {
            let mut env = us::env_for(&base, home, "1.2.0");
            env.bundle = Some(bundle);
            env
        });
        let (a, mut vcx) = us::open(cx).await;
        vcx.dispatch_action(kimbo::CheckForUpdates);
        us::wait_until(&mut vcx, "the release", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        assert_eq!(updates_line(&mut vcx, a), "v1.3.0 is available.");
        assert_eq!(server.hits("latest.json"), 1);

        us::click_on(&mut vcx, "button:Download & install");
        us::wait_until(&mut vcx, "the download", |vcx| {
            matches!(us::status(vcx), UpdateUi::Downloading(_))
        });
        vcx.dispatch_action(kimbo::CheckForUpdates);
        us::draw(&mut vcx);
        assert!(matches!(us::status(&mut vcx), UpdateUi::Downloading(_)));
        assert_eq!(server.hits("latest.json"), 1, "no second check");
        vcx.update(|_, cx| kimbo::updater::state::cancel(cx));
        gate.store(true, Ordering::SeqCst);
    }

    /// Two windows, one download: started from A's About, B's About shows
    /// the same download line; Cancel in B stops it for both, offers
    /// the release again, and the tarball was fetched once.
    #[gpui::test]
    async fn two_windows_share_one_download(cx: &mut TestAppContext) {
        let tarball = us::read_fixture("app-1.3.0.tar.gz");
        let gate = std::sync::Arc::new(AtomicBool::new(false));
        let route = tarball_route("1.3.0");
        let server = us::UpServer::start(vec![
            (
                "latest.json",
                us::Route::Body(latest_json_for("1.3.0", "app-1.3.0.tar.gz.sig")),
            ),
            (route.as_str(), us::Route::Gated(tarball, gate.clone())),
        ]);
        let base = server.base();
        let bundle = running_bundle();
        let for_env = bundle.clone();
        let home = us::install_app(cx, move |home| {
            let mut env = us::env_for(&base, home, "1.2.0");
            env.bundle = Some(for_env);
            env
        });
        let (a, mut vcx_a) = us::open(cx).await;
        let (b, mut vcx_b) = us::open(cx).await;
        open_about(&mut vcx_b, b);
        vcx_a.update(|window, _| window.activate_window());
        open_about(&mut vcx_a, a);
        assert_eq!(
            updates_line(&mut vcx_a, a),
            "Click 'Check for updates' to check."
        );
        us::click_on(&mut vcx_a, "button:Check for updates");
        us::wait_until(&mut vcx_a, "the release", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        assert_eq!(updates_line(&mut vcx_b, b), "v1.3.0 is available.");
        us::click_on(&mut vcx_a, "button:Download & install");
        us::wait_until(&mut vcx_b, "B showing the download", |vcx| {
            // latest.json has no size: "Downloading…" with no percent.
            updates_line(vcx, b).starts_with("Downloading")
        });
        let line_b = updates_line(&mut vcx_b, b);
        assert_eq!(updates_line(&mut vcx_a, a), line_b, "both show the same");
        assert!(
            us::drawn(&mut vcx_b, "about-update-progress"),
            "B draws the bar"
        );
        assert!(us::drawn(&mut vcx_b, "button:Cancel"));
        assert!(!us::drawn(&mut vcx_b, "button:Download & install"));
        // Starting again from B while it runs starts nothing.
        vcx_b.update(|_, cx| kimbo::updater::state::start_install(cx));

        us::click_on(&mut vcx_b, "button:Cancel");
        gate.store(true, Ordering::SeqCst);
        us::wait_until(&mut vcx_b, "the release offered again", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        assert_eq!(updates_line(&mut vcx_b, b), "v1.3.0 is available.");
        assert_eq!(updates_line(&mut vcx_a, a), "v1.3.0 is available.");
        assert!(us::drawn(&mut vcx_a, "button:Download & install"));
        assert_eq!(server.hits(&route), 1, "one download");
        let cache = home.join("Library/Caches/com.kimbo.terminal/updates");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !files_in(&cache).is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "the cancelled download is left: {:?}",
                files_in(&cache)
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(
            std::fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap(),
            "<plist><key>CFBundleShortVersionString</key><string>1.2.0</string></plist>",
            "the app bundle is untouched"
        );
    }

    /// A download whose signature does not match (latest.json has no
    /// sha256, so the signature alone catches it): a toast, the unverified
    /// file deleted, the app untouched, Try again offered.
    #[gpui::test]
    async fn failed_check_toasts_and_deletes_the_download(cx: &mut TestAppContext) {
        let mut tarball = us::read_fixture("app-1.3.0.tar.gz");
        tarball[100] ^= 0x01;
        let route = tarball_route("1.3.0");
        let server = us::UpServer::start(vec![
            (
                "latest.json",
                us::Route::Body(latest_json_for("1.3.0", "app-1.3.0.tar.gz.sig")),
            ),
            (route.as_str(), us::Route::Body(tarball)),
        ]);
        let base = server.base();
        let bundle = running_bundle();
        let for_env = bundle.clone();
        let home = us::install_app(cx, move |home| {
            let mut env = us::env_for(&base, home, "1.2.0");
            env.bundle = Some(for_env);
            env
        });
        let (a, mut vcx) = us::open(cx).await;
        open_about(&mut vcx, a);
        us::click_on(&mut vcx, "button:Check for updates");
        us::wait_until(&mut vcx, "the release", |vcx| {
            matches!(us::status(vcx), UpdateUi::Available(_))
        });
        us::click_on(&mut vcx, "button:Download & install");
        us::wait_until(&mut vcx, "the failure", |vcx| {
            matches!(us::status(vcx), UpdateUi::Failed(_))
        });
        let safety =
            "The download didn't pass its safety check, so Kimbo deleted it. Try again later.";
        let shown = toasts(&mut vcx, a);
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].message, safety);
        assert_eq!(
            updates_line(&mut vcx, a),
            format!("Update failed: {safety}")
        );
        assert!(us::drawn(&mut vcx, "button:Try again"));
        let cache = home.join("Library/Caches/com.kimbo.terminal/updates");
        assert_eq!(
            files_in(&cache),
            Vec::<String>::new(),
            "the download is gone"
        );
        assert_eq!(
            std::fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap(),
            "<plist><key>CFBundleShortVersionString</key><string>1.2.0</string></plist>",
            "the app bundle is untouched"
        );
    }

    /// The server is down: "Couldn't check (offline?)" and Try again,
    /// which checks again.
    #[gpui::test]
    async fn offline_shows_try_again(cx: &mut TestAppContext) {
        let base = us::dead_base();
        us::install_app(cx, |home| us::env_for(&base, home, "1.2.0"));
        let (a, mut vcx) = us::open(cx).await;
        open_about(&mut vcx, a);
        us::click_on(&mut vcx, "button:Check for updates");
        us::wait_until(&mut vcx, "the failure", |vcx| {
            matches!(us::status(vcx), UpdateUi::Failed(_))
        });
        assert_eq!(updates_line(&mut vcx, a), "Couldn't check (offline?)");
        assert!(
            toasts(&mut vcx, a).is_empty(),
            "a failed check is not a toast"
        );
        us::click_on(&mut vcx, "button:Try again");
        us::wait_until(&mut vcx, "the second failure", |vcx| {
            matches!(us::status(vcx), UpdateUi::Failed(_))
        });
        assert!(us::drawn(&mut vcx, "button:Try again"));
    }
}
