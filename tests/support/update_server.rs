//! Shared by tests/updater.rs and tests/system_writes.rs: a local HTTP
//! server on 127.0.0.1 serving fixed routes, the test key's verifier, and
//! the app set up on a temporary `HOME` with an updater environment that
//! reaches only that server. No real network, no release key, no real app
//! is replaced.

#![allow(
    dead_code,
    reason = "shared by many test binaries, each uses part of it"
)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use kimbo::data::DataPaths;
use kimbo::updater::download::Net;
use kimbo::updater::manifest::Release;
use kimbo::updater::state::{Seams, UpdaterEnv};
use kimbo::updater::verify::{verify_with, Unverified, Verified};
use kimbo::updater::{UpdateError, UpdateUi};
use kimbo::{open_main_window, KimboWindow, TerminalLaunch};
use sha2::{Digest, Sha256};

pub const WAIT: Duration = Duration::from_secs(15);

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/updater")
        .join(name)
}

pub fn read_fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

/// A `.sig` fixture as a manifest carries it (base64 of the `.sig` text).
pub fn sig_b64(name: &str) -> String {
    std::fs::read_to_string(fixture(name))
        .unwrap()
        .trim()
        .to_string()
}

pub fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const TEST_PUBKEY: &str = include_str!("../fixtures/updater/test.key.pub");

/// The test key's minisign check, no Apple check (the fixtures are not
/// Apple signed).
pub fn test_verify(file: Unverified, release: &Release) -> Result<Verified, UpdateError> {
    verify_with(file, release, TEST_PUBKEY, |_| Ok(()))
}

pub fn ok_check(_: &Path) -> Result<(), String> {
    Ok(())
}

#[derive(Clone)]
pub enum Route {
    Body(Vec<u8>),
    /// The first half, then the rest once the gate opens.
    Gated(Vec<u8>, Arc<AtomicBool>),
    /// What the test last put there; `None` answers 404.
    Live(Arc<Mutex<Option<Vec<u8>>>>),
}

pub struct UpServer {
    pub port: u16,
    hits: Arc<Mutex<HashMap<String, usize>>>,
}

impl UpServer {
    pub fn start(routes: Vec<(&str, Route)>) -> UpServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<HashMap<String, Route>> = Arc::new(
            routes
                .into_iter()
                .map(|(p, r)| (p.to_string(), r))
                .collect(),
        );
        let hits = Arc::new(Mutex::new(HashMap::new()));
        let counter = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let routes = routes.clone();
                let counter = counter.clone();
                std::thread::spawn(move || handle(stream, &routes, &counter));
            }
        });
        UpServer { port, hits }
    }

    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    pub fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }
}

fn handle(
    mut stream: TcpStream,
    routes: &HashMap<String, Route>,
    hits: &Mutex<HashMap<String, usize>>,
) {
    let mut req = Vec::new();
    let mut buf = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&req);
    let path = text
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .trim_start_matches('/')
        .to_string();
    *hits.lock().unwrap().entry(path.clone()).or_default() += 1;
    let head = |len: usize| {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n")
    };
    let route = match routes.get(&path) {
        Some(Route::Live(body)) => body.lock().unwrap().clone().map(Route::Body),
        other => other.cloned(),
    };
    match route {
        None | Some(Route::Live(_)) => {
            stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .ok();
        }
        Some(Route::Body(body)) => {
            stream.write_all(head(body.len()).as_bytes()).ok();
            stream.write_all(&body).ok();
        }
        Some(Route::Gated(body, gate)) => {
            stream.write_all(head(body.len()).as_bytes()).ok();
            let half = body.len() / 2;
            stream.write_all(&body[..half]).ok();
            stream.flush().ok();
            let deadline = Instant::now() + WAIT;
            while !gate.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            stream.write_all(&body[half..]).ok();
        }
    }
}

/// A port nothing listens on.
pub fn dead_base() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}/")
}

pub fn temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "kimbo-update-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// The environment of a test: manifests and artifacts from `server`
/// (artifact URLs under `releases/download/` are fetched from it), the
/// caches folder under `home`, the test key.
pub fn env_for(server_base: &str, home: &Path, current: &str) -> UpdaterEnv {
    UpdaterEnv {
        current_version: current.into(),
        cache_dir: home.join("Library/Caches/com.kimbo.terminal/updates"),
        net: Net {
            allow_http: true,
            extra_hosts: vec!["127.0.0.1".into()],
            ..Net::default()
        },
        verify: test_verify,
        launch_delay: Duration::from_secs(5),
        now: SystemTime::now,
        seams: Seams::test_server(
            server_base,
            "https://github.com/lucatescari/kimbo-terminal/releases/download/",
        )
        .bundle_id("com.kimbo.terminal.test"),
        bundle: None,
        apple_check: ok_check,
    }
}

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// The app on a temporary `HOME`, panes running a quiet `/bin/sh`, and
/// `env(home)` as the updater's environment. Returns the `HOME`.
pub fn install_app(cx: &mut TestAppContext, env: impl FnOnce(&Path) -> UpdaterEnv) -> PathBuf {
    // Why: the panes' reader threads and the updater's threads wake the
    // app from outside the test scheduler. Cost: gpui's non-determinism
    // check is off for this test.
    cx.executor().allow_parking();
    let home = temp_dir("home");
    let env = env(&home);
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TempHome(home.clone()));
        kimbo::settings_apply::install(cx, Some(DataPaths::for_home(&home)));
        let mut launch = TerminalLaunch::isolated_sh(home.clone());
        launch.pane.cols = 80;
        launch.pane.rows = 24;
        cx.set_global(launch);
        kimbo::updater::state::install(cx, env);
    });
    home
}

pub async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    draw(&mut vcx);
    (handle, vcx)
}

pub fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

pub fn status(vcx: &mut VisualTestContext) -> UpdateUi {
    vcx.update(|_, cx| kimbo::updater::state::status(cx))
}

/// Draws frames (real time passes) until `pred` holds.
pub fn wait_until(
    vcx: &mut VisualTestContext,
    what: &str,
    mut pred: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + WAIT;
    loop {
        draw(vcx);
        if pred(vcx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "never saw {what}; status {:?}",
            status(vcx)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

pub fn click_on(vcx: &mut VisualTestContext, name: &str) {
    draw(vcx);
    let b = vcx
        .debug_bounds(selector(name.to_string()))
        .unwrap_or_else(|| panic!("{name} was not drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    draw(vcx);
}

pub fn drawn(vcx: &mut VisualTestContext, name: &str) -> bool {
    draw(vcx);
    vcx.debug_bounds(selector(name.to_string())).is_some()
}
