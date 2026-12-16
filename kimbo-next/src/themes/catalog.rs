//! The community theme catalog: the kimbo-themes `index.json` and its
//! theme files, behind [`ThemeCatalog`] so tests never touch the network.
//! [`HttpCatalog`] is the only code that calls `ureq`: HTTPS only, today's
//! three GitHub hosts only (every redirect hop checked), a 10 s timeout and
//! capped bodies. Fetches run on the background executor; the results are
//! applied on the UI thread through the [`Catalog`] global.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{App, Global, Task};
use kimbo_config::community::{CommunityIndex, CommunityThemeEntry};

use super::library::ThemeLibrary;
use crate::data::{theme_slug, ImportError, MAX_THEME_BYTES};

/// The community index (kimbo-config's `INDEX_URL`, which is private there).
pub const INDEX_URL: &str =
    "https://raw.githubusercontent.com/lucatescari/kimbo-themes/main/index.json";
/// A fetched index younger than this is kept (kimbo-config's `CACHE_TTL`).
pub const CACHE_TTL: Duration = Duration::from_secs(5 * 60);
/// The most of `index.json` that is read.
pub const MAX_INDEX_BYTES: u64 = 1024 * 1024;
/// Today's allowlist for the index, the theme files and their redirects.
pub const ALLOWED_HOSTS: [&str; 3] = [
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "github.com",
];
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 10;

/// Where the index and theme files come from. Blocking: always called on
/// `cx.background_executor()`.
pub trait ThemeCatalog: Send + Sync + 'static {
    fn index(&self) -> anyhow::Result<CommunityIndex>;
    fn download(&self, entry: &CommunityThemeEntry) -> anyhow::Result<Vec<u8>>;
}

/// Which URLs a request may reach. Production allows HTTPS to
/// [`ALLOWED_HOSTS`] only; the unit tests add their local server.
#[derive(Clone, Debug, Default)]
struct Net {
    allow_http: bool,
    extra_hosts: Vec<String>,
}

impl Net {
    fn allows(&self, url: &url::Url) -> Result<(), String> {
        let scheme_ok = url.scheme() == "https" || (self.allow_http && url.scheme() == "http");
        if !scheme_ok {
            return Err(format!("{url} is not an HTTPS address"));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(format!("{url} carries a user name"));
        }
        let host = url.host_str().unwrap_or("");
        let listed = ALLOWED_HOSTS.contains(&host) || self.extra_hosts.iter().any(|h| h == host);
        // An explicit port only for the test server.
        let port_ok = url.port().is_none() || self.extra_hosts.iter().any(|h| h == host);
        if listed && port_ok {
            Ok(())
        } else {
            Err(format!("{host:?} is not an allowed host"))
        }
    }
}

/// Whether `url` may be fetched: HTTPS, no user name, no explicit port, a
/// host in [`ALLOWED_HOSTS`].
pub fn check_url(url: &str) -> Result<(), String> {
    check_with(url, &Net::default()).map(|_| ())
}

fn check_with(url: &str, net: &Net) -> Result<url::Url, String> {
    let parsed = url::Url::parse(url).map_err(|e| format!("bad address {url:?}: {e}"))?;
    net.allows(&parsed)?;
    Ok(parsed)
}

/// The real catalog over HTTPS.
pub struct HttpCatalog {
    index_url: String,
    net: Net,
    agent: ureq::Agent,
}

impl Default for HttpCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpCatalog {
    pub fn new() -> Self {
        Self::with(INDEX_URL.to_string(), Net::default())
    }

    fn with(index_url: String, net: Net) -> Self {
        let agent = ureq::Agent::config_builder()
            .https_only(!net.allow_http)
            // Redirects are followed by hand so every hop is checked.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .user_agent(crate::USER_AGENT)
            .timeout_global(Some(TIMEOUT))
            .build()
            .new_agent();
        HttpCatalog {
            index_url,
            net,
            agent,
        }
    }

    /// GET `url` with every redirect hop checked against the allowlist,
    /// reading at most `cap` bytes (one more is an error).
    fn fetch(&self, url: &str, cap: u64) -> anyhow::Result<Vec<u8>> {
        let mut current = check_with(url, &self.net).map_err(anyhow::Error::msg)?;
        for _ in 0..=MAX_REDIRECTS {
            let mut resp = self.agent.get(current.as_str()).call()?;
            let status = resp.status();
            if status.is_redirection() {
                let location = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| anyhow::anyhow!("redirect ({status}) without a location"))?;
                let next = current.join(location)?;
                check_with(next.as_str(), &self.net)
                    .map_err(|e| anyhow::anyhow!("redirect refused: {e}"))?;
                current = next;
                continue;
            }
            if !status.is_success() {
                anyhow::bail!("the server answered {status}");
            }
            let mut body = Vec::new();
            resp.body_mut()
                .as_reader()
                .take(cap + 1)
                .read_to_end(&mut body)?;
            if body.len() as u64 > cap {
                anyhow::bail!("the response is larger than {cap} bytes");
            }
            return Ok(body);
        }
        anyhow::bail!("too many redirects")
    }
}

impl ThemeCatalog for HttpCatalog {
    fn index(&self) -> anyhow::Result<CommunityIndex> {
        let body = self.fetch(&self.index_url, MAX_INDEX_BYTES)?;
        Ok(serde_json::from_slice(&body)?)
    }

    fn download(&self, entry: &CommunityThemeEntry) -> anyhow::Result<Vec<u8>> {
        self.fetch(&entry.download_url, MAX_THEME_BYTES)
    }
}

/// The test seam: `index: None` is offline. `files` maps a slug to its
/// download; `calls` counts index fetches, `downloads` theme downloads.
#[derive(Default)]
pub struct FakeCatalog {
    pub index: Option<CommunityIndex>,
    pub files: HashMap<String, Vec<u8>>,
    pub calls: AtomicUsize,
    pub downloads: AtomicUsize,
}

impl FakeCatalog {
    /// No network at all (tests, `--bench`).
    pub fn offline() -> Self {
        Self::default()
    }
}

impl ThemeCatalog for FakeCatalog {
    fn index(&self) -> anyhow::Result<CommunityIndex> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.index.clone().ok_or_else(|| anyhow::anyhow!("offline"))
    }

    fn download(&self, entry: &CommunityThemeEntry) -> anyhow::Result<Vec<u8>> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        self.files
            .get(&entry.slug)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no file for {}", entry.slug))
    }
}

/// What the gallery shows.
#[derive(Clone, Debug)]
pub enum CatalogState {
    Idle,
    Loading,
    Offline,
    Ready(Arc<CommunityIndex>),
}

/// The catalog, a gpui global. Views observe it with
/// `cx.observe_global::<Catalog>`.
pub struct Catalog {
    pub state: CatalogState,
    pub fetched_at: Option<Instant>,
    pub source: Arc<dyn ThemeCatalog>,
    in_flight: Arc<AtomicBool>,
    /// Slugs whose install is running (one download per slug).
    installing: Arc<Mutex<HashSet<String>>>,
}

impl Global for Catalog {}

/// Clears the index fetch's in-flight flag when dropped, so a fetch task
/// that is dropped or panics never blocks the next refresh.
struct InFlight(Arc<AtomicBool>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// A slug's install claim, released when dropped (however the install
/// ends).
struct Claim {
    set: Arc<Mutex<HashSet<String>>>,
    slug: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Ok(mut set) = self.set.lock() {
            set.remove(&self.slug);
        }
    }
}

/// Runs `f`, turning a panic into an error.
fn no_panic<T>(f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err(anyhow::anyhow!("the fetch panicked")))
}

/// Installs the catalog over `source`, idle (nothing fetched yet).
pub fn init(cx: &mut App, source: Arc<dyn ThemeCatalog>) {
    cx.set_global(Catalog {
        state: CatalogState::Idle,
        fetched_at: None,
        source,
        in_flight: Arc::default(),
        installing: Arc::default(),
    });
}

/// An offline catalog unless one is installed (tests, `--bench`).
pub fn init_offline(cx: &mut App) {
    if !cx.has_global::<Catalog>() {
        init(cx, Arc::new(FakeCatalog::offline()));
    }
}

/// The catalog's state; `Idle` before [`init`].
pub fn state(cx: &App) -> &CatalogState {
    static IDLE: CatalogState = CatalogState::Idle;
    cx.try_global::<Catalog>().map_or(&IDLE, |c| &c.state)
}

/// Fetches the index on the background executor. One fetch at a time; a
/// `Ready` index younger than [`CACHE_TTL`] is kept unless `force`. The
/// result is applied on the UI thread and the observers are notified. A
/// failed refresh of a `Ready` index keeps it.
pub fn refresh(cx: &mut App, force: bool) {
    let now = cx.background_executor().now();
    let Some(catalog) = cx.try_global::<Catalog>() else {
        return;
    };
    let fresh = matches!(catalog.state, CatalogState::Ready(_))
        && catalog
            .fetched_at
            .is_some_and(|at| now.saturating_duration_since(at) < CACHE_TTL);
    if catalog.in_flight.load(Ordering::SeqCst) || (fresh && !force) {
        return;
    }
    let source = catalog.source.clone();
    let catalog = cx.global_mut::<Catalog>();
    catalog.in_flight.store(true, Ordering::SeqCst);
    let guard = InFlight(catalog.in_flight.clone());
    if !matches!(catalog.state, CatalogState::Ready(_)) {
        catalog.state = CatalogState::Loading;
    }
    let fetch = cx
        .background_executor()
        .spawn(async move { no_panic(|| source.index()) });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let result = fetch.await;
        cx.update(|cx| {
            let now = cx.background_executor().now();
            drop(guard);
            let catalog = cx.global_mut::<Catalog>();
            match result {
                Ok(index) => {
                    catalog.state = CatalogState::Ready(Arc::new(index));
                    catalog.fetched_at = Some(now);
                }
                Err(e) => {
                    log::warn!("community theme index: {e:#}");
                    if !matches!(catalog.state, CatalogState::Ready(_)) {
                        catalog.state = CatalogState::Offline;
                    }
                }
            }
        });
    })
    .detach();
}

/// The index entries not installed yet (no installed theme has the slug),
/// in index order. Entries whose slug is not a valid slug are left out.
/// Empty unless the index is `Ready`.
pub fn not_installed(cx: &App) -> Vec<CommunityThemeEntry> {
    let CatalogState::Ready(index) = state(cx) else {
        return Vec::new();
    };
    let installed = ThemeLibrary::installed(cx);
    index
        .themes
        .iter()
        .filter(|e| theme_slug(&e.slug).as_deref() == Some(e.slug.as_str()))
        .filter(|e| !installed.iter().any(|t| t.slug == e.slug))
        .cloned()
        .collect()
}

/// A theme file with this slug is installed (a built-in's slug is left
/// to [`ThemeLibrary::install_bytes`], which refuses it).
fn on_disk(cx: &App, slug: &str) -> bool {
    !super::builtin::is_builtin(slug) && ThemeLibrary::installed(cx).iter().any(|t| t.slug == slug)
}

/// The install of `slug` is running.
pub fn installing(cx: &App, slug: &str) -> bool {
    cx.try_global::<Catalog>()
        .and_then(|c| c.installing.lock().ok().map(|s| s.contains(slug)))
        .unwrap_or(false)
}

/// Why a community theme was not installed.
#[derive(Debug)]
pub enum InstallError {
    Offline,
    NotInIndex,
    /// The same slug is being installed already.
    InProgress,
    /// A theme with this slug is installed already (never overwritten).
    AlreadyInstalled,
    Download(String),
    Invalid(ImportError),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InstallError::Offline => write!(f, "The community gallery is offline."),
            InstallError::NotInIndex => write!(f, "This theme is not in the community gallery."),
            InstallError::InProgress => write!(f, "This theme is being installed already."),
            InstallError::AlreadyInstalled => {
                write!(f, "A theme with this name is installed already.")
            }
            InstallError::Download(e) => write!(f, "Could not download the theme: {e}"),
            InstallError::Invalid(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for InstallError {}

/// Downloads `slug` on the background executor, then on the UI thread
/// validates and writes it with [`ThemeLibrary::install_bytes`] (the
/// import's checks and caps) and makes it the theme (today, Install also
/// activates). One install per slug at a time ([`installing`]); a slug
/// that is installed already (before or by the time the download ends)
/// is never overwritten. Observers hear when an install starts and ends.
pub fn install(cx: &mut App, slug: &str) -> Task<Result<(), InstallError>> {
    let Some(catalog) = cx.try_global::<Catalog>() else {
        return Task::ready(Err(InstallError::Offline));
    };
    let CatalogState::Ready(index) = &catalog.state else {
        return Task::ready(Err(InstallError::Offline));
    };
    let Some(entry) = index.themes.iter().find(|e| e.slug == slug).cloned() else {
        return Task::ready(Err(InstallError::NotInIndex));
    };
    if on_disk(cx, slug) {
        return Task::ready(Err(InstallError::AlreadyInstalled));
    }
    let set = catalog.installing.clone();
    if !set
        .lock()
        .map(|mut s| s.insert(slug.to_string()))
        .unwrap_or(false)
    {
        return Task::ready(Err(InstallError::InProgress));
    }
    let claim = Claim {
        set,
        slug: slug.to_string(),
    };
    let source = catalog.source.clone();
    // Observers see the install start.
    cx.global_mut::<Catalog>();
    let download = cx
        .background_executor()
        .spawn(async move { no_panic(|| source.download(&entry)).map(|b| (entry.slug, b)) });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let downloaded = download.await;
        cx.update(|cx| {
            let result = downloaded
                .map_err(|e| InstallError::Download(format!("{e:#}")))
                .and_then(|(slug, bytes)| {
                    if on_disk(cx, &slug) {
                        return Err(InstallError::AlreadyInstalled);
                    }
                    ThemeLibrary::install_bytes(cx, &slug, &bytes)
                        .map_err(InstallError::Invalid)?;
                    crate::settings::update(cx, |s| s.config.theme.name = slug);
                    Ok(())
                });
            drop(claim);
            // Observers see the install end.
            cx.global_mut::<Catalog>();
            result
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{DataPaths, THEMES_DIR};
    use crate::settings;
    use gpui::TestAppContext;
    use kimbo_config::community::ManifestSwatches;
    use std::fs;
    use std::io::Write as _;
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn temp(tag: &str) -> TempDir {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-catalog-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn entry(slug: &str, url: &str) -> CommunityThemeEntry {
        CommunityThemeEntry {
            slug: slug.into(),
            name: slug.into(),
            theme_type: "dark".into(),
            author: "lucatescari".into(),
            version: "1.0.0".into(),
            swatches: ManifestSwatches {
                background: "#282a36".into(),
                foreground: "#f8f8f2".into(),
                accent: "#bd93f9".into(),
                cursor: "#f8f8f2".into(),
            },
            download_url: url.into(),
        }
    }

    fn index(slugs: &[&str]) -> CommunityIndex {
        CommunityIndex {
            generated: "2026-12-15T00:00:00Z".into(),
            themes: slugs
                .iter()
                .map(|s| {
                    entry(
                        s,
                        &format!("https://raw.githubusercontent.com/x/themes/{s}.json"),
                    )
                })
                .collect(),
        }
    }

    const DRACULA: &[u8] = include_bytes!("../../tests/fixtures/themes/dracula.json");

    fn setup(cx: &mut TestAppContext, home: &Path, fake: FakeCatalog) -> Arc<FakeCatalog> {
        let data = DataPaths::from_home(home);
        let fake = Arc::new(fake);
        let source: Arc<dyn ThemeCatalog> = fake.clone();
        cx.update(|cx| {
            crate::init(cx);
            settings::store::install(cx, Some(data.clone()));
            ThemeLibrary::init(cx, data);
            init(cx, source);
        });
        fake
    }

    fn calls(fake: &FakeCatalog) -> usize {
        fake.calls.load(Ordering::SeqCst)
    }

    #[test]
    fn check_url_allows_only_github_https() {
        assert!(check_url("https://raw.githubusercontent.com/x").is_ok());
        assert!(check_url("https://objects.githubusercontent.com/x").is_ok());
        assert!(check_url("https://github.com/x").is_ok());
        for bad in [
            "http://raw.githubusercontent.com/x",
            "https://evil.example",
            "https://github.com.evil.example",
            "https://raw.githubusercontent.com@evil.example/",
            "https://raw.githubusercontent.com:8443/x",
            "file:///etc/hosts",
            "not a url",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[gpui::test]
    fn refresh_runs_one_fetch_at_a_time(cx: &mut TestAppContext) {
        let t = temp("refresh");
        let fake = setup(
            cx,
            &t.0,
            FakeCatalog {
                index: Some(index(&["dracula"])),
                ..Default::default()
            },
        );
        cx.update(|cx| {
            refresh(cx, false);
            assert!(matches!(state(cx), CatalogState::Loading));
            refresh(cx, false);
        });
        cx.run_until_parked();
        assert_eq!(calls(&fake), 1);
        cx.read(|cx| assert!(matches!(state(cx), CatalogState::Ready(_))));
        cx.update(|cx| refresh(cx, false));
        cx.run_until_parked();
        assert_eq!(calls(&fake), 1, "a fresh index is kept");
        cx.executor()
            .advance_clock(CACHE_TTL + Duration::from_secs(1));
        cx.update(|cx| refresh(cx, false));
        cx.run_until_parked();
        assert_eq!(calls(&fake), 2, "a stale index is fetched again");
        cx.update(|cx| refresh(cx, true));
        cx.run_until_parked();
        assert_eq!(calls(&fake), 3, "force fetches a fresh index");
    }

    #[gpui::test]
    fn offline_index_gives_offline_state(cx: &mut TestAppContext) {
        let t = temp("offline");
        let data = DataPaths::from_home(&t.0);
        let own = data.own().join(THEMES_DIR);
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("dracula.json"), DRACULA).unwrap();
        setup(cx, &t.0, FakeCatalog::offline());
        let seen = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = seen.clone();
        let _sub =
            cx.update(|cx| cx.observe_global::<Catalog>(move |_| counter.set(counter.get() + 1)));
        cx.update(|cx| refresh(cx, false));
        cx.run_until_parked();
        assert!(seen.get() >= 1, "observers hear the result");
        cx.read(|cx| {
            assert!(matches!(state(cx), CatalogState::Offline));
            assert!(not_installed(cx).is_empty());
            let slugs: Vec<_> = ThemeLibrary::installed(cx)
                .iter()
                .map(|t| t.slug.clone())
                .collect();
            let mut want: Vec<String> = super::super::builtin::BUILTIN_SLUGS
                .iter()
                .map(|s| s.to_string())
                .collect();
            want.push("dracula".into());
            assert_eq!(slugs, want);
        });
        let r = cx.update(|cx| install(cx, "dracula"));
        assert!(matches!(
            cx.foreground_executor().block_test(r),
            Err(InstallError::Offline)
        ));
    }

    #[gpui::test]
    fn install_downloads_validates_and_applies(cx: &mut TestAppContext) {
        let t = temp("install");
        let mut files = HashMap::new();
        files.insert("dracula".to_string(), DRACULA.to_vec());
        setup(
            cx,
            &t.0,
            FakeCatalog {
                index: Some(index(&["catppuccin-mocha", "dracula", "nord"])),
                files,
                ..Default::default()
            },
        );
        cx.update(|cx| refresh(cx, false));
        cx.run_until_parked();
        cx.read(|cx| {
            let slugs: Vec<_> = not_installed(cx).into_iter().map(|e| e.slug).collect();
            assert_eq!(slugs, ["catppuccin-mocha", "dracula", "nord"]);
        });
        let task = cx.update(|cx| install(cx, "dracula"));
        cx.run_until_parked();
        cx.foreground_executor().block_test(task).unwrap();
        let written = DataPaths::from_home(&t.0)
            .own()
            .join(THEMES_DIR)
            .join("dracula.json");
        assert_eq!(fs::read(&written).unwrap(), DRACULA);
        cx.read(|cx| {
            assert_eq!(settings::current(cx).config.theme.name, "dracula");
            assert_eq!(crate::look::current(cx).theme.name, "Dracula");
            let slugs: Vec<_> = not_installed(cx).into_iter().map(|e| e.slug).collect();
            assert_eq!(slugs, ["catppuccin-mocha", "nord"]);
        });
        let r = cx.update(|cx| install(cx, "solarized"));
        assert!(matches!(
            cx.foreground_executor().block_test(r),
            Err(InstallError::NotInIndex)
        ));
    }

    #[gpui::test]
    fn install_rejects_a_bad_download(cx: &mut TestAppContext) {
        let t = temp("broken");
        let mut files = HashMap::new();
        files.insert("broken".to_string(), b"{".to_vec());
        files.insert("huge".to_string(), vec![b' '; MAX_THEME_BYTES as usize + 1]);
        files.insert("kimbo-light".to_string(), DRACULA.to_vec());
        files.insert("../evil".to_string(), DRACULA.to_vec());
        setup(
            cx,
            &t.0,
            FakeCatalog {
                index: Some(index(&["broken", "huge", "kimbo-light", "../evil"])),
                files,
                ..Default::default()
            },
        );
        cx.update(|cx| refresh(cx, false));
        cx.run_until_parked();
        let before = cx.read(|cx| settings::current(cx).config.theme.name.clone());
        let attempt = |cx: &mut TestAppContext, slug: &str| {
            let task = cx.update(|cx| install(cx, slug));
            cx.run_until_parked();
            cx.foreground_executor().block_test(task)
        };
        assert!(matches!(
            attempt(cx, "broken"),
            Err(InstallError::Invalid(ImportError::Parse(_)))
        ));
        assert!(matches!(
            attempt(cx, "huge"),
            Err(InstallError::Invalid(ImportError::TooLarge))
        ));
        assert!(matches!(
            attempt(cx, "kimbo-light"),
            Err(InstallError::Invalid(ImportError::Builtin(_)))
        ));
        assert!(matches!(
            attempt(cx, "../evil"),
            Err(InstallError::Invalid(ImportError::BadName))
        ));
        let own = DataPaths::from_home(&t.0).own().join(THEMES_DIR);
        let written: Vec<_> = fs::read_dir(&own)
            .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(written.is_empty(), "{written:?}");
        assert!(!t.0.join("evil.json").exists());
        cx.read(|cx| assert_eq!(settings::current(cx).config.theme.name, before));
    }

    #[gpui::test]
    fn a_double_install_downloads_once(cx: &mut TestAppContext) {
        let t = temp("double");
        let mut files = HashMap::new();
        files.insert("dracula".to_string(), DRACULA.to_vec());
        let fake = setup(
            cx,
            &t.0,
            FakeCatalog {
                index: Some(index(&["dracula"])),
                files,
                ..Default::default()
            },
        );
        cx.update(|cx| refresh(cx, false));
        cx.run_until_parked();
        let first = cx.update(|cx| install(cx, "dracula"));
        let second = cx.update(|cx| install(cx, "dracula"));
        cx.run_until_parked();
        assert!(cx.foreground_executor().block_test(first).is_ok());
        assert!(cx.foreground_executor().block_test(second).is_err());
        assert_eq!(fake.downloads.load(Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn install_never_overwrites_an_installed_theme(cx: &mut TestAppContext) {
        let t = temp("overwrite");
        let mut files = HashMap::new();
        files.insert("dracula".to_string(), DRACULA.to_vec());
        files.insert("mine".to_string(), DRACULA.to_vec());
        setup(
            cx,
            &t.0,
            FakeCatalog {
                index: Some(index(&["dracula", "mine"])),
                files,
                ..Default::default()
            },
        );
        let own = DataPaths::from_home(&t.0).own().join(THEMES_DIR);
        let theirs = br##"{"name":"Mine","base":"dark","tokens":{"bg":"#010203"}}"##;
        cx.update(|cx| {
            ThemeLibrary::install_bytes(cx, "mine", theirs).unwrap();
            refresh(cx, false);
        });
        cx.run_until_parked();
        // Installed before the click.
        let r = cx.update(|cx| install(cx, "mine"));
        cx.run_until_parked();
        assert!(cx.foreground_executor().block_test(r).is_err());
        assert_eq!(fs::read(own.join("mine.json")).unwrap(), theirs);
        // Installed (imported) while the download runs.
        let r = cx.update(|cx| install(cx, "dracula"));
        cx.update(|cx| ThemeLibrary::install_bytes(cx, "dracula", theirs).unwrap());
        cx.run_until_parked();
        assert!(cx.foreground_executor().block_test(r).is_err());
        assert_eq!(fs::read(own.join("dracula.json")).unwrap(), theirs);
        cx.read(|cx| assert_ne!(settings::current(cx).config.theme.name, "dracula"));
    }

    /// An index fetch that panics the first time.
    struct Panics(AtomicUsize);
    impl ThemeCatalog for Panics {
        fn index(&self) -> anyhow::Result<CommunityIndex> {
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("boom");
            }
            Ok(index(&["dracula"]))
        }
        fn download(&self, _: &CommunityThemeEntry) -> anyhow::Result<Vec<u8>> {
            anyhow::bail!("no")
        }
    }

    #[gpui::test]
    fn a_panicking_fetch_does_not_block_the_next_refresh(cx: &mut TestAppContext) {
        let t = temp("panic");
        setup(cx, &t.0, FakeCatalog::offline());
        let source = Arc::new(Panics(AtomicUsize::new(0)));
        cx.update(|cx| init(cx, source.clone()));
        cx.update(|cx| refresh(cx, false));
        cx.run_until_parked();
        cx.update(|cx| refresh(cx, false));
        cx.run_until_parked();
        assert_eq!(source.0.load(Ordering::SeqCst), 2, "the second refresh ran");
        cx.read(|cx| assert!(matches!(state(cx), CatalogState::Ready(_))));
    }

    // HttpCatalog against a local server only: no real network.

    fn respond(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    }

    fn handle(mut stream: TcpStream, port: u16) {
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
        match path.as_str() {
            "/index.json" => {
                let mut idx = index(&["dracula"]);
                idx.themes[0].download_url = format!("http://127.0.0.1:{port}/hop");
                respond(
                    &mut stream,
                    "200 OK",
                    "",
                    &serde_json::to_vec(&idx).unwrap(),
                )
            }
            "/hop" => respond(
                &mut stream,
                "302 Found",
                &format!("Location: http://127.0.0.1:{port}/dracula.json\r\n"),
                b"",
            ),
            "/dracula.json" => respond(&mut stream, "200 OK", "", DRACULA),
            "/away" => respond(
                &mut stream,
                "302 Found",
                &format!("Location: http://localhost:{port}/dracula.json\r\n"),
                b"",
            ),
            "/huge.json" => respond(
                &mut stream,
                "200 OK",
                "",
                &vec![b' '; MAX_THEME_BYTES as usize + 1],
            ),
            "/huge-index.json" => respond(
                &mut stream,
                "200 OK",
                "",
                &vec![b' '; MAX_INDEX_BYTES as usize + 1],
            ),
            _ => respond(&mut stream, "404 Not Found", "", b"not found"),
        }
    }

    fn server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || handle(stream, port));
            }
        });
        port
    }

    fn local(port: u16, index_path: &str) -> HttpCatalog {
        HttpCatalog::with(
            format!("http://127.0.0.1:{port}/{index_path}"),
            Net {
                allow_http: true,
                extra_hosts: vec!["127.0.0.1".into()],
            },
        )
    }

    #[test]
    fn http_catalog_fetches_and_follows_allowed_redirects() {
        let port = server();
        let http = local(port, "index.json");
        let idx = http.index().unwrap();
        assert_eq!(idx.themes[0].slug, "dracula");
        assert_eq!(http.download(&idx.themes[0]).unwrap(), DRACULA);
    }

    #[test]
    fn http_catalog_refuses_other_hosts_and_big_bodies() {
        let port = server();
        let http = local(port, "huge-index.json");
        let err = http.index().unwrap_err().to_string();
        assert!(err.contains("larger than"), "{err}");
        let at = |path: &str| entry("x", &format!("http://127.0.0.1:{port}/{path}"));
        let err = http.download(&at("away")).unwrap_err().to_string();
        assert!(err.contains("redirect refused"), "{err}");
        let err = http.download(&at("huge.json")).unwrap_err().to_string();
        assert!(err.contains("larger than"), "{err}");
        let err = http
            .download(&entry("x", "https://evil.example/x.json"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("not an allowed host"), "{err}");
        // The production catalog refuses the test server outright.
        let err = HttpCatalog::new()
            .download(&at("dracula.json"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("not an HTTPS address"), "{err}");
    }
}
