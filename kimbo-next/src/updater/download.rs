//! Fetching manifests and downloading artifacts over HTTPS, with redirects
//! only to GitHub's hosts, a size cap and a running sha256. A partial file
//! never survives a failure or a cancel.

use super::manifest::Release;
use super::verify::Unverified;
use super::{UpdateError, ALLOWED_HOSTS, MAX_SIZE};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

/// Which URLs a request may reach. Production is [`Net::github`]; tests add
/// their local server's host and allow plain http.
#[derive(Clone, Debug, Default)]
pub struct Net {
    pub allow_http: bool,
    pub extra_hosts: Vec<String>,
    /// When set, these hosts instead of [`ALLOWED_HOSTS`].
    pub only_hosts: Option<Vec<String>>,
    /// When set, a URL's path must start with it.
    pub path_prefix: Option<String>,
}

impl Net {
    /// HTTPS only, to [`ALLOWED_HOSTS`] only.
    pub fn github() -> Net {
        Net::default()
    }

    pub(crate) fn allows(&self, url: &url::Url) -> bool {
        let scheme_ok = url.scheme() == "https" || (self.allow_http && url.scheme() == "http");
        let Some(host) = url.host_str() else {
            return false;
        };
        let host_ok = match &self.only_hosts {
            Some(hosts) => hosts.iter().any(|h| h == host),
            None => ALLOWED_HOSTS.contains(&host),
        } || self.extra_hosts.iter().any(|h| h == host);
        let path_ok = self
            .path_prefix
            .as_ref()
            .is_none_or(|prefix| url.path().starts_with(prefix.as_str()));
        scheme_ok && url.username().is_empty() && url.password().is_none() && host_ok && path_ok
    }
}

const MANIFEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A stalled transfer (no bytes for this long) counts as a network failure.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 10;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const PROGRESS_STEP: u64 = 64 * 1024;

fn agent(net: &Net, global: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(!net.allow_http)
        // Redirects are followed by hand so every hop is checked.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .user_agent(crate::USER_AGENT)
        .timeout_global(global)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .build()
        .new_agent()
}

/// GET `url`, following up to [`MAX_REDIRECTS`] redirects, each of which
/// must pass `net`. `Err` carries the reason as text.
fn get(
    agent: &ureq::Agent,
    url: &str,
    net: &Net,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut current = url::Url::parse(url).map_err(|e| format!("bad url {url:?}: {e}"))?;
    if !net.allows(&current) {
        return Err(format!("{current} is not an allowed address"));
    }
    for _ in 0..=MAX_REDIRECTS {
        let resp = agent
            .get(current.as_str())
            .call()
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_redirection() {
            return if status.is_success() {
                Ok(resp)
            } else {
                Err(format!("the server answered {status}"))
            };
        }
        let location = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| format!("redirect ({status}) without a location"))?;
        let next = current
            .join(location)
            .map_err(|e| format!("bad redirect {location:?}: {e}"))?;
        if !net.allows(&next) {
            let host = next.host_str().unwrap_or("?");
            return Err(format!("redirect to {host} is not allowed"));
        }
        current = next;
    }
    Err("too many redirects".into())
}

/// The manifest at `url`, at most 64 KiB, within 10 s.
pub fn fetch_manifest(url: &str) -> Result<Vec<u8>, UpdateError> {
    fetch_manifest_with(url, &Net::github())
}

pub fn fetch_manifest_with(url: &str, net: &Net) -> Result<Vec<u8>, UpdateError> {
    fetch_capped(url, net, MAX_MANIFEST_BYTES, MANIFEST_TIMEOUT)
}

/// The body at `url`, at most `cap` bytes, within `timeout`, every hop
/// checked against `net`.
pub fn fetch_capped(
    url: &str,
    net: &Net,
    cap: u64,
    timeout: Duration,
) -> Result<Vec<u8>, UpdateError> {
    let agent = agent(net, Some(timeout));
    let mut resp = get(&agent, url, net).map_err(UpdateError::Offline)?;
    let mut body = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(cap + 1)
        .read_to_end(&mut body)
        .map_err(|e| UpdateError::Offline(e.to_string()))?;
    if body.len() as u64 > cap {
        return Err(UpdateError::Manifest(format!(
            "the answer is larger than {cap} bytes"
        )));
    }
    Ok(body)
}

/// Deletes the file it points at when dropped, unless disarmed: every early
/// return below removes the partial file this way.
struct PartGuard(Option<PathBuf>);

impl Drop for PartGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn disk(e: std::io::Error) -> UpdateError {
    UpdateError::Disk(e.to_string())
}

/// Remove every regular file in the updater's own folder: older downloads
/// and stale `.part` files from a crash.
fn clear_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Download `release` into `dest_dir` (production: [`super::cache_dir`]).
pub fn download(
    release: &Release,
    dest_dir: &Path,
    on_progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<Unverified, UpdateError> {
    download_with(release, dest_dir, on_progress, cancel, &Net::github())
}

/// Stream `release.url` to `<dest_dir>/<file>.part`, hashing as it goes,
/// abort past the manifest's size or 1 GB, and rename to
/// `<file>.unverified` on success: a name nothing would take for an
/// installable file. Only [`super::verify::verify`] turns it into `<file>`.
/// Older files in `dest_dir` are removed first. Any failure or a cancel
/// deletes the part.
pub fn download_with(
    release: &Release,
    dest_dir: &Path,
    on_progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
    net: &Net,
) -> Result<Unverified, UpdateError> {
    let name = release
        .file_name()
        .ok_or_else(|| UpdateError::Manifest(format!("no file name in {:?}", release.url)))?
        .to_string();
    let cap = release.size.unwrap_or(MAX_SIZE).min(MAX_SIZE);
    std::fs::create_dir_all(dest_dir).map_err(disk)?;
    clear_dir(dest_dir);
    let part = dest_dir.join(format!("{name}.part"));
    let done = dest_dir.join(format!("{name}.unverified"));

    let agent = agent(net, None);
    let mut resp = get(&agent, &release.url, net).map_err(UpdateError::Network)?;
    let too_big = || UpdateError::Verify(format!("the download is larger than {cap} bytes"));
    let length = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if length.is_some_and(|n| n > cap) {
        return Err(too_big());
    }
    let total = release.size.or(length);

    let mut guard = PartGuard(None);
    // Whatever sits at the part's path goes first (clear_dir leaves links
    // alone), and the part is created new: a planted symlink is never
    // followed.
    match std::fs::remove_file(&part) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(disk(e)),
        _ => {}
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .map_err(disk)?;
    guard.0 = Some(part.clone());
    let mut reader = resp.body_mut().as_reader();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut reported: u64 = 0;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(UpdateError::Cancelled);
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        downloaded += n as u64;
        if downloaded > cap {
            return Err(too_big());
        }
        file.write_all(&buf[..n]).map_err(disk)?;
        hasher.update(&buf[..n]);
        if downloaded - reported >= PROGRESS_STEP {
            reported = downloaded;
            on_progress(Progress { downloaded, total });
        }
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(UpdateError::Cancelled);
    }
    if let Some(expected) = release.size {
        if downloaded != expected {
            return Err(UpdateError::Network(format!(
                "the download ended after {downloaded} of {expected} bytes"
            )));
        }
    }
    if reported != downloaded {
        on_progress(Progress { downloaded, total });
    }
    if let Some(want) = &release.sha256 {
        let got = hex(&hasher.finalize());
        if !got.eq_ignore_ascii_case(want) {
            return Err(UpdateError::Verify(format!(
                "sha256 {got} does not match the manifest's {want}"
            )));
        }
    }
    file.sync_all().map_err(disk)?;
    drop(file);
    std::fs::rename(&part, &done).map_err(disk)?;
    guard.0 = None;
    Ok(Unverified::new(done))
}
