//! Reading the notes and their images from the repository's `whats-new/`
//! folder on `raw.githubusercontent.com`, and nowhere else.

use std::sync::Arc;
use std::time::Duration;

use gpui::RenderImage;

use crate::updater::download::{fetch_capped, Net};
use crate::updater::{Channel, UpdateError};

/// Where the notes live.
pub const NOTES_BASE: &str =
    "https://raw.githubusercontent.com/lucatescari/kimbo-terminal/main/whats-new/";
/// The notes file's cap.
pub const MAX_NOTES: u64 = 256 * 1024;
/// Each image's cap.
pub const MAX_IMAGE: u64 = 5 * 1024 * 1024;
/// Each request's time limit.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// The notes file a channel reads.
pub fn notes_file(channel: Channel) -> &'static str {
    match channel {
        Channel::Stable => "stable.md",
        Channel::Unstable | Channel::Next => "unstable.md",
    }
}

/// HTTPS to the notes folder only.
pub fn net() -> Net {
    Net {
        only_hosts: Some(vec!["raw.githubusercontent.com".into()]),
        path_prefix: Some("/lucatescari/kimbo-terminal/main/whats-new/".into()),
        ..Net::default()
    }
}

/// The channel's notes under `base`, as text.
pub fn fetch_notes(base: &str, channel: Channel, net: &Net) -> Result<String, UpdateError> {
    let url = format!("{base}{}", notes_file(channel));
    let bytes = fetch_capped(&url, net, MAX_NOTES, TIMEOUT)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `src` (from an entry) under `base`; `None` when it would leave `base`.
pub fn image_url(base: &str, src: &str) -> Option<String> {
    let base_url = url::Url::parse(base).ok()?;
    let joined = base_url.join(src).ok()?;
    let inside = joined.scheme() == base_url.scheme()
        && joined.host_str() == base_url.host_str()
        && joined.port() == base_url.port()
        && joined.path().starts_with(base_url.path());
    inside.then(|| joined.to_string())
}

/// The image at `url`, decoded (first frame).
pub fn fetch_image(url: &str, net: &Net) -> Result<Arc<RenderImage>, UpdateError> {
    let bytes = fetch_capped(url, net, MAX_IMAGE, TIMEOUT)?;
    crate::images::decode_bytes(&bytes)
        .map(|d| d.rgba)
        .map_err(|e| UpdateError::Manifest(format!("the image could not be read: {e:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(net: &Net, url: &str) -> bool {
        net.allows(&url::Url::parse(url).unwrap())
    }

    #[test]
    fn net_allows_only_the_notes_folder() {
        let n = net();
        assert!(allowed(&n, &format!("{NOTES_BASE}unstable.md")));
        assert!(allowed(&n, &format!("{NOTES_BASE}images/a.png")));
        assert!(!allowed(
            &n,
            "https://raw.githubusercontent.com/other/repo/main/x"
        ));
        assert!(!allowed(
            &n,
            "https://raw.githubusercontent.com/lucatescari/kimbo-terminal/main/README.md"
        ));
        assert!(!allowed(&n, &NOTES_BASE.replace("https", "http")));
        assert!(!allowed(
            &n,
            "https://github.com/lucatescari/kimbo-terminal/main/whats-new/x"
        ));
    }

    #[test]
    fn github_net_unchanged() {
        let n = Net::github();
        assert!(allowed(&n, "https://github.com/x"));
        assert!(!allowed(&n, &format!("{NOTES_BASE}unstable.md")));
    }

    #[test]
    fn image_paths_stay_in_the_folder() {
        assert_eq!(
            image_url(NOTES_BASE, "images/a.png"),
            Some(format!("{NOTES_BASE}images/a.png"))
        );
        assert_eq!(image_url(NOTES_BASE, "../../x.png"), None);
        assert_eq!(image_url(NOTES_BASE, "images/../../x.png"), None);
        assert_eq!(image_url(NOTES_BASE, "/x.png"), None);
        assert_eq!(image_url(NOTES_BASE, "https://evil.example/x.png"), None);
    }

    #[test]
    fn notes_file_per_channel() {
        assert_eq!(notes_file(Channel::Stable), "stable.md");
        assert_eq!(notes_file(Channel::Unstable), "unstable.md");
        assert_eq!(notes_file(Channel::Next), "unstable.md");
    }
}
