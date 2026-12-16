//! The crossover build's install (`--features crossover`): swapping the
//! app bundle, the whole update flow ending in a restart, and reinstalling
//! stable. Every bundle here is a temporary folder; the server is local;
//! nothing is opened and no real app is touched.

#![cfg(feature = "crossover")]

#[path = "support/update_server.rs"]
mod update_server;

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{TestAppContext, VisualTestContext};
use kimbo_next::crossover::bundle_swap::{
    check_target, swap_and_clean, swap_with, SwapMode, TODAYS_APP,
};
use kimbo_next::data::DataPaths;
use kimbo_next::engine::conformance::row_text;
use kimbo_next::session::{scrollback_file, ShapeNode};
use kimbo_next::settings::model::Settings;
use kimbo_next::startup::Startup;
use kimbo_next::updater::{UpdateError, UpdateUi};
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
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Review Focus 5: the step that puts the new bundle in place fails (the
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
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn only_an_app_bundle_other_than_todays_kimbo_is_a_target() {
    assert!(matches!(
        check_target(Path::new(TODAYS_APP)),
        Err(UpdateError::Install(_))
    ));
    let root = us::temp_dir("target");
    assert!(check_target(&root).is_err(), "not a .app");
    assert!(check_target(Path::new("Kimbo.app")).is_err(), "relative");
    let app = make_bundle(&root, "1.2.0");
    assert!(check_target(&app).is_ok());
    let _ = std::fs::remove_dir_all(&root);
}

/// Today's `latest.json` for `version`'s tarball (the test fixture).
fn latest_json(version: &str) -> Vec<u8> {
    serde_json::json!({
        "version": format!("v{version}"),
        "notes": "notes",
        "pub_date": "2026-12-15T10:00:00Z",
        "platforms": {
            "darwin-aarch64": {
                "signature": us::sig_b64("app-1.3.0.tar.gz.sig"),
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
    tar_server_with(
        manifest_version,
        us::Route::Body(us::read_fixture("app-1.3.0.tar.gz")),
    )
}

/// `latest.json` saying `manifest_version`, its tarball URL serving the
/// 1.3.0 fixture through `route` (a manifest may lie about the version).
fn tar_server_with(manifest_version: &str, route: us::Route) -> us::UpServer {
    let tarball = format!("v{manifest_version}/Kimbo.app.tar.gz");
    us::UpServer::start(vec![
        (
            "latest.json",
            us::Route::Body(latest_json(manifest_version)),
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

fn pids(
    vcx: &mut VisualTestContext,
    handle: gpui::WindowHandle<kimbo_next::KimboWindow>,
) -> Vec<u32> {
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

/// The whole crossover flow with the fixtures: check, download, verify,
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
    // Sessions are saved to the temp HOME's own folder.
    let data = DataPaths::from_home(&home);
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

    vcx.update(|_, cx| kimbo_next::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo_next::updater::state::start_install(cx));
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
    vcx_b.update(|window, cx| window.dispatch_action(Box::new(kimbo_next::CloseWindow), cx));
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        use kimbo_next::session::book::{SaveReason, SessionSaver};
        assert!(SessionSaver::save_scrollback(cx, SaveReason::Periodic).is_none());
        assert!(SessionSaver::save_shape(cx).is_none());
    });
    // The restart saved like Quit: both windows with all three panes, and
    // B's pane naming a scrollback file that holds what it printed (a pane
    // that printed nothing saves no file). The panes the sweep ended never
    // replaced it.
    vcx.run_until_parked();
    let bytes = std::fs::read(data.own().join("session.json")).expect("session.json written");
    let session = kimbo_next::session::parse(&bytes).expect("session parses");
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
    let _ = std::fs::remove_dir_all(&root);
}

/// Prints `marker` in the one pane of `handle` and waits until the engine
/// holds it as a row of output.
fn print_marker(
    vcx: &mut VisualTestContext,
    handle: gpui::WindowHandle<kimbo_next::KimboWindow>,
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

/// Running 1.4.0, stable is 1.3.0: a check finds nothing, Reinstall latest
/// stable installs 1.3.0 anyway and restarts.
#[gpui::test]
async fn reinstall_stable_allows_downgrade(cx: &mut TestAppContext) {
    let server = tar_server("1.3.0");
    let base = server.base();
    let root = us::temp_dir("bundle");
    let bundle = make_bundle(&root, "1.4.0");
    let for_env = bundle.clone();
    us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "1.4.0");
        env.bundle = Some(for_env);
        env
    });
    let restarted = watch_restart(cx);
    let (_a, mut vcx) = us::open(cx).await;
    vcx.update(|_, cx| kimbo_next::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the check", |vcx| {
        us::status(vcx) == UpdateUi::UpToDate
    });
    vcx.update(|_, cx| kimbo_next::updater::state::reinstall_stable(cx));
    us::wait_until(&mut vcx, "the restart", |_| restarted.borrow().is_some());
    assert_eq!(restarted.borrow().clone(), Some(Some(bundle.clone())));
    assert_eq!(version_of(&bundle), "1.3.0", "downgraded");
    let _ = std::fs::remove_dir_all(&root);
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
    vcx.update(|_, cx| kimbo_next::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo_next::updater::state::start_install(cx));
    us::wait_until(&mut vcx, "the refusal", |vcx| {
        matches!(us::status(vcx), UpdateUi::Failed(UpdateError::Install(_)))
    });
    assert!(restarted.borrow().is_none(), "no restart");
}

// ---------------------------------------------------------------------------
// T28 review fixes
// ---------------------------------------------------------------------------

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
    vcx.update(|_, cx| kimbo_next::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo_next::updater::state::start_install(cx));
    let text = install_failure(&mut vcx);
    assert!(text.contains("version 1.3.0, not 1.4.0"), "{text}");
    assert_eq!(tree(&bundle), before, "the bundle is unchanged");
    assert_eq!(names(&root), ["Kimbo.app"], "no staging folder left");
    assert!(restarted.borrow().is_none(), "no restart");
    let _ = std::fs::remove_dir_all(&root);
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
    vcx.update(|_, cx| kimbo_next::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo_next::updater::state::start_install(cx));
    let text = install_failure(&mut vcx);
    assert!(
        text.contains("com.kimbo.terminal.test, not com.kimbo.terminal"),
        "{text}"
    );
    assert_eq!(tree(&bundle), before, "the bundle is unchanged");
    assert_eq!(names(&root), ["Kimbo.app"], "no staging folder left");
    assert!(restarted.borrow().is_none(), "no restart");
    let _ = std::fs::remove_dir_all(&root);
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
    vcx.update(|_, cx| kimbo_next::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo_next::updater::state::start_install(cx));
    let text = install_failure(&mut vcx);
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(text.contains("is not writable"), "{text}");
    assert_eq!(
        server.hits("v1.3.0/Kimbo.app.tar.gz"),
        0,
        "nothing was downloaded"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Today's Kimbo in any letter case, and a translocated copy, are refused
/// for what they are.
#[test]
fn todays_kimbo_in_any_case_and_translocated_apps_are_refused() {
    for path in [
        TODAYS_APP,
        "/applications/kimbo.APP",
        "/APPLICATIONS/Kimbo.app/",
    ] {
        match check_target(Path::new(path)) {
            Err(UpdateError::Install(text)) => {
                assert_eq!(text, "refusing to replace today's Kimbo", "{path}")
            }
            other => panic!("{path}: {other:?}"),
        }
    }
    let root = us::temp_dir("transloc");
    let app = make_bundle(&root.join("AppTranslocation/ABC/d"), "1.2.0");
    match check_target(&app) {
        Err(UpdateError::Install(text)) => {
            assert!(text.contains("temporary location"), "{text}")
        }
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(&root);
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
    let _ = std::fs::remove_dir_all(&root);
}

/// A reinstall asked while a download runs does nothing, and leaves
/// nothing behind: a later check that finds a release only offers it.
#[gpui::test]
async fn a_refused_reinstall_does_not_install_later(cx: &mut TestAppContext) {
    let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server = tar_server_with(
        "1.3.0",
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
    vcx.update(|_, cx| kimbo_next::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the release", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo_next::updater::state::start_install(cx));
    us::wait_until(&mut vcx, "the download", |vcx| {
        matches!(us::status(vcx), UpdateUi::Downloading(_))
    });
    // Busy: refused.
    vcx.update(|_, cx| kimbo_next::updater::state::reinstall_stable(cx));
    vcx.update(|_, cx| kimbo_next::updater::state::cancel(cx));
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    us::wait_until(&mut vcx, "the cancel", |vcx| {
        matches!(us::status(vcx), UpdateUi::Available(_))
    });
    vcx.update(|_, cx| kimbo_next::updater::state::check(cx, true));
    us::wait_until(&mut vcx, "the check", |vcx| {
        us::status(vcx) != UpdateUi::Checking
    });
    assert!(
        matches!(us::status(&mut vcx), UpdateUi::Available(_)),
        "only offered: {:?}",
        us::status(&mut vcx)
    );
    assert_eq!(version_of(&bundle), "1.2.0");
    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------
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
    use kimbo_claude_notify::{encode_event_line, HookPayload, NotifyKind as HookKind};
    use kimbo_next::claude::monitor::{ClaudeMonitor, HUD_POLL};
    use kimbo_next::claude::notify::{NotifyEvent, NotifyKind};
    use kimbo_next::claude::probe::ProcessTable;
    use kimbo_next::claude::{ClaudeEnv, ClaudeHome};
    use kimbo_next::crossover::notify_socket::{
        clear_stale_socket, socket_path, ClearError, NotifyListener, MAX_CONNECTIONS,
    };
    use kimbo_next::settings::{self, model::Tri};
    use kimbo_next::{open_main_window, TerminalLaunch};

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
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Home(dir)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn stop_line(session: &str) -> String {
        encode_event_line(
            &HookPayload {
                session_id: session.into(),
                kind: HookKind::Stop,
                message: None,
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
        rx: &async_channel::Receiver<NotifyEvent>,
        within: Duration,
    ) -> Option<NotifyEvent> {
        let deadline = Instant::now() + within;
        loop {
            if let Ok(ev) = rx.try_recv() {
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
            }
        );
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

    /// The listener runs alone in a child process of this test binary
    /// (`listener_in_child`), so the RSS measured is the listener's only,
    /// not the other tests' running beside it; this test attacks it and
    /// samples the child's RSS before and during the attack.
    #[test]
    fn socket_survives_hostile_peers() {
        use std::io::BufRead as _;
        use std::process::{Command, Stdio};
        let home = Home::new();
        let path = socket_path(&home.0);
        let mut child = {
            let _spawns = SPAWNS.lock().unwrap_or_else(|e| e.into_inner());
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "notify_socket::listener_in_child",
                    "--exact",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("KIMBO_TEST_SOCKET", &path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap()
        };
        let pid = child.id();
        let (lines_tx, lines) = std::sync::mpsc::channel::<String>();
        let stdout = child.stdout.take().unwrap();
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
            let _ = send(&path, &big);
        }
        // Invalid UTF-8, then a line that is no event.
        let _ = send(&path, b"{\"session_id\":\"\xff\xfe\",\"kind\":\"stop\"}\n");
        let _ = send(&path, b"rm -rf /\n");
        // 40 connections held open without a newline: at most
        // MAX_CONNECTIONS readers, each gone after its 2 s.
        let idle: Vec<UnixStream> = (0..40)
            .filter_map(|_| {
                let mut s = UnixStream::connect(&path).ok()?;
                let _ = s.write_all(b"{\"session_id\":");
                Some(s)
            })
            .collect();
        const { assert!(MAX_CONNECTIONS < 40) };
        std::thread::sleep(Duration::from_millis(2300));
        // 1000 valid lines within a second from 10 threads.
        let started = Instant::now();
        let flood: Vec<_> = (0..10)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for i in 0..100 {
                        let _ = send(&path, stop_line(&format!("flood-{t}-{i}")).as_bytes());
                    }
                })
            })
            .collect();
        for f in flood {
            f.join().unwrap();
        }
        assert!(started.elapsed() < Duration::from_secs(5));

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
            while let Ok(ev) = rx.recv_blocking() {
                println!("ev {}", ev.session_id);
            }
        });
        println!("ready");
        let mut sink = Vec::new();
        let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut sink);
    }

    /// Well over the burst plus a second's refill, as fast as one peer
    /// can: the rate cap drops some of it.
    #[test]
    fn rate_cap_drops_a_flood() {
        use kimbo_next::crossover::notify_socket::{EVENTS_PER_SEC, EVENT_BURST};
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
            let _ = send(&path, stop_line(&format!("r-{i}")).as_bytes());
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

    // Why: SPAWNS is held while the window opens (its shell spawns, an
    // await): other tests only wait on another thread, nothing here
    // awaits a task that needs the lock.
    #[allow(clippy::await_holding_lock)]
    /// The app over a short temp home with the notify socket started and
    /// the monitor on a fixture table; Claude runs in the first pane.
    async fn app_with_socket(
        cx: &mut TestAppContext,
    ) -> (
        Home,
        gpui::WindowHandle<kimbo_next::KimboWindow>,
        VisualTestContext,
        String,
    ) {
        cx.executor().allow_parking();
        let home = Home::new();
        let h = home.0.clone();
        let rows: std::sync::Arc<std::sync::Mutex<Vec<(u32, u32, String)>>> = Default::default();
        let source = rows.clone();
        cx.update(|cx| {
            kimbo_next::init(cx);
            cx.set_global(TerminalLaunch::isolated_sh(h.clone()));
            kimbo_next::claude::install(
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
            settings::store::install(cx, Some(kimbo_next::data::DataPaths::from_home(&h)));
            settings::update(cx, |s| s.prefs.notify_on_stop = Tri::On);
            kimbo_next::crossover::notify_socket::start(cx);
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

    #[gpui::test]
    async fn socket_event_reaches_the_pane(cx: &mut TestAppContext) {
        let (home, handle, mut vcx, session) = app_with_socket(cx).await;
        let path = socket_path(&home.0);
        assert!(path.exists(), "the socket is bound in the temp home");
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
        vcx.update(|_, cx| cx.set_global(kimbo_next::QuitRequests::default()));
        vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo_next::Quit), cx));
        let deadline = Instant::now() + Duration::from_secs(5);
        while vcx.read(|cx| cx.global::<kimbo_next::QuitRequests>().0) == 0 {
            assert!(Instant::now() < deadline, "never quit");
            std::thread::sleep(Duration::from_millis(10));
            vcx.run_until_parked();
        }
        assert!(!path.exists(), "the quit left the socket behind");
    }
}
