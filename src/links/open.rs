//! Opening a link the user ⌘-clicked: URLs through the scheme gate, a
//! `file://` URL of this Mac as the path it names, and paths
//! resolved again off the UI thread and only within the opener scope. A
//! file that would run when opened is shown in Finder instead.
//! Link text never reaches a shell: gpui hands it to the system opener.

use std::path::PathBuf;

use gpui::{App, AsyncApp, Global};
use kimbo_core::document::is_markdown;

use super::file_url::local_path;
use super::resolve::{is_program, may_open, resolve_in};
use super::scheme::{is_allowed_uri, trimmable};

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

impl LinkTarget {
    /// The `file:` URL a program linked its text to, without the control
    /// characters around it.
    fn file_url(&self) -> Option<&str> {
        let LinkTarget::Url(url) = self else {
            return None;
        };
        let url = url.trim_matches(trimmable);
        let scheme = url.get(..5)?;
        scheme.eq_ignore_ascii_case("file:").then_some(url)
    }

    /// Whether it names a file, which Finder can show.
    pub fn is_file(&self) -> bool {
        matches!(self, LinkTarget::Path(_)) || self.file_url().is_some()
    }
}

/// Where a file opens. A program is shown in Finder whatever is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    DefaultApp,
    Finder,
    /// A Markdown file is left to the caller ([`LinkAction::Document`]);
    /// any other goes to its default app.
    Reader,
    /// Any file is left to the caller, also a program: it is only read.
    Read,
}

/// What became of the last activation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAction {
    OpenedUrl(String),
    OpenedPath(PathBuf),
    Revealed(PathBuf),
    /// A file the caller asked for ([`How::Reader`], [`How::Read`]).
    Document(PathBuf),
    /// A program: shown in Finder, not run.
    ShownInstead(PathBuf),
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

/// Told what became of a click, once that is known.
pub type OnDone = Box<dyn FnOnce(&LinkAction, &mut App)>;

fn record(action: LinkAction, done: OnDone, cx: &mut App) {
    done(&action, cx);
    match &action {
        LinkAction::Refused(why) => log::debug!("link refused: {why}"),
        other => log::info!("link: {other:?}"),
    }
    cx.set_global(LastLinkAction(Some(action)));
}

/// Opens `target`. A URL must pass the scheme gate. A path is resolved
/// again on the background executor (it may have gone since the hover),
/// must lie within the opener scope, and then opens as `how` says.
/// `done` hears the outcome.
pub fn activate(target: LinkTarget, how: How, done: OnDone, cx: &mut App) {
    let target = match target.file_url() {
        Some(url) => match local_path(url) {
            Some(path) => LinkTarget::Path(path),
            None => {
                let why = format!("not a file on this Mac: {url}");
                return record(LinkAction::Refused(why), done, cx);
            }
        },
        None => target,
    };
    match target {
        LinkTarget::Url(url) => {
            let trimmed = url.trim_matches(trimmable);
            if is_allowed_uri(trimmed) {
                let opened = trimmed.to_owned();
                cx.open_url(&opened);
                record(LinkAction::OpenedUrl(opened), done, cx);
            } else {
                record(
                    LinkAction::Refused(format!("scheme not allowed: {url}")),
                    done,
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
                    done,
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
                    .filter(|real| how != How::Read || real.is_file())
                    .map(|real| {
                        let read = match how {
                            How::Read => true,
                            How::Reader => real.is_file() && is_markdown(&real),
                            How::DefaultApp | How::Finder => false,
                        };
                        (how != How::Read && is_program(&real), read, real)
                    })
            });
            cx.spawn(async move |cx: &mut AsyncApp| {
                let resolved = check.await;
                cx.update(|cx| match resolved {
                    Some((_, _, real)) if how == How::Finder => {
                        reveal_path(&real, cx);
                        record(LinkAction::Revealed(real), done, cx);
                    }
                    Some((true, _, real)) => {
                        reveal_path(&real, cx);
                        record(LinkAction::ShownInstead(real), done, cx);
                    }
                    Some((false, true, real)) => {
                        record(LinkAction::Document(real), done, cx);
                    }
                    Some((false, false, real)) => {
                        cx.open_with_system(&real);
                        record(LinkAction::OpenedPath(real), done, cx);
                    }
                    None => record(
                        LinkAction::Refused(format!(
                            "missing or outside the opener scope: {shown}"
                        )),
                        done,
                        cx,
                    ),
                })
            })
            .detach();
        }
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

    fn activate(target: LinkTarget, reveal: bool, cx: &mut App) {
        let how = if reveal { How::Finder } else { How::DefaultApp };
        super::activate(target, how, Box::new(|_, _| {}), cx);
    }

    /// The caller gets Markdown files only, and never what a Markdown name
    /// hides.
    #[gpui::test]
    fn only_a_real_document_is_left_to_the_reader(cx: &mut TestAppContext) {
        let home = TempDir::new("reader-home");
        let at = |name: &str| home.path().join(name);
        std::fs::write(at("plan.md"), "x").unwrap();
        std::fs::write(at("plan.txt"), "x").unwrap();
        std::fs::write(at("setup.command"), "x").unwrap();
        std::fs::create_dir(at("folder.md")).unwrap();
        std::os::unix::fs::symlink(at("setup.command"), at("fake.md")).unwrap();
        cx.update(|cx| {
            cx.set_global(PathResolver {
                home: Some(home.path().to_path_buf()),
            })
        });
        let real = |name: &str| at(name).canonicalize().unwrap();
        for (name, want) in [
            ("plan.md", LinkAction::Document(real("plan.md"))),
            ("plan.txt", LinkAction::OpenedPath(real("plan.txt"))),
            ("folder.md", LinkAction::OpenedPath(real("folder.md"))),
            ("fake.md", LinkAction::ShownInstead(real("setup.command"))),
        ] {
            let target = LinkTarget::Path(at(name));
            cx.update(|cx| super::activate(target, How::Reader, Box::new(|_, _| {}), cx));
            cx.run_until_parked();
            assert_eq!(cx.update(|cx| last_link_action(cx)), Some(want), "{name}");
        }
    }

    /// A name that looks like a document may lead to a script or an app.
    #[gpui::test]
    fn a_click_never_starts_a_program(cx: &mut TestAppContext) {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let home = TempDir::new("program-home");
        let at = |name: &str| home.path().join(name);
        std::fs::write(at("setup.command"), "#!/bin/sh\n").unwrap();
        symlink(at("setup.command"), at("README.md")).unwrap();
        std::fs::create_dir(at("Notes.app")).unwrap();
        std::fs::write(at("install"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(at("install"), std::fs::Permissions::from_mode(0o755)).unwrap();
        cx.update(|cx| {
            cx.set_global(PathResolver {
                home: Some(home.path().to_path_buf()),
            })
        });
        for (name, real) in [
            ("README.md", "setup.command"),
            ("Notes.app", "Notes.app"),
            ("install", "install"),
        ] {
            cx.update(|cx| activate(LinkTarget::Path(at(name)), false, cx));
            cx.run_until_parked();
            assert_eq!(cx.opened_path(), None, "{name} was opened");
            assert_eq!(
                cx.update(|cx| last_link_action(cx)),
                Some(LinkAction::ShownInstead(at(real).canonicalize().unwrap())),
                "{name}"
            );
        }
    }

    /// `ls --hyperlink`, eza and Claude Code link file names this way.
    #[gpui::test]
    fn a_file_url_opens_like_the_path_it_names(cx: &mut TestAppContext) {
        let home = TempDir::new("fileurl-open");
        let file = home.path().join("my note.txt");
        std::fs::write(&file, "x").unwrap();
        std::fs::write(home.path().join("setup.command"), "x").unwrap();
        let real = file.canonicalize().unwrap();
        cx.update(|cx| {
            cx.set_global(PathResolver {
                home: Some(home.path().to_path_buf()),
            })
        });
        let h = home.path().display();
        for url in [
            format!("file://{h}/my%20note.txt"),
            format!("file://localhost{h}/my%20note.txt"),
        ] {
            assert!(LinkTarget::Url(url.clone()).is_file());
            cx.update(|cx| activate(LinkTarget::Url(url.clone()), false, cx));
            cx.run_until_parked();
            assert_eq!(
                cx.update(|cx| last_link_action(cx)),
                Some(LinkAction::OpenedPath(real.clone())),
                "{url}"
            );
        }
        let program = LinkTarget::Url(format!("file://{h}/setup.command"));
        cx.update(|cx| activate(program, false, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_path(), Some(real), "the script did not open");
        assert!(matches!(
            cx.update(|cx| last_link_action(cx)),
            Some(LinkAction::ShownInstead(_))
        ));
    }

    /// A `file:` URL reaches no further than a printed path, and no other
    /// computer.
    #[gpui::test]
    fn file_urls_are_scoped_like_paths(cx: &mut TestAppContext) {
        let home = TempDir::new("fileurl-home");
        let file = home.path().join("note.txt");
        std::fs::write(&file, "x").unwrap();
        cx.update(|cx| {
            cx.set_global(PathResolver {
                home: Some(home.path().to_path_buf()),
            })
        });
        let refused = |cx: &mut TestAppContext, url: &str| {
            cx.update(|cx| activate(LinkTarget::Url(url.into()), false, cx));
            cx.run_until_parked();
            assert_eq!(cx.opened_url(), None, "{url} reached open_url");
            assert_eq!(cx.opened_path(), None, "{url} opened a path");
            assert!(
                matches!(
                    cx.update(|cx| last_link_action(cx)),
                    Some(LinkAction::Refused(_))
                ),
                "{url} was not refused"
            );
        };
        let h = home.path().display().to_string();
        let climb = format!("file://{h}/..%2F..%2F..%2F..%2F..%2F..%2F..%2F..%2Fetc/hosts");
        for url in [
            "file:///etc/hosts".to_string(),
            format!("file://elsewhere.example{}", file.display()),
            format!("file:{}", file.display()),
            format!("file://{}/gone.txt", home.path().display()),
            "file://127.0.0.1/etc/hosts".to_string(),
            "file:/etc/hosts".to_string(),
            "file:etc/hosts".to_string(),
            "file:///Applications/X.app".to_string(),
            "file://evil.example/x".to_string(),
            " \u{1}FILE:///etc/hosts".to_string(),
            "FILE:///etc/hosts".to_string(),
            climb,
        ] {
            refused(cx, &url);
        }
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
