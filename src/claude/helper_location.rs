//! Where the helpers Claude's hooks run are, and whether they stay there. A
//! mounted disk image goes when it is ejected, and another image can take
//! its place; macOS runs a copy it does not trust yet from a random folder.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Global};

use super::claude_install::NOTIFY_SIDECAR;
use crate::cli::transient_location;
use crate::notice::{self, Toast};

const TOAST_DURATION: Duration = Duration::from_secs(12);

/// The folder of the bundled helpers: `Contents/MacOS` of the running
/// bundle, else the executable's folder (a dev build).
pub(super) fn sidecar_dir(cx: &App) -> Option<PathBuf> {
    cx.path_for_auxiliary_executable(NOTIFY_SIDECAR)
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        })
}

/// Kimbo's helpers are in a copy (this bundle) that goes away.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TemporaryCopy(PathBuf);

impl std::fmt::Display for TemporaryCopy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Move Kimbo to Applications first. It runs from {}.",
            self.0.display()
        )
    }
}

impl std::error::Error for TemporaryCopy {}

/// Refuses the helper `helper` in a disk image or a translocated copy. One
/// on an external drive passes, unlike for the command line link. Blocks on
/// the disk.
pub(super) fn check(helper: &Path) -> Result<(), TemporaryCopy> {
    refuse(helper, on_writable_volume)
}

fn refuse(helper: &Path, writable: impl Fn(&Path) -> bool) -> Result<(), TemporaryCopy> {
    let Some(bundle) = transient_location(helper) else {
        return Ok(());
    };
    // Kimbo's disk image mounts read-only, a drive that apps are installed
    // on does not.
    if helper.starts_with("/Volumes") && writable(helper) {
        return Ok(());
    }
    Err(TemporaryCopy(bundle))
}

/// Whether `path` is on a volume mounted for writing; `false` when that
/// cannot be told.
fn on_writable_volume(path: &Path) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut volume = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `path` is a NUL-terminated string and `volume` has room for the
    // struct; both outlive the call.
    if unsafe { libc::statfs(path.as_ptr(), volume.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: `statfs` returned 0, so it filled `volume` in.
    let flags = unsafe { volume.assume_init() }.f_flags;
    flags & libc::MNT_RDONLY as u32 == 0
}

struct Told;

impl Global for Told {}

/// Whether `error` is a [`TemporaryCopy`]. If so the user is told what to
/// do, once a run: every new Claude session tries again.
pub(super) fn tell_once(cx: &mut App, error: &anyhow::Error) -> bool {
    if !error.is::<TemporaryCopy>() {
        return false;
    }
    if !cx.has_global::<Told>() {
        cx.set_global(Told);
        notice::show(
            cx,
            Toast::info("Move Kimbo to Applications")
                .detail("Then it can show Claude's notifications and limits.")
                .duration(TOAST_DURATION),
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELPER: &str = "Kimbo.app/Contents/MacOS/kimbo-claude-notify";

    #[test]
    fn an_image_and_a_translocated_copy_are_refused_and_a_drive_is_not() {
        let refused = |dir: &str, writable: bool| {
            refuse(&Path::new(dir).join(HELPER), |_| writable)
                .err()
                .map(|TemporaryCopy(bundle)| bundle)
        };
        let image = Some(PathBuf::from("/Volumes/Kimbo/Kimbo.app"));
        assert_eq!(refused("/Volumes/Kimbo", false), image);
        assert_eq!(refused("/Volumes/My Disk/Applications", true), None);
        let copy = "/private/var/folders/x/T/AppTranslocation/1/d";
        for writable in [false, true] {
            assert_eq!(
                refused(copy, writable),
                Some(Path::new(copy).join("Kimbo.app"))
            );
            assert_eq!(refused("/Applications", writable), None);
        }
    }

    /// macOS mounts its own system volume read-only.
    #[test]
    fn a_volume_says_whether_it_can_be_written() {
        assert!(!on_writable_volume(Path::new("/System/Library")));
        assert!(on_writable_volume(&std::env::temp_dir()));
        assert!(!on_writable_volume(Path::new("/Volumes/no such volume")));
    }
}
