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
use kimbo_next::crossover::bundle_swap::{check_target, swap_with, SwapMode, TODAYS_APP};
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
    us::UpServer::start(vec![
        (
            "latest.json",
            us::Route::Body(latest_json(manifest_version)),
        ),
        (
            "v1.3.0/Kimbo.app.tar.gz",
            us::Route::Body(us::read_fixture("app-1.3.0.tar.gz")),
        ),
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
    us::install_app(cx, move |home| {
        let mut env = us::env_for(&base, home, "1.2.0");
        env.bundle = Some(for_env);
        env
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
    let _ = std::fs::remove_dir_all(&root);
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
