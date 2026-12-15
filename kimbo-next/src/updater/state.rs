//! The updater's shared state: one per app, so every window's About page
//! shows the same check and the same download. The work (fetching,
//! downloading, verifying, opening) runs on its own thread, never on the UI
//! thread; the UI thread only applies what it reports.
//!
//! Installing happens only with a [`Verified`] file, which only
//! [`super::verify`] makes (sha256, minisign signature, Apple code
//! signature). The preview opens the verified DMG with the system opener,
//! marked quarantined; nothing replaces the running app. The crossover
//! build swaps the running bundle (`crate::crossover::bundle_swap`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Global, Task};

use super::download::{download_with, fetch_manifest_with, Net, Progress};
use super::manifest::{self, ArtifactKind, Release};
use super::verify::{Unverified, Verified};
use super::{Channel, UpdateError};
use crate::toast::Toast;

/// The launch check waits this long after the first window opens.
pub const LAUNCH_DELAY: Duration = Duration::from_secs(5);
/// The Tauri manifest's platform key for this build.
pub const TAURI_PLATFORM: &str = "darwin-aarch64";

/// What the About page shows.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum UpdateUi {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Progress),
    Verifying,
    /// Verified, being installed (opened or swapped in).
    Ready(PathBuf),
    /// The preview's installer is open.
    Opened,
    Failed(UpdateError),
}

impl UpdateUi {
    /// A download, check or install is running.
    pub fn busy(&self) -> bool {
        matches!(
            self,
            UpdateUi::Checking
                | UpdateUi::Downloading(_)
                | UpdateUi::Verifying
                | UpdateUi::Ready(_)
        )
    }
}

/// Checks a downloaded file; production: [`super::verify::verify`].
pub type VerifyFn = fn(Unverified, &Release) -> Result<Verified, UpdateError>;
/// Acts on a path (opens it, checks its code signature).
pub type PathFn = fn(&Path) -> Result<(), String>;

/// Where the updater reads from and writes to. [`UpdaterEnv::production`]
/// is the app's; tests build their own (a local server, a temp folder, the
/// test key, an opener that opens nothing). Without one installed the
/// updater does nothing, so tests that install none never touch the
/// network.
#[derive(Clone)]
pub struct UpdaterEnv {
    pub current_version: String,
    /// The updater's own caches folder.
    pub cache_dir: PathBuf,
    pub net: Net,
    pub verify: VerifyFn,
    /// Opens the preview's verified DMG.
    pub open: PathFn,
    pub launch_delay: Duration,
    /// Test seam: manifests come from here (`next.json`, `latest.json`,
    /// `unstable/latest.json`) instead of GitHub.
    #[doc(hidden)]
    pub manifest_base: Option<String>,
    /// Test seam: an artifact URL starting with `.0` is fetched from `.1`
    /// instead, after the manifest's checks passed.
    #[doc(hidden)]
    pub asset_rewrite: Option<(String, String)>,
    /// The running app's bundle, the only one an install may replace
    /// (crossover). `None` outside a `.app`.
    pub bundle: Option<PathBuf>,
    /// The code signature check on an extracted `.app` (crossover).
    pub apple_check: PathFn,
}

impl UpdaterEnv {
    /// The app's: GitHub, the release key and the Developer ID check, the
    /// caches folder under `$HOME`, the system opener. `None` without
    /// `$HOME`.
    pub fn production() -> Option<UpdaterEnv> {
        Some(UpdaterEnv {
            current_version: crate::version::current().version,
            cache_dir: super::cache_dir()?,
            net: Net::github(),
            verify: super::verify::verify,
            open: open_with_system,
            launch_delay: LAUNCH_DELAY,
            manifest_base: None,
            asset_rewrite: None,
            bundle: running_bundle(),
            apple_check: super::verify::apple_check_production,
        })
    }

    fn manifest_url(&self, channel: Channel) -> String {
        match &self.manifest_base {
            None => channel.manifest_url().to_string(),
            Some(base) => format!(
                "{base}{}",
                match channel {
                    Channel::Next => "next.json",
                    Channel::Stable => "latest.json",
                    Channel::Unstable => "unstable/latest.json",
                }
            ),
        }
    }
}

/// `/usr/bin/open <path>`: the system opener (Finder mounts a DMG).
fn open_with_system(path: &Path) -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg(path)
        .status()
        .map_err(|e| format!("couldn't run open: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("open exited with {status}"))
    }
}

/// The `.app` bundle the running executable sits in, if any.
pub fn running_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    bundle_of(&exe)
}

/// The innermost `.app` folder holding `exe` (`<x>.app/Contents/MacOS/<exe>`).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let shaped = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension().is_some_and(|e| e == "app");
    shaped.then(|| app.to_path_buf())
}

/// The one updater of the app.
#[derive(Default)]
pub struct UpdaterState {
    env: Option<UpdaterEnv>,
    status: UpdateUi,
    /// The last good check per channel (kept for the process lifetime).
    checked: Vec<(Channel, UpdateUi)>,
    cancel: Option<Arc<AtomicBool>>,
    opened: Option<PathBuf>,
    /// The launch check is scheduled (once per app run).
    launch_scheduled: bool,
    /// The next check that finds an update shows the launch toast.
    toast_when_available: bool,
    toasted: bool,
    /// The next check that finds a release installs it (reinstall).
    install_when_available: bool,
    /// Bumped by every check, so a stale result is dropped.
    generation: u64,
    _launch: Option<Task<()>>,
}

impl Global for UpdaterState {}

/// Installs the updater's environment. The app installs
/// [`UpdaterEnv::production`]; tests their own.
pub fn install(cx: &mut App, env: UpdaterEnv) {
    cx.default_global::<UpdaterState>().env = Some(env);
}

/// What the About page shows now.
pub fn status(cx: &App) -> UpdateUi {
    cx.try_global::<UpdaterState>()
        .map(|s| s.status.clone())
        .unwrap_or_default()
}

/// The DMG the preview opened last ("Show in Finder").
pub fn opened_path(cx: &App) -> Option<PathBuf> {
    cx.try_global::<UpdaterState>()
        .and_then(|s| s.opened.clone())
}

/// The version the app reports to the updater.
pub fn current_version(cx: &App) -> String {
    cx.try_global::<UpdaterState>()
        .and_then(|s| s.env.as_ref())
        .map(|e| e.current_version.clone())
        .unwrap_or_else(|| crate::version::current().version)
}

fn set_status(cx: &mut App, status: UpdateUi) {
    cx.default_global::<UpdaterState>().status = status;
    cx.refresh_windows();
}

/// A window opened: the first one schedules the launch check when
/// `updates.auto_check` is on.
pub fn window_opened(cx: &mut App) {
    let Some(state) = cx.try_global::<UpdaterState>() else {
        return;
    };
    let Some(delay) = state.env.as_ref().map(|e| e.launch_delay) else {
        return;
    };
    if state.launch_scheduled {
        return;
    }
    let auto = crate::settings::current(cx).config.updates.auto_check;
    let state = cx.global_mut::<UpdaterState>();
    state.launch_scheduled = true;
    if !auto {
        return;
    }
    let task = cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        cx.background_executor().timer(delay).await;
        cx.update(|cx| {
            cx.global_mut::<UpdaterState>().toast_when_available = true;
            check(cx, false);
        });
    });
    cx.global_mut::<UpdaterState>()._launch = Some(task);
}

/// Checks the channel this build follows ([`super::channel`]). A result is
/// kept for the process lifetime; `force` checks again.
pub fn check(cx: &mut App, force: bool) {
    let channel = super::channel(cx);
    check_channel(cx, channel, force, false);
}

/// Reinstall latest stable (crossover): any stable version other than the
/// running one, older included, then installs it.
pub fn reinstall_stable(cx: &mut App) {
    cx.default_global::<UpdaterState>().install_when_available = true;
    check_channel(cx, Channel::Stable, true, true);
}

fn check_channel(cx: &mut App, channel: Channel, force: bool, allow_downgrade: bool) {
    let Some(state) = cx.try_global::<UpdaterState>() else {
        return;
    };
    let Some(env) = state.env.clone() else {
        return;
    };
    if state.status.busy() && !matches!(state.status, UpdateUi::Checking) {
        return;
    }
    if !force {
        if let Some((_, found)) = state.checked.iter().find(|(c, _)| *c == channel) {
            let found = found.clone();
            set_status(cx, found.clone());
            after_check(cx, &found);
            return;
        }
    }
    let state = cx.global_mut::<UpdaterState>();
    state.generation += 1;
    let generation = state.generation;
    set_status(cx, UpdateUi::Checking);

    let (tx, rx) = async_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("kimbo-updater-check".into())
        .spawn(move || {
            let _ = tx.send_blocking(fetch_release(&env, channel, allow_downgrade));
        });
    if let Err(e) = spawned {
        set_status(cx, UpdateUi::Failed(UpdateError::Offline(e.to_string())));
        return;
    }
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let Ok(result) = rx.recv().await else {
            return;
        };
        cx.update(|cx| {
            if cx.global::<UpdaterState>().generation != generation {
                return;
            }
            let found = match result {
                Ok(Some(release)) => UpdateUi::Available(release),
                Ok(None) => UpdateUi::UpToDate,
                Err(e) => UpdateUi::Failed(e),
            };
            if !matches!(found, UpdateUi::Failed(_)) && !allow_downgrade {
                let state = cx.global_mut::<UpdaterState>();
                state.checked.retain(|(c, _)| *c != channel);
                state.checked.push((channel, found.clone()));
            }
            set_status(cx, found.clone());
            after_check(cx, &found);
        });
    })
    .detach();
}

/// The launch toast and the reinstall's install, once a check found a
/// release.
fn after_check(cx: &mut App, found: &UpdateUi) {
    let state = cx.global_mut::<UpdaterState>();
    let toast = std::mem::take(&mut state.toast_when_available);
    let install = std::mem::take(&mut state.install_when_available);
    let UpdateUi::Available(release) = found else {
        return;
    };
    if install {
        start_install(cx);
        return;
    }
    if toast && !cx.global::<UpdaterState>().toasted {
        cx.global_mut::<UpdaterState>().toasted = true;
        let toast = Toast::info(format!("Update available: v{}", release.version))
            .detail("Click to install")
            .sticky()
            .on_click(|window, cx| {
                let Some(Some(root)) = window.root::<crate::KimboWindow>() else {
                    return;
                };
                // The click runs inside the window's own listener: open
                // Settings once that update ends.
                window.defer(cx, move |window, cx| {
                    root.update(cx, |root, cx| {
                        root.open_settings(
                            Some(crate::settings_ui::SettingsPage::About),
                            window,
                            cx,
                        )
                    });
                });
            });
        crate::toast::show(cx, toast);
    }
}

/// Fetches and checks the manifest: `Some` when its release should be
/// offered. Runs on the check thread.
fn fetch_release(
    env: &UpdaterEnv,
    channel: Channel,
    allow_downgrade: bool,
) -> Result<Option<Release>, UpdateError> {
    let bytes = fetch_manifest_with(&env.manifest_url(channel), &env.net)?;
    let mut release = match channel {
        Channel::Next => manifest::parse_next_json(&bytes)?,
        Channel::Stable | Channel::Unstable => {
            manifest::parse_tauri_latest(&bytes, TAURI_PLATFORM)?
        }
    };
    if let Some((from, to)) = &env.asset_rewrite {
        if let Some(rest) = release.url.strip_prefix(from.as_str()) {
            release.url = format!("{to}{rest}");
        }
    }
    let offer = if allow_downgrade {
        manifest::is_newer_allow_downgrade(&release.version, &env.current_version)
    } else {
        manifest::is_newer(&release.version, &env.current_version)
    };
    Ok(offer.then_some(release))
}

/// What the install thread reports.
enum Step {
    Progress(Progress),
    Verifying,
    Ready(PathBuf),
    Opened(PathBuf),
    /// The new bundle is in place at this path (crossover).
    #[cfg_attr(not(feature = "crossover"), allow(dead_code))]
    Swapped(PathBuf),
    Failed(UpdateError),
}

/// Downloads, verifies and installs the release the page offers. One
/// download for the whole app: a second call while one runs does nothing.
pub fn start_install(cx: &mut App) {
    let Some(state) = cx.try_global::<UpdaterState>() else {
        return;
    };
    let (Some(env), UpdateUi::Available(release)) = (state.env.clone(), state.status.clone())
    else {
        return;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    cx.global_mut::<UpdaterState>().cancel = Some(cancel.clone());
    set_status(
        cx,
        UpdateUi::Downloading(Progress {
            downloaded: 0,
            total: release.size,
        }),
    );
    let (tx, rx) = async_channel::unbounded();
    let work = release.clone();
    let spawned = std::thread::Builder::new()
        .name("kimbo-updater-install".into())
        .spawn(move || {
            let send = |step| {
                let _ = tx.send_blocking(step);
            };
            let last = match install_steps(&env, &work, &cancel, &send) {
                Ok(step) => step,
                Err(e) => Step::Failed(e),
            };
            send(last);
        });
    if let Err(e) = spawned {
        set_status(cx, UpdateUi::Failed(UpdateError::Disk(e.to_string())));
        return;
    }
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        while let Ok(step) = rx.recv().await {
            cx.update(|cx| apply(cx, step, &release));
        }
    })
    .detach();
}

fn apply(cx: &mut App, step: Step, release: &Release) {
    match step {
        Step::Progress(p) => {
            if matches!(status(cx), UpdateUi::Downloading(_)) {
                set_status(cx, UpdateUi::Downloading(p));
            }
        }
        Step::Verifying => set_status(cx, UpdateUi::Verifying),
        Step::Ready(path) => set_status(cx, UpdateUi::Ready(path)),
        Step::Opened(path) => {
            let state = cx.global_mut::<UpdaterState>();
            state.cancel = None;
            state.opened = Some(path);
            set_status(cx, UpdateUi::Opened);
        }
        Step::Swapped(_bundle) => {
            cx.global_mut::<UpdaterState>().cancel = None;
            #[cfg(feature = "crossover")]
            crate::crossover::bundle_swap::restart_into(cx, _bundle);
        }
        Step::Failed(UpdateError::Cancelled) => {
            cx.global_mut::<UpdaterState>().cancel = None;
            set_status(cx, UpdateUi::Available(release.clone()));
        }
        Step::Failed(e) => {
            cx.global_mut::<UpdaterState>().cancel = None;
            crate::toast::show(cx, Toast::error(e.user_text()));
            set_status(cx, UpdateUi::Failed(e));
        }
    }
}

/// Download, verify (a failure deletes the file), then install. Runs on
/// the install thread.
fn install_steps(
    env: &UpdaterEnv,
    release: &Release,
    cancel: &AtomicBool,
    send: &dyn Fn(Step),
) -> Result<Step, UpdateError> {
    let unverified = download_with(
        release,
        &env.cache_dir,
        &mut |p| send(Step::Progress(p)),
        cancel,
        &env.net,
    )?;
    if cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(unverified.path());
        return Err(UpdateError::Cancelled);
    }
    send(Step::Verifying);
    let verified = (env.verify)(unverified, release)?;
    send(Step::Ready(verified.path().to_path_buf()));
    match release.kind {
        ArtifactKind::Dmg => {
            install_dmg(&verified, env.open)?;
            Ok(Step::Opened(verified.path().to_path_buf()))
        }
        ArtifactKind::AppTarGz => install_app(env, verified),
    }
}

#[cfg(feature = "crossover")]
fn install_app(env: &UpdaterEnv, verified: Verified) -> Result<Step, UpdateError> {
    let bundle = env
        .bundle
        .clone()
        .ok_or_else(|| UpdateError::Install("Kimbo is not running from an app bundle".into()))?;
    let result = crate::crossover::bundle_swap::install(&verified, &bundle, env.apple_check);
    let _ = std::fs::remove_file(verified.path());
    result.map(|()| Step::Swapped(bundle))
}

/// The preview never replaces itself.
#[cfg(not(feature = "crossover"))]
fn install_app(_env: &UpdaterEnv, verified: Verified) -> Result<Step, UpdateError> {
    let _ = std::fs::remove_file(verified.path());
    Err(UpdateError::Install(
        "this build installs only Kimbo Next previews".into(),
    ))
}

/// Marks the verified DMG quarantined, as a browser download is (so
/// Gatekeeper checks the app copied out of it), and opens it.
pub fn install_dmg(dmg: &Verified, open: PathFn) -> Result<(), UpdateError> {
    set_quarantine(dmg.path()).map_err(|e| UpdateError::Disk(e.to_string()))?;
    open(dmg.path()).map_err(UpdateError::Install)
}

fn set_quarantine(path: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn setxattr(
            path: *const std::ffi::c_char,
            name: *const std::ffi::c_char,
            value: *const std::ffi::c_void,
            size: usize,
            position: u32,
            options: std::ffi::c_int,
        ) -> std::ffi::c_int;
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let value = format!("0081;{secs:x};Kimbo Next;");
    let p = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let name = c"com.apple.quarantine";
    // SAFETY: both strings are NUL-terminated and outlive the call; `value`
    // points at `value.len()` readable bytes.
    let rc = unsafe {
        setxattr(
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

/// Stops the running download; its part file is deleted and the release
/// is offered again.
pub fn cancel(cx: &mut App) {
    if let Some(cancel) = cx
        .try_global::<UpdaterState>()
        .and_then(|s| s.cancel.as_ref())
    {
        cancel.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_is_found_only_inside_an_app() {
        assert_eq!(
            bundle_of(Path::new("/x/Kimbo Next.app/Contents/MacOS/kimbo-next")),
            Some(PathBuf::from("/x/Kimbo Next.app"))
        );
        assert_eq!(bundle_of(Path::new("/x/target/debug/kimbo-next")), None);
        assert_eq!(
            bundle_of(Path::new("/x/target/debug/deps/updater-123")),
            None
        );
        assert_eq!(bundle_of(Path::new("/x/Kimbo.app/Contents/kimbo")), None);
    }
}
