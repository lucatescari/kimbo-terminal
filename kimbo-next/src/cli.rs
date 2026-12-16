//! The command line tool (decision D): `kimbo-next [--new-window]
//! [<folder>...]` opens each folder (or the current one) in a Kimbo Next
//! tab.
//!
//! The bundle carries a launcher script, `Contents/Resources/bin/kimbo-next`
//! (`packaging/bin/kimbo-next`), that runs the app binary with `--cli`.
//! `main` sees `--cli` before gpui starts and runs [`run_cli`], which never
//! opens a window itself. Ruling P6C-6: each folder is handed over the way
//! Finder does it, `/usr/bin/open -a <this bundle> <folder>`, so it arrives
//! as a `file://` URL through `application:openURLs:` and opens at once,
//! like a folder dropped on the Dock (a local user action: no question, no
//! rate limit). `--new-window` instead sends Task 25's link
//! (`kimbo-next://open?path=...&window=new`, percent-encoded), which asks
//! first like every link. No argument is ever shell text: `open` gets
//! separate argv entries.
//!
//! It never talks to or launches today's Kimbo: the bundle id is this
//! bundle's own, and the preview build refuses today's id.
//!
//! [`install_cli`] puts a symlink `<link_dir>/kimbo-next` to the launcher,
//! only when the user clicks Install in Settings > Advanced. A file there
//! that is not our link is never replaced (today's `kimbo` CLI included).

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The command's name: `kimbo-next`, or `kimbo` in the crossover build.
pub const CLI_NAME: &str = if cfg!(feature = "crossover") {
    "kimbo"
} else {
    "kimbo-next"
};

/// Where the link goes in production.
pub const LINK_DIR: &str = "/usr/local/bin";

/// This build's bundle id when the running bundle has none (`cargo run`).
pub const BUNDLE_ID: &str = if cfg!(feature = "crossover") {
    "com.kimbo.terminal"
} else {
    "com.kimbo.terminal.next"
};

/// Today's app's bundle id, which the preview build never opens.
const TODAYS_BUNDLE_ID: &str = "com.kimbo.terminal";

/// The launcher's folder, relative to the bundle's `Contents`; the
/// launcher is named [`CLI_NAME`] (`scripts/bundle-app.sh`).
const LAUNCHER_IN_CONTENTS: &str = "Resources/bin";

fn usage() -> String {
    format!(
        "Usage: {CLI_NAME} [--new-window] [<folder>...]\n\
         \n\
         Opens each folder, or the current folder, in a new {app} tab.\n\
         \n\
         Options:\n\
         \x20 --new-window   Open in a new window ({app} asks first)\n\
         \x20 -h, --help     Show this help\n\
         \x20 -v, --version  Show the version\n",
        app = crate::APP_NAME
    )
}

/// `Kimbo Next <version> (<build>)`, from the bundle (`dev` without one).
pub fn version_line() -> String {
    let info = crate::version::current();
    format!(
        "{} {} ({})",
        crate::APP_NAME,
        info.version,
        info.build_id.as_deref().unwrap_or("dev")
    )
}

/// What the tool hands to the app, one per folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliOpen {
    /// A canonical folder, opened as a document the way Finder does it: it
    /// arrives as a `file://` URL and opens without a question.
    Folder(PathBuf),
    /// A `kimbo-next://` link (`--new-window`): asks first in the app.
    Link(String),
}

/// Runs the command line tool: `args` without the program name and
/// `--cli`; `open` hands one folder or link to the app.
pub fn run_cli(
    args: &[OsString],
    cwd: &Path,
    open: &mut dyn FnMut(&CliOpen) -> io::Result<()>,
) -> ExitCode {
    let code = run_cli_to(
        args,
        cwd,
        open,
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
    );
    ExitCode::from(code)
}

/// [`run_cli`] writing to `out` and `err`; returns the exit status.
pub fn run_cli_to(
    args: &[OsString],
    cwd: &Path,
    open: &mut dyn FnMut(&CliOpen) -> io::Result<()>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let mut new_window = false;
    let mut folders: Vec<&OsStr> = Vec::new();
    let mut only_folders = false;
    for arg in args {
        let text = arg.to_str();
        if only_folders || !arg.as_bytes().starts_with(b"-") || arg.len() == 1 {
            folders.push(arg);
            continue;
        }
        match text {
            Some("--") => only_folders = true,
            Some("--new-window") => new_window = true,
            Some("-h" | "--help") => {
                let _ = out.write_all(usage().as_bytes());
                return 0;
            }
            Some("-v" | "--version") => {
                let _ = writeln!(out, "{}", version_line());
                return 0;
            }
            _ => {
                let _ = writeln!(err, "{CLI_NAME}: unknown option: {}", shown(arg));
                let _ = err.write_all(usage().as_bytes());
                return 2;
            }
        }
    }
    let mut dirs = Vec::new();
    let mut failed = false;
    if folders.is_empty() {
        folders.push(OsStr::new("."));
    }
    for folder in folders {
        let too_long = |p: &Path| p.as_os_str().len() > crate::os::MAX_PATH_LEN;
        if too_long(&cwd.join(folder)) {
            let _ = writeln!(
                err,
                "{CLI_NAME}: path too long (over {} bytes): {}",
                crate::os::MAX_PATH_LEN,
                shown(folder)
            );
            failed = true;
            continue;
        }
        match folder_at(cwd, folder) {
            // The app refuses longer paths: say so here, open nothing.
            Some(dir) if too_long(&dir) => {
                let _ = writeln!(
                    err,
                    "{CLI_NAME}: path too long (over {} bytes): {}",
                    crate::os::MAX_PATH_LEN,
                    shown(folder)
                );
                failed = true;
            }
            Some(dir) => dirs.push(dir),
            None => {
                let _ = writeln!(err, "{CLI_NAME}: not a folder: {}", shown(folder));
                failed = true;
            }
        }
    }
    for dir in dirs {
        let target = if new_window {
            CliOpen::Link(open_url(&dir, true))
        } else {
            CliOpen::Folder(dir)
        };
        if let Err(error) = open(&target) {
            let _ = writeln!(
                err,
                "{CLI_NAME}: could not open {}: {error}",
                crate::APP_NAME
            );
            return 1;
        }
    }
    if failed {
        1
    } else {
        0
    }
}

/// `arg` as typed, control characters shown as `?`.
fn shown(arg: &OsStr) -> String {
    arg.to_string_lossy()
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// `folder` resolved against `cwd`, canonical, when it is an existing
/// folder.
fn folder_at(cwd: &Path, folder: &OsStr) -> Option<PathBuf> {
    let path = cwd.join(folder);
    let canonical = std::fs::canonicalize(path).ok()?;
    canonical.is_dir().then_some(canonical)
}

/// A folder as Task 25's link: every byte but unreserved ASCII
/// percent-encoded.
pub fn open_url(dir: &Path, new_window: bool) -> String {
    let mut url = format!("{}://open?path=", crate::os::URL_SCHEME);
    for &b in dir.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    if new_window {
        url.push_str("&window=new");
    }
    url
}

/// The bundle id to hand URLs to: the running bundle's, else this build's.
/// The preview build refuses today's app's id.
pub fn target_bundle_id(found: Option<&str>) -> Result<String, String> {
    let id = found.unwrap_or(BUNDLE_ID);
    if id == BUNDLE_ID || (cfg!(feature = "crossover") && id == TODAYS_BUNDLE_ID) {
        Ok(id.to_string())
    } else if id == TODAYS_BUNDLE_ID {
        Err(format!("refusing to open today's Kimbo ({id})"))
    } else {
        Err(format!("unexpected bundle id {id}"))
    }
}

/// The running bundle's `CFBundleIdentifier`, if it has one.
pub fn running_bundle_id() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::NSBundle;
        NSBundle::mainBundle()
            .bundleIdentifier()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// The running bundle's folder (`.../Kimbo Next.app`), when this binary
/// runs from a bundle with an id.
pub fn running_bundle_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::NSBundle;
        let bundle = NSBundle::mainBundle();
        bundle.bundleIdentifier().filter(|id| !id.is_empty())?;
        let path = PathBuf::from(bundle.bundlePath().to_string());
        (path.is_absolute() && path.extension().is_some_and(|e| e == "app")).then_some(path)
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// Which app `open` hands things to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppRef {
    /// This bundle, by its folder (`open -a`): this exact copy.
    Bundle(PathBuf),
    /// A bundle id (`open -b`), when not run from a bundle (`cargo run`).
    Id(String),
}

/// `/usr/bin/open`'s arguments for `target`, each a separate entry:
/// `-a <bundle> <folder>` (or `-b <id> <folder>`), the link in place of the
/// folder for [`CliOpen::Link`]. Folders are canonical, so absolute: never
/// read as an option.
pub fn open_argv(app: &AppRef, target: &CliOpen) -> Vec<OsString> {
    let mut argv = match app {
        AppRef::Bundle(path) => vec![OsString::from("-a"), path.clone().into_os_string()],
        AppRef::Id(id) => vec![OsString::from("-b"), OsString::from(id)],
    };
    argv.push(match target {
        CliOpen::Folder(dir) => dir.clone().into_os_string(),
        CliOpen::Link(url) => OsString::from(url),
    });
    argv
}

/// The production `open`: `/usr/bin/open` with [`open_argv`].
pub fn open_with_system(app: &AppRef) -> impl FnMut(&CliOpen) -> io::Result<()> + '_ {
    move |target: &CliOpen| {
        let status = std::process::Command::new("/usr/bin/open")
            .args(open_argv(app, target))
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("open exited with {status}")))
        }
    }
}

// ---- install ----

/// Whether the command is installed in a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliStatus {
    /// Our link is there.
    Installed,
    /// Nothing is there.
    Missing,
    /// Something else is there; it is never replaced.
    Foreign,
}

/// Why an install or uninstall did not happen.
#[derive(Debug)]
pub enum CliInstallError {
    /// This copy has no launcher (not run from a bundle).
    NoLauncher(PathBuf),
    /// This copy runs from a place the link would not outlive: a disk
    /// image or other volume (`/Volumes`), or App Translocation.
    Location(PathBuf),
    /// Another program's file is at the link's place.
    Foreign(PathBuf),
    /// The folder is not writable without an administrator.
    NotWritable(PathBuf),
    /// The administrator prompt was cancelled or failed.
    Admin(String),
    Io(io::Error),
}

impl std::fmt::Display for CliInstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CliInstallError::NoLauncher(p) => {
                write!(
                    f,
                    "This copy has no command line launcher at {}.",
                    p.display()
                )
            }
            CliInstallError::Location(p) => write!(
                f,
                "{app} is running from {}. Move {app} to the Applications folder, open it \
                 from there, then install the command line tool.",
                p.display(),
                app = crate::APP_NAME
            ),
            CliInstallError::Foreign(p) => write!(f, "Another program uses {}.", p.display()),
            CliInstallError::NotWritable(p) => write!(f, "{} is not writable.", p.display()),
            CliInstallError::Admin(e) => write!(f, "{e}"),
            CliInstallError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// `<link_dir>/<CLI_NAME>`.
pub fn link_path(link_dir: &Path) -> PathBuf {
    link_dir.join(CLI_NAME)
}

/// What is at `<link_dir>/<CLI_NAME>`.
pub fn cli_status(link_dir: &Path, launcher: &Path) -> CliStatus {
    let link = link_path(link_dir);
    match std::fs::symlink_metadata(&link) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => CliStatus::Missing,
        Err(_) => CliStatus::Foreign,
        Ok(meta) if meta.file_type().is_symlink() => match std::fs::read_link(&link) {
            Ok(target) if target == launcher => CliStatus::Installed,
            _ => CliStatus::Foreign,
        },
        Ok(_) => CliStatus::Foreign,
    }
}

/// The bundle around `launcher` when it runs from a place a link would
/// dangle from later: a disk image or other volume under `/Volumes`, or a
/// randomized App Translocation copy (a quarantined app opened where it
/// was downloaded).
pub fn transient_location(launcher: &Path) -> Option<PathBuf> {
    let transient = launcher.starts_with("/Volumes")
        || launcher
            .components()
            .any(|c| c.as_os_str() == "AppTranslocation");
    if !transient {
        return None;
    }
    let bundle = launcher
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .unwrap_or(launcher);
    Some(bundle.to_path_buf())
}

/// Links `<link_dir>/<CLI_NAME>` to `launcher`. Already ours: done.
/// Something else there: [`CliInstallError::Foreign`], untouched.
pub fn install_cli(link_dir: &Path, launcher: &Path) -> Result<PathBuf, CliInstallError> {
    if !launcher.is_file() {
        return Err(CliInstallError::NoLauncher(launcher.to_path_buf()));
    }
    if let Some(bundle) = transient_location(launcher) {
        return Err(CliInstallError::Location(bundle));
    }
    let link = link_path(link_dir);
    match cli_status(link_dir, launcher) {
        CliStatus::Installed => return Ok(link),
        CliStatus::Foreign => return Err(CliInstallError::Foreign(link)),
        CliStatus::Missing => {}
    }
    let made = std::fs::create_dir_all(link_dir)
        .and_then(|()| std::os::unix::fs::symlink(launcher, &link));
    match made {
        Ok(()) => Ok(link),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            Err(CliInstallError::NotWritable(link_dir.to_path_buf()))
        }
        // Appeared meanwhile: not replaced.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Err(CliInstallError::Foreign(link))
        }
        Err(error) => Err(CliInstallError::Io(error)),
    }
}

/// [`install_cli`], and when the folder is not writable, the same link
/// made as an administrator through `osascript` (macOS asks for the
/// password). Blocks: run it off the UI thread.
pub fn install_cli_as_admin(link_dir: &Path, launcher: &Path) -> Result<PathBuf, CliInstallError> {
    match install_cli(link_dir, launcher) {
        Err(CliInstallError::NotWritable(_)) => {
            let link = link_path(link_dir);
            let script = admin_script(&link, launcher).ok_or_else(|| {
                CliInstallError::Admin("The path has a control character.".into())
            })?;
            run_osascript(&script)?;
            match cli_status(link_dir, launcher) {
                CliStatus::Installed => Ok(link),
                _ => Err(CliInstallError::Admin("The link was not made.".into())),
            }
        }
        other => other,
    }
}

/// [`uninstall_cli`], and when the folder is not writable, the same
/// removal as an administrator (only after checking the link is ours).
pub fn uninstall_cli_as_admin(link_dir: &Path, launcher: &Path) -> Result<(), CliInstallError> {
    match uninstall_cli(link_dir, launcher) {
        Err(CliInstallError::NotWritable(_)) => {
            let link = link_path(link_dir);
            let script = admin_remove_script(&link).ok_or_else(|| {
                CliInstallError::Admin("The path has a control character.".into())
            })?;
            run_osascript(&script)?;
            match cli_status(link_dir, launcher) {
                CliStatus::Missing => Ok(()),
                _ => Err(CliInstallError::Admin("The link was not removed.".into())),
            }
        }
        other => other,
    }
}

fn run_osascript(script: &str) -> Result<(), CliInstallError> {
    let output = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .output()
        .map_err(CliInstallError::Io)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(CliInstallError::Admin(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ))
    }
}

/// Removes our link; anything else there stays.
pub fn uninstall_cli(link_dir: &Path, launcher: &Path) -> Result<(), CliInstallError> {
    let link = link_path(link_dir);
    match cli_status(link_dir, launcher) {
        CliStatus::Missing => Ok(()),
        CliStatus::Foreign => Err(CliInstallError::Foreign(link)),
        CliStatus::Installed => match std::fs::remove_file(&link) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                Err(CliInstallError::NotWritable(link_dir.to_path_buf()))
            }
            Err(error) => Err(CliInstallError::Io(error)),
        },
    }
}

/// Where Settings installs the command: the link folder, the launcher, and
/// whether an unwritable folder may ask for an administrator. Production
/// without this gpui global; tests install one with temporary folders.
#[derive(Clone, Debug)]
pub struct CliPaths {
    pub link_dir: PathBuf,
    pub launcher: PathBuf,
    pub ask_admin: bool,
}

impl gpui::Global for CliPaths {}

impl CliPaths {
    /// `/usr/local/bin` and this bundle's launcher.
    pub fn production() -> CliPaths {
        let launcher = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.parent()?.join(LAUNCHER_IN_CONTENTS)))
            .unwrap_or_default()
            .join(CLI_NAME);
        CliPaths {
            link_dir: PathBuf::from(LINK_DIR),
            launcher,
            ask_admin: true,
        }
    }

    /// The global, else [`CliPaths::production`].
    pub fn of(cx: &gpui::App) -> CliPaths {
        cx.try_global::<CliPaths>()
            .cloned()
            .unwrap_or_else(CliPaths::production)
    }

    pub fn status(&self) -> CliStatus {
        cli_status(&self.link_dir, &self.launcher)
    }

    /// Installs (asking for an administrator when allowed and needed).
    /// Blocks: run it off the UI thread.
    pub fn install(&self) -> Result<PathBuf, CliInstallError> {
        if self.ask_admin {
            install_cli_as_admin(&self.link_dir, &self.launcher)
        } else {
            install_cli(&self.link_dir, &self.launcher)
        }
    }

    /// Uninstalls our link. Blocks: run it off the UI thread.
    pub fn uninstall(&self) -> Result<(), CliInstallError> {
        if self.ask_admin {
            uninstall_cli_as_admin(&self.link_dir, &self.launcher)
        } else {
            uninstall_cli(&self.link_dir, &self.launcher)
        }
    }

    /// What Settings shows for `status`.
    pub fn status_text(&self, status: CliStatus) -> String {
        let link = link_path(&self.link_dir);
        match status {
            CliStatus::Installed => format!("Installed at {}", link.display()),
            CliStatus::Missing => "Not installed".to_string(),
            CliStatus::Foreign => format!("Another program uses {}", link.display()),
        }
    }
}

/// The AppleScript that makes the link as an administrator (macOS asks
/// for the password): `mkdir -p` the folder, then `ln -sh` (no `-f`, so a
/// file that appeared meanwhile is never replaced; `-h`, so a link to a
/// folder that appeared there is not followed into that folder). `None` for a path with
/// a control character.
fn admin_script(link: &Path, launcher: &Path) -> Option<String> {
    let dir = link.parent()?;
    let command = format!(
        "/bin/mkdir -p {} && /bin/ln -sh {} {}",
        sh_quote(dir)?,
        sh_quote(launcher)?,
        sh_quote(link)?
    );
    Some(as_admin(&command))
}

/// The AppleScript that removes the link as an administrator.
fn admin_remove_script(link: &Path) -> Option<String> {
    Some(as_admin(&format!("/bin/rm {}", sh_quote(link)?)))
}

/// `command` in `do shell script "..." with administrator privileges`,
/// escaped for an AppleScript string.
fn as_admin(command: &str) -> String {
    let escaped = command.replace('\\', "\\\\").replace('"', "\\\"");
    format!("do shell script \"{escaped}\" with administrator privileges")
}

/// `path` in single quotes for `sh` (`'` as `'\''`). `None` for a path
/// that is not UTF-8 or has a control character.
fn sh_quote(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    Some(format!("'{}'", text.replace('\'', "'\\''")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Temp {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kimbo-next-cli-{tag}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Temp(std::fs::canonicalize(&dir).unwrap())
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Runs the tool; returns the status, stdout, stderr and what it
    /// handed to the app.
    fn run(args: &[&str], cwd: &Path) -> (u8, String, String, Vec<CliOpen>) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let mut opened = Vec::new();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_cli_to(
            &args,
            cwd,
            &mut |target| {
                opened.push(target.clone());
                Ok(())
            },
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
            opened,
        )
    }

    fn enc(p: &Path) -> String {
        p.to_str()
            .unwrap()
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect()
    }

    fn scheme() -> &'static str {
        crate::os::URL_SCHEME
    }

    #[test]
    fn cli_resolves_folders_and_hands_them_over_like_finder() {
        let t = Temp::new("paths");
        let w = t.0.join("w");
        std::fs::create_dir_all(w.join("a b")).unwrap();
        std::fs::create_dir_all(w.join("c%d")).unwrap();
        let (code, _, err, opened) = run(&["a b", "../w/c%d", "/tmp/x\ny"], &w);
        assert_eq!(code, 1, "one was not a folder");
        // Ruling P6C-6: folders, not links, so the app opens them without
        // a question, like Finder.
        assert_eq!(
            opened,
            [
                CliOpen::Folder(w.join("a b")),
                CliOpen::Folder(w.join("c%d"))
            ]
        );
        assert_eq!(err, format!("{CLI_NAME}: not a folder: /tmp/x?y\n"));

        // No folder: the current one. A file is not a folder.
        let (code, _, _, opened) = run(&[], &w);
        assert_eq!(code, 0);
        assert_eq!(opened, [CliOpen::Folder(w.clone())]);
        std::fs::write(w.join("f"), "x").unwrap();
        let (code, _, err, opened) = run(&["f"], &w);
        assert_eq!((code, opened.len()), (1, 0));
        assert_eq!(err, format!("{CLI_NAME}: not a folder: f\n"));
        // After `--` a name that looks like a flag is a folder.
        std::fs::create_dir_all(w.join("-v")).unwrap();
        let (code, out, _, opened) = run(&["--", "-v"], &w);
        assert_eq!((code, out.as_str()), (0, ""));
        assert_eq!(opened, [CliOpen::Folder(w.join("-v"))]);
    }

    #[test]
    fn open_argv_is_separate_entries() {
        let app = AppRef::Bundle(PathBuf::from("/Apps/It's Kimbo Next.app"));
        let dir = PathBuf::from("/w/a b; $(touch pwned) -v");
        assert_eq!(
            open_argv(&app, &CliOpen::Folder(dir.clone())),
            [
                OsString::from("-a"),
                OsString::from("/Apps/It's Kimbo Next.app"),
                dir.clone().into_os_string(),
            ]
        );
        let link = open_url(&dir, true);
        assert_eq!(
            open_argv(&AppRef::Id(BUNDLE_ID.into()), &CliOpen::Link(link.clone())),
            [
                OsString::from("-b"),
                OsString::from(BUNDLE_ID),
                OsString::from(link),
            ]
        );
    }

    #[test]
    fn version_and_help_never_open() {
        let t = Temp::new("version");
        for flag in ["--version", "-v"] {
            let (code, out, err, urls) = run(&[flag], &t.0);
            assert_eq!(code, 0);
            assert_eq!(out, format!("{} 0.0.0-dev (dev)\n", crate::APP_NAME));
            assert_eq!((err.as_str(), urls.len()), ("", 0));
        }
        for flag in ["--help", "-h"] {
            let (code, out, err, urls) = run(&[flag], &t.0);
            assert_eq!(code, 0);
            assert!(out.starts_with(&format!("Usage: {CLI_NAME} ")), "{out}");
            assert_eq!((err.as_str(), urls.len()), ("", 0));
        }
        let (code, out, err, urls) = run(&["--bogus", "."], &t.0);
        assert_eq!(code, 2);
        assert_eq!((out.as_str(), urls.len()), ("", 0));
        assert!(
            err.starts_with(&format!("{CLI_NAME}: unknown option: --bogus\nUsage: ")),
            "{err}"
        );
    }

    #[test]
    fn new_window_flag_sends_the_link() {
        let t = Temp::new("window");
        let w = t.0.join("a b");
        std::fs::create_dir_all(w.join("c%d")).unwrap();
        let (code, _, _, opened) = run(&["--new-window", ".", "c%d"], &w);
        assert_eq!(code, 0);
        let links = [
            format!("{}://open?path={}&window=new", scheme(), enc(&w)),
            format!(
                "{}://open?path={}&window=new",
                scheme(),
                enc(&w.join("c%d"))
            ),
        ];
        assert_eq!(
            opened,
            links.clone().map(CliOpen::Link),
            "--new-window keeps the link, which asks first"
        );
        assert!(links[0].ends_with("%2Fa%20b&window=new"), "{}", links[0]);
        assert!(links[1].ends_with("%2Fc%25d&window=new"), "{}", links[1]);
        // Every link is one Task 25 accepts, for the same folder.
        for (url, dir) in links.iter().zip([w.clone(), w.join("c%d")]) {
            let request = crate::os::parse_open_url(url).expect("valid link");
            assert_eq!(request.dir, dir);
            assert!(request.new_window && request.from_link);
        }
    }

    #[test]
    fn a_failed_open_is_reported() {
        let t = Temp::new("fail");
        let args = [OsString::from(".")];
        let mut err = Vec::new();
        let code = run_cli_to(
            &args,
            &t.0,
            &mut |_| Err(io::Error::other("no app")),
            &mut Vec::new(),
            &mut err,
        );
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("{CLI_NAME}: could not open {}: no app\n", crate::APP_NAME)
        );
    }

    #[test]
    fn never_targets_todays_app() {
        assert_eq!(target_bundle_id(None).as_deref(), Ok(BUNDLE_ID));
        #[cfg(not(feature = "crossover"))]
        {
            assert_eq!(BUNDLE_ID, "com.kimbo.terminal.next");
            assert_eq!(
                target_bundle_id(Some("com.kimbo.terminal.next")).as_deref(),
                Ok("com.kimbo.terminal.next")
            );
            assert!(target_bundle_id(Some("com.kimbo.terminal")).is_err());
            assert!(target_bundle_id(Some("com.example.other")).is_err());
        }
    }

    #[test]
    fn install_links_and_refuses_foreign() {
        let t = Temp::new("install");
        let bin = t.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let launcher = t.0.join("Kimbo Next.app/Contents/Resources/bin/kimbo-next");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::write(&launcher, "#!/bin/sh\n").unwrap();

        assert_eq!(cli_status(&bin, &launcher), CliStatus::Missing);
        let link = install_cli(&bin, &launcher).expect("installs");
        assert_eq!(link, bin.join(CLI_NAME));
        assert_eq!(cli_status(&bin, &launcher), CliStatus::Installed);
        assert_eq!(std::fs::read_link(&link).unwrap(), launcher);
        assert_eq!(std::fs::canonicalize(&link).unwrap(), launcher);
        // Again: still ours, nothing changes.
        assert!(install_cli(&bin, &launcher).is_ok());
        uninstall_cli(&bin, &launcher).expect("uninstalls");
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "our link is gone"
        );
        assert_eq!(cli_status(&bin, &launcher), CliStatus::Missing);

        // A regular file (today's CLI, say): Foreign, never replaced or
        // removed.
        std::fs::write(&link, "someone else's").unwrap();
        assert_eq!(cli_status(&bin, &launcher), CliStatus::Foreign);
        assert!(matches!(
            install_cli(&bin, &launcher),
            Err(CliInstallError::Foreign(_))
        ));
        assert!(matches!(
            uninstall_cli(&bin, &launcher),
            Err(CliInstallError::Foreign(_))
        ));
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "someone else's");

        // A link to another program: Foreign too.
        std::fs::remove_file(&link).unwrap();
        let other = t.0.join("other");
        std::fs::write(&other, "x").unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert_eq!(cli_status(&bin, &launcher), CliStatus::Foreign);
        assert!(install_cli(&bin, &launcher).is_err());
        assert!(uninstall_cli(&bin, &launcher).is_err());
        assert_eq!(std::fs::read_link(&link).unwrap(), other);

        // No launcher (not run from a bundle): nothing is linked.
        std::fs::remove_file(&link).unwrap();
        assert!(matches!(
            install_cli(&bin, &t.0.join("nope")),
            Err(CliInstallError::NoLauncher(_))
        ));
        assert!(std::fs::symlink_metadata(&link).is_err());
    }

    #[test]
    fn admin_command_quotes_paths() {
        let script = admin_script(
            Path::new("/usr/local/bin/kimbo-next"),
            Path::new("/Apps/It's \"Kimbo\" \\ Next.app/Contents/Resources/bin/kimbo-next"),
        )
        .expect("a script");
        assert_eq!(
            script,
            "do shell script \"/bin/mkdir -p '/usr/local/bin' && /bin/ln -sh \
             '/Apps/It'\\\\''s \\\"Kimbo\\\" \\\\ Next.app/Contents/Resources/bin/kimbo-next' \
             '/usr/local/bin/kimbo-next'\" with administrator privileges"
        );
        assert!(admin_script(Path::new("/usr/local/bin/k"), Path::new("/a\nb")).is_none());
    }

    #[test]
    fn a_path_too_long_for_the_app_is_refused() {
        let t = Temp::new("long");
        std::fs::create_dir_all(t.0.join("ok")).unwrap();
        // macOS paths stop at 1024 bytes, so the long one is typed: the
        // app would refuse it, and so does the tool, with a clear message.
        let long = "./".repeat(crate::os::MAX_PATH_LEN / 2 + 1);
        let (code, _, err, opened) = run(&[&long, "ok"], &t.0);
        assert_eq!(code, 1);
        assert_eq!(opened, [CliOpen::Folder(t.0.join("ok"))]);
        assert_eq!(
            err,
            format!(
                "{CLI_NAME}: path too long (over {} bytes): {long}\n",
                crate::os::MAX_PATH_LEN
            )
        );
    }

    #[test]
    fn install_refuses_a_transient_location() {
        assert_eq!(
            transient_location(Path::new(
                "/Volumes/Kimbo Next/Kimbo Next.app/Contents/Resources/bin/kimbo-next"
            )),
            Some(PathBuf::from("/Volumes/Kimbo Next/Kimbo Next.app"))
        );
        assert_eq!(
            transient_location(Path::new(
                "/Applications/Kimbo Next.app/Contents/Resources/bin/kimbo-next"
            )),
            None
        );
        let t = Temp::new("transloc");
        let bin = t.0.join("bin");
        let app = t.0.join("AppTranslocation/1234/d/Kimbo Next.app");
        let launcher = app.join("Contents/Resources/bin/kimbo-next");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::write(&launcher, "#!/bin/sh\n").unwrap();
        let error = install_cli(&bin, &launcher).expect_err("refused");
        assert!(
            matches!(&error, CliInstallError::Location(p) if *p == app),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            format!(
                "{name} is running from {}. Move {name} to the Applications folder, \
                 open it from there, then install the command line tool.",
                app.display(),
                name = crate::APP_NAME
            )
        );
        assert!(
            std::fs::symlink_metadata(bin.join(CLI_NAME)).is_err(),
            "no link"
        );
    }

    /// A fake bundle with the packaged launcher and an app binary that
    /// prints its arguments (or `print`).
    fn fake_bundle(root: &Path, print: &str) -> PathBuf {
        let contents = root.join("Fake.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::create_dir_all(contents.join(LAUNCHER_IN_CONTENTS)).unwrap();
        let app = contents.join("MacOS/kimbo-next");
        std::fs::write(&app, format!("#!/bin/sh\n{print}\n")).unwrap();
        let launcher = contents.join(LAUNCHER_IN_CONTENTS).join("kimbo-next");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/bin/kimbo-next");
        std::fs::copy(&source, &launcher).unwrap();
        use std::os::unix::fs::PermissionsExt;
        for f in [&app, &launcher] {
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        launcher
    }

    /// Runs `cmd`, killing it after 10 s; `None` when it had to be killed.
    fn output_within(mut cmd: std::process::Command) -> Option<std::process::Output> {
        use std::time::{Duration, Instant};
        let mut child = cmd
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("runs");
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(child.wait_with_output().unwrap())
    }

    #[test]
    fn launcher_stops_on_a_link_loop() {
        let t = Temp::new("loop");
        std::os::unix::fs::symlink(t.0.join("b"), t.0.join("a")).unwrap();
        std::os::unix::fs::symlink(t.0.join("a"), t.0.join("b")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/bin/kimbo-next");
        // `sh -c '. launcher' <link>`: `$0` is the looping link, as when
        // the launcher runs through it.
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(format!(". '{}'", source.display()))
            .arg(t.0.join("a"));
        let output = output_within(cmd).expect("ends instead of looping forever");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("too many levels of links"),
            "{output:?}"
        );
    }

    #[test]
    fn launcher_ignores_cdpath() {
        let t = Temp::new("cdpath");
        fake_bundle(&t.0, "printf '%s\\n' \"$@\"");
        // A decoy bundle CDPATH would find for a relative folder.
        let decoy = t.0.join("decoy");
        fake_bundle(&decoy, "echo decoy");
        std::fs::create_dir_all(decoy.join("bin")).unwrap();
        // bin/kimbo-next -> ../Fake.app/...: a relative link, run as a
        // relative path, so the launcher's folder starts with `bin/`.
        let bin = t.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(
            "../Fake.app/Contents/Resources/bin/kimbo-next",
            bin.join("kimbo-next"),
        )
        .unwrap();
        let mut cmd = std::process::Command::new("bin/kimbo-next");
        cmd.arg("x").current_dir(&t.0).env("CDPATH", &decoy);
        let output = output_within(cmd).expect("ends");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "--cli\nx\n");
    }

    #[test]
    fn launcher_script_runs_cli_mode() {
        let t = Temp::new("launcher");
        let contents = t.0.join("Fake.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::create_dir_all(contents.join(LAUNCHER_IN_CONTENTS)).unwrap();
        let app = contents.join("MacOS/kimbo-next");
        std::fs::write(&app, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        let launcher = contents.join(LAUNCHER_IN_CONTENTS).join("kimbo-next");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/bin/kimbo-next");
        std::fs::copy(&source, &launcher).unwrap();
        use std::os::unix::fs::PermissionsExt;
        for f in [&app, &launcher] {
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Run through a link in another folder, as from /usr/local/bin.
        let bin = t.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(&launcher, bin.join("kimbo-next")).unwrap();
        let output = std::process::Command::new(bin.join("kimbo-next"))
            .args(["a b", "--new-window", "$(touch pwned)"])
            .current_dir(&t.0)
            .output()
            .expect("runs");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "--cli\na b\n--new-window\n$(touch pwned)\n"
        );
        assert!(!t.0.join("pwned").exists());
    }
}
