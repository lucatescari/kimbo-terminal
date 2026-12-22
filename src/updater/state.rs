//! The updater's shared state: one per app, so every window's About page
//! shows the same check and the same download. The work (fetching,
//! downloading, verifying, opening) runs on its own thread, never on the UI
//! thread; the UI thread only applies what it reports.
//!
//! Installing happens only with a [`Verified`] file, which only
//! [`super::verify`] makes (sha256 when the manifest has one, minisign
//! signature; the Apple code signature is checked on the extracted app).
//! The install swaps the running bundle ([`super::bundle_swap`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{App, Global, Task};
use kimbo_core::update_schedule::{check_due, LastCheck};

use super::bundle_swap;
use super::download::{download_with, fetch_manifest_with, Net, Progress};
use super::manifest::{self, Release};
use super::verify::{Unverified, Verified};
use super::{Channel, UpdateError};
use crate::notice::Toast;

/// The launch check waits this long after the first window opens.
pub const LAUNCH_DELAY: Duration = Duration::from_secs(5);
/// How often the wall clock is read for the next automatic check: a timer
/// for the whole day would stand still while the Mac sleeps.
const CLOCK_EVERY: Duration = Duration::from_secs(5 * 60);
/// The manifest's platform key for this build (Tauri updater format).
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
    /// Verified, being swapped in.
    Ready(PathBuf),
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
/// Acts on a path (checks its code signature).
pub type PathFn = fn(&Path) -> Result<(), String>;

/// Where the updater reads from and writes to. [`UpdaterEnv::production`]
/// is the app's; tests build their own (a local server, a temp folder, the
/// test key). Without one installed the
/// updater does nothing, so tests that install none never touch the
/// network.
#[derive(Clone)]
pub struct UpdaterEnv {
    pub current_version: String,
    /// The updater's own caches folder.
    pub cache_dir: PathBuf,
    pub net: Net,
    pub verify: VerifyFn,
    pub launch_delay: Duration,
    /// The wall clock the daily check goes by.
    pub now: fn() -> SystemTime,
    /// Test seams; [`Seams::default`] (none) in the app.
    pub seams: Seams,
    /// The running app's bundle, the only one an install may replace.
    /// `None` outside a `.app`.
    pub bundle: Option<PathBuf>,
    /// The code signature check on an extracted `.app`.
    pub apple_check: PathFn,
}

/// What only tests change: where manifests and artifacts come from, and
/// the bundle id an installed app must have. The fields are private and
/// the builders exist only in debug builds (tests), so a release build
/// cannot point the updater away from the pinned GitHub URLs.
#[derive(Clone, Debug, Default)]
pub struct Seams {
    /// Manifests come from here (`latest.json`, `unstable/latest.json`)
    /// instead of GitHub.
    manifest_base: Option<String>,
    /// An artifact URL starting with `.0` is fetched from `.1` instead,
    /// after the manifest's checks passed.
    asset_rewrite: Option<(String, String)>,
    /// The bundle id an install must have, instead of the channel's.
    bundle_id: Option<String>,
}

#[cfg(debug_assertions)]
impl Seams {
    /// Manifests from `base`; artifact URLs under `asset_prefix` fetched
    /// from `base`.
    #[doc(hidden)]
    pub fn test_server(base: &str, asset_prefix: &str) -> Seams {
        Seams {
            manifest_base: Some(base.to_string()),
            asset_rewrite: Some((asset_prefix.to_string(), base.to_string())),
            bundle_id: None,
        }
    }

    /// The bundle id an install must have.
    #[doc(hidden)]
    pub fn bundle_id(mut self, id: &str) -> Seams {
        self.bundle_id = Some(id.to_string());
        self
    }
}

impl UpdaterEnv {
    /// The app's: GitHub, the release key and the Developer ID check, the
    /// caches folder under `$HOME`. `None` without `$HOME`.
    pub fn production() -> Option<UpdaterEnv> {
        Some(UpdaterEnv {
            current_version: crate::version::current().version,
            cache_dir: super::cache_dir()?,
            net: Net::github(),
            verify: super::verify::verify,
            launch_delay: LAUNCH_DELAY,
            now: SystemTime::now,
            seams: Seams::default(),
            bundle: running_bundle(),
            apple_check: super::verify::apple_check_production,
        })
    }

    fn manifest_url(&self, channel: Channel) -> String {
        match &self.seams.manifest_base {
            None => channel.manifest_url().to_string(),
            Some(base) => format!(
                "{base}{}",
                match channel {
                    Channel::Stable => "latest.json",
                    Channel::Unstable => "unstable/latest.json",
                }
            ),
        }
    }

    /// The bundle id an app installed from `channel` must have.
    pub fn bundle_id(&self, channel: Channel) -> String {
        self.seams
            .bundle_id
            .clone()
            .unwrap_or_else(|| channel.bundle_id().to_string())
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

/// Why a check runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    /// The user asked for it, and sees it run.
    Asked,
    /// It was due. It shows only what [`replaces`] lets it.
    Automatic,
    /// Reinstall latest stable: it takes older versions too, and installs
    /// what it finds.
    Reinstall,
}

/// Whether what an automatic check found replaces what About shows. It
/// never hides an update on offer, and a failure says nothing new once
/// something else shows.
fn replaces(shown: &UpdateUi, found: &UpdateUi) -> bool {
    match found {
        UpdateUi::Available(_) => true,
        UpdateUi::UpToDate => !matches!(shown, UpdateUi::Available(_)),
        _ => *shown == UpdateUi::Idle,
    }
}

/// The one updater of the app.
#[derive(Default)]
pub struct UpdaterState {
    env: Option<UpdaterEnv>,
    status: UpdateUi,
    /// The last good check per channel (kept for the process lifetime).
    checked: Vec<(Channel, UpdateUi)>,
    cancel: Option<Arc<AtomicBool>>,
    /// The last check for an update that ended.
    last_check: Option<LastCheck>,
    /// The versions a toast announced.
    announced: Vec<String>,
    /// The channel the offered release came from, and whether it may be
    /// older than the running app (reinstall).
    offer: Option<(Channel, bool)>,
    /// Bumped by every check, so a stale result is dropped.
    generation: u64,
    /// Runs the automatic checks, from the first window on.
    automatic: Option<Task<()>>,
}

impl Global for UpdaterState {}

/// Installs the updater's environment. The app installs
/// [`UpdaterEnv::production`]; tests their own.
pub fn install(cx: &mut App, env: UpdaterEnv) {
    cx.default_global::<UpdaterState>().env = Some(env);
}

pub fn status(cx: &App) -> UpdateUi {
    cx.try_global::<UpdaterState>()
        .map(|s| s.status.clone())
        .unwrap_or_default()
}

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

/// A window opened: the first one starts the automatic checks, one after
/// the launch delay and then one whenever [`check_due`] says so.
pub fn window_opened(cx: &mut App) {
    let Some(state) = cx.try_global::<UpdaterState>() else {
        return;
    };
    let Some(delay) = state.env.as_ref().map(|e| e.launch_delay) else {
        return;
    };
    if state.automatic.is_some() {
        return;
    }
    let task = cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        cx.background_executor().timer(delay).await;
        loop {
            cx.update(check_if_due);
            cx.background_executor().timer(CLOCK_EVERY).await;
        }
    });
    cx.global_mut::<UpdaterState>().automatic = Some(task);
}

/// Starts an automatic check when one is due, `updates.auto_check` is on
/// and nothing else runs.
fn check_if_due(cx: &mut App) {
    if !crate::settings::current(cx).config.updates.auto_check {
        return;
    }
    let state = cx.global::<UpdaterState>();
    let Some(env) = &state.env else {
        return;
    };
    if state.status.busy() || !check_due(state.last_check, (env.now)()) {
        return;
    }
    start_check(cx, super::channel(cx), Reason::Automatic);
}

/// Checks the channel the app follows ([`super::channel`]). A result is
/// kept for the process lifetime; `force` checks again.
pub fn check(cx: &mut App, force: bool) {
    let channel = super::channel(cx);
    let kept = cx
        .try_global::<UpdaterState>()
        .filter(|s| !force && (!s.status.busy() || s.status == UpdateUi::Checking))
        .and_then(|s| s.checked.iter().find(|(c, _)| *c == channel))
        .map(|(_, found)| found.clone());
    let Some(found) = kept else {
        start_check(cx, channel, Reason::Asked);
        return;
    };
    if matches!(found, UpdateUi::Available(_)) {
        cx.global_mut::<UpdaterState>().offer = Some((channel, false));
    }
    set_status(cx, found);
}

/// Reinstall latest stable: any stable version other than the running one,
/// older ones included down to [`manifest::OLDEST_REINSTALL`], then
/// installs it.
pub fn reinstall_stable(cx: &mut App) {
    start_check(cx, Channel::Stable, Reason::Reinstall);
}

/// Asks `channel` for its release on a thread of its own. Does nothing
/// during a download or an install.
fn start_check(cx: &mut App, channel: Channel, reason: Reason) {
    let Some(state) = cx.try_global::<UpdaterState>() else {
        return;
    };
    let busy = state.status.busy() && !matches!(state.status, UpdateUi::Checking);
    let Some(env) = state.env.clone().filter(|_| !busy) else {
        return;
    };
    let state = cx.global_mut::<UpdaterState>();
    state.generation += 1;
    let generation = state.generation;
    if reason != Reason::Automatic {
        set_status(cx, UpdateUi::Checking);
    }

    let (tx, rx) = async_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("kimbo-updater-check".into())
        .spawn(move || {
            let allow_downgrade = reason == Reason::Reinstall;
            tx.send_blocking(fetch_release(&env, channel, allow_downgrade))
                .ok();
        });
    if let Err(e) = spawned {
        let failed = Err(UpdateError::Offline(e.to_string()));
        finish_check(cx, channel, reason, failed);
        return;
    }
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let Ok(result) = rx.recv().await else {
            return;
        };
        cx.update(|cx| {
            if cx.global::<UpdaterState>().generation == generation {
                finish_check(cx, channel, reason, result);
            }
        });
    })
    .detach();
}

/// Keeps and shows what a check found, then announces it (automatic) or
/// installs it (reinstall).
fn finish_check(
    cx: &mut App,
    channel: Channel,
    reason: Reason,
    result: Result<Option<Release>, UpdateError>,
) {
    let found = match result {
        Ok(Some(release)) => UpdateUi::Available(release),
        Ok(None) => UpdateUi::UpToDate,
        Err(e) => UpdateUi::Failed(e),
    };
    let state = cx.global_mut::<UpdaterState>();
    // A download began meanwhile. The check counts as not made, so it runs
    // again afterwards.
    if reason == Reason::Automatic && state.status.busy() {
        return;
    }
    if reason != Reason::Reinstall {
        let failed = matches!(found, UpdateUi::Failed(_));
        let at = state
            .env
            .as_ref()
            .map_or_else(SystemTime::now, |env| (env.now)());
        state.last_check = Some(LastCheck { at, failed });
        if !failed {
            state.checked.retain(|(c, _)| *c != channel);
            state.checked.push((channel, found.clone()));
        }
    }
    if reason == Reason::Automatic && !replaces(&state.status, &found) {
        return;
    }
    let release = match &found {
        UpdateUi::Available(release) => {
            state.offer = Some((channel, reason == Reason::Reinstall));
            Some(release.clone())
        }
        _ => None,
    };
    set_status(cx, found);
    match (release, reason) {
        (Some(_), Reason::Reinstall) => start_install(cx),
        (Some(release), Reason::Automatic) => announce(cx, release.version),
        _ => {}
    }
}

/// One toast per version, however often a check finds it.
fn announce(cx: &mut App, version: String) {
    let announced = &mut cx.global_mut::<UpdaterState>().announced;
    if announced.contains(&version) {
        return;
    }
    let toast = Toast::info(format!("Update available: v{version}"))
        .detail("Click to install")
        .sticky()
        .on_click(crate::host::open_about);
    announced.push(version);
    crate::notice::show(cx, toast);
}

/// Fetches and checks the manifest: `Some` when its release should be
/// offered. Runs on the check thread.
fn fetch_release(
    env: &UpdaterEnv,
    channel: Channel,
    allow_downgrade: bool,
) -> Result<Option<Release>, UpdateError> {
    let bytes = fetch_manifest_with(&env.manifest_url(channel), &env.net)?;
    let mut release = manifest::parse_tauri_latest(&bytes, TAURI_PLATFORM)?;
    if let Some(reason) = manifest::refusal(&release.version, channel, allow_downgrade) {
        return Err(UpdateError::Manifest(reason));
    }
    if let Some((from, to)) = &env.seams.asset_rewrite {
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
    /// The new bundle is in place at this path.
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
    let (channel, allow_downgrade) = state.offer.unwrap_or((super::channel(cx), false));
    let target = Target {
        channel,
        allow_downgrade,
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
                tx.send_blocking(step).ok();
            };
            let last = match install_steps(&env, &work, target, &cancel, &send) {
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
        Step::Swapped(bundle) => {
            cx.global_mut::<UpdaterState>().cancel = None;
            bundle_swap::restart_into(cx, bundle);
        }
        Step::Failed(UpdateError::Cancelled) => {
            cx.global_mut::<UpdaterState>().cancel = None;
            set_status(cx, UpdateUi::Available(release.clone()));
        }
        Step::Failed(e) => {
            cx.global_mut::<UpdaterState>().cancel = None;
            crate::notice::show(cx, Toast::error(e.user_text()));
            set_status(cx, UpdateUi::Failed(e));
        }
    }
}

/// Where the offered release came from.
#[derive(Clone, Copy, Debug)]
struct Target {
    channel: Channel,
    allow_downgrade: bool,
}

/// Download, verify (a failure deletes the file), then install. Runs on
/// the install thread. The target is checked before the download, so a
/// bundle that cannot be replaced fails at once.
fn install_steps(
    env: &UpdaterEnv,
    release: &Release,
    target: Target,
    cancel: &AtomicBool,
    send: &dyn Fn(Step),
) -> Result<Step, UpdateError> {
    preflight_app(env)?;
    let unverified = download_with(
        release,
        &env.cache_dir,
        &mut |p| send(Step::Progress(p)),
        cancel,
        &env.net,
    )?;
    if cancel.load(Ordering::SeqCst) {
        std::fs::remove_file(unverified.path()).ok();
        return Err(UpdateError::Cancelled);
    }
    send(Step::Verifying);
    let verified = (env.verify)(unverified, release)?;
    send(Step::Ready(verified.path().to_path_buf()));
    install_app(env, release, target, verified)
}

fn running_bundle_of(env: &UpdaterEnv) -> Result<PathBuf, UpdateError> {
    env.bundle
        .clone()
        .ok_or_else(|| UpdateError::Install("Kimbo is not running from an app bundle".into()))
}

fn preflight_app(env: &UpdaterEnv) -> Result<(), UpdateError> {
    bundle_swap::preflight(&running_bundle_of(env)?)
}

fn install_app(
    env: &UpdaterEnv,
    release: &Release,
    target: Target,
    verified: Verified,
) -> Result<Step, UpdateError> {
    let result = running_bundle_of(env).and_then(|bundle| {
        let expect = bundle_swap::Expect {
            version: release.version.clone(),
            current: env.current_version.clone(),
            channel: target.channel,
            allow_downgrade: target.allow_downgrade,
            bundle_id: env.bundle_id(target.channel),
        };
        bundle_swap::install(&verified, &bundle, env.apple_check, &expect).map(|()| bundle)
    });
    std::fs::remove_file(verified.path()).ok();
    result.map(Step::Swapped)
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
    fn an_automatic_check_never_hides_an_offer() {
        let release = |version: &str| {
            UpdateUi::Available(Release {
                version: version.into(),
                build_id: None,
                url: String::new(),
                size: None,
                sha256: None,
                signature: String::new(),
                notes: None,
            })
        };
        let failed = UpdateUi::Failed(UpdateError::Offline("x".into()));
        assert!(replaces(&release("1.3.0"), &release("1.4.0")));
        assert!(!replaces(&release("1.3.0"), &UpdateUi::UpToDate));
        assert!(!replaces(&release("1.3.0"), &failed));
        assert!(replaces(&failed, &UpdateUi::UpToDate));
        assert!(replaces(&failed, &release("1.3.0")));
        assert!(replaces(&UpdateUi::Idle, &failed), "the first check");
        assert!(!replaces(&UpdateUi::UpToDate, &failed));
    }

    #[test]
    fn bundle_is_found_only_inside_an_app() {
        assert_eq!(
            bundle_of(Path::new("/x/Kimbo.app/Contents/MacOS/kimbo")),
            Some(PathBuf::from("/x/Kimbo.app"))
        );
        assert_eq!(bundle_of(Path::new("/x/target/debug/kimbo")), None);
        assert_eq!(
            bundle_of(Path::new("/x/target/debug/deps/updater-123")),
            None
        );
        assert_eq!(bundle_of(Path::new("/x/Kimbo.app/Contents/kimbo")), None);
    }
}
