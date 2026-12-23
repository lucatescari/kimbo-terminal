//! The code that writes outside Kimbo's data folder: swapping the app
//! bundle, the whole update flow ending in a restart, and reinstalling
//! stable; the notify socket; Claude's hooks and statusLine. Every bundle
//! here is a temporary folder; the server is local; nothing is opened and
//! no real app is touched.

#[path = "support/update_server.rs"]
mod update_server;

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{TestAppContext, VisualTestContext};
use kimbo::data::DataPaths;
use kimbo::engine::conformance::row_text;
use kimbo::session::{scrollback_file, ShapeNode};
use kimbo::settings::model::Settings;
use kimbo::startup::Startup;
use kimbo::updater::bundle_swap::{check_target, swap_and_clean, swap_with, SwapMode};
use kimbo::updater::{UpdateError, UpdateUi};
use update_server as us;

/// A `Kimbo.app` at `dir` whose Info.plist says `version`, with an
/// executable.
fn make_bundle(dir: &Path, version: &str) -> PathBuf {
    let app = dir.join("Kimbo.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        format!("<plist><key>CFBundleShortVersionString</key><string>{version}</string></plist>"),
    )
    .unwrap();
    let exe = app.join("Contents/MacOS/kimbo");
    std::fs::write(&exe, format!("#!/bin/sh\necho {version}\n")).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    app
}

fn version_of(app: &Path) -> String {
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    let key = plist.find("CFBundleShortVersionString").unwrap();
    let start = key + plist[key..].find("<string>").unwrap() + "<string>".len();
    let end = plist[start..].find("</string>").unwrap() + start;
    plist[start..end].to_string()
}

/// Every file under `dir` with its bytes and mode, sorted.
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>, u32)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap().flatten() {
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(dir).unwrap().to_path_buf();
                out.push((
                    rel,
                    std::fs::read(&path).unwrap(),
                    meta.permissions().mode(),
                ));
            }
        }
    }
    out.sort();
    out
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn swap_replaces_the_bundle() {
    for mode in [SwapMode::Atomic, SwapMode::Renames] {
        let root = us::temp_dir("swap");
        let current = make_bundle(&root, "1.2.0");
        let staged = make_bundle(&root.join(".stage"), "1.3.0");
        swap_with(&current, &staged, mode, &mut || {}).expect("swaps");
        assert_eq!(version_of(&current), "1.3.0", "{mode:?}");
        assert!(!staged.exists(), "{mode:?}: the staged path is gone");
        assert_eq!(
            names(&root),
            [".stage", "Kimbo.app"],
            "{mode:?}: no .old left"
        );
        assert!(names(&root.join(".stage")).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }
}

/// The step that puts the new bundle in place fails (the
/// staged bundle vanished midway): the current bundle is there, byte for
/// byte, its executable still executable, and no `.old` is left.
#[test]
fn failed_swap_keeps_the_current_bundle() {
    for mode in [SwapMode::Atomic, SwapMode::Renames] {
        let root = us::temp_dir("swapfail");
        let current = make_bundle(&root, "1.2.0");
        let before = tree(&current);
        let staged = make_bundle(&root.join(".stage"), "1.3.0");
        let gone = staged.clone();
        let r = swap_with(&current, &staged, mode, &mut || {
            std::fs::remove_dir_all(&gone).unwrap();
        });
        assert!(matches!(r, Err(UpdateError::Disk(_))), "{mode:?}: {r:?}");
        assert_eq!(tree(&current), before, "{mode:?}: restored byte for byte");
        let exe = std::fs::metadata(current.join("Contents/MacOS/kimbo")).unwrap();
        assert_eq!(exe.permissions().mode() & 0o777, 0o755, "{mode:?}");
        assert_eq!(
            names(&root),
            [".stage", "Kimbo.app"],
            "{mode:?}: no .old left"
        );
        std::fs::remove_dir_all(&root).ok();
    }
}

#[test]
fn only_an_app_bundle_is_a_target() {
    assert_eq!(kimbo::APP_NAME, "Kimbo");
    let root = us::temp_dir("target");
    assert!(check_target(&root).is_err(), "not a .app");
    assert!(check_target(Path::new("Kimbo.app")).is_err(), "relative");
    let app = make_bundle(&root, "1.2.0");
    assert!(check_target(&app).is_ok());
    std::fs::remove_dir_all(&root).ok();
}

/// A `latest.json` saying `version`, signed for the tarball `fixture`.
fn latest_json(version: &str, fixture: &str) -> Vec<u8> {
    serde_json::json!({
        "version": format!("v{version}"),
        "notes": "notes",
        "pub_date": "2026-12-15T10:00:00Z",
        "platforms": {
            "darwin-aarch64": {
                "signature": us::sig_b64(&format!("{fixture}.sig")),
                "url": format!(
                    "https://github.com/lucatescari/kimbo-terminal/releases/download/v{version}/Kimbo.app.tar.gz"
                ),
            }
        }
    })
    .to_string()
    .into_bytes()
}

fn tar_server(manifest_version: &str) -> us::UpServer {
    let fixture = "app-1.3.0.tar.gz";
    let route = us::Route::Body(us::read_fixture(fixture));
    tar_server_with(manifest_version, fixture, route)
}

/// `latest.json` saying `manifest_version`, its tarball URL serving
/// `fixture` through `route` (a manifest may lie about the version).
fn tar_server_with(manifest_version: &str, fixture: &str, route: us::Route) -> us::UpServer {
    let tarball = format!("v{manifest_version}/Kimbo.app.tar.gz");
    us::UpServer::start(vec![
        (
            "latest.json",
            us::Route::Body(latest_json(manifest_version, fixture)),
        ),
        (tarball.as_str(), route),
    ])
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn pids(vcx: &mut VisualTestContext, handle: gpui::WindowHandle<kimbo::KimboWindow>) -> Vec<u32> {
    handle
        .update(vcx, |root, _, cx| {
            let mut v = Vec::new();
            root.tabs()
                .for_each_view(cx, |view, _| v.push(view.pane().pid()));
            v
        })
        .unwrap()
}

/// Watches for the app's restart; the cell gets its path.
fn watch_restart(cx: &mut TestAppContext) -> Rc<RefCell<Option<Option<PathBuf>>>> {
    let rx = cx.expect_restart();
    let cell: Rc<RefCell<Option<Option<PathBuf>>>> = Rc::default();
    let out = cell.clone();
    cx.spawn(async move |_| {
        if let Ok((path, _)) = rx.await {
            *out.borrow_mut() = Some(path);
        }
    })
    .detach();
    cell
}

/// The whole update flow with the fixtures: check, download, verify,
/// stage, swap, then every pane's processes are ended and the app
/// restarts into the bundle's path, which now holds 1.3.0.
#[gpui::test]
async fn install_restarts_after_sweeping(cx: &mut TestAppContext) {
    let server = tar_server("1.3.0");
    let base = server.base();
    let root = us::temp_dir("bundle");
    let bundle = make_bundle(&root, "1.2.0");
    let for_env = bundle.clone();
    let home = us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "1.2.0");
        env.bundle = Some(for_env);
        env
    });
    // Sessions are saved to the temp HOME's data folder.
    let data = DataPaths::for_home(&home);
    cx.update(|cx| {
        cx.set_global(Startup::load(data.clone(), &Settings::defaults()));
    });
    let restarted = watch_restart(cx);
    let (a, mut vcx) = us::open(cx).await;
    vcx.simulate_keystrokes("cmd-d");
    us::draw(&mut vcx);
    let (b, mut vcx_b) = us::open(cx).await;
    let mut all = pids(&mut vcx, a);
    all.extend(pids(&mut vcx_b, b));
    assert_eq!(all.len(), 3, "two panes in A, one in B");
    assert!(all.iter().all(|p| alive(*p)));
    print_marker(&mut vcx_b, b, "sweep-marker");

    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo::updater::state::start_install(cx));
    us::wait_until(&mut vcx, "the restart", |_| restarted.borrow().is_some());
    assert_eq!(
        restarted.borrow().clone(),
        Some(Some(bundle.clone())),
        "restarts into the running bundle's path"
    );
    assert_eq!(version_of(&bundle), "1.3.0", "the new bundle is in place");
    let exe = std::fs::metadata(bundle.join("Contents/MacOS/kimbo")).unwrap();
    assert_eq!(exe.permissions().mode() & 0o777, 0o755);
    assert_eq!(names(&root), ["Kimbo.app"], "no staging or .old left");
    let deadline = Instant::now() + Duration::from_secs(5);
    while all.iter().any(|p| alive(*p)) {
        assert!(Instant::now() < deadline, "panes still running: {all:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    // A close after the sweep (here B's, as a pane's exit or the OS could
    // start) and a periodic save change nothing on disk any more.
    vcx_b.update(|window, cx| window.dispatch_action(Box::new(kimbo::CloseWindow), cx));
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        use kimbo::session::book::{SaveReason, SessionSaver};
        assert!(SessionSaver::save_scrollback(cx, SaveReason::Periodic).is_none());
        assert!(SessionSaver::save_shape(cx).is_none());
    });
    // The restart saved like Quit: both windows with all three panes, and
    // B's pane naming a scrollback file that holds what it printed (a pane
    // that printed nothing saves no file). The panes the sweep ended never
    // replaced it.
    vcx.run_until_parked();
    let bytes = std::fs::read(data.dir().join("session.json")).expect("session.json written");
    let session = kimbo::session::parse(&bytes).expect("session parses");
    assert_eq!(session.windows.len(), 2, "both windows saved: {session:#?}");
    let leaves: Vec<Option<String>> = session
        .windows
        .iter()
        .flat_map(|w| w.tabs.iter())
        .flat_map(|t| t.tree.leaves())
        .map(|l| match l {
            ShapeNode::Leaf { scrollback, .. } => scrollback.clone(),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(leaves.len(), 3, "every pane: {leaves:?}");
    let names: Vec<String> = leaves.into_iter().flatten().collect();
    let marked = names.iter().any(|n| {
        scrollback_file::read(&data, n)
            .is_some_and(|raw| String::from_utf8_lossy(&raw).contains("sweep-marker"))
    });
    assert!(marked, "B's scrollback holds its output: {names:?}");
    std::fs::remove_dir_all(&root).ok();
}

/// Prints `marker` in the one pane of `handle` and waits until the engine
/// holds it as a row of output.
fn print_marker(
    vcx: &mut VisualTestContext,
    handle: gpui::WindowHandle<kimbo::KimboWindow>,
    marker: &str,
) {
    let view = handle
        .update(vcx, |root, _, _| {
            let panes = root.tabs().panes(root.tabs().active());
            panes.view(panes.active()).expect("pane").clone()
        })
        .unwrap();
    let line = format!("printf '%s\\n' {marker}\n");
    assert!(vcx.update(|_, cx| view.read(cx).pane().write(line.as_bytes())));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        vcx.run_until_parked();
        let found = vcx.update(|_, cx| {
            let engine = view.read(cx).pane().engine();
            let (_, rows) = engine.size();
            let top = -(engine.history_len() as isize);
            (top..rows as isize)
                .any(|y| row_text(&**engine, y).is_some_and(|r| r.trim_end() == marker))
        });
        if found {
            return;
        }
        assert!(Instant::now() < deadline, "the pane never printed {marker}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Running 2.1.0, stable is 2.0.1: a check finds nothing, Reinstall latest
/// stable installs 2.0.1 anyway and restarts.
#[gpui::test]
async fn reinstall_stable_allows_downgrade(cx: &mut TestAppContext) {
    let fixture = "app-2.0.1.tar.gz";
    let route = us::Route::Body(us::read_fixture(fixture));
    let server = tar_server_with("2.0.1", fixture, route);
    let base = server.base();
    let root = us::temp_dir("bundle");
    let bundle = make_bundle(&root, "2.1.0");
    let for_env = bundle.clone();
    us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "2.1.0");
        env.bundle = Some(for_env);
        env
    });
    let restarted = watch_restart(cx);
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the check", |vcx| {
        us::status(vcx) == UpdateUi::UpToDate
    });
    vcx.update(|_, cx| kimbo::updater::state::reinstall_stable(cx));
    us::wait_until(&mut vcx, "the restart", |_| restarted.borrow().is_some());
    assert_eq!(restarted.borrow().clone(), Some(Some(bundle.clone())));
    assert_eq!(version_of(&bundle), "2.0.1", "downgraded");
    std::fs::remove_dir_all(&root).ok();
}

/// The stable feed names a Kimbo 1 release, correctly signed: Reinstall
/// latest stable refuses it before the download.
#[gpui::test]
async fn reinstall_stable_refuses_kimbo_1(cx: &mut TestAppContext) {
    let server = tar_server("1.3.0");
    let base = server.base();
    let root = us::temp_dir("bundle");
    let bundle = make_bundle(&root, "2.1.2");
    let for_env = bundle.clone();
    us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "2.1.2");
        env.bundle = Some(for_env);
        env
    });
    let restarted = watch_restart(cx);
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo::updater::state::reinstall_stable(cx));
    us::wait_until(&mut vcx, "the end of it", |vcx| {
        restarted.borrow().is_some() || matches!(us::status(vcx), UpdateUi::Failed(_))
    });
    assert_eq!(version_of(&bundle), "2.1.2", "the app is unchanged");
    assert_eq!(server.hits("v1.3.0/Kimbo.app.tar.gz"), 0, "no download");
    assert!(
        matches!(
            us::status(&mut vcx),
            UpdateUi::Failed(UpdateError::Manifest(_))
        ),
        "{:?}",
        us::status(&mut vcx)
    );
    assert!(restarted.borrow().is_none(), "no restart");
    std::fs::remove_dir_all(&root).ok();
}

/// The stable feed names a newer pre-release: someone on the stable
/// channel is not offered it.
#[gpui::test]
async fn the_stable_channel_refuses_a_pre_release(cx: &mut TestAppContext) {
    let server = tar_server("2.1.2-unstable.1");
    let base = server.base();
    us::install_app(cx, |home| us::env_for(&base, home, "2.1.1"));
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the answer", |vcx| !us::status(vcx).busy());
    assert!(
        matches!(
            us::status(&mut vcx),
            UpdateUi::Failed(UpdateError::Manifest(_))
        ),
        "{:?}",
        us::status(&mut vcx)
    );
}

/// Not running from an app bundle (tests, `cargo run`): the install is
/// refused, nothing restarts.
#[gpui::test]
async fn install_refuses_without_a_bundle(cx: &mut TestAppContext) {
    let server = tar_server("1.3.0");
    let base = server.base();
    us::install_app(cx, |home| us::env_for(&base, home, "1.2.0"));
    let restarted = watch_restart(cx);
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo::updater::state::start_install(cx));
    us::wait_until(&mut vcx, "the refusal", |vcx| {
        matches!(us::status(vcx), UpdateUi::Failed(UpdateError::Install(_)))
    });
    assert!(restarted.borrow().is_none(), "no restart");
}

/// The install failed with an `Install` error; its text.
fn install_failure(vcx: &mut VisualTestContext) -> String {
    us::wait_until(vcx, "the refusal", |vcx| {
        matches!(us::status(vcx), UpdateUi::Failed(_))
    });
    match us::status(vcx) {
        UpdateUi::Failed(UpdateError::Install(text)) => text,
        other => panic!("not an install error: {other:?}"),
    }
}

/// A signed tarball whose app is not what the manifest says (version or
/// bundle id) is refused after staging: the bundle is unchanged, the
/// staging folder is gone and nothing restarts.
#[gpui::test]
async fn staged_app_must_be_the_release_the_manifest_names(cx: &mut TestAppContext) {
    // The manifest calls the 1.3.0 tarball 1.4.0.
    let server = tar_server("1.4.0");
    let base = server.base();
    let root = us::temp_dir("bundle");
    let bundle = make_bundle(&root, "1.2.0");
    let before = tree(&bundle);
    let for_env = bundle.clone();
    us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "1.2.0");
        env.bundle = Some(for_env);
        env
    });
    let restarted = watch_restart(cx);
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo::updater::state::start_install(cx));
    let text = install_failure(&mut vcx);
    assert!(text.contains("version 1.3.0, not 1.4.0"), "{text}");
    assert_eq!(tree(&bundle), before, "the bundle is unchanged");
    assert_eq!(names(&root), ["Kimbo.app"], "no staging folder left");
    assert!(restarted.borrow().is_none(), "no restart");
    std::fs::remove_dir_all(&root).ok();
}

#[gpui::test]
async fn staged_app_must_have_the_channels_bundle_id(cx: &mut TestAppContext) {
    let server = tar_server("1.3.0");
    let base = server.base();
    let root = us::temp_dir("bundle");
    let bundle = make_bundle(&root, "1.2.0");
    let before = tree(&bundle);
    let for_env = bundle.clone();
    us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "1.2.0");
        // The fixture is com.kimbo.terminal.test.
        env.seams = env.seams.bundle_id("com.kimbo.terminal");
        env.bundle = Some(for_env);
        env
    });
    let restarted = watch_restart(cx);
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo::updater::state::start_install(cx));
    let text = install_failure(&mut vcx);
    assert!(
        text.contains("com.kimbo.terminal.test, not com.kimbo.terminal"),
        "{text}"
    );
    assert_eq!(tree(&bundle), before, "the bundle is unchanged");
    assert_eq!(names(&root), ["Kimbo.app"], "no staging folder left");
    assert!(restarted.borrow().is_none(), "no restart");
    std::fs::remove_dir_all(&root).ok();
}

/// A bundle in a folder the app cannot write to fails before anything is
/// downloaded, with copy that says what to do.
#[gpui::test]
async fn unwritable_folder_fails_before_the_download(cx: &mut TestAppContext) {
    let server = tar_server("1.3.0");
    let base = server.base();
    let root = us::temp_dir("bundle");
    let bundle = make_bundle(&root, "1.2.0");
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
    let for_env = bundle.clone();
    us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "1.2.0");
        env.bundle = Some(for_env);
        env
    });
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo::updater::state::start_install(cx));
    let text = install_failure(&mut vcx);
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(text.contains("is not writable"), "{text}");
    assert_eq!(
        server.hits("v1.3.0/Kimbo.app.tar.gz"),
        0,
        "nothing was downloaded"
    );
    std::fs::remove_dir_all(&root).ok();
}

/// A translocated copy is refused for what it is.
#[test]
fn translocated_apps_are_refused() {
    let root = us::temp_dir("transloc");
    let app = make_bundle(&root.join("AppTranslocation/ABC/d"), "1.2.0");
    match check_target(&app) {
        Err(UpdateError::Install(text)) => {
            assert!(text.contains("temporary location"), "{text}")
        }
        other => panic!("{other:?}"),
    }
    std::fs::remove_dir_all(&root).ok();
}

/// Putting the new bundle in place fails and so does moving the old one
/// back: the error names where the old app is, and neither app is
/// deleted.
#[test]
fn failed_rollback_keeps_both_apps() {
    let root = us::temp_dir("rollback");
    let current = make_bundle(&root, "1.2.0");
    let before = tree(&current);
    let staged = make_bundle(&root.join(".stage"), "1.3.0");
    let blocker = current.clone();
    let r = swap_and_clean(&current, &staged, SwapMode::Renames, &mut || {
        // A file where the bundle was: neither folder can be renamed onto it.
        std::fs::write(&blocker, b"in the way").unwrap();
    });
    let old = root.join(format!("Kimbo.app.old-{}", std::process::id()));
    match r {
        Err(UpdateError::Install(text)) => {
            assert!(text.contains(&old.display().to_string()), "{text}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(tree(&old), before, "the old app is whole");
    assert_eq!(version_of(&staged), "1.3.0", "the new app is kept");
    std::fs::remove_dir_all(&root).ok();
}

/// A reinstall asked while a download runs does nothing, and leaves
/// nothing behind: a later check that finds a release only offers it.
#[gpui::test]
async fn a_refused_reinstall_does_not_install_later(cx: &mut TestAppContext) {
    let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server = tar_server_with(
        "1.3.0",
        "app-1.3.0.tar.gz",
        us::Route::Gated(us::read_fixture("app-1.3.0.tar.gz"), gate.clone()),
    );
    let base = server.base();
    let root = us::temp_dir("bundle");
    let bundle = make_bundle(&root, "1.2.0");
    let for_env = bundle.clone();
    us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "1.2.0");
        env.bundle = Some(for_env);
        env
    });
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo::updater::state::start_install(cx));
    us::wait_until(&mut vcx, "the download", |vcx| {
        matches!(us::status(vcx), UpdateUi::Downloading(_))
    });
    // Busy: refused.
    vcx.update(|_, cx| kimbo::updater::state::reinstall_stable(cx));
    vcx.update(|_, cx| kimbo::updater::state::cancel(cx));
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    us::wait_until(&mut vcx, "the cancel", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the check", |vcx| {
        us::status(vcx) != UpdateUi::Checking
    });
    assert!(
        matches!(us::status(&mut vcx), UpdateUi::Available(_)),
        "only offered: {:?}",
        us::status(&mut vcx)
    );
    assert_eq!(version_of(&bundle), "1.2.0");
    std::fs::remove_dir_all(&root).ok();
}

// The notify socket. Every socket lives under a short temp folder (a
// Unix socket path is limited to 104 bytes), never the user's home.

mod notify_socket {
    use std::io::Write;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use gpui::{TestAppContext, VisualTestContext};
    use kimbo::claude::monitor::{ClaudeMonitor, HUD_POLL};
    use kimbo::claude::notify::{NotifyEvent, NotifyKind};
    use kimbo::claude::notify_socket::{
        clear_stale_socket, socket_path, ClearError, Incoming, NotifyListener, MAX_CONNECTIONS,
    };
    use kimbo::claude::probe::ProcessTable;
    use kimbo::claude::{ClaudeEnv, ClaudeHome};
    use kimbo::settings::{self, model::Tri};
    use kimbo::{open_main_window, TerminalLaunch};
    use kimbo_claude_notify::{encode_event_line, HookPayload, NotifyKind as HookKind};
    use kimbo_core::showing::Reply;

    /// Held while a test here spawns a process or binds a socket that
    /// must not leak into one.
    static SPAWNS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A fresh short temp home, removed on drop.
    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kx{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            Home(dir)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn stop_line(session: &str) -> String {
        encode_event_line(
            &HookPayload {
                session_id: session.into(),
                kind: HookKind::Stop,
                message: None,
                notification_type: None,
            },
            1234,
        )
    }

    fn send(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut s = UnixStream::connect(path)?;
        s.write_all(bytes)?;
        Ok(())
    }

    fn recv_within(
        rx: &async_channel::Receiver<Incoming>,
        within: Duration,
    ) -> Option<NotifyEvent> {
        let deadline = Instant::now() + within;
        loop {
            if let Ok(Incoming::Event(ev)) = rx.try_recv() {
                return Some(ev);
            }
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn listener_delivers_a_hook_line() {
        let home = Home::new();
        let path = socket_path(&home.0);
        assert_eq!(path, home.0.join(".kimbo").join("notify.sock"));
        let (tx, rx) = async_channel::bounded(64);
        let _listener = NotifyListener::spawn(path.clone(), tx).expect("binds");
        assert_eq!(mode(path.parent().unwrap()), 0o700, "the folder");
        assert_eq!(mode(&path), 0o600, "the socket");
        assert!(std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_socket());

        send(&path, stop_line("abc-123").as_bytes()).unwrap();
        let ev = recv_within(&rx, Duration::from_secs(1)).expect("the event");
        assert_eq!(
            ev,
            NotifyEvent {
                session_id: "abc-123".into(),
                kind: NotifyKind::Stop,
                ts: 1234,
                message: None,
                about: None,
            }
        );
    }

    /// Sends a request to show `/a/plan.md`, and gives what comes back.
    fn ask(path: &Path) -> String {
        let mut stream = UnixStream::connect(path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream
            .write_all(b"{\"kind\":\"show\",\"path\":\"/a/plan.md\",\"pid\":7}\n")
            .unwrap();
        let mut answer = String::new();
        std::io::Read::read_to_string(&mut stream, &mut answer).unwrap();
        answer
    }

    #[test]
    fn a_request_to_show_a_file_is_answered() {
        let home = Home::new();
        let path = socket_path(&home.0);
        let (tx, rx) = async_channel::bounded(64);
        let listener = NotifyListener::spawn(path.clone(), tx).expect("binds");
        let app = std::thread::spawn(move || {
            let mut asked = 0;
            while let Ok(Incoming::Show(show)) = rx.recv_blocking() {
                assert_eq!(show.request.target.path, Path::new("/a/plan.md"));
                assert_eq!((show.request.pid, &show.request.session), (7, &None));
                asked += 1;
                show.answer(Reply(Ok(())));
            }
            asked
        });
        assert_eq!(ask(&path), "{\"ok\":true}\n");
        let answers: Vec<String> = (0..20).map(|_| ask(&path)).collect();
        assert!(
            answers.contains(&"{\"ok\":false,\"why\":\"too-many\"}\n".to_owned()),
            "a flood is refused: {answers:?}"
        );
        drop(listener);
        assert!(app.join().unwrap() < 20);
    }

    #[test]
    fn stale_socket_is_replaced_live_one_is_not() {
        let home = Home::new();
        let path = socket_path(&home.0);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A dead socket of ours: bound, then its listener gone. A process
        // spawned beside the bind (macOS sets close-on-exec after
        // `socket()`) can inherit the listener and keep it alive, so the
        // tests here that spawn hold SPAWNS, and the socket must be seen
        // dead before the test goes on.
        {
            let _spawns = SPAWNS.lock().unwrap_or_else(|e| e.into_inner());
            drop(UnixListener::bind(&path).unwrap());
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(&path).is_ok() {
            assert!(Instant::now() < deadline, "the dead socket stays alive");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(path.exists());
        let (tx, rx) = async_channel::bounded(64);
        let listener = NotifyListener::spawn(path.clone(), tx).expect("a dead socket is replaced");
        send(&path, stop_line("s1").as_bytes()).unwrap();
        assert!(recv_within(&rx, Duration::from_secs(1)).is_some());
        drop(listener);

        // A live one, held by the test: spawn yields, the test's keeps
        // accepting.
        let held = UnixListener::bind(&path).unwrap();
        assert!(matches!(
            clear_stale_socket(&path),
            Err(ClearError::AlreadyListening)
        ));
        let (tx, _rx) = async_channel::bounded(64);
        assert!(NotifyListener::spawn(path.clone(), tx).is_err());
        let _c = UnixStream::connect(&path).unwrap();
        held.set_nonblocking(true).unwrap();
        assert!(held.accept().is_ok(), "the test's listener still accepts");
    }

    #[test]
    fn refuses_symlinks_other_files_and_open_folders() {
        let home = Home::new();
        let path = socket_path(&home.0);
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();

        // A symlink at the socket's path: refused, its target untouched.
        let target = home.0.join("target");
        std::fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(matches!(
            clear_stale_socket(&path),
            Err(ClearError::Unsafe(_))
        ));
        let (tx, _rx) = async_channel::bounded(64);
        assert!(NotifyListener::spawn(path.clone(), tx).is_err());
        assert!(std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        std::fs::remove_file(&path).unwrap();

        // A plain file: not ours to remove.
        std::fs::write(&path, b"junk").unwrap();
        let (tx, _rx) = async_channel::bounded(64);
        assert!(NotifyListener::spawn(path.clone(), tx).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"junk");
        std::fs::remove_file(&path).unwrap();

        // The folder a symlink: refused.
        let real = home.0.join("real");
        std::fs::create_dir_all(&real).unwrap();
        // (with the lock file the starts above left beside the socket)
        std::fs::remove_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(&real, &dir).unwrap();
        let (tx, _rx) = async_channel::bounded(64);
        assert!(NotifyListener::spawn(path.clone(), tx).is_err());
        assert!(!real.join("notify.sock").exists());
        std::fs::remove_file(&dir).unwrap();

        // A folder others may enter is closed to 0700 first.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        let (tx, _rx) = async_channel::bounded(64);
        let _l = NotifyListener::spawn(path.clone(), tx).expect("binds");
        assert_eq!(mode(&dir), 0o700);
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.uid(), std::fs::metadata(&home.0).unwrap().uid());
    }

    /// The resident set of process `pid`, in KiB (`ps`).
    fn rss_kib(pid: u32) -> Option<u64> {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }

    /// The listener at `path`, in a child process of this test binary
    /// (`listener_in_child`).
    fn spawn_listener(path: &Path) -> std::process::Child {
        use std::process::{Command, Stdio};
        let _spawns = SPAWNS.lock().unwrap_or_else(|e| e.into_inner());
        Command::new(std::env::current_exe().unwrap())
            .args([
                "notify_socket::listener_in_child",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("KIMBO_TEST_SOCKET", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap()
    }

    /// The lines of `stdout`, read on a thread of their own.
    fn lines_of(stdout: std::process::ChildStdout) -> std::sync::mpsc::Receiver<String> {
        use std::io::BufRead as _;
        let (lines_tx, lines) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
            {
                if lines_tx.send(line).is_err() {
                    return;
                }
            }
        });
        lines
    }

    /// Sends 1000 valid lines from 10 threads, within five seconds.
    fn flood(path: &Path) {
        let started = Instant::now();
        let flood: Vec<_> = (0..10)
            .map(|t| {
                let path = path.to_path_buf();
                std::thread::spawn(move || {
                    for i in 0..100 {
                        send(&path, stop_line(&format!("flood-{t}-{i}")).as_bytes()).ok();
                    }
                })
            })
            .collect();
        for f in flood {
            f.join().unwrap();
        }
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// The listener runs alone in a child process of this test binary
    /// (`listener_in_child`), so the RSS measured is the listener's only,
    /// not the other tests' running beside it; this test attacks it and
    /// samples the child's RSS before and during the attack.
    #[test]
    fn socket_survives_hostile_peers() {
        let home = Home::new();
        let path = socket_path(&home.0);
        let mut child = spawn_listener(&path);
        let pid = child.id();
        let lines = lines_of(child.stdout.take().unwrap());
        let mut all = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let line = lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("the child never got ready");
            all.push(line.clone());
            // libtest prints the test's name on the same line first.
            if line.ends_with("ready") {
                break;
            }
        }
        let before = rss_kib(pid).expect("the child's RSS");
        // Samples the child's RSS until told to stop; gives the peak.
        let sampling = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let flag = sampling.clone();
        let sampler = std::thread::spawn(move || {
            let mut peak = 0;
            while flag.load(Ordering::SeqCst) {
                if let Some(r) = rss_kib(pid) {
                    peak = peak.max(r);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            peak
        });

        // A 10 MB line: dropped, the connection closed (the write fails).
        {
            let big = vec![b'a'; 10 * 1024 * 1024];
            send(&path, &big).ok();
        }
        // Invalid UTF-8, then a line that is no event.
        send(&path, b"{\"session_id\":\"\xff\xfe\",\"kind\":\"stop\"}\n").ok();
        send(&path, b"rm -rf /\n").ok();
        // 40 connections held open without a newline: at most
        // MAX_CONNECTIONS readers, each gone after its 2 s.
        let idle: Vec<UnixStream> = (0..40)
            .filter_map(|_| {
                let mut s = UnixStream::connect(&path).ok()?;
                s.write_all(b"{\"session_id\":").ok();
                Some(s)
            })
            .collect();
        const { assert!(MAX_CONNECTIONS < 40) };
        std::thread::sleep(Duration::from_millis(2300));
        // 1000 valid lines within five seconds from 10 threads.
        flood(&path);

        // A valid line after all that (the server given a moment to
        // drain the flood's queued connections, which the OS refuses
        // past its backlog): delivered within 2 s, the idle peers still
        // holding their connections.
        std::thread::sleep(Duration::from_millis(200));
        send(&path, stop_line("after").as_bytes()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut after = false;
        while !after {
            let Ok(line) = lines.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            else {
                break;
            };
            after = line == "ev after";
            all.push(line);
        }
        sampling.store(false, Ordering::SeqCst);
        let peak = sampler.join().unwrap();
        drop(idle);
        drop(child.stdin.take());
        let status = child.wait().unwrap();
        while let Ok(line) = lines.recv_timeout(Duration::from_secs(5)) {
            all.push(line);
        }
        let text = all.join("\n");
        assert!(after, "the line after the attack never arrived: {text}");
        // Nothing of the above arrived but flood lines and the last one.
        let events: Vec<&String> = all.iter().filter(|l| l.starts_with("ev ")).collect();
        for ev in &events {
            assert!(
                ev.starts_with("ev flood-") || ev.as_str() == "ev after",
                "{ev}"
            );
        }
        let flood_got = events.iter().filter(|l| l.starts_with("ev flood-")).count();
        assert!(flood_got <= 1000, "{flood_got} flood events");
        assert!(status.success(), "{text}");
        assert!(text.contains("1 passed"), "the child ran nothing: {text}");
        let grew = peak.saturating_sub(before);
        assert!(
            grew < 16 * 1024,
            "RSS grew {grew} KiB (peak {peak}, before {before})"
        );
    }

    /// The listener for `socket_survives_hostile_peers`: binds the path in
    /// `KIMBO_TEST_SOCKET`, prints `ready`, then `ev <session>` for every
    /// event, until its stdin closes.
    #[test]
    #[ignore = "run by socket_survives_hostile_peers"]
    fn listener_in_child() {
        let path = PathBuf::from(std::env::var_os("KIMBO_TEST_SOCKET").expect("the socket path"));
        let (tx, rx) = async_channel::bounded(2048);
        let _listener = NotifyListener::spawn(path, tx).expect("binds");
        std::thread::spawn(move || {
            while let Ok(Incoming::Event(ev)) = rx.recv_blocking() {
                println!("ev {}", ev.session_id);
            }
        });
        println!("ready");
        let mut sink = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin(), &mut sink).ok();
    }

    /// Well over the burst plus a second's refill, as fast as one peer
    /// can: the rate cap drops some of it.
    #[test]
    fn rate_cap_drops_a_flood() {
        use kimbo::claude::notify_socket::{EVENTS_PER_SEC, EVENT_BURST};
        let home = Home::new();
        let path = socket_path(&home.0);
        let (tx, rx) = async_channel::bounded(10_000);
        let spawned = Instant::now();
        let _listener = NotifyListener::spawn(path.clone(), tx).expect("binds");
        const SENT: usize = 3000;
        // One peer, one connection after another: the readers keep up, so
        // the reader cap and the listen backlog drop next to nothing and
        // what is missing is the rate cap's.
        for i in 0..SENT {
            send(&path, stop_line(&format!("r-{i}")).as_bytes()).ok();
        }
        // The readers still running finish.
        std::thread::sleep(Duration::from_millis(100));
        let elapsed = spawned.elapsed().as_secs_f64();
        let mut got = 0usize;
        while rx.try_recv().is_ok() {
            got += 1;
        }
        let allowed = (EVENT_BURST + EVENTS_PER_SEC * elapsed) as usize;
        assert!(got > 0, "nothing arrived");
        assert!(
            got <= allowed,
            "{got} events in {elapsed:.2} s, the cap allows {allowed}"
        );
        assert!(got < SENT, "nothing was dropped");
    }

    /// Only a refused connection makes a socket stale: one we may not
    /// connect to (mode 000) is an error and stays.
    #[test]
    fn a_socket_we_cannot_probe_is_not_removed() {
        let home = Home::new();
        let path = socket_path(&home.0);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let held = {
            let _spawns = SPAWNS.lock().unwrap_or_else(|e| e.into_inner());
            UnixListener::bind(&path).unwrap()
        };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(
            matches!(clear_stale_socket(&path), Err(ClearError::Io(_))),
            "a probe that fails without a refusal is an error"
        );
        assert!(path.exists(), "the live socket was removed");
        let (tx, _rx) = async_channel::bounded(4);
        assert!(NotifyListener::spawn(path.clone(), tx).is_err());
        assert!(path.exists());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _c = UnixStream::connect(&path).unwrap();
        held.set_nonblocking(true).unwrap();
        assert!(held.accept().is_ok(), "the test's listener still accepts");
    }

    /// Two starts at once: while another holds the lock beside the socket,
    /// this one yields and leaves the (dead) socket there alone.
    #[test]
    fn a_start_yields_while_another_holds_the_lock() {
        let home = Home::new();
        let path = socket_path(&home.0);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        {
            let _spawns = SPAWNS.lock().unwrap_or_else(|e| e.into_inner());
            drop(UnixListener::bind(&path).unwrap());
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(&path).is_ok() {
            assert!(Instant::now() < deadline, "the dead socket stays alive");
            std::thread::sleep(Duration::from_millis(20));
        }
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("sock.lock"))
            .unwrap();
        lock.lock().unwrap();
        let ino = std::fs::symlink_metadata(&path).unwrap().ino();
        let (tx, _rx) = async_channel::bounded(4);
        assert!(NotifyListener::spawn(path.clone(), tx).is_err());
        assert_eq!(
            std::fs::symlink_metadata(&path).unwrap().ino(),
            ino,
            "the socket was cleared or bound under another's lock"
        );
        lock.unlock().unwrap();
        let (tx, _rx) = async_channel::bounded(4);
        let _l = NotifyListener::spawn(path.clone(), tx).expect("binds once the lock is free");
    }

    #[test]
    fn drop_removes_only_our_file() {
        let home = Home::new();
        let path = socket_path(&home.0);
        let (tx, _rx) = async_channel::bounded(64);
        let listener = NotifyListener::spawn(path.clone(), tx).unwrap();
        drop(listener);
        assert!(!path.exists(), "our socket is gone");

        let (tx, _rx) = async_channel::bounded(64);
        let listener = NotifyListener::spawn(path.clone(), tx).unwrap();
        // Someone replaced the file with a socket of their own.
        std::fs::remove_file(&path).unwrap();
        let other = UnixListener::bind(&path).unwrap();
        drop(listener);
        assert!(path.exists(), "the other socket stays");
        let _c = UnixStream::connect(&path).unwrap();
        other.set_nonblocking(true).unwrap();
        assert!(other.accept().is_ok());
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "SPAWNS is held while the window opens; nothing awaited here needs the lock"
    )]
    /// The app over a short temp home with the notify socket started and
    /// the monitor on a fixture table; Claude runs in the first pane.
    async fn app_with_socket(
        cx: &mut TestAppContext,
    ) -> (
        Home,
        gpui::WindowHandle<kimbo::KimboWindow>,
        VisualTestContext,
        String,
    ) {
        cx.executor().allow_parking();
        let home = Home::new();
        let h = home.0.clone();
        let rows: std::sync::Arc<std::sync::Mutex<Vec<(u32, u32, String)>>> = Default::default();
        let source = rows.clone();
        cx.update(|cx| {
            kimbo::init(cx);
            cx.set_global(TerminalLaunch::isolated_sh(h.clone()));
            kimbo::claude::install(
                cx,
                ClaudeEnv {
                    home: Some(ClaudeHome::new(&h)),
                    path: h.join("bin").into_os_string(),
                    shell: "/bin/sh".into(),
                },
            );
            ClaudeMonitor::start(cx);
            ClaudeMonitor::set_table_source(
                cx,
                Box::new(move || Some(ProcessTable(source.lock().unwrap().clone()))),
            );
            kimbo::settings_apply::install(cx, Some(kimbo::data::DataPaths::for_home(&h)));
            settings::update(cx, |s| s.prefs.notify_on_stop = Tri::On);
            kimbo::claude::notify_socket::start(cx);
        });
        let spawns = SPAWNS.lock().unwrap_or_else(|e| e.into_inner());
        let handle = cx.update(open_main_window).await.expect("window opens");
        let mut vcx = VisualTestContext::from_window(handle.into(), cx);
        vcx.update(|window, _| window.activate_window());
        vcx.run_until_parked();
        drop(spawns);
        let pid = handle
            .update(&mut vcx, |root, _, cx| {
                let g = root.tabs().panes(0);
                g.view(g.ids()[0]).unwrap().read(cx).pane().pid()
            })
            .unwrap();
        let session = "6523937f-34ba-4eec-b5f8-000000700001".to_string();
        let dir = h.join(".claude/sessions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("700001.json"),
            format!(
                r#"{{"pid":700001,"sessionId":"{session}","cwd":"/work/proj","startedAt":{},"status":"idle"}}"#,
                now_ms() - 60_000
            ),
        )
        .unwrap();
        rows.lock().unwrap().push((700_001, pid, "claude".into()));
        vcx.executor().advance_clock(HUD_POLL);
        vcx.run_until_parked();
        (home, handle, vcx, session)
    }

    /// The bind (folder checks, the lock, a probe of a stale socket) runs
    /// off the UI thread: `start` returns before the socket exists, and it
    /// is there once the background work ran. A stop before the bind
    /// finished leaves no socket behind.
    #[gpui::test]
    async fn the_bind_runs_off_the_ui_thread(cx: &mut TestAppContext) {
        // Why: the listener's own thread runs outside the test scheduler.
        cx.executor().allow_parking();
        let home = Home::new();
        let path = socket_path(&home.0);
        let h = home.0.clone();
        let bound_at_once = cx.update(|cx| {
            kimbo::claude::install(
                cx,
                ClaudeEnv {
                    home: Some(ClaudeHome::new(&h)),
                    path: h.join("bin").into_os_string(),
                    shell: "/bin/sh".into(),
                },
            );
            kimbo::claude::notify_socket::start(cx);
            path.exists()
        });
        assert!(!bound_at_once, "start bound the socket on the UI thread");
        cx.run_until_parked();
        assert!(path.exists(), "the socket is bound once the work ran");
        cx.update(kimbo::claude::notify_socket::stop);
        assert!(!path.exists());

        // Stopped before the bind finished: nothing stays.
        cx.update(|cx| {
            kimbo::claude::notify_socket::start(cx);
            kimbo::claude::notify_socket::stop(cx);
        });
        cx.run_until_parked();
        assert!(!path.exists(), "a stop before the bind left the socket");
    }

    #[gpui::test]
    async fn socket_event_reaches_the_pane(cx: &mut TestAppContext) {
        let (home, handle, mut vcx, session) = app_with_socket(cx).await;
        let path = socket_path(&home.0);
        assert!(path.exists(), "the socket is bound in the temp home");
        // The pane has the focus: only a window in the background is told.
        vcx.deactivate_window();
        send(&path, stop_line(&session).as_bytes()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            vcx.run_until_parked();
            let toasts = handle.update(&mut vcx, |r, _, _| r.toasts()).unwrap();
            if let Some(t) = toasts.first() {
                assert!(t.message.starts_with("Claude finished in "), "{t:?}");
                break;
            }
            assert!(Instant::now() < deadline, "no toast from the socket");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[gpui::test]
    async fn quit_removes_the_socket(cx: &mut TestAppContext) {
        let (home, _handle, mut vcx, _session) = app_with_socket(cx).await;
        let path = socket_path(&home.0);
        assert!(path.exists());
        vcx.update(|_, cx| cx.set_global(kimbo::QuitRequests::default()));
        vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo::Quit), cx));
        let deadline = Instant::now() + Duration::from_secs(5);
        while vcx.read(|cx| cx.global::<kimbo::QuitRequests>().0) == 0 {
            assert!(Instant::now() < deadline, "never quit");
            std::thread::sleep(Duration::from_millis(10));
            vcx.run_until_parked();
        }
        assert!(!path.exists(), "the quit left the socket behind");
    }
}

// Claude's hooks, statusLine and wrappers. Every Claude home is a temp
// folder given to the installer through `ClaudeHome::new`; the processes
// run here get a temp HOME and CFFIXED_USER_HOME. Nothing reads or
// writes the user's real home.

mod claude_install {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use gpui::{TestAppContext, VisualTestContext};
    use kimbo::claude::claude_install::{
        ClaudeInstaller, HookStatus, HooksOutcome, StatusLineAction, NOTIFY_SIDECAR,
        STATUSLINE_SIDECAR,
    };
    use kimbo::claude::monitor::{ClaudeMonitor, HUD_POLL};
    use kimbo::claude::probe::ProcessTable;
    use kimbo::claude::{ClaudeEnv, ClaudeHome};
    use kimbo::data::DataPaths;
    use kimbo::settings::{self, model::Settings, model::Tri};
    use kimbo::toast::{ToastInfo, ToastKind};
    use kimbo::{open_main_window, KimboWindow, TerminalLaunch};

    /// A fresh short temp folder (a socket path must stay under 104
    /// bytes), removed on drop.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kci{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            // The real path (macOS /var is a link to /private/var), so
            // paths compare with what the installer resolves.
            Tmp(std::fs::canonicalize(&dir).unwrap())
        }

        fn claude(&self) -> PathBuf {
            self.0.join(".claude")
        }

        fn settings(&self) -> PathBuf {
            self.claude().join("settings.json")
        }

        fn data_dir(&self) -> PathBuf {
            DataPaths::for_home(&self.0).dir().to_path_buf()
        }

        /// Stand-in helpers (never run) in `<tmp>/sidecars`.
        fn sidecars(&self) -> PathBuf {
            let dir = self.0.join("sidecars");
            std::fs::create_dir_all(&dir).unwrap();
            for name in [NOTIFY_SIDECAR, STATUSLINE_SIDECAR] {
                std::fs::write(dir.join(name), "stand-in, never run").unwrap();
            }
            dir
        }

        fn installer(&self) -> ClaudeInstaller {
            ClaudeInstaller::new(
                ClaudeHome::new(&self.0),
                &DataPaths::for_home(&self.0),
                self.sidecars(),
            )
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    /// Every file under `dir` (links not followed), relative, sorted.
    fn files(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).unwrap().flatten() {
                let path = entry.path();
                if std::fs::symlink_metadata(&path).unwrap().is_dir() {
                    stack.push(path);
                } else {
                    out.push(path.strip_prefix(dir).unwrap().display().to_string());
                }
            }
        }
        out.sort();
        out
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    fn json(path: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// A settings file with other keys and other tools' hooks.
    const OTHERS: &str = r#"{
  "model": "opus",
  "permissions": { "allow": ["Bash(ls:*)"], "deny": [] },
  "hooks": {
    "Stop": [
      { "matcher": "", "hooks": [{ "type": "command", "command": "/opt/other/stop.sh", "timeout": 5 }] }
    ],
    "PreToolUse": [
      { "matcher": "Bash", "hooks": [{ "type": "command", "command": "/opt/other/pre.sh" }] }
    ]
  },
  "env": { "FOO": "bar" }
}"#;

    #[test]
    fn installer_writes_only_inside_the_temp_home() {
        let tmp = Tmp::new();
        let inst = tmp.installer();
        for p in [
            inst.settings_path(),
            inst.notify_wrapper_path(),
            inst.statusline_wrapper_path(),
            inst.backup_path(),
        ] {
            assert!(
                p.starts_with(&tmp.0),
                "{} is outside the temp home",
                p.display()
            );
        }
        assert_eq!(inst.hooks_status(), HookStatus::NotInstalled);
        assert_eq!(inst.install_hooks().unwrap(), HooksOutcome::Installed);
        assert_eq!(
            inst.install_statusline(false).unwrap(),
            StatusLineAction::InstallSilently
        );
        assert_eq!(inst.hooks_status(), HookStatus::Installed);
        assert_eq!(
            files(&tmp.0),
            [
                ".claude/kimbo-notify.sh",
                ".claude/kimbo-statusline.sh",
                ".claude/settings.json",
                "sidecars/kimbo-claude-notify",
                "sidecars/kimbo-claude-statusline",
            ],
            "nothing else is created, no temp file is left"
        );
        assert_eq!(mode(&inst.notify_wrapper_path()), 0o755);
        assert_eq!(mode(&inst.statusline_wrapper_path()), 0o755);
        let v = json(&tmp.settings());
        let wrapper = inst.notify_wrapper_path().display().to_string();
        for event in ["Stop", "Notification"] {
            assert_eq!(
                v.pointer(&format!("/hooks/{event}/0/hooks/0/command")),
                Some(&serde_json::Value::from(wrapper.clone()))
            );
        }
        assert_eq!(
            v.pointer("/statusLine/command").and_then(|c| c.as_str()),
            Some(inst.statusline_wrapper_path().to_str().unwrap())
        );
        // Again: nothing changes, not even the file's inode.
        let ino = std::fs::metadata(tmp.settings()).unwrap().ino();
        assert_eq!(inst.install_hooks().unwrap(), HooksOutcome::NoOp);
        assert_eq!(
            inst.install_statusline(false).unwrap(),
            StatusLineAction::AlreadyOurs
        );
        assert_eq!(std::fs::metadata(tmp.settings()).unwrap().ino(), ino);
    }

    /// The stand-in helpers inside a copy macOS runs from a random folder.
    fn translocated(tmp: &Tmp) -> PathBuf {
        let dir = tmp
            .0
            .join("AppTranslocation/1234/d/Kimbo.app/Contents/MacOS");
        std::fs::create_dir_all(&dir).unwrap();
        for name in [NOTIFY_SIDECAR, STATUSLINE_SIDECAR] {
            std::fs::write(dir.join(name), "stand-in, never run").unwrap();
        }
        dir
    }

    /// Hooks into a copy that goes away would run whatever is there later.
    #[test]
    fn a_temporary_copy_never_gets_the_hooks() {
        let tmp = Tmp::new();
        let (home, data) = (ClaudeHome::new(&tmp.0), DataPaths::for_home(&tmp.0));
        let image = PathBuf::from("/Volumes/kimbo-no-such-image/Kimbo.app/Contents/MacOS");
        for helpers in [translocated(&tmp), image] {
            let inst = ClaudeInstaller::new(home.clone(), &data, &helpers);
            for refused in [
                inst.install_hooks().map(|_| ()),
                inst.install_statusline(false).map(|_| ()),
                inst.install_statusline(true).map(|_| ()),
            ] {
                let why = format!("{:#}", refused.unwrap_err());
                assert!(why.contains("Applications"), "{why}");
            }
            assert!(!tmp.claude().exists(), "something was written");
        }

        // The installed copy's hooks stay as they are.
        let installed = tmp.installer();
        installed.install_hooks().unwrap();
        installed.install_statusline(false).unwrap();
        let read = |p: PathBuf| std::fs::read(p).unwrap();
        let before = [
            read(installed.notify_wrapper_path()),
            read(installed.statusline_wrapper_path()),
            read(tmp.settings()),
        ];
        let copy = ClaudeInstaller::new(home, &data, translocated(&tmp));
        copy.rewrite_wrappers_if_present().unwrap();
        assert_eq!(copy.hooks_status(), HookStatus::Installed);
        assert_eq!(
            before,
            [
                read(installed.notify_wrapper_path()),
                read(installed.statusline_wrapper_path()),
                read(tmp.settings()),
            ]
        );
    }

    /// Claude runs a hook through a shell, which splits a bare path at the
    /// space in the user's folder.
    #[test]
    fn hooks_run_from_a_home_with_a_space() {
        let tmp = Tmp::new();
        let home = tmp.0.join("a b's");
        let helpers = tmp.sidecars();
        for name in [NOTIFY_SIDECAR, STATUSLINE_SIDECAR] {
            let helper = helpers.join(name);
            std::fs::write(&helper, format!("#!/bin/sh\necho ran-{name}\n")).unwrap();
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let inst = ClaudeInstaller::new(
            ClaudeHome::new(&home),
            &DataPaths::for_home(&home),
            &helpers,
        );
        inst.install_hooks().unwrap();
        inst.install_statusline(false).unwrap();
        let v = json(&inst.settings_path());
        for (at, name) in [
            ("/hooks/Stop/0/hooks/0/command", NOTIFY_SIDECAR),
            ("/hooks/Notification/0/hooks/0/command", NOTIFY_SIDECAR),
            ("/statusLine/command", STATUSLINE_SIDECAR),
        ] {
            let command = v.pointer(at).and_then(|c| c.as_str()).unwrap();
            let out = std::process::Command::new("/bin/sh")
                .args(["-c", command])
                .env("HOME", &tmp.0)
                .env("CFFIXED_USER_HOME", &tmp.0)
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                format!("ran-{name}\n"),
                "{command}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        // Found again, so nothing is added twice.
        assert_eq!(inst.hooks_status(), HookStatus::Installed);
        assert_eq!(inst.install_hooks().unwrap(), HooksOutcome::NoOp);
        assert_eq!(
            inst.install_statusline(false).unwrap(),
            StatusLineAction::AlreadyOurs
        );

        // Beside entries from before the quoting, removing takes both.
        let raw = inst.notify_wrapper_path().display().to_string();
        let mut v = json(&inst.settings_path());
        for event in ["Stop", "Notification"] {
            v["hooks"][event]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({ "hooks": [{ "type": "command", "command": raw }] }));
        }
        v["statusLine"]["command"] = inst.statusline_wrapper_path().display().to_string().into();
        std::fs::write(inst.settings_path(), v.to_string()).unwrap();
        assert_eq!(inst.hooks_status(), HookStatus::Installed);
        inst.uninstall_hooks().unwrap();
        inst.uninstall_statusline().unwrap();
        assert_eq!(json(&inst.settings_path()), serde_json::json!({}));
    }

    #[test]
    fn merge_keeps_other_tools_and_the_mode_and_is_idempotent() {
        let tmp = Tmp::new();
        let inst = tmp.installer();
        std::fs::create_dir_all(tmp.claude()).unwrap();
        std::fs::write(tmp.settings(), OTHERS).unwrap();
        std::fs::set_permissions(tmp.settings(), std::fs::Permissions::from_mode(0o600)).unwrap();
        inst.install_hooks().unwrap();
        inst.install_statusline(false).unwrap();
        let once = std::fs::read(tmp.settings()).unwrap();
        inst.install_hooks().unwrap();
        inst.install_statusline(false).unwrap();
        assert_eq!(std::fs::read(tmp.settings()).unwrap(), once, "idempotent");
        assert_eq!(mode(&tmp.settings()), 0o600, "the mode is kept");

        let v = json(&tmp.settings());
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["model", "permissions", "hooks", "env", "statusLine"]);
        let stop = v.pointer("/hooks/Stop").unwrap().as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(
            stop[0],
            serde_json::json!({ "matcher": "", "hooks": [{ "type": "command", "command": "/opt/other/stop.sh", "timeout": 5 }] })
        );

        // Removing Kimbo's gives back exactly the other tools' settings.
        inst.uninstall_hooks().unwrap();
        inst.uninstall_statusline().unwrap();
        assert_eq!(
            json(&tmp.settings()),
            serde_json::from_str::<serde_json::Value>(OTHERS).unwrap()
        );
        assert_eq!(mode(&tmp.settings()), 0o600);
        assert!(!inst.notify_wrapper_path().exists());
        assert!(!inst.statusline_wrapper_path().exists());
    }

    #[test]
    fn malformed_settings_are_never_written() {
        let tmp = Tmp::new();
        let inst = tmp.installer();
        std::fs::create_dir_all(tmp.claude()).unwrap();
        for bad in ["{ \"model\": \"opus\", ", "[1, 2]", "\"text\""] {
            std::fs::write(tmp.settings(), bad).unwrap();
            assert!(inst.install_hooks().is_err(), "{bad}");
            assert!(inst.install_statusline(false).is_err(), "{bad}");
            assert!(inst.install_statusline(true).is_err(), "{bad}");
            assert!(inst.uninstall_hooks().is_err(), "{bad}");
            assert!(inst.uninstall_statusline().is_err(), "{bad}");
            assert_eq!(std::fs::read_to_string(tmp.settings()).unwrap(), bad);
            if serde_json::from_str::<serde_json::Value>(bad).is_err() {
                assert_eq!(inst.hooks_status(), HookStatus::Unknown);
            }
        }
        assert_eq!(
            files(&tmp.claude()),
            ["settings.json"],
            "no wrapper was written"
        );
    }

    #[test]
    fn a_symlinked_settings_file_is_followed_as_today() {
        let tmp = Tmp::new();
        let inst = tmp.installer();
        let dotfiles = tmp.0.join("dotfiles");
        std::fs::create_dir_all(&dotfiles).unwrap();
        let target = dotfiles.join("claude-settings.json");
        std::fs::write(&target, r#"{"model":"opus"}"#).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::create_dir_all(tmp.claude()).unwrap();
        std::os::unix::fs::symlink(&target, tmp.settings()).unwrap();
        inst.install_hooks().unwrap();
        assert!(
            std::fs::symlink_metadata(tmp.settings())
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link stays"
        );
        let v = json(&target);
        assert_eq!(v["model"], "opus");
        assert!(
            v.pointer("/hooks/Stop").is_some(),
            "the target holds the hooks"
        );
        assert_eq!(mode(&target), 0o640);
        assert_eq!(
            files(&dotfiles),
            ["claude-settings.json"],
            "no temp file left"
        );
    }

    /// A dangling link and a looping one: every install and removal is
    /// refused, nothing appears where the link points, the links stay.
    #[test]
    fn dangling_and_looping_settings_links_are_refused() {
        let tmp = Tmp::new();
        let inst = tmp.installer();
        std::fs::create_dir_all(tmp.claude()).unwrap();
        let gone = tmp.0.join("dotfiles/settings.json");
        let looping = tmp.claude().join("loop.json");
        for to in [gone.clone(), looping.clone()] {
            std::fs::remove_file(tmp.settings()).ok();
            std::os::unix::fs::symlink(&to, tmp.settings()).unwrap();
            if to == looping {
                std::fs::remove_file(&looping).ok();
                std::os::unix::fs::symlink(tmp.settings(), &looping).unwrap();
            }
            assert!(inst.install_hooks().is_err(), "{}", to.display());
            assert!(inst.install_statusline(false).is_err(), "{}", to.display());
            assert!(inst.install_statusline(true).is_err(), "{}", to.display());
            assert!(!gone.exists() && !tmp.0.join("dotfiles").exists());
            assert_eq!(std::fs::read_link(tmp.settings()).unwrap(), to);
            if to == looping {
                assert_eq!(std::fs::read_link(&looping).unwrap(), tmp.settings());
            }
            assert!(!inst.backup_path().exists());
        }
    }

    /// A statusLine with no command string is the user's: kept unless
    /// asked, and backed up before a replace.
    #[test]
    fn a_statusline_without_a_command_is_backed_up() {
        let tmp = Tmp::new();
        let inst = tmp.installer();
        std::fs::create_dir_all(tmp.claude()).unwrap();
        let theirs = r#"{"statusLine":{"type":"static","text":"hi"}}"#;
        std::fs::write(tmp.settings(), theirs).unwrap();
        assert!(matches!(
            inst.install_statusline(false).unwrap(),
            StatusLineAction::AskFirst(_)
        ));
        assert_eq!(std::fs::read_to_string(tmp.settings()).unwrap(), theirs);
        inst.install_statusline(true).unwrap();
        let backup = json(&inst.backup_path());
        assert_eq!(
            backup["original_status_line"],
            serde_json::json!({"type":"static","text":"hi"})
        );
    }

    #[test]
    fn foreign_statusline_asks_first() {
        let tmp = Tmp::new();
        let inst = tmp.installer();
        std::fs::create_dir_all(tmp.claude()).unwrap();
        let theirs =
            r#"{"theme":"dark","statusLine":{"type":"command","command":"other.sh","padding":0}}"#;
        std::fs::write(tmp.settings(), theirs).unwrap();
        assert_eq!(
            inst.install_statusline(false).unwrap(),
            StatusLineAction::AskFirst("other.sh".into())
        );
        assert_eq!(std::fs::read_to_string(tmp.settings()).unwrap(), theirs);
        assert!(!inst.statusline_wrapper_path().exists());
        assert!(!inst.backup_path().exists());

        // Asked: theirs is saved in the data folder, then replaced.
        assert_eq!(
            inst.install_statusline(true).unwrap(),
            StatusLineAction::AskFirst("other.sh".into())
        );
        let backup = json(&inst.backup_path());
        assert_eq!(
            backup["original_status_line"],
            serde_json::json!({"type":"command","command":"other.sh","padding":0})
        );
        assert!(inst.backup_path().starts_with(tmp.data_dir()));
        assert_eq!(
            json(&tmp.settings())
                .pointer("/statusLine/command")
                .and_then(|c| c.as_str()),
            Some(inst.statusline_wrapper_path().to_str().unwrap())
        );
        // Removed: theirs is back, the backup gone.
        inst.uninstall_statusline().unwrap();
        assert_eq!(
            json(&tmp.settings()),
            serde_json::from_str::<serde_json::Value>(theirs).unwrap()
        );
        assert!(!inst.backup_path().exists());
    }

    #[test]
    fn removing_never_drops_a_statusline_the_user_set_since() {
        let tmp = Tmp::new();
        let inst = tmp.installer();
        inst.install_statusline(false).unwrap();
        let newer = r#"{"statusLine":{"type":"command","command":"/u/newer.sh"}}"#;
        std::fs::write(tmp.settings(), newer).unwrap();
        inst.uninstall_statusline().unwrap();
        assert_eq!(std::fs::read_to_string(tmp.settings()).unwrap(), newer);
        assert!(!inst.statusline_wrapper_path().exists());
    }

    #[test]
    fn a_missing_helper_installs_nothing() {
        let tmp = Tmp::new();
        let empty = tmp.0.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let inst = ClaudeInstaller::new(
            ClaudeHome::new(&tmp.0),
            &DataPaths::for_home(&tmp.0),
            &empty,
        );
        assert!(inst.install_hooks().is_err());
        assert!(inst.install_statusline(false).is_err());
        assert!(
            !tmp.claude().exists(),
            "no hook may point at a missing helper"
        );
    }

    #[test]
    fn wrappers_point_at_the_bundle() {
        let tmp = Tmp::new();
        let sidecars = tmp.sidecars();
        let bundle = sidecars.display().to_string();
        let inst = ClaudeInstaller::new(
            ClaudeHome::new(&tmp.0),
            &DataPaths::for_home(&tmp.0),
            &sidecars,
        );
        // Not installed: nothing is created.
        inst.rewrite_wrappers_if_present().unwrap();
        assert!(!tmp.claude().exists());

        std::fs::create_dir_all(tmp.claude()).unwrap();
        for p in [inst.notify_wrapper_path(), inst.statusline_wrapper_path()] {
            std::fs::write(&p, "#!/bin/sh\nexec /old/place \"$@\"\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        inst.rewrite_wrappers_if_present().unwrap();
        let notify = std::fs::read_to_string(inst.notify_wrapper_path()).unwrap();
        assert!(notify.starts_with("#!/bin/sh\n"));
        assert!(
            notify.contains(&format!("exec \"{bundle}/kimbo-claude-notify\" \"$@\"")),
            "{notify}"
        );
        let status = std::fs::read_to_string(inst.statusline_wrapper_path()).unwrap();
        assert!(
            status.contains(&format!("KIMBO_APP_DATA=\"{}\"", tmp.data_dir().display())),
            "{status}"
        );
        assert!(
            status.contains(&format!("exec \"{bundle}/kimbo-claude-statusline\" \"$@\"")),
            "{status}"
        );
        assert!(!notify.contains('\u{2014}') && !status.contains('\u{2014}'));
        assert_eq!(mode(&inst.notify_wrapper_path()), 0o755);
        assert_eq!(mode(&inst.statusline_wrapper_path()), 0o755);
    }

    /// A launch from a bundle without the helpers (a broken copy) leaves
    /// the old wrappers as they were: a hook keeps pointing at an app that
    /// has the helper rather than at one that does not.
    #[test]
    fn a_missing_helper_keeps_the_old_wrappers() {
        let tmp = Tmp::new();
        let empty = tmp.0.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let inst = ClaudeInstaller::new(
            ClaudeHome::new(&tmp.0),
            &DataPaths::for_home(&tmp.0),
            &empty,
        );
        std::fs::create_dir_all(tmp.claude()).unwrap();
        let old = "#!/bin/sh\nexec /old/place \"$@\"\n";
        for p in [inst.notify_wrapper_path(), inst.statusline_wrapper_path()] {
            std::fs::write(&p, old).unwrap();
        }
        inst.rewrite_wrappers_if_present().unwrap();
        for p in [inst.notify_wrapper_path(), inst.statusline_wrapper_path()] {
            assert_eq!(std::fs::read_to_string(&p).unwrap(), old, "{}", p.display());
        }
    }

    /// Builds the real `kimbo-claude-notify` (its own target folder in the
    /// temp home), installs the hooks with it, and runs the wrapper as
    /// Claude would, with HOME and CFFIXED_USER_HOME the temp home and a
    /// Stop payload on stdin: the event reaches the notify listener.
    #[test]
    fn real_sidecar_reaches_the_socket() {
        use kimbo::claude::notify_socket::{socket_path, Incoming, NotifyListener};
        use std::io::Write as _;
        use std::process::{Command, Stdio};
        let tmp = Tmp::new();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        let target = tmp.0.join("target");
        let built = Command::new(option_env!("CARGO").unwrap_or("cargo"))
            .args([
                "build",
                "--offline",
                "--quiet",
                "--bin",
                NOTIFY_SIDECAR,
                "--manifest-path",
            ])
            .arg(repo.join("crates/kimbo-claude-notify/Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .env_remove("RUSTFLAGS")
            .output()
            .expect("cargo runs");
        assert!(built.status.success(), "the sidecar builds: {built:?}");
        let sidecars = target.join("debug");
        let inst = ClaudeInstaller::new(
            ClaudeHome::new(&tmp.0),
            &DataPaths::for_home(&tmp.0),
            &sidecars,
        );
        assert_eq!(inst.install_hooks().unwrap(), HooksOutcome::Installed);
        let command = json(&tmp.settings())
            .pointer("/hooks/Stop/0/hooks/0/command")
            .and_then(|c| c.as_str())
            .unwrap()
            .to_string();
        assert_eq!(command, inst.notify_wrapper_path().to_str().unwrap());

        let (tx, rx) = async_channel::bounded(8);
        let _listener = NotifyListener::spawn(socket_path(&tmp.0), tx).expect("binds");
        let mut child = Command::new(&command)
            .env_clear()
            .env("HOME", &tmp.0)
            .env("CFFIXED_USER_HOME", &tmp.0)
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .spawn()
            .expect("the wrapper runs");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"session_id":"real-sidecar-1","hook_event_name":"Stop","cwd":"/w"}"#)
            .unwrap();
        assert!(child.wait().unwrap().success());
        let deadline = Instant::now() + Duration::from_secs(5);
        let ev = loop {
            if let Ok(Incoming::Event(ev)) = rx.try_recv() {
                break ev;
            }
            assert!(Instant::now() < deadline, "no event from the real sidecar");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(ev.session_id, "real-sidecar-1");
        assert_eq!(ev.kind, kimbo::claude::notify::NotifyKind::Stop);
    }

    #[test]
    fn bundle_carries_the_sidecars() {
        let tmp = Tmp::new();
        let fake = tmp.0.join("bin");
        std::fs::write(&fake, "not a real binary").unwrap();
        let sidecars = tmp.sidecars();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let out = std::process::Command::new(root.join("scripts/bundle-app.sh"))
            .arg(&fake)
            .args(["1.2.3", "test"])
            .arg(tmp.0.join("out"))
            .arg(&sidecars)
            .output()
            .expect("bundle-app runs");
        assert!(out.status.success(), "{out:?}");
        // The bundle is Kimbo.app, its executable `kimbo`, its plist
        // com.kimbo.terminal, no "Next" anywhere.
        let contents = tmp.0.join("out/Kimbo.app/Contents");
        let macos = contents.join("MacOS");
        assert!(macos.join("kimbo").is_file());
        assert!(contents.join("Resources/bin/kimbo").is_file());
        assert!(contents.join("Resources/Kimbo.icns").is_file());
        let plist = std::fs::read_to_string(contents.join("Info.plist")).unwrap();
        assert!(
            plist.contains("<string>com.kimbo.terminal</string>"),
            "{plist}"
        );
        assert!(!plist.contains("Next"), "{plist}");
        for name in [NOTIFY_SIDECAR, STATUSLINE_SIDECAR] {
            assert_eq!(
                std::fs::read(macos.join(name)).unwrap(),
                std::fs::read(sidecars.join(name)).unwrap()
            );
            assert_eq!(mode(&macos.join(name)), 0o755);
        }
        // A folder without them is refused.
        let out = std::process::Command::new(root.join("scripts/bundle-app.sh"))
            .arg(&fake)
            .args(["1.2.3", "test"])
            .arg(tmp.0.join("out2"))
            .arg(tmp.0.join("nowhere"))
            .output()
            .unwrap();
        assert!(!out.status.success());
    }

    // The auto-install, on the gpui test platform.

    struct App {
        tmp: Tmp,
        handle: gpui::WindowHandle<KimboWindow>,
        vcx: VisualTestContext,
        pid: u32,
    }

    impl App {
        /// Claude in the first pane as session `session` (its session file
        /// rewritten), then one monitor tick.
        fn session(&mut self, session: &str) {
            let dir = self.tmp.claude().join("sessions");
            std::fs::create_dir_all(&dir).unwrap();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64;
            std::fs::write(
                dir.join("710001.json"),
                format!(
                    r#"{{"pid":710001,"sessionId":"{session}","cwd":"/work/proj","startedAt":{},"status":"idle"}}"#,
                    now - 60_000
                ),
            )
            .unwrap();
            self.vcx.executor().advance_clock(HUD_POLL);
            self.vcx.run_until_parked();
        }

        fn toasts(&mut self) -> Vec<ToastInfo> {
            self.handle
                .update(&mut self.vcx, |r, _, _| r.toasts())
                .unwrap()
        }

        fn prefs(&mut self) -> (Tri, Tri, Tri) {
            self.vcx.update(|_, cx| {
                let p = &settings::current(cx).prefs;
                (
                    p.claude_rate_limits_enabled,
                    p.notify_on_stop,
                    p.notify_on_permission,
                )
            })
        }
    }

    async fn app(cx: &mut TestAppContext, prefs: impl FnOnce(&mut Settings)) -> App {
        app_in(cx, Tmp::new(), prefs).await
    }

    async fn app_in(cx: &mut TestAppContext, tmp: Tmp, prefs: impl FnOnce(&mut Settings)) -> App {
        let sidecars = tmp.sidecars();
        app_from(cx, tmp, sidecars, prefs).await
    }

    /// The app with its helpers in `sidecars`.
    async fn app_from(
        cx: &mut TestAppContext,
        tmp: Tmp,
        sidecars: PathBuf,
        prefs: impl FnOnce(&mut Settings),
    ) -> App {
        // Why: the panes' reader threads wake the views from outside the
        // test scheduler.
        cx.executor().allow_parking();
        let h = tmp.0.clone();
        let rows: std::sync::Arc<std::sync::Mutex<Vec<(u32, u32, String)>>> = Default::default();
        let source = rows.clone();
        cx.update(|cx| {
            kimbo::init(cx);
            cx.set_global(TerminalLaunch::isolated_sh(h.clone()));
            kimbo::claude::install(
                cx,
                ClaudeEnv {
                    home: Some(ClaudeHome::new(&h)),
                    path: h.join("bin").into_os_string(),
                    shell: "/bin/sh".into(),
                },
            );
            ClaudeMonitor::start(cx);
            ClaudeMonitor::set_table_source(
                cx,
                Box::new(move || Some(ProcessTable(source.lock().unwrap().clone()))),
            );
            kimbo::settings_apply::install(cx, Some(DataPaths::for_home(&h)));
            settings::update(cx, prefs);
            kimbo::claude::claude_install::start(cx, sidecars);
        });
        let handle = cx.update(open_main_window).await.expect("window opens");
        let mut vcx = VisualTestContext::from_window(handle.into(), cx);
        vcx.update(|window, _| window.activate_window());
        vcx.run_until_parked();
        let pid = handle
            .update(&mut vcx, |root, _, cx| {
                let g = root.tabs().panes(0);
                g.view(g.ids()[0]).unwrap().read(cx).pane().pid()
            })
            .unwrap();
        rows.lock().unwrap().push((710_001, pid, "claude".into()));
        App {
            tmp,
            handle,
            vcx,
            pid,
        }
    }

    #[gpui::test]
    async fn first_session_auto_installs_once(cx: &mut TestAppContext) {
        let mut app = app(cx, |_| {}).await;
        assert_eq!(app.prefs(), (Tri::Unset, Tri::Unset, Tri::Unset));
        assert!(!app.tmp.settings().exists(), "nothing before a session");
        app.session("6523937f-34ba-4eec-b5f8-000000710001");
        let first = app.toasts();
        let mut messages: Vec<(ToastKind, String, Option<String>)> = first
            .iter()
            .map(|t| (t.kind, t.message.clone(), t.detail.clone()))
            .collect();
        messages.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(
            messages,
            [
                (
                    ToastKind::Success,
                    "Kimbo enabled Claude notifications.".to_string(),
                    Some("Disable in Settings → Claude Code → Notifications.".to_string())
                ),
                (
                    ToastKind::Success,
                    "Kimbo enabled rate-limit display in Claude.".to_string(),
                    Some("Disable in Settings → Claude Code → HUD.".to_string())
                ),
            ]
        );
        assert_eq!(app.prefs(), (Tri::On, Tri::On, Tri::On));
        let v = json(&app.tmp.settings());
        let notify = app.tmp.claude().join("kimbo-notify.sh");
        let status = app.tmp.claude().join("kimbo-statusline.sh");
        for event in ["Stop", "Notification"] {
            assert_eq!(
                v.pointer(&format!("/hooks/{event}/0/hooks/0/command"))
                    .and_then(|c| c.as_str()),
                Some(notify.to_str().unwrap())
            );
        }
        assert_eq!(
            v.pointer("/statusLine/command").and_then(|c| c.as_str()),
            Some(status.to_str().unwrap())
        );
        let written = std::fs::read(app.tmp.settings()).unwrap();

        // A second session: no second install, no new toast.
        let last = first.iter().map(|t| t.id.0).max().unwrap();
        app.session("6523937f-34ba-4eec-b5f8-000000710002");
        assert!(
            app.toasts().iter().all(|t| t.id.0 <= last),
            "a second install ran: {:?}",
            app.toasts()
        );
        assert_eq!(std::fs::read(app.tmp.settings()).unwrap(), written);
        let _ = app.pid;
    }

    #[gpui::test]
    async fn decided_prefs_are_left_alone(cx: &mut TestAppContext) {
        let mut app = app(cx, |s| s.prefs.notify_on_stop = Tri::Off).await;
        app.session("6523937f-34ba-4eec-b5f8-000000710003");
        let v = json(&app.tmp.settings());
        assert!(v.get("hooks").is_none(), "hooks written: {v}");
        assert!(!app.tmp.claude().join("kimbo-notify.sh").exists());
        assert_eq!(app.prefs(), (Tri::On, Tri::Off, Tri::Unset));
        let toasts = app.toasts();
        assert_eq!(toasts.len(), 1, "{toasts:?}");
        assert_eq!(
            toasts[0].message,
            "Kimbo enabled rate-limit display in Claude."
        );
    }

    #[gpui::test]
    async fn a_foreign_statusline_is_kept_and_dismissed(cx: &mut TestAppContext) {
        let mut app = app(cx, |s| s.prefs.notify_on_permission = Tri::Dismissed).await;
        std::fs::create_dir_all(app.tmp.claude()).unwrap();
        let theirs = r#"{"statusLine":{"type":"command","command":"~/bar.sh"}}"#;
        std::fs::write(app.tmp.settings(), theirs).unwrap();
        app.session("6523937f-34ba-4eec-b5f8-000000710004");
        assert_eq!(std::fs::read_to_string(app.tmp.settings()).unwrap(), theirs);
        assert_eq!(app.prefs().0, Tri::Dismissed);
        let toasts = app.toasts();
        assert_eq!(toasts.len(), 1, "{toasts:?}");
        assert_eq!(toasts[0].kind, ToastKind::Info);
        assert_eq!(toasts[0].message, "Enable rate-limit display in Claude?");
        assert_eq!(
            toasts[0].detail.as_deref(),
            Some("Your current statusLine (~/bar.sh) would be replaced. Toggle in Settings → Claude Code → HUD if you'd like to enable it.")
        );
    }

    #[gpui::test]
    async fn a_failed_hook_install_is_tried_again(cx: &mut TestAppContext) {
        let mut app = app(cx, |s| s.prefs.claude_rate_limits_enabled = Tri::Off).await;
        std::fs::create_dir_all(app.tmp.claude()).unwrap();
        std::fs::write(app.tmp.settings(), "{ broken").unwrap();
        app.session("6523937f-34ba-4eec-b5f8-000000710005");
        let toasts = app.toasts();
        assert_eq!(toasts.len(), 1, "{toasts:?}");
        assert_eq!(toasts[0].kind, ToastKind::Error);
        assert_eq!(toasts[0].message, "Couldn't enable Claude notifications");
        assert_eq!(
            std::fs::read_to_string(app.tmp.settings()).unwrap(),
            "{ broken"
        );
        assert_eq!(app.prefs(), (Tri::Off, Tri::Unset, Tri::Unset));
        // Fixed, the next session installs.
        std::fs::write(app.tmp.settings(), "{}").unwrap();
        app.session("6523937f-34ba-4eec-b5f8-000000710006");
        assert_eq!(app.prefs(), (Tri::Off, Tri::On, Tri::On));
        assert!(json(&app.tmp.settings()).pointer("/hooks/Stop").is_some());
    }

    /// Every session tries again and fails again; the user hears it once.
    #[gpui::test]
    async fn a_temporary_copy_says_once_to_move_it(cx: &mut TestAppContext) {
        let tmp = Tmp::new();
        let sidecars = translocated(&tmp);
        let mut app = app_from(cx, tmp, sidecars, |_| {}).await;
        app.session("6523937f-34ba-4eec-b5f8-000000710008");
        let first = app.toasts();
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0].kind, ToastKind::Info);
        assert_eq!(first[0].message, "Move Kimbo to Applications");
        app.session("6523937f-34ba-4eec-b5f8-000000710009");
        let last = first[0].id.0;
        assert!(app.toasts().iter().all(|t| t.id.0 <= last), "said again");
        assert_eq!(app.prefs(), (Tri::Unset, Tri::Unset, Tri::Unset));
        assert!(!app.tmp.settings().exists());
    }

    /// Kimbo 1 was told no (its ui-prefs.json): the first session
    /// installs nothing.
    #[gpui::test]
    async fn off_prefs_stop_the_auto_install(cx: &mut TestAppContext) {
        let tmp = Tmp::new();
        let dir = tmp.data_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ui-prefs.json"),
            r#"{"version":1,"prefs":{"notifyOnStop":false,"notifyOnPermission":false,"claudeRateLimitsEnabled":false}}"#,
        )
        .unwrap();
        let mut app = app_in(cx, tmp, |_| {}).await;
        assert_eq!(app.prefs(), (Tri::Off, Tri::Off, Tri::Off));
        app.session("6523937f-34ba-4eec-b5f8-000000710007");
        assert!(!app.tmp.settings().exists(), "settings.json written");
        assert!(!app.tmp.claude().join("kimbo-notify.sh").exists());
        assert!(!app.tmp.claude().join("kimbo-statusline.sh").exists());
        assert!(app.toasts().is_empty(), "{:?}", app.toasts());
    }

    // Settings' Claude Code page writes through the installer.

    /// Opens Settings at the Claude Code page in `app`'s window, at the
    /// board's size.
    fn claude_page(app: &mut App) -> gpui::Entity<kimbo::settings_ui::SettingsView> {
        use kimbo::settings_ui::SettingsPage;
        app.vcx
            .simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
        app.handle
            .update(&mut app.vcx, |root, window, cx| {
                root.open_settings(Some(SettingsPage::ClaudeCode), window, cx)
            })
            .unwrap();
        settle(&mut app.vcx);
        app.handle
            .update(&mut app.vcx, |root, _, _| root.settings_view().cloned())
            .unwrap()
            .expect("Settings is open")
    }

    fn settle(vcx: &mut VisualTestContext) {
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(20));
            vcx.run_until_parked();
        }
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
    }

    fn drawn(vcx: &mut VisualTestContext, name: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        vcx.debug_bounds(Box::leak(name.to_string().into_boxed_str()))
    }

    /// Scrolls the page until `name` is inside the content, then clicks it.
    fn click(vcx: &mut VisualTestContext, name: &str) {
        for _ in 0..100 {
            let b = drawn(vcx, name).unwrap_or_else(|| panic!("{name} was not drawn"));
            let c = drawn(vcx, "settings-content").expect("the content");
            let pad = gpui::px(32.0);
            if b.top() >= c.top() + pad && b.bottom() <= c.bottom() - pad {
                vcx.simulate_click(b.center(), gpui::Modifiers::none());
                settle(vcx);
                return;
            }
            let lines = if b.bottom() > c.bottom() - pad {
                -1.0
            } else {
                1.0
            };
            vcx.simulate_event(gpui::ScrollEvent {
                position: c.center(),
                delta: gpui::ScrollDelta::Lines(gpui::point(0.0, lines)),
                modifiers: gpui::Modifiers::none(),
                touch_phase: gpui::TouchPhase::Moved,
                ..Default::default()
            });
            settle(vcx);
        }
        panic!("{name} never scrolled into view");
    }

    /// Settles until the hooks row shows `want` (status | button).
    fn hooks_row(
        vcx: &mut VisualTestContext,
        view: &gpui::Entity<kimbo::settings_ui::SettingsView>,
        want: &str,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let shown = vcx.update(|_, cx| view.read(cx).value_shown("Hooks install state", cx));
            if shown.as_deref() == Some(want) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the hooks row shows {shown:?}, not {want}"
            );
            settle(vcx);
        }
    }

    #[gpui::test]
    async fn hooks_row_installs_and_uninstalls(cx: &mut TestAppContext) {
        let mut app = app(cx, |_| {}).await;
        std::fs::create_dir_all(app.tmp.claude()).unwrap();
        std::fs::write(app.tmp.settings(), OTHERS).unwrap();
        let view = claude_page(&mut app);
        hooks_row(&mut app.vcx, &view, "Not installed | Install");

        click(&mut app.vcx, "button:Install");
        hooks_row(&mut app.vcx, &view, "Installed | Uninstall");
        let v = json(&app.tmp.settings());
        let notify = app.tmp.claude().join("kimbo-notify.sh");
        for event in ["Stop", "Notification"] {
            let entries = v
                .pointer(&format!("/hooks/{event}"))
                .unwrap()
                .as_array()
                .unwrap();
            assert!(
                entries
                    .iter()
                    .any(|e| e.pointer("/hooks/0/command").and_then(|c| c.as_str())
                        == Some(notify.to_str().unwrap())),
                "{event}: {v}"
            );
        }
        assert_eq!(v["model"], "opus", "other keys kept");
        assert!(notify.exists());

        click(&mut app.vcx, "button:Uninstall");
        hooks_row(&mut app.vcx, &view, "Not installed | Install");
        let v = json(&app.tmp.settings());
        assert_eq!(
            v.pointer("/hooks/Stop/0/hooks/0/command")
                .and_then(|c| c.as_str()),
            Some("/opt/other/stop.sh"),
            "only Kimbo's entries went: {v}"
        );
        assert!(v.pointer("/hooks/Notification").is_none(), "{v}");
        assert!(!notify.exists());

        // A notification switch keeps the hooks in step.
        click(&mut app.vcx, "switch:Notify on turn finished");
        hooks_row(&mut app.vcx, &view, "Installed | Uninstall");
        assert_eq!(app.prefs().1, Tri::On);
        click(&mut app.vcx, "switch:Notify on turn finished");
        hooks_row(&mut app.vcx, &view, "Not installed | Install");
        assert_eq!(app.prefs().1, Tri::Off);

        // A settings file that does not parse: the error toast, nothing written.
        std::fs::write(app.tmp.settings(), "{ broken").unwrap();
        click(&mut app.vcx, "button:Install");
        hooks_row(&mut app.vcx, &view, "Unknown | Install");
        assert_eq!(
            std::fs::read_to_string(app.tmp.settings()).unwrap(),
            "{ broken"
        );
        let errors: Vec<_> = app
            .toasts()
            .into_iter()
            .filter(|t| t.kind == ToastKind::Error)
            .map(|t| t.message)
            .collect();
        assert_eq!(errors, ["Couldn't install Claude hooks"]);
    }

    /// A click on `at` handed to the window (move and down in one update,
    /// up in its own): unlike `simulate_click`,
    /// nothing runs in between, so a job the click starts is still
    /// running when the next tap lands. Then a frame, so the next tap
    /// sees the new state.
    fn tap(vcx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
        vcx.update(|window, cx| {
            let none = gpui::Modifiers::none();
            window.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: none,
                }),
                cx,
            );
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position: at,
                    modifiers: none,
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
        });
        vcx.update(|window, cx| {
            let none = gpui::Modifiers::none();
            window.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position: at,
                    modifiers: none,
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                }),
                cx,
            );
        });
        vcx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    /// Whether the hooks are in Claude's settings (both events).
    fn hooks_in(app: &App) -> bool {
        let v = json(&app.tmp.settings());
        let notify = app.tmp.claude().join("kimbo-notify.sh");
        ["Stop", "Notification"].iter().all(|event| {
            v.pointer(&format!("/hooks/{event}"))
                .and_then(|a| a.as_array())
                .is_some_and(|a| {
                    a.iter().any(|e| {
                        e.pointer("/hooks/0/command").and_then(|c| c.as_str())
                            == Some(notify.to_str().unwrap())
                    })
                })
        })
    }

    /// Installer jobs run one at a time and each acts on the prefs as they
    /// are when it runs: a switch flipped while the Uninstall button's job
    /// runs is not lost, and quick toggles end with the hooks matching the
    /// last one.
    #[gpui::test]
    async fn quick_toggles_end_in_step_with_the_prefs(cx: &mut TestAppContext) {
        let mut app = app(cx, |s| {
            s.prefs.notify_on_stop = Tri::On;
            s.prefs.notify_on_permission = Tri::On;
        })
        .await;
        std::fs::create_dir_all(app.tmp.claude()).unwrap();
        std::fs::write(app.tmp.settings(), OTHERS).unwrap();
        let view = claude_page(&mut app);
        click(&mut app.vcx, "button:Install");
        hooks_row(&mut app.vcx, &view, "Installed | Uninstall");
        // Both controls on screen, then taps with no settling in between.
        click(&mut app.vcx, "switch:Notify on turn finished");
        click(&mut app.vcx, "switch:Notify on turn finished");
        let at = |vcx: &mut VisualTestContext, name: &str| {
            drawn(vcx, name)
                .unwrap_or_else(|| panic!("{name} was not drawn"))
                .center()
        };
        let uninstall = at(&mut app.vcx, "button:Uninstall");
        let stop = at(&mut app.vcx, "switch:Notify on turn finished");
        let perm = at(&mut app.vcx, "switch:Notify on permission needed");

        // Uninstall, and while it runs turn one notification off: the
        // other is still on, so the hooks must end installed.
        tap(&mut app.vcx, uninstall);
        tap(&mut app.vcx, stop);
        settle(&mut app.vcx);
        assert_eq!(app.prefs().1, Tri::Off);
        assert_eq!(app.prefs().2, Tri::On);
        hooks_row(&mut app.vcx, &view, "Installed | Uninstall");
        assert!(hooks_in(&app), "{}", json(&app.tmp.settings()));

        // Off, on, off in quick succession: both off at the end.
        tap(&mut app.vcx, perm);
        tap(&mut app.vcx, stop);
        tap(&mut app.vcx, stop);
        settle(&mut app.vcx);
        assert_eq!((app.prefs().1, app.prefs().2), (Tri::Off, Tri::Off));
        hooks_row(&mut app.vcx, &view, "Not installed | Install");
        assert!(!hooks_in(&app), "{}", json(&app.tmp.settings()));

        // And back on, quickly: on at the end.
        tap(&mut app.vcx, perm);
        tap(&mut app.vcx, perm);
        tap(&mut app.vcx, perm);
        settle(&mut app.vcx);
        assert_eq!(app.prefs().2, Tri::On);
        hooks_row(&mut app.vcx, &view, "Installed | Uninstall");
        assert!(hooks_in(&app), "{}", json(&app.tmp.settings()));
    }

    /// The switch's job may run before the button's, although the click on the
    /// button came first: the switch still decides.
    #[test]
    fn a_switch_flipped_after_uninstall_wins_in_either_order() {
        for switch_first in [true, false] {
            let tmp = Tmp::new();
            std::fs::create_dir_all(tmp.claude()).unwrap();
            let i = tmp.installer();
            let mut prefs = i.latest_prefs();
            prefs.notify_on_permission = Tri::On;
            i.note_prefs(prefs);
            i.install_hooks().unwrap();

            let at_click = i.syncs_asked();
            i.ask_sync();
            if switch_first {
                i.sync_hooks().unwrap();
                i.press_hooks_button(true, at_click).unwrap();
            } else {
                i.press_hooks_button(true, at_click).unwrap();
                i.sync_hooks().unwrap();
            }
            assert_eq!(i.hooks_status(), HookStatus::Installed, "{switch_first}");

            // Uninstall alone still uninstalls.
            i.press_hooks_button(true, i.syncs_asked()).unwrap();
            assert_eq!(i.hooks_status(), HookStatus::NotInstalled);
        }
    }

    #[gpui::test]
    async fn rate_switch_backs_up_and_says_so(cx: &mut TestAppContext) {
        let mut app = app(cx, |_| {}).await;
        std::fs::create_dir_all(app.tmp.claude()).unwrap();
        let theirs = r#"{"statusLine":{"type":"command","command":"~/bar.sh"}}"#;
        std::fs::write(app.tmp.settings(), theirs).unwrap();
        let _view = claude_page(&mut app);
        click(&mut app.vcx, "switch:Show Claude rate limits");
        assert_eq!(app.prefs().0, Tri::On);
        let status = app.tmp.claude().join("kimbo-statusline.sh");
        assert_eq!(
            json(&app.tmp.settings())
                .pointer("/statusLine/command")
                .and_then(|c| c.as_str()),
            Some(status.to_str().unwrap())
        );
        let backup = json(&app.tmp.data_dir().join("claude-statusline-backup.json"));
        assert_eq!(backup["original_status_line"]["command"], "~/bar.sh");
        let shown: Vec<_> = app
            .toasts()
            .into_iter()
            .map(|t| (t.kind, t.message, t.detail))
            .collect();
        assert_eq!(
            shown,
            [(
                ToastKind::Success,
                "Rate-limit display enabled".to_string(),
                Some(
                    "Your statusLine (~/bar.sh) was saved. It comes back when you turn this off."
                        .to_string()
                )
            )]
        );

        // Off: theirs comes back.
        click(&mut app.vcx, "switch:Show Claude rate limits");
        assert_eq!(app.prefs().0, Tri::Off);
        assert_eq!(
            json(&app.tmp.settings())
                .pointer("/statusLine/command")
                .and_then(|c| c.as_str()),
            Some("~/bar.sh")
        );
        assert!(app
            .toasts()
            .iter()
            .any(|t| t.kind == ToastKind::Info && t.message == "Rate-limit display disabled"));
    }
}
