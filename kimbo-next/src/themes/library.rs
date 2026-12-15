//! The installed themes: the built-ins, Kimbo Next's own `themes/` and
//! today's (read only). Importing and installing write to the own folder
//! only, through [`DataPaths`]; uninstalling removes own files only, never
//! a built-in and never a file in today's folder.

use std::path::Path;

use gpui::{App, Global};
use kimbo_config::look::{Base, LookTheme, Origin, ThemeEntry};

use super::builtin::{builtin, is_builtin, BUILTIN_SLUGS};
use super::preview::PreviewColors;
use crate::data::{theme_slug, DataPaths, ImportError, THEMES_DIR};
use crate::look;

/// One card of the installed grid.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledTheme {
    pub slug: String,
    pub name: String,
    pub base: Base,
    pub author: Option<String>,
    pub version: Option<String>,
    pub origin: Origin,
    pub preview: PreviewColors,
    /// An own file: the card offers to uninstall it.
    pub removable: bool,
}

/// Why a theme was not uninstalled.
#[derive(Debug)]
pub enum UninstallError {
    Builtin,
    /// The theme lives in today's Kimbo folder, which Kimbo Next only reads.
    NotOwn,
    Missing,
    Io(std::io::Error),
}

impl std::fmt::Display for UninstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UninstallError::Builtin => write!(f, "Built-in themes cannot be removed."),
            UninstallError::NotOwn => write!(
                f,
                "This theme belongs to Kimbo. Remove it there to remove it here."
            ),
            UninstallError::Missing => write!(f, "This theme is not installed."),
            UninstallError::Io(e) => write!(f, "Could not remove the theme: {e}"),
        }
    }
}

impl std::error::Error for UninstallError {}

/// The installed themes, a gpui global. Views observe it with
/// `cx.observe_global::<ThemeLibrary>`; every change also redraws every
/// window.
pub struct ThemeLibrary {
    data: Option<DataPaths>,
    installed: Vec<InstalledTheme>,
}

impl Global for ThemeLibrary {}

/// The card of a loaded theme.
pub fn installed_of(t: LookTheme) -> InstalledTheme {
    let removable = matches!(t.origin, Origin::Own(_)) && !is_builtin(&t.slug);
    let some = |s: String| (!s.is_empty()).then_some(s);
    InstalledTheme {
        preview: PreviewColors::of(&t),
        slug: t.slug,
        name: t.name,
        base: t.base,
        author: some(t.author),
        version: some(t.version),
        origin: t.origin,
        removable,
    }
}

/// Built-ins first in [`BUILTIN_SLUGS`] order, then the rest by name (case
/// insensitive). A slug in both folders shows once, the own one.
fn scan(data: Option<&DataPaths>) -> Vec<InstalledTheme> {
    let Some(data) = data else {
        return BUILTIN_SLUGS
            .iter()
            .filter_map(|slug| builtin(slug))
            .map(installed_of)
            .collect();
    };
    let dirs = data.theme_dirs();
    // `list` gives each slug once, the one `load` finds (own before
    // today's), with the built-ins first.
    let mut all: Vec<InstalledTheme> = super::list(&dirs)
        .into_iter()
        .map(|e| installed_of(super::load(&e.slug, &dirs)))
        .collect();
    let split = all
        .iter()
        .take_while(|t| is_builtin(&t.slug))
        .count()
        .min(BUILTIN_SLUGS.len());
    all[split..].sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.slug.cmp(&b.slug))
    });
    all
}

impl ThemeLibrary {
    /// Installs the library over `data` and gives the look its theme list.
    pub fn init(cx: &mut App, data: DataPaths) {
        Self::install(cx, Some(data));
    }

    /// The built-ins only, nothing on disk read (tests, `--bench`). Kept
    /// when a library is installed already.
    pub fn init_builtin(cx: &mut App) {
        if !cx.has_global::<ThemeLibrary>() {
            Self::install(cx, None);
        }
    }

    fn install(cx: &mut App, data: Option<DataPaths>) {
        let installed = scan(data.as_ref());
        cx.set_global(ThemeLibrary { data, installed });
        Self::sync_look(cx);
    }

    fn sync_look(cx: &mut App) {
        if !cx.has_global::<look::Look>() {
            return;
        }
        let themes: Vec<ThemeEntry> = Self::installed(cx)
            .iter()
            .map(|t| ThemeEntry {
                slug: t.slug.clone(),
                name: t.name.clone(),
                base: t.base,
                origin: t.origin.clone(),
            })
            .collect();
        cx.global_mut::<look::Look>().themes = themes;
        cx.refresh_windows();
    }

    /// The installed themes; empty before [`ThemeLibrary::init`].
    pub fn installed(cx: &App) -> &[InstalledTheme] {
        cx.try_global::<ThemeLibrary>()
            .map_or(&[], |l| l.installed.as_slice())
    }

    fn data(cx: &App) -> Option<DataPaths> {
        cx.try_global::<ThemeLibrary>()?.data.clone()
    }

    /// Rescans the folders, updates the look's theme list, notifies the
    /// observers and redraws every window.
    pub fn reload(cx: &mut App) {
        let data = Self::data(cx);
        Self::install(cx, data);
    }

    /// Copies the theme file at `path` into the own `themes/` and returns
    /// its slug ([`DataPaths::import_theme`]).
    pub fn import(cx: &mut App, path: &Path) -> Result<String, ImportError> {
        let data = Self::data(cx).ok_or_else(no_folder)?;
        let slug = data.import_theme(path)?;
        Self::reload(cx);
        Ok(slug)
    }

    /// Writes `bytes` as the own theme `slug`, with the checks of
    /// [`ThemeLibrary::import`] (the gallery's install).
    pub fn install_bytes(cx: &mut App, slug: &str, bytes: &[u8]) -> Result<(), ImportError> {
        let data = Self::data(cx).ok_or_else(no_folder)?;
        data.install_theme_bytes(slug, bytes)?;
        Self::reload(cx);
        Ok(())
    }

    /// Removes the own theme `slug`. The file goes first; only once it is
    /// gone does an active theme switch to Kimbo Dark (through the
    /// settings).
    pub fn uninstall(cx: &mut App, slug: &str) -> Result<(), UninstallError> {
        if is_builtin(slug) {
            return Err(UninstallError::Builtin);
        }
        // Only a slug the scan listed: never a path from the caller.
        if theme_slug(slug).as_deref() != Some(slug) {
            return Err(UninstallError::Missing);
        }
        let origin = Self::installed(cx)
            .iter()
            .find(|t| t.slug == slug)
            .map(|t| t.origin.clone())
            .ok_or(UninstallError::Missing)?;
        match origin {
            Origin::Own(_) => {}
            Origin::Builtin => return Err(UninstallError::Builtin),
            Origin::KimboLegacy(_) | Origin::KimboNew(_) => return Err(UninstallError::NotOwn),
        }
        let data = Self::data(cx).ok_or(UninstallError::Missing)?;
        // The file first: a remove that fails leaves the theme in use.
        data.remove_own(&format!("{THEMES_DIR}/{slug}.json"))
            .map_err(UninstallError::Io)?;
        if crate::settings::current(cx).config.theme.name == slug {
            crate::settings::update(cx, |s| s.config.theme.name = "kimbo-dark".into());
        }
        if look::current(cx).theme.slug == slug {
            look::set_theme(cx, builtin("kimbo-dark").expect("kimbo-dark is built in"));
        }
        Self::reload(cx);
        Ok(())
    }
}

fn no_folder() -> ImportError {
    ImportError::Io(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "there is no data folder to save themes in",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings;
    use gpui::TestAppContext;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn temp(tag: &str) -> TempDir {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-library-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn theme_file(dir: &Path, slug: &str, name: &str) {
        fs::create_dir_all(dir).unwrap();
        let body = format!(
            r##"{{"name":"{name}","base":"dark","author":"me","tokens":{{"bg":"#102030"}}}}"##
        );
        fs::write(dir.join(format!("{slug}.json")), body).unwrap();
    }

    fn setup(cx: &mut TestAppContext, home: &Path) -> DataPaths {
        let data = DataPaths::from_home(home);
        let d = data.clone();
        cx.update(|cx| {
            crate::init(cx);
            settings::store::install(cx, Some(d.clone()));
            ThemeLibrary::init(cx, d);
        });
        data
    }

    fn slugs(cx: &mut TestAppContext) -> Vec<String> {
        cx.read(|cx| {
            ThemeLibrary::installed(cx)
                .iter()
                .map(|t| t.slug.clone())
                .collect()
        })
    }

    #[gpui::test]
    fn installed_lists_builtins_then_by_name(cx: &mut TestAppContext) {
        let t = temp("list");
        let data = DataPaths::from_home(&t.0);
        let own = data.own().join(THEMES_DIR);
        let legacy = data.legacy().join(THEMES_DIR);
        theme_file(&own, "zeta", "Zeta");
        theme_file(&own, "alpha", "alpha own");
        theme_file(&legacy, "alpha", "Alpha legacy");
        theme_file(&legacy, "beta", "Beta");
        setup(cx, &t.0);
        let mut want: Vec<String> = BUILTIN_SLUGS.iter().map(|s| s.to_string()).collect();
        want.extend(["alpha", "beta", "zeta"].map(String::from));
        assert_eq!(slugs(cx), want);
        cx.read(|cx| {
            let all = ThemeLibrary::installed(cx);
            let alpha = &all[4];
            assert_eq!(alpha.name, "alpha own");
            assert!(matches!(alpha.origin, Origin::Own(_)));
            assert!(alpha.removable);
            assert_eq!(alpha.author.as_deref(), Some("me"));
            assert!(!all[5].removable, "today's folder is read only");
            assert!(all[..4].iter().all(|t| !t.removable));
            // The look cycles through the same list.
            let look: Vec<_> = look::current(cx)
                .themes
                .iter()
                .map(|e| e.slug.clone())
                .collect();
            assert_eq!(look, all.iter().map(|t| t.slug.clone()).collect::<Vec<_>>());
        });
    }

    #[gpui::test]
    fn import_and_reload_notify_observers(cx: &mut TestAppContext) {
        let t = temp("import");
        setup(cx, &t.0);
        let src = t.0.join("Night Sky.json");
        fs::write(
            &src,
            r##"{"name":"Night Sky","base":"dark","tokens":{"bg":"#000010"}}"##,
        )
        .unwrap();
        let seen = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = seen.clone();
        let _sub = cx.update(|cx| {
            cx.observe_global::<ThemeLibrary>(move |_| counter.set(counter.get() + 1))
        });
        let slug = cx.update(|cx| ThemeLibrary::import(cx, &src)).unwrap();
        assert_eq!(slug, "night-sky");
        assert!(seen.get() >= 1);
        assert!(slugs(cx).contains(&"night-sky".to_string()));
        let err = cx
            .update(|cx| ThemeLibrary::install_bytes(cx, "kimbo-light", b"{}"))
            .unwrap_err();
        assert!(matches!(err, ImportError::Builtin(_)));
    }

    #[gpui::test]
    fn uninstall_refuses_todays_folder(cx: &mut TestAppContext) {
        let t = temp("legacy");
        let data = DataPaths::from_home(&t.0);
        let legacy = data.legacy().join(THEMES_DIR);
        theme_file(&legacy, "old", "Old");
        let before = fs::read(legacy.join("old.json")).unwrap();
        setup(cx, &t.0);
        let r = cx.update(|cx| ThemeLibrary::uninstall(cx, "old"));
        assert!(matches!(r, Err(UninstallError::NotOwn)), "{r:?}");
        assert_eq!(fs::read(legacy.join("old.json")).unwrap(), before);
        for slug in BUILTIN_SLUGS {
            let r = cx.update(|cx| ThemeLibrary::uninstall(cx, slug));
            assert!(matches!(r, Err(UninstallError::Builtin)), "{slug}: {r:?}");
        }
        for slug in ["nope", "../kimbo/themes/old", "/etc/hosts", ".."] {
            let r = cx.update(|cx| ThemeLibrary::uninstall(cx, slug));
            assert!(matches!(r, Err(UninstallError::Missing)), "{slug}: {r:?}");
        }
        assert_eq!(fs::read(legacy.join("old.json")).unwrap(), before);
        assert!(slugs(cx).contains(&"old".to_string()));
    }

    #[gpui::test]
    fn uninstall_refuses_an_own_file_that_links_out(cx: &mut TestAppContext) {
        let t = temp("link");
        let data = DataPaths::from_home(&t.0);
        let legacy = data.legacy().join(THEMES_DIR);
        theme_file(&legacy, "linked", "Linked");
        let own = data.own().join(THEMES_DIR);
        fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(legacy.join("linked.json"), own.join("linked.json")).unwrap();
        setup(cx, &t.0);
        let r = cx.update(|cx| ThemeLibrary::uninstall(cx, "linked"));
        assert!(matches!(r, Err(UninstallError::Io(_))), "{r:?}");
        assert!(legacy.join("linked.json").exists());
        assert!(fs::symlink_metadata(own.join("linked.json")).is_ok());
    }

    #[gpui::test]
    fn uninstall_refuses_a_symlinked_themes_folder(cx: &mut TestAppContext) {
        let t = temp("linkdir");
        let data = DataPaths::from_home(&t.0);
        let elsewhere = t.0.join("elsewhere");
        theme_file(&elsewhere, "moss", "Moss");
        fs::create_dir_all(data.own()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, data.own().join(THEMES_DIR)).unwrap();
        setup(cx, &t.0);
        assert!(
            slugs(cx).contains(&"moss".to_string()),
            "listed through the link"
        );
        let r = cx.update(|cx| ThemeLibrary::uninstall(cx, "moss"));
        assert!(matches!(r, Err(UninstallError::Io(_))), "{r:?}");
        assert!(elsewhere.join("moss.json").exists(), "the file stays");
        assert!(slugs(cx).contains(&"moss".to_string()));
    }

    #[gpui::test]
    fn a_failed_uninstall_keeps_the_active_theme(cx: &mut TestAppContext) {
        let t = temp("activelink");
        let data = DataPaths::from_home(&t.0);
        let legacy = data.legacy().join(THEMES_DIR);
        theme_file(&legacy, "linked", "Linked");
        let own = data.own().join(THEMES_DIR);
        fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(legacy.join("linked.json"), own.join("linked.json")).unwrap();
        fs::write(
            data.own().join("config.toml"),
            "[theme]\nname = \"linked\"\n",
        )
        .unwrap();
        setup(cx, &t.0);
        cx.read(|cx| assert_eq!(look::current(cx).theme.slug, "linked"));
        let r = cx.update(|cx| ThemeLibrary::uninstall(cx, "linked"));
        assert!(matches!(r, Err(UninstallError::Io(_))), "{r:?}");
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(settings::current(cx).config.theme.name, "linked");
            assert_eq!(look::current(cx).theme.slug, "linked");
        });
    }

    #[gpui::test]
    fn uninstalling_the_active_theme_switches_after_the_remove(cx: &mut TestAppContext) {
        let t = temp("active");
        let data = DataPaths::from_home(&t.0);
        let own_themes = data.own().join(THEMES_DIR);
        theme_file(&own_themes, "forest", "Forest");
        fs::write(
            data.own().join("config.toml"),
            "[theme]\nname = \"forest\"\n",
        )
        .unwrap();
        setup(cx, &t.0);
        cx.read(|cx| {
            assert_eq!(settings::current(cx).config.theme.name, "forest");
            assert_eq!(look::current(cx).theme.slug, "forest");
        });
        cx.update(|cx| ThemeLibrary::uninstall(cx, "forest"))
            .unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(settings::current(cx).config.theme.name, "kimbo-dark");
            assert_eq!(look::current(cx).theme.slug, "kimbo-dark");
            assert!(!look::current(cx).themes.iter().any(|e| e.slug == "forest"));
        });
        assert!(!own_themes.join("forest.json").exists());
        assert!(!slugs(cx).contains(&"forest".to_string()));
    }
}
