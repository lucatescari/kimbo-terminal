//! Replacing the running app with a verified update:
//! extract the verified `.app.tar.gz` next to the running bundle, check the
//! extracted app's code signature, swap it into place in one step, then
//! save the sessions, end every pane's processes and restart.
//!
//! The swap is atomic: `renamex_np(RENAME_SWAP)` exchanges the two folders,
//! so the bundle's path always holds a whole app, old or new. Where the
//! volume cannot swap, two renames are used and a failed second rename
//! puts the old bundle back.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::App;

use crate::updater::manifest;
use crate::updater::state::PathFn;
use crate::updater::verify::Verified;
use crate::updater::{Channel, UpdateError};

fn install_error(detail: impl Into<String>) -> UpdateError {
    UpdateError::Install(detail.into())
}

/// What the staged app must be: its `CFBundleShortVersionString` the
/// release's version (newer than the running one unless a downgrade was
/// asked for, and one [`manifest::refusal`] lets through) and its
/// `CFBundleIdentifier` the channel's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expect {
    pub version: String,
    pub current: String,
    pub channel: Channel,
    pub allow_downgrade: bool,
    pub bundle_id: String,
}

/// Refuses a bundle the running app may not replace: anything but an
/// absolute `.app` folder, and an app macOS runs from a translocated copy.
pub fn check_target(bundle: &Path) -> Result<(), UpdateError> {
    if bundle
        .extension()
        .is_none_or(|e| !e.eq_ignore_ascii_case("app"))
        || !bundle.is_absolute()
    {
        return Err(install_error(format!(
            "{} is not an app bundle",
            bundle.display()
        )));
    }
    if bundle
        .components()
        .any(|c| c.as_os_str() == "AppTranslocation")
    {
        return Err(install_error(
            "macOS is running this copy from a temporary location. Move the app to your Applications folder, open it from there and try again",
        ));
    }
    let meta = std::fs::symlink_metadata(bundle).map_err(|e| install_error(e.to_string()))?;
    if !meta.is_dir() {
        return Err(install_error(format!(
            "{} is not a folder",
            bundle.display()
        )));
    }
    Ok(())
}

/// Everything an install needs that can be known before downloading: a
/// target [`check_target`] accepts, in a folder the app can write to (the
/// staging folder and the swap both live there).
pub fn preflight(bundle: &Path) -> Result<(), UpdateError> {
    check_target(bundle)?;
    let parent = bundle
        .parent()
        .ok_or_else(|| install_error("the bundle has no folder"))?;
    let probe = parent.join(format!(".kimbo-write-probe-{}", std::process::id()));
    match std::fs::create_dir(&probe) {
        Ok(()) => {
            std::fs::remove_dir(&probe).ok();
            Ok(())
        }
        Err(e) => Err(install_error(format!(
            "{} is not writable ({e}). Move the app to a folder you can write to and try again",
            parent.display()
        ))),
    }
}

/// Stage, then swap: the whole install of a verified tarball over
/// `bundle`. Shells out: never on the UI thread.
pub fn install(
    tar_gz: &Verified,
    bundle: &Path,
    apple_check: PathFn,
    expect: &Expect,
) -> Result<(), UpdateError> {
    check_target(bundle)?;
    let parent = bundle
        .parent()
        .ok_or_else(|| install_error("the bundle has no folder"))?;
    let staged = stage(tar_gz, parent, apple_check, expect)?;
    swap_and_clean(bundle, &staged, SwapMode::Atomic, &mut || {})
}

/// [`swap_with`], then removes the staging folder around `staged`, except
/// when the swap failed and left no app folder at `bundle`: then the staged app
/// stays too, so the user keeps a working copy (the error names where the
/// previous app is).
#[doc(hidden)]
pub fn swap_and_clean(
    bundle: &Path,
    staged: &Path,
    mode: SwapMode,
    midway: &mut dyn FnMut(),
) -> Result<(), UpdateError> {
    let result = swap_with(bundle, staged, mode, midway);
    let whole = std::fs::symlink_metadata(bundle).is_ok_and(|m| m.is_dir());
    let keep = result.is_err() && !whole;
    if !keep {
        if let Some(dir) = staged.parent() {
            std::fs::remove_dir_all(dir).ok();
        }
    }
    result
}

/// One value of the app's `Contents/Info.plist`, read with
/// `/usr/bin/plutil` (fixed arguments, never on the UI thread).
fn plist_value(app: &Path, key: &str) -> Result<String, UpdateError> {
    let out = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .map_err(|e| install_error(format!("couldn't run plutil: {e}")))?;
    if !out.status.success() {
        return Err(install_error(format!(
            "the update's Info.plist has no {key}"
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The staged app is the release it claims to be (see [`Expect`]).
fn check_staged(app: &Path, expect: &Expect) -> Result<(), UpdateError> {
    let version = plist_value(app, "CFBundleShortVersionString")?;
    if !manifest::same_version(&version, &expect.version) {
        return Err(install_error(format!(
            "the update is version {version}, not {}",
            expect.version
        )));
    }
    if let Some(reason) = manifest::refusal(&version, expect.channel, expect.allow_downgrade) {
        return Err(install_error(reason));
    }
    let offered = if expect.allow_downgrade {
        manifest::is_newer_allow_downgrade(&version, &expect.current)
    } else {
        manifest::is_newer(&version, &expect.current)
    };
    if !offered {
        return Err(install_error(format!(
            "the update ({version}) is not newer than {}",
            expect.current
        )));
    }
    let id = plist_value(app, "CFBundleIdentifier")?;
    if id != expect.bundle_id {
        return Err(install_error(format!(
            "the update is {id}, not {}",
            expect.bundle_id
        )));
    }
    Ok(())
}

/// Removes the staging folder unless disarmed.
struct DirGuard(Option<PathBuf>);

impl Drop for DirGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            std::fs::remove_dir_all(dir).ok();
        }
    }
}

/// Extracts the verified tarball with `/usr/bin/tar -xzf` into a new
/// folder inside `staging_parent` (next to the bundle, so the swap stays on
/// one volume), requires exactly one `*.app` folder in it, and runs
/// `apple_check` on that app (production: `codesign --verify` and the Team
/// ID), then reads its Info.plist against `expect`. Returns the staged
/// app; its folder is the caller's to remove. On any failure the folder is
/// removed.
pub fn stage(
    tar_gz: &Verified,
    staging_parent: &Path,
    apple_check: PathFn,
    expect: &Expect,
) -> Result<PathBuf, UpdateError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = staging_parent.join(format!(
        ".kimbo-update-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    // A fresh folder: `create_dir` fails if anything is already there.
    std::fs::create_dir(&dir).map_err(|e| UpdateError::Disk(e.to_string()))?;
    let mut guard = DirGuard(Some(dir.clone()));
    let out = std::process::Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(tar_gz.path())
        .arg("-C")
        .arg(&dir)
        .output()
        .map_err(|e| install_error(format!("couldn't run tar: {e}")))?;
    if !out.status.success() {
        return Err(install_error(format!(
            "couldn't extract the update: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let entries: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| UpdateError::Disk(e.to_string()))?
        .flatten()
        .collect();
    let [entry] = entries.as_slice() else {
        return Err(install_error(format!(
            "the update holds {} items, not one app",
            entries.len()
        )));
    };
    let app = entry.path();
    let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
    if !is_dir || app.extension().is_none_or(|e| e != "app") {
        return Err(install_error("the update holds no app"));
    }
    apple_check(&app).map_err(UpdateError::Verify)?;
    check_staged(&app, expect)?;
    guard.0 = None;
    Ok(app)
}

/// How [`swap_with`] exchanges the folders.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwapMode {
    /// `renamex_np(RENAME_SWAP)`, falling back to [`SwapMode::Renames`]
    /// where the volume cannot swap.
    Atomic,
    /// Rename the current bundle aside, the staged one into place, and
    /// back on failure.
    Renames,
}

/// Puts `staged` at `current`; the old bundle is removed after success.
/// On failure `current` is left as it was, unless putting it back failed
/// too: then the error names where the previous app is.
pub fn swap(current: &Path, staged: &Path) -> Result<(), UpdateError> {
    swap_with(current, staged, SwapMode::Atomic, &mut || {})
}

/// [`swap`] with the mode given and `midway` run just before the step that
/// puts the new bundle in place (a test seam for a failing step).
#[doc(hidden)]
pub fn swap_with(
    current: &Path,
    staged: &Path,
    mode: SwapMode,
    midway: &mut dyn FnMut(),
) -> Result<(), UpdateError> {
    let disk = |e: std::io::Error| UpdateError::Disk(e.to_string());
    if mode == SwapMode::Atomic {
        midway();
        return match rename_swap(staged, current) {
            Ok(()) => {
                // `staged` now holds the old bundle.
                std::fs::remove_dir_all(staged).ok();
                Ok(())
            }
            Err(e) if e.raw_os_error() == Some(ENOTSUP) => {
                swap_with(current, staged, SwapMode::Renames, &mut || {})
            }
            Err(e) => Err(disk(e)),
        };
    }
    let name = current
        .file_name()
        .ok_or_else(|| install_error("the bundle has no name"))?;
    let old = current.with_file_name(format!(
        "{}.old-{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    if std::fs::symlink_metadata(&old).is_ok() {
        return Err(install_error(format!("{} is in the way", old.display())));
    }
    std::fs::rename(current, &old).map_err(disk)?;
    midway();
    if let Err(e) = std::fs::rename(staged, current) {
        if let Err(back) = std::fs::rename(&old, current) {
            log::error!("update: the old bundle is at {} ({back})", old.display());
            return Err(install_error(format!(
                "the update couldn't be put in place ({e}) and the previous app couldn't be moved back ({back}). The previous app is at {}, the new one at {}",
                old.display(),
                staged.display()
            )));
        }
        return Err(disk(e));
    }
    std::fs::remove_dir_all(&old).ok();
    Ok(())
}

const ENOTSUP: i32 = 45;

/// Exchanges `a` and `b` in one step (`renamex_np` with `RENAME_SWAP`).
fn rename_swap(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn renamex_np(
            from: *const std::ffi::c_char,
            to: *const std::ffi::c_char,
            flags: std::ffi::c_uint,
        ) -> std::ffi::c_int;
    }
    const RENAME_SWAP: std::ffi::c_uint = 0x2;
    let c = |p: &Path| {
        std::ffi::CString::new(p.as_os_str().as_bytes())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))
    };
    let (a, b) = (c(a)?, c(b)?);
    // SAFETY: both paths are NUL-terminated and outlive the call.
    let rc = unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_SWAP) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Ends every pane's process tree in every window, after saving the
/// sessions, the scrollback and the settings exactly as Quit does
/// ([`crate::save_for_exit`]). The session is then sealed: nothing the
/// ended panes or a close before the restart cause replaces it.
pub fn sweep(cx: &mut App) {
    crate::save_for_exit(cx);
    crate::session::book::SessionSaver::seal(cx);
    crate::host::kill_all_panes(cx);
}

/// The new bundle is in place: sweep, then restart into it.
pub fn restart_into(cx: &mut App, bundle: PathBuf) {
    sweep(cx);
    cx.set_restart_path(bundle);
    cx.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the staged app says about itself is checked too, not only the
    /// manifest.
    #[test]
    fn a_staged_app_the_channel_may_not_bring_is_refused() {
        let root = std::env::temp_dir().join(format!("kimbo-staged-{}", std::process::id()));
        let check = |version: &str, channel, allow_downgrade| {
            let app = root.join(format!("{version}.app"));
            std::fs::create_dir_all(app.join("Contents")).unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!(
                    "<plist><dict><key>CFBundleShortVersionString</key><string>{version}</string>\
                     <key>CFBundleIdentifier</key><string>com.kimbo.terminal</string></dict></plist>"
                ),
            )
            .unwrap();
            check_staged(
                &app,
                &Expect {
                    version: version.into(),
                    current: "2.1.1".into(),
                    channel,
                    allow_downgrade,
                    bundle_id: "com.kimbo.terminal".into(),
                },
            )
        };
        assert_eq!(check("2.0.1", Channel::Stable, true), Ok(()));
        assert_eq!(check("2.1.2-unstable.1", Channel::Unstable, false), Ok(()));
        assert_eq!(
            check("1.2.8", Channel::Stable, true),
            Err(install_error("version 1.2.8 is older than 2.0.0"))
        );
        assert_eq!(
            check("2.1.2-unstable.1", Channel::Stable, false),
            Err(install_error(
                "version 2.1.2-unstable.1 is not a stable release"
            ))
        );
        std::fs::remove_dir_all(&root).ok();
    }
}
