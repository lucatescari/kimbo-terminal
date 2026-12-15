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
