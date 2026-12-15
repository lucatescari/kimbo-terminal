//! Finding an installed Kimbo Next and reading its version.

use std::path::{Path, PathBuf};

pub const BUNDLE_ID: &str = "com.kimbo.terminal.next";

/// Where Launch Services knows Kimbo Next to be installed. Copies on a
/// mounted volume are skipped: once the DMG is open, Launch Services also
/// knows the app inside it, and that copy is not installed yet.
/// NSWorkspace is not main-thread-only, so this runs on the async runtime.
#[cfg(target_os = "macos")]
pub fn installed_app() -> Option<PathBuf> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    objc2::rc::autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let urls =
            workspace.URLsForApplicationsWithBundleIdentifier(&NSString::from_str(BUNDLE_ID));
        let paths: Vec<PathBuf> = urls
            .iter()
            .filter_map(|url| url.path().map(|p| PathBuf::from(p.to_string())))
            .collect();
        pick_installed(paths)
    })
}

#[cfg(not(target_os = "macos"))]
pub fn installed_app() -> Option<PathBuf> {
    None
}

fn pick_installed(paths: Vec<PathBuf>) -> Option<PathBuf> {
    paths
        .into_iter()
        .find(|p| !p.starts_with("/Volumes") && p.join("Contents/Info.plist").is_file())
}

/// `CFBundleShortVersionString` from the bundle's Info.plist.
pub fn version_at(app: &Path) -> Option<String> {
    let value = plist::Value::from_file(app.join("Contents/Info.plist")).ok()?;
    value
        .as_dictionary()?
        .get("CFBundleShortVersionString")?
        .as_string()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_copies_on_mounted_volumes_and_missing_bundles() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("Kimbo Next.app");
        std::fs::create_dir_all(real.join("Contents")).unwrap();
        std::fs::write(real.join("Contents/Info.plist"), b"x").unwrap();
        let gone = tmp.path().join("Gone.app");
        let mounted = PathBuf::from("/Volumes/Kimbo Next/Kimbo Next.app");
        assert_eq!(
            pick_installed(vec![mounted.clone(), gone, real.clone()]),
            Some(real)
        );
        assert_eq!(pick_installed(vec![mounted]), None);
    }
}
