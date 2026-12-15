//! Try Kimbo Next: check the preview manifest, download the DMG, verify it
//! (sha256, minisign, Apple code signature), mark it quarantined and open
//! it. Download state lives in [`NextPreviewState`] so every Settings view,
//! in any window, sees the same running download.

pub mod download;
pub mod installed;
pub mod manifest;

use serde::Serialize;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FailKind {
    Network,
    Verify,
    Disk,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub kind: FailKind,
    pub detail: String,
}

impl Failure {
    pub fn new(kind: FailKind, detail: impl Into<String>) -> Self {
        Failure {
            kind,
            detail: detail.into(),
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "event", content = "data", rename_all = "camelCase")]
pub enum NextPreviewEvent {
    Progress { downloaded: u64, total: Option<u64> },
    Verifying,
    Opened { path: String },
    Failed { kind: FailKind, detail: String },
    Cancelled,
}

use download::Source;
use manifest::Manifest;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The download as a Settings view first sees it (`next_preview_check`).
/// The failure kind serializes as `reason` because `kind` is the tag.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum DownloadState {
    #[default]
    Idle,
    Downloading {
        downloaded: u64,
        total: Option<u64>,
    },
    Verifying,
    Opened {
        path: String,
    },
    Failed {
        #[serde(rename = "reason")]
        kind: FailKind,
        detail: String,
    },
}

#[derive(Serialize, Clone, Debug)]
pub struct NextPreviewInfo {
    pub available: bool,
    pub version: Option<String>,
    pub size: Option<u64>,
    pub installed_version: Option<String>,
    pub update_available: bool,
    pub state: DownloadState,
}

/// What `next_preview_attach` found: whether this view now follows a
/// running download, and the download state read at the same time.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct NextPreviewAttach {
    pub attached: bool,
    pub state: DownloadState,
}

/// Why `next_preview_download` could not start, as the Settings row needs it.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum StartError {
    /// No preview is published right now.
    None,
    /// The manifest could not be fetched or read.
    Network { detail: String },
    /// This Kimbo cannot download the preview at all; retrying won't help.
    Setup { reason: SetupReason, detail: String },
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SetupReason {
    /// Not a Developer ID signed Kimbo, so the DMG's Team ID can't be matched.
    Unsigned,
    /// No caches folder to download into.
    Caches,
    /// The updater public key is missing from the config.
    Key,
}

type Sink = Box<dyn Fn(&NextPreviewEvent) -> bool + Send + Sync>;

/// Runs once the DMG is verified (opens it); an error becomes a disk failure.
pub type OnVerified = Box<dyn FnOnce(&Path) -> Result<(), String> + Send>;

pub struct DownloadJob {
    pub source: Source,
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub pubkey_b64: String,
    pub apple_check: fn(&Path) -> Result<(), String>,
    pub on_verified: OnVerified,
}

#[derive(Default)]
pub struct Shared {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Bumped by every start and cancel; events from an older job are ignored.
    generation: u64,
    running: bool,
    last: Option<NextPreviewEvent>,
    sinks: Vec<(u64, Sink)>,
    next_sink_id: u64,
    handle: Option<tauri::async_runtime::JoinHandle<()>>,
    part: Option<PathBuf>,
    state: DownloadState,
    last_dmg: Option<PathBuf>,
}

impl Inner {
    fn is_current(&self, generation: u64) -> bool {
        self.running && self.generation == generation
    }

    /// Record and broadcast an event from job `generation`; subscribers
    /// whose window is gone are dropped. Terminal events end the job:
    /// subscribers and the handle are cleared.
    fn emit(&mut self, generation: u64, event: NextPreviewEvent) {
        if !self.is_current(generation) {
            return;
        }
        let terminal = match &event {
            NextPreviewEvent::Progress { downloaded, total } => {
                self.state = DownloadState::Downloading {
                    downloaded: *downloaded,
                    total: *total,
                };
                false
            }
            NextPreviewEvent::Verifying => {
                self.state = DownloadState::Verifying;
                false
            }
            NextPreviewEvent::Opened { path } => {
                self.state = DownloadState::Opened { path: path.clone() };
                true
            }
            NextPreviewEvent::Failed { kind, detail } => {
                self.state = DownloadState::Failed {
                    kind: *kind,
                    detail: detail.clone(),
                };
                true
            }
            NextPreviewEvent::Cancelled => {
                self.state = DownloadState::Idle;
                true
            }
        };
        self.sinks.retain(|(_, sink)| sink(&event));
        self.last = Some(event);
        if terminal {
            self.running = false;
            self.sinks.clear();
            self.handle = None;
            self.part = None;
        }
    }
}

/// A subscriber added by [`NextPreviewState::subscribe`]. Dropping it
/// without [`Subscription::keep`] removes the sink again, so a download call
/// that returns early (offline, no preview) leaves no stale sink behind.
pub struct Subscription {
    state: NextPreviewState,
    id: u64,
    running: bool,
    kept: bool,
}

impl Subscription {
    /// Whether a download was already running when it subscribed.
    pub fn running(&self) -> bool {
        self.running
    }

    /// Keep the sink until the download ends.
    pub fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if !self.kept {
            self.state.lock().sinks.retain(|(id, _)| *id != self.id);
        }
    }
}

/// Shared by every window's Settings view (Tauri-managed).
#[derive(Clone, Default)]
pub struct NextPreviewState(Arc<Shared>);

impl NextPreviewState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Subscribe to the download's events. While one runs, the sink first
    /// gets the latest event (so a view opened mid-download shows progress
    /// at once). A sink returning false is dropped. When nothing runs there
    /// is nothing to replay: the finished state comes from `snapshot()` via
    /// `next_preview_check`, and replaying an old terminal event here would
    /// flash it in a view that is about to start a new download.
    pub fn subscribe(&self, sink: Sink) -> Subscription {
        let mut inner = self.lock();
        inner.next_sink_id += 1;
        let id = inner.next_sink_id;
        let running = inner.running;
        let alive = match (&inner.last, running) {
            (Some(last), true) => sink(last),
            _ => true,
        };
        if alive {
            inner.sinks.push((id, sink));
        }
        Subscription {
            state: self.clone(),
            id,
            running,
            kept: false,
        }
    }

    /// [`subscribe`](Self::subscribe) and keep the sink. Returns whether a
    /// download is running. The commands use `subscribe`, which can undo it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn attach(&self, sink: Sink) -> bool {
        let sub = self.subscribe(sink);
        let running = sub.running();
        sub.keep();
        running
    }

    /// Follow the running download, but never start one. Returns whether it
    /// attached and the download state, so a view that opens after the job
    /// ended shows the finished state instead.
    pub fn attach_if_running(&self, sink: Sink) -> (bool, DownloadState) {
        let sub = self.subscribe(sink);
        let running = sub.running();
        let state = self.snapshot();
        if running {
            sub.keep();
        }
        (running, state)
    }

    /// Remove stale `*.part` files from `dir` unless a download runs. The
    /// check and the removal happen under the state lock, so a download
    /// cannot start in between and lose its partial file.
    pub fn clean_stale_if_idle(&self, dir: &Path) -> bool {
        let inner = self.lock();
        if inner.running {
            return false;
        }
        download::clean_stale(dir);
        drop(inner);
        true
    }

    /// Start `job` unless a download already runs (then false).
    pub fn start(&self, job: DownloadJob) -> bool {
        let mut inner = self.lock();
        if inner.running {
            return false;
        }
        inner.generation += 1;
        let generation = inner.generation;
        inner.running = true;
        inner.last = None;
        // The new download removes older DMGs, so there is nothing to show.
        inner.last_dmg = None;
        inner.state = DownloadState::Downloading {
            downloaded: 0,
            total: job.manifest.size,
        };
        inner.part = Some(job.dir.join(format!("{}.part", job.manifest.file_name())));

        let me = self.clone();
        // The lock is held until the handle is stored, so the job cannot
        // emit (or finish) before this function is done.
        inner.handle = Some(tauri::async_runtime::spawn(async move {
            let DownloadJob {
                source,
                manifest,
                dir,
                pubkey_b64,
                apple_check,
                on_verified,
            } = job;
            let progress = me.clone();
            let mut on_event = move |e: NextPreviewEvent| progress.lock().emit(generation, e);
            let result = download::download_verified(
                &source,
                &manifest,
                &dir,
                &pubkey_b64,
                apple_check,
                &mut on_event,
            )
            .await;
            me.complete(generation, result, on_verified);
        }));
        true
    }

    /// Finish job `generation`. The generation check and `on_verified` (which
    /// opens the DMG) run under the state lock, so a cancel either lands
    /// before (nothing is opened) or after (the job is already over).
    fn complete(&self, generation: u64, result: Result<PathBuf, Failure>, on_verified: OnVerified) {
        let mut inner = self.lock();
        if !inner.is_current(generation) {
            return;
        }
        let event = match result {
            Ok(path) => match on_verified(&path) {
                Ok(()) => {
                    inner.last_dmg = Some(path.clone());
                    NextPreviewEvent::Opened {
                        path: path.to_string_lossy().into_owned(),
                    }
                }
                Err(detail) => NextPreviewEvent::Failed {
                    kind: FailKind::Disk,
                    detail,
                },
            },
            Err(f) => NextPreviewEvent::Failed {
                kind: f.kind,
                detail: f.detail,
            },
        };
        inner.emit(generation, event);
    }

    /// Abort the running download and delete its partial file.
    pub fn cancel(&self) -> bool {
        let mut inner = self.lock();
        if !inner.running {
            return false;
        }
        if let Some(handle) = inner.handle.take() {
            handle.abort();
        }
        // Aborting drops the job's future, whose file guard deletes the
        // partial file too; this covers a job that has not been polled yet.
        if let Some(part) = inner.part.take() {
            let _ = std::fs::remove_file(part);
        }
        let generation = inner.generation;
        inner.emit(generation, NextPreviewEvent::Cancelled);
        // Ignore anything the aborted job still emits before its next await.
        inner.generation += 1;
        true
    }

    pub fn snapshot(&self) -> DownloadState {
        self.lock().state.clone()
    }

    /// The last DMG that was verified and opened, for "Show in Finder".
    pub fn last_dmg(&self) -> Option<PathBuf> {
        self.lock().last_dmg.clone()
    }
}

// ---- Commands -------------------------------------------------------------
// All async: Tauri runs them on its async runtime, off the macOS UI thread.

/// Manifest, installed copy and download state for the Settings row.
#[tauri::command]
pub async fn next_preview_check(
    state: tauri::State<'_, NextPreviewState>,
) -> Result<NextPreviewInfo, String> {
    // Only stale partial files go here; an opened DMG must survive the
    // focus re-check while the user drags from it (ruling F6). File IO and
    // Launch Services lookups run on the blocking pool.
    let shared = state.inner().clone();
    let local = tauri::async_runtime::spawn_blocking(move || {
        if let Some(dir) = download::cache_dir() {
            shared.clean_stale_if_idle(&dir);
        }
        installed::installed_app().and_then(|app| installed::version_at(&app))
    });
    let manifest = download::fetch_manifest(&Source::github()).await?;
    let installed_version = local.await.map_err(|e| e.to_string())?;
    let update_available = match (&manifest, &installed_version) {
        (Some(m), Some(have)) => manifest::is_newer(&m.version, have),
        _ => false,
    };
    Ok(NextPreviewInfo {
        available: manifest.is_some(),
        version: manifest.as_ref().map(|m| m.version.clone()),
        size: manifest.as_ref().and_then(|m| m.size),
        installed_version,
        update_available,
        state: state.snapshot(),
    })
}

/// Follow a running download without ever starting one (a Settings view
/// that opens, or re-checks on focus, while a download may be running).
#[tauri::command]
pub async fn next_preview_attach(
    state: tauri::State<'_, NextPreviewState>,
    on_event: tauri::ipc::Channel<NextPreviewEvent>,
) -> Result<NextPreviewAttach, String> {
    let (attached, state) =
        state.attach_if_running(Box::new(move |e| on_event.send(e.clone()).is_ok()));
    Ok(NextPreviewAttach { attached, state })
}

/// What a download needs before it starts: a signed Kimbo (the DMG must
/// match its Team ID), a caches folder and the updater key.
fn setup_checks(
    signed: bool,
    dir: Option<PathBuf>,
    pubkey: Result<String, String>,
) -> Result<(PathBuf, String), StartError> {
    if !signed {
        return Err(StartError::Setup {
            reason: SetupReason::Unsigned,
            detail: "this Kimbo build is not signed".into(),
        });
    }
    let dir = dir.ok_or_else(|| StartError::Setup {
        reason: SetupReason::Caches,
        detail: "Couldn't find the caches folder.".into(),
    })?;
    let pubkey = pubkey.map_err(|detail| StartError::Setup {
        reason: SetupReason::Key,
        detail,
    })?;
    Ok((dir, pubkey))
}

/// Start the download, or only subscribe when one already runs.
#[tauri::command]
pub async fn next_preview_download(
    app: tauri::AppHandle,
    state: tauri::State<'_, NextPreviewState>,
    on_event: tauri::ipc::Channel<NextPreviewEvent>,
) -> Result<(), StartError> {
    // Every early return below drops `sub`, which removes the sink again.
    let sub = state.subscribe(Box::new(move |e| on_event.send(e.clone()).is_ok()));
    if sub.running() {
        sub.keep();
        return Ok(());
    }
    // Before any network: an unsigned build would download the whole DMG
    // only to fail the Team ID check at the end.
    // codesign is a shell-out: keep it off the async workers.
    let signed = tauri::async_runtime::spawn_blocking(|| download::own_team_id().is_some())
        .await
        .unwrap_or(false);
    let (dir, pubkey_b64) = setup_checks(signed, download::cache_dir(), updater_pubkey(&app))?;
    let source = Source::github();
    let manifest = download::fetch_manifest(&source)
        .await
        .map_err(|detail| StartError::Network { detail })?
        .ok_or(StartError::None)?;
    let opener_app = app.clone();
    state.start(DownloadJob {
        source,
        manifest,
        dir,
        pubkey_b64,
        apple_check: download::apple_check_production,
        on_verified: Box::new(move |path| {
            use tauri_plugin_opener::OpenerExt;
            opener_app
                .opener()
                .open_path(path.to_string_lossy(), None::<&str>)
                .map_err(|e| e.to_string())
        }),
    });
    // Started, or another view started one in between: either way this
    // view follows the running download.
    sub.keep();
    Ok(())
}

/// The updater's minisign public key from `tauri.conf.json`.
fn updater_pubkey(app: &tauri::AppHandle) -> Result<String, String> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .map(str::to_string)
        .ok_or_else(|| "The updater public key is missing.".to_string())
}

#[tauri::command]
pub async fn next_preview_cancel(state: tauri::State<'_, NextPreviewState>) -> Result<(), String> {
    state.cancel();
    Ok(())
}

#[tauri::command]
pub async fn next_preview_open_installed(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let path = tauri::async_runtime::spawn_blocking(installed::installed_app)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Kimbo Next is not installed.".to_string())?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn next_preview_reveal(
    app: tauri::AppHandle,
    state: tauri::State<'_, NextPreviewState>,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let path = state
        .last_dmg()
        .ok_or_else(|| "There is no download to show.".to_string())?;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::download::testkit::*;
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn ok_check(_: &Path) -> Result<(), String> {
        Ok(())
    }

    fn job(server: &Server, dir: &Path, opened: mpsc::Sender<PathBuf>) -> DownloadJob {
        DownloadJob {
            source: server.source(),
            manifest: server.manifest(),
            dir: dir.to_path_buf(),
            pubkey_b64: pubkey(),
            apple_check: ok_check,
            on_verified: Box::new(move |p| {
                let _ = opened.send(p.to_path_buf());
                Ok(())
            }),
        }
    }

    /// A sink that forwards every event to a channel the test reads.
    fn sink() -> (Sink, mpsc::Receiver<NextPreviewEvent>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        (
            Box::new(move |e| tx.lock().unwrap().send(e.clone()).is_ok()),
            rx,
        )
    }

    fn recv(rx: &mpsc::Receiver<NextPreviewEvent>) -> NextPreviewEvent {
        rx.recv_timeout(Duration::from_secs(10))
            .expect("no event within 10 s")
    }

    fn until_terminal(rx: &mpsc::Receiver<NextPreviewEvent>) -> Vec<NextPreviewEvent> {
        let mut seen = Vec::new();
        loop {
            let e = recv(rx);
            let done = matches!(
                e,
                NextPreviewEvent::Opened { .. }
                    | NextPreviewEvent::Failed { .. }
                    | NextPreviewEvent::Cancelled
            );
            seen.push(e);
            if done {
                return seen;
            }
        }
    }

    fn is_progress(e: &NextPreviewEvent) -> bool {
        matches!(e, NextPreviewEvent::Progress { .. })
    }

    #[test]
    fn second_subscriber_sees_progress_and_final_event() {
        let server = Server::start(Mode::Slow);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (opened_tx, opened_rx) = mpsc::channel();

        let (sink_a, rx_a) = sink();
        assert!(!state.attach(sink_a), "nothing is running yet");
        assert!(state.start(job(&server, tmp.path(), opened_tx.clone())));
        assert!(
            !state.start(job(&server, tmp.path(), opened_tx)),
            "one at a time"
        );

        let first_a = recv(&rx_a);
        assert!(is_progress(&first_a), "{first_a:?}");

        // A second Settings view attaches mid-download.
        let (sink_b, rx_b) = sink();
        assert!(state.attach(sink_b), "a download is running");
        let first_b = recv(&rx_b);
        assert!(
            is_progress(&first_b),
            "B's first event is the replayed progress: {first_b:?}"
        );

        let end_a = until_terminal(&rx_a);
        let end_b = until_terminal(&rx_b);
        let expected = tmp.path().join(DMG);
        let opened = NextPreviewEvent::Opened {
            path: expected.to_string_lossy().into_owned(),
        };
        assert_eq!(end_a.last(), Some(&opened), "A: {end_a:?}");
        assert_eq!(end_b.last(), Some(&opened), "B: {end_b:?}");
        assert!(end_b.contains(&NextPreviewEvent::Verifying), "{end_b:?}");
        assert_eq!(
            opened_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            expected
        );
        assert_eq!(
            state.snapshot(),
            DownloadState::Opened {
                path: expected.to_string_lossy().into_owned()
            }
        );
        assert_eq!(state.last_dmg(), Some(expected));
        // Finished: a new subscriber is told nothing runs.
        let (sink_c, _rx_c) = sink();
        assert!(!state.attach(sink_c));
    }

    #[test]
    fn on_verified_error_is_a_disk_failure() {
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (sink_a, rx_a) = sink();
        state.attach(sink_a);
        let mut j = job(&server, tmp.path(), mpsc::channel().0);
        j.on_verified = Box::new(|_| Err("Finder said no".into()));
        assert!(state.start(j));
        let end = until_terminal(&rx_a);
        let failed = NextPreviewEvent::Failed {
            kind: FailKind::Disk,
            detail: "Finder said no".into(),
        };
        assert_eq!(end.last(), Some(&failed));
        assert_eq!(
            state.snapshot(),
            DownloadState::Failed {
                kind: FailKind::Disk,
                detail: "Finder said no".into()
            }
        );
    }

    #[test]
    fn cancel_removes_part() {
        let server = Server::start(Mode::Slow);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (sink_a, rx_a) = sink();
        state.attach(sink_a);
        assert!(!state.cancel(), "nothing to cancel yet");
        assert!(state.start(job(&server, tmp.path(), mpsc::channel().0)));
        assert!(is_progress(&recv(&rx_a)));

        assert!(state.cancel());
        let end = until_terminal(&rx_a);
        assert_eq!(end.last(), Some(&NextPreviewEvent::Cancelled), "{end:?}");

        let has_part = || {
            std::fs::read_dir(tmp.path())
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".part"))
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while has_part() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!has_part(), "the .part is still there 2 s after cancel");
        assert_eq!(state.snapshot(), DownloadState::Idle);
        // Nothing from the aborted job arrives after Cancelled.
        assert!(rx_a.recv_timeout(Duration::from_millis(300)).is_err());
        assert!(!state.cancel());
    }

    fn has_part(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".part"))
    }

    #[test]
    fn check_cleanup_spares_the_running_jobs_part() {
        let server = Server::start(Mode::Slow);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (sink_a, rx_a) = sink();
        state.attach(sink_a);
        assert!(state.start(job(&server, tmp.path(), mpsc::channel().0)));
        assert!(is_progress(&recv(&rx_a)));
        assert!(!state.clean_stale_if_idle(tmp.path()), "a download runs");
        assert!(
            has_part(tmp.path()),
            "the running download's .part was deleted"
        );
        until_terminal(&rx_a);
        std::fs::write(tmp.path().join("stale.part"), b"x").unwrap();
        assert!(state.clean_stale_if_idle(tmp.path()));
        assert!(!has_part(tmp.path()));
    }

    #[test]
    fn start_clears_the_previous_dmg() {
        let server = Server::start(Mode::Good);
        let slow = Server::start(Mode::Slow);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (sink_a, rx_a) = sink();
        state.attach(sink_a);
        assert!(state.start(job(&server, tmp.path(), mpsc::channel().0)));
        until_terminal(&rx_a);
        assert!(state.last_dmg().is_some());

        let (sink_b, rx_b) = sink();
        state.attach(sink_b);
        assert!(state.start(job(&slow, tmp.path(), mpsc::channel().0)));
        // The new download removed the old DMG, so Show in Finder has
        // nothing to point at until it finishes.
        assert_eq!(state.last_dmg(), None);
        assert!(state.cancel());
        until_terminal(&rx_b);
    }

    #[test]
    fn cancel_before_completion_never_opens() {
        // The job finished verifying, but a cancel won the race: the
        // verified DMG must not be opened.
        let server = Server::start(Mode::Slow);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (sink_a, rx_a) = sink();
        state.attach(sink_a);
        assert!(state.start(job(&server, tmp.path(), mpsc::channel().0)));
        let generation = state.lock().generation;
        assert!(state.cancel());
        let (opened_tx, opened_rx) = mpsc::channel();
        state.complete(
            generation,
            Ok(tmp.path().join(DMG)),
            Box::new(move |p| {
                opened_tx.send(p.to_path_buf()).unwrap();
                Ok(())
            }),
        );
        assert!(
            opened_rx.try_recv().is_err(),
            "the DMG was opened after cancel"
        );
        assert_eq!(state.last_dmg(), None);
        assert_eq!(
            until_terminal(&rx_a).last(),
            Some(&NextPreviewEvent::Cancelled)
        );
        assert_eq!(state.snapshot(), DownloadState::Idle);
    }

    #[test]
    fn dropped_subscription_gets_no_later_events() {
        // A download call that returns early (offline, no preview) drops
        // its subscription; a later download must not feed that sink.
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (stale, rx_stale) = sink();
        let sub = state.subscribe(stale);
        assert!(!sub.running());
        drop(sub);

        let (sink_a, rx_a) = sink();
        let kept = state.subscribe(sink_a);
        kept.keep();
        assert!(state.start(job(&server, tmp.path(), mpsc::channel().0)));
        until_terminal(&rx_a);
        assert!(
            rx_stale.try_recv().is_err(),
            "a dropped subscription still got events"
        );
    }

    #[test]
    fn attach_after_the_job_ended_starts_nothing() {
        // A second Settings view re-attaching (on open or on focus) must
        // only follow a running download, never start one.
        let server = Server::start(Mode::Good);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (opened_tx, opened_rx) = mpsc::channel();
        let (sink_a, rx_a) = sink();
        state.attach(sink_a);
        assert!(state.start(job(&server, tmp.path(), opened_tx)));
        until_terminal(&rx_a);
        opened_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let generation = state.lock().generation;
        let before = state.snapshot();
        assert!(matches!(before, DownloadState::Opened { .. }), "{before:?}");

        let (late, rx_late) = sink();
        let (attached, snapshot) = state.attach_if_running(late);
        assert!(!attached, "nothing runs, so nothing to follow");
        assert_eq!(snapshot, before, "the finished state comes back");
        let inner = state.lock();
        assert_eq!(inner.generation, generation, "a job was started");
        assert!(!inner.running, "a download is running");
        assert!(inner.sinks.is_empty(), "the late sink was kept");
        drop(inner);
        assert!(rx_late.try_recv().is_err(), "an old event was replayed");
        assert!(opened_rx.try_recv().is_err(), "something was opened again");
    }

    #[test]
    fn attach_while_running_follows_the_download() {
        let server = Server::start(Mode::Slow);
        let tmp = tempfile::tempdir().unwrap();
        let state = NextPreviewState::default();
        let (sink_a, rx_a) = sink();
        state.attach(sink_a);
        assert!(state.start(job(&server, tmp.path(), mpsc::channel().0)));
        assert!(is_progress(&recv(&rx_a)));
        let generation = state.lock().generation;

        let (late, rx_late) = sink();
        let (attached, snapshot) = state.attach_if_running(late);
        assert!(attached);
        assert!(
            matches!(snapshot, DownloadState::Downloading { .. }),
            "{snapshot:?}"
        );
        assert!(is_progress(&recv(&rx_late)), "the latest event is replayed");
        assert!(state.cancel());
        assert_eq!(
            until_terminal(&rx_late).last(),
            Some(&NextPreviewEvent::Cancelled)
        );
        assert_eq!(
            state.lock().generation,
            generation + 1,
            "only cancel bumps it"
        );
    }

    #[test]
    fn setup_checks_name_what_is_missing() {
        let dir = PathBuf::from("/tmp/caches");
        let key = || Ok::<_, String>("KEY".to_string());
        assert_eq!(
            setup_checks(false, Some(dir.clone()), key()),
            Err(StartError::Setup {
                reason: SetupReason::Unsigned,
                detail: "this Kimbo build is not signed".into(),
            })
        );
        assert!(matches!(
            setup_checks(true, None, key()),
            Err(StartError::Setup {
                reason: SetupReason::Caches,
                ..
            })
        ));
        assert!(matches!(
            setup_checks(true, Some(dir.clone()), Err("gone".into())),
            Err(StartError::Setup {
                reason: SetupReason::Key,
                ..
            })
        ));
        assert_eq!(
            setup_checks(true, Some(dir.clone()), key()),
            Ok((dir, "KEY".into()))
        );
    }

    #[test]
    fn start_errors_serialize_as_the_frontend_expects() {
        let j = |e: &StartError| serde_json::to_value(e).unwrap();
        assert_eq!(j(&StartError::None), serde_json::json!({"kind": "none"}));
        assert_eq!(
            j(&StartError::Network {
                detail: "offline".into()
            }),
            serde_json::json!({"kind": "network", "detail": "offline"})
        );
        assert_eq!(
            j(&StartError::Setup {
                reason: SetupReason::Unsigned,
                detail: "x".into()
            }),
            serde_json::json!({"kind": "setup", "reason": "unsigned", "detail": "x"})
        );
        assert_eq!(
            serde_json::to_value(NextPreviewAttach {
                attached: false,
                state: DownloadState::Idle
            })
            .unwrap(),
            serde_json::json!({"attached": false, "state": {"kind": "idle"}})
        );
    }

    #[test]
    fn version_at_reads_fixture_app() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Kimbo Next.app");
        assert_eq!(installed::version_at(&app), None);
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        assert_eq!(installed::version_at(&app), None, "no Info.plist");
        let mut dict = plist::Dictionary::new();
        dict.insert("CFBundleShortVersionString".into(), "0.1.4".into());
        dict.insert("CFBundleIdentifier".into(), installed::BUNDLE_ID.into());
        plist::Value::Dictionary(dict)
            .to_file_xml(app.join("Contents/Info.plist"))
            .unwrap();
        assert_eq!(installed::version_at(&app), Some("0.1.4".into()));
    }

    #[test]
    fn events_serialize_as_the_frontend_expects() {
        let j = |e: &NextPreviewEvent| serde_json::to_value(e).unwrap();
        assert_eq!(
            j(&NextPreviewEvent::Progress {
                downloaded: 5,
                total: Some(9)
            }),
            serde_json::json!({"event": "progress", "data": {"downloaded": 5, "total": 9}})
        );
        assert_eq!(
            j(&NextPreviewEvent::Verifying),
            serde_json::json!({"event": "verifying"})
        );
        assert_eq!(
            j(&NextPreviewEvent::Failed {
                kind: FailKind::Verify,
                detail: "x".into()
            }),
            serde_json::json!({"event": "failed", "data": {"kind": "verify", "detail": "x"}})
        );
        assert_eq!(
            serde_json::to_value(DownloadState::Downloading {
                downloaded: 1,
                total: None
            })
            .unwrap(),
            serde_json::json!({"kind": "downloading", "downloaded": 1, "total": null})
        );
        assert_eq!(
            serde_json::to_value(DownloadState::Failed {
                kind: FailKind::Disk,
                detail: "d".into()
            })
            .unwrap(),
            serde_json::json!({"kind": "failed", "reason": "disk", "detail": "d"})
        );
        assert_eq!(
            serde_json::to_value(DownloadState::Idle).unwrap(),
            serde_json::json!({"kind": "idle"})
        );
    }
}
