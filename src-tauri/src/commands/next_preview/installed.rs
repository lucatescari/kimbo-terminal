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

/// The copy to use: never one on a mounted volume, in the Trash or in a
/// `target/` build folder. /Applications wins, then ~/Applications, then
/// whatever Launch Services listed first.
fn pick_installed(paths: Vec<PathBuf>) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    pick_installed_from(paths, Path::new("/"), home.as_deref())
}

fn pick_installed_from(paths: Vec<PathBuf>, root: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let usable = |p: &PathBuf| {
        !p.starts_with("/Volumes")
            && !p.components().any(|c| {
                let c = c.as_os_str();
                c == ".Trash" || c == "target"
            })
            && p.join("Contents/Info.plist").is_file()
    };
    let rank = |p: &PathBuf| {
        if p.starts_with(root.join("Applications")) {
            0
        } else if home.is_some_and(|h| p.starts_with(h.join("Applications"))) {
            1
        } else {
            2
        }
    };
    paths
        .into_iter()
        .filter(usable)
        .enumerate()
        .min_by_key(|(i, p)| (rank(p), *i))
        .map(|(_, p)| p)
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

    fn bundle(root: &Path, rel: &str) -> PathBuf {
        let app = root.join(rel);
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), b"x").unwrap();
        app
    }

    #[test]
    fn skips_trash_and_build_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let trash = bundle(tmp.path(), "Users/me/.Trash/Kimbo Next.app");
        let built = bundle(
            tmp.path(),
            "src/kimbo-next/target/release/bundle/Kimbo Next.app",
        );
        let real = bundle(tmp.path(), "Users/me/Downloads/Kimbo Next.app");
        assert_eq!(
            pick_installed(vec![trash.clone(), built.clone(), real.clone()]),
            Some(real)
        );
        assert_eq!(pick_installed(vec![trash, built]), None);
    }

    #[test]
    fn prefers_applications_then_home_applications() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("Users/me");
        let other = bundle(tmp.path(), "Users/me/Downloads/Kimbo Next.app");
        let home_apps = bundle(&home, "Applications/Kimbo Next.app");
        let system = bundle(tmp.path(), "Applications/Kimbo Next.app");
        let pick = |paths: Vec<PathBuf>| pick_installed_from(paths, tmp.path(), Some(&home));
        assert_eq!(
            pick(vec![other.clone(), home_apps.clone(), system.clone()]),
            Some(system)
        );
        assert_eq!(
            pick(vec![other.clone(), home_apps.clone()]),
            Some(home_apps)
        );
        assert_eq!(pick(vec![other.clone()]), Some(other));
    }
}
