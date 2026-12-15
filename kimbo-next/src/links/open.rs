//! Opening a link the user ⌘-clicked: URLs through the scheme gate (a
//! `file:` URL is taken as the path it names), paths
//! resolved again off the UI thread and only within today's opener scope.
//! Link text never reaches a shell: gpui hands it to the system opener.

use std::path::PathBuf;

use gpui::{App, AsyncApp, Global};

use super::resolve::{may_open, resolve_in};
use super::scheme::is_allowed_uri;

/// The home directory path resolution and the opener scope use. `run`
/// installs one from `$HOME`; tests install one with a temp home.
#[derive(Clone, Debug)]
pub struct PathResolver {
    pub home: Option<PathBuf>,
}

impl Global for PathResolver {}

impl PathResolver {
    /// `$HOME`, when set to an absolute path.
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|h| h.is_absolute());
        Self { home }
    }
}

/// What a ⌘-click points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    Url(String),
    Path(PathBuf),
}

/// What became of the last activation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAction {
    OpenedUrl(String),
    OpenedPath(PathBuf),
    Revealed(PathBuf),
    Refused(String),
}

#[derive(Default)]
struct LastLinkAction(Option<LinkAction>);

impl Global for LastLinkAction {}

/// The outcome of the last [`activate`], once it has finished.
pub fn last_link_action(cx: &App) -> Option<LinkAction> {
    cx.try_global::<LastLinkAction>()
        .and_then(|last| last.0.clone())
}

fn record(action: LinkAction, cx: &mut App) {
    match &action {
        LinkAction::Refused(why) => log::warn!("link refused: {why}"),
        other => log::info!("link: {other:?}"),
    }
    cx.set_global(LastLinkAction(Some(action)));
}

/// Opens `target`. A URL must pass the scheme gate. A path is resolved
/// again on the background executor (it may have gone since the hover),
/// must lie within the opener scope, and is then revealed in Finder when
/// `reveal`, else opened in its default app.
pub fn activate(target: LinkTarget, reveal: bool, cx: &mut App) {
    match target {
        LinkTarget::Url(url) => {
            match file_url_path(&url) {
                FileUrl::NotFile => {}
                FileUrl::Path(path) => return activate(LinkTarget::Path(path), reveal, cx),
                FileUrl::Refused(why) => {
                    return record(LinkAction::Refused(format!("{why}: {url}")), cx);
                }
            }
            if is_allowed_uri(&url) {
                cx.open_url(&url);
                record(LinkAction::OpenedUrl(url), cx);
            } else {
                record(
                    LinkAction::Refused(format!("scheme not allowed: {url}")),
                    cx,
                );
            }
        }
        LinkTarget::Path(path) => {
            let home = cx.try_global::<PathResolver>().and_then(|r| r.home.clone());
            let shown = path.display().to_string();
            let from_home = path
                .to_str()
                .is_some_and(|raw| raw == "~" || raw.starts_with("~/"));
            if from_home && home.is_none() {
                return record(
                    LinkAction::Refused(format!("no home folder for {shown}")),
                    cx,
                );
            }
            let check = cx.background_executor().spawn(async move {
                let raw = path.to_str()?;
                // Only an absolute path or one from the home: never one
                // relative to wherever the app process happens to run.
                if !(path.is_absolute() || raw == "~" || raw.starts_with("~/")) {
                    return None;
                }
                resolve_in(raw, None, home.as_deref(), false)
                    .filter(|real| may_open(real, home.as_deref()))
            });
            cx.spawn(async move |cx: &mut AsyncApp| {
                let resolved = check.await;
                cx.update(|cx| match resolved {
                    Some(real) if reveal => {
                        reveal_path(&real, cx);
                        record(LinkAction::Revealed(real), cx);
                    }
                    Some(real) => {
                        cx.open_with_system(&real);
                        record(LinkAction::OpenedPath(real), cx);
                    }
                    None => record(
                        LinkAction::Refused(format!(
                            "missing or outside the opener scope: {shown}"
                        )),
                        cx,
                    ),
                })
            })
            .detach();
        }
    }
}

enum FileUrl {
    /// Not a `file:` URL: the scheme gate decides.
    NotFile,
    /// A local file URL, as the path it names (percent-decoded).
    Path(PathBuf),
    Refused(&'static str),
}

/// Whether `uri` is a `file:` URL, and if so the local path it names. The
/// host must be empty or `localhost`; anything else is refused, as is a
/// URL that does not convert to a path. Leading and trailing whitespace
/// and control characters are stripped first, as the scheme gate does.
fn file_url_path(uri: &str) -> FileUrl {
    let trimmed = uri.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
    });
    let is_file = trimmed
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("file:"));
    if !is_file {
        return FileUrl::NotFile;
    }
    let Ok(url) = ::url::Url::parse(trimmed) else {
        return FileUrl::Refused("file URL does not parse");
    };
    if !matches!(url.host_str(), None | Some("") | Some("localhost")) {
        return FileUrl::Refused("file URL names another host");
    }
    match url.to_file_path() {
        Ok(path) if path.is_absolute() => FileUrl::Path(path),
        _ => FileUrl::Refused("file URL names no local path"),
    }
}

/// Installed by tests on gpui's test platform, whose `reveal_path` is
/// unimplemented (it panics): a reveal is then only recorded. The app
/// never installs it.
pub struct RecordRevealsOnly;

impl Global for RecordRevealsOnly {}

/// Reveals in Finder. gpui's test platform leaves `reveal_path`
/// unimplemented (it panics), so unit tests, and tests that install
/// [`RecordRevealsOnly`], only record the outcome.
fn reveal_path(path: &std::path::Path, cx: &App) {
    if cfg!(test) || cx.has_global::<RecordRevealsOnly>() {
        return;
    }
    cx.reveal_path(path);
}

#[cfg(test)]
mod tests {
    use super::super::resolve::testdir::TempDir;
    use super::*;
    use gpui::TestAppContext;

    /// T10 security fix: a `file:` URL is a path, so it goes through
    /// resolution and the opener scope, never straight to `open_url`.
    #[gpui::test]
    fn file_urls_are_scoped_like_paths(cx: &mut TestAppContext) {
        let home = TempDir::new("fileurl-home");
        let file = home.path().join("note.txt");
        std::fs::write(&file, "x").unwrap();
        let real = file.canonicalize().unwrap();
        cx.update(|cx| {
            cx.set_global(PathResolver {
                home: Some(home.path().to_path_buf()),
            })
        });
        let refused = |cx: &mut TestAppContext, url: &str| {
            cx.update(|cx| activate(LinkTarget::Url(url.into()), false, cx));
            cx.run_until_parked();
            assert_eq!(cx.opened_url(), None, "{url} reached open_url");
            assert!(
                matches!(
                    cx.update(|cx| last_link_action(cx)),
                    Some(LinkAction::Refused(_))
                ),
                "{url} was not refused"
            );
        };
        refused(cx, "file:///etc/hosts");
        refused(cx, "file:///Applications/X.app");
        refused(cx, "file://evil.example/x");
        refused(cx, " \u{1}FILE:///etc/hosts");
        let climb = format!(
            "file://{}/..%2F..%2F..%2F..%2F..%2F..%2F..%2F..%2Fetc/hosts",
            home.path().display()
        );
        refused(cx, &climb);
        assert_eq!(cx.opened_path(), None);

        let ok = format!("file://{}", file.display());
        cx.update(|cx| activate(LinkTarget::Url(ok.clone()), false, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_url(), None, "a file URL never reaches open_url");
        assert_eq!(cx.opened_path(), Some(real.clone()));
        assert_eq!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::OpenedPath(real.clone()))
        );
        let local = format!("file://localhost{}", file.display());
        cx.update(|cx| activate(LinkTarget::Url(local), false, cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::OpenedPath(real))
        );
    }

    /// `~/x` with no home known is refused, never resolved against the
    /// process's folder.
    #[gpui::test]
    fn tilde_without_a_home_is_refused(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(PathResolver { home: None }));
        cx.update(|cx| activate(LinkTarget::Path("~/Cargo.toml".into()), false, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_path(), None);
        assert!(matches!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::Refused(_))
        ));
    }

    #[gpui::test]
    fn activate_opens_and_refuses(cx: &mut TestAppContext) {
        let home = TempDir::new("open-home");
        let file = home.path().join("note.txt");
        std::fs::write(&file, "x").unwrap();
        let real = file.canonicalize().unwrap();
        cx.update(|cx| {
            cx.set_global(PathResolver {
                home: Some(home.path().to_path_buf()),
            })
        });

        // An allowed URL goes to the system opener.
        cx.update(|cx| activate(LinkTarget::Url("https://a.example".into()), false, cx));
        assert_eq!(cx.opened_url().as_deref(), Some("https://a.example"));
        assert_eq!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::OpenedUrl("https://a.example".into()))
        );

        // A hostile scheme opens nothing.
        cx.update(|cx| activate(LinkTarget::Url("javascript:x".into()), false, cx));
        assert_eq!(cx.opened_url().as_deref(), Some("https://a.example"));
        assert!(matches!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::Refused(_))
        ));

        // A file under the home opens at its canonical path.
        cx.update(|cx| activate(LinkTarget::Path(file.clone()), false, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_path(), Some(real.clone()));
        assert_eq!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::OpenedPath(real.clone()))
        );

        // Reveal goes to Finder, not the default app.
        cx.update(|cx| activate(LinkTarget::Path(file.clone()), true, cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::Revealed(real.clone()))
        );

        // Outside the scope: refused, nothing opened.
        cx.update(|cx| activate(LinkTarget::Path("/etc/hosts".into()), false, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_path(), Some(real.clone()));
        assert!(matches!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::Refused(_))
        ));

        // A symlink in the home leading out of the scope: refused.
        let link = home.path().join("hosts-link");
        std::os::unix::fs::symlink("/etc/hosts", &link).unwrap();
        cx.update(|cx| activate(LinkTarget::Path(link), false, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_path(), Some(real.clone()));
        assert!(matches!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::Refused(_))
        ));

        // Deleted since the hover: refused, nothing opened.
        let gone = home.path().join("gone.txt");
        std::fs::write(&gone, "x").unwrap();
        std::fs::remove_file(&gone).unwrap();
        cx.update(|cx| activate(LinkTarget::Path(gone), false, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_path(), Some(real));
        assert!(matches!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::Refused(_))
        ));
    }
}
