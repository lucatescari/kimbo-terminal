//! Where the look is read from: kimbo-next's own folder, then today's
//! Kimbo folder (read only, never written), then the built-ins.

use std::path::{Path, PathBuf};

use kimbo_config::look::{list, load, read_layered, ThemeDirs};

use super::Look;

/// `$HOME/Library/Application Support/kimbo-next` (kimbo-next's own data)
/// and `$HOME/Library/Application Support/kimbo` (today's Kimbo, read only).
///
/// `None` when HOME is unset or empty: nothing is read and the app runs
/// with the built-in look.
///
/// The only place 1c names a data folder. It switches to the try-kimbo-next
/// lane's `DataPaths` once both are merged.
pub(crate) fn data_roots() -> Option<(PathBuf, PathBuf)> {
    data_roots_in(std::env::var_os("HOME"))
}

/// [`data_roots`] for `home`; `None` (the built-in look) when HOME is
/// unset or empty.
fn data_roots_in(home: Option<std::ffi::OsString>) -> Option<(PathBuf, PathBuf)> {
    let home = PathBuf::from(home.filter(|h| !h.is_empty())?);
    let support = home.join("Library").join("Application Support");
    Some((support.join("kimbo-next"), support.join("kimbo")))
}

fn read_config(root: &Path) -> Option<String> {
    let path = root.join("config.toml");
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            log::warn!("could not read {}: {error}", path.display());
            None
        }
    }
}

/// The look the settings in the two folders give: each `config.toml` read
/// (never written, never created), layered, and the configured theme
/// looked up in `own_root/themes`, then `kimbo_root/themes`, then the
/// built-ins (Kimbo Dark when it is nowhere). Opacity starts at 1.0.
pub fn load_look(own_root: &Path, kimbo_root: &Path) -> Look {
    let own = read_config(own_root);
    let kimbo = read_config(kimbo_root);
    let settings = read_layered(own.as_deref(), kimbo.as_deref());
    let dirs = ThemeDirs {
        own: own_root.join("themes"),
        kimbo: Some(kimbo_root.join("themes")),
    };
    Look {
        theme: load(&settings.theme, &dirs),
        opacity: 1.0,
        font: settings.font,
        mascot: settings.mascot,
        themes: list(&dirs),
        dirs: Some(dirs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kimbo_config::look::Origin;
    use std::fs;
    use std::time::SystemTime;

    /// A fresh, empty temporary folder for one test.
    fn temp_root(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-sources-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn snapshot(paths: &[PathBuf]) -> Vec<(Vec<u8>, SystemTime)> {
        paths
            .iter()
            .map(|p| {
                (
                    fs::read(p).unwrap(),
                    fs::metadata(p).unwrap().modified().unwrap(),
                )
            })
            .collect()
    }

    fn kimbo_with(root: &Path, theme: &str) -> Vec<PathBuf> {
        let kimbo = root.join("kimbo");
        fs::create_dir_all(kimbo.join("themes")).unwrap();
        let config = kimbo.join("config.toml");
        fs::write(&config, format!("[theme]\nname = \"{theme}\"\n")).unwrap();
        let ocean = kimbo.join("themes").join("ocean.json");
        fs::write(
            &ocean,
            r##"{"name":"Ocean","type":"dark","colors":{"terminal.background":"#0B1D2A","terminal.foreground":"#D8E6F0"}}"##,
        )
        .unwrap();
        vec![config, ocean]
    }

    #[test]
    fn load_look_reads_both_roots_read_only() {
        let root = temp_root("read-only");
        let files = kimbo_with(&root, "ocean");
        let before = snapshot(&files);
        let own = root.join("kimbo-next");

        let look = load_look(&own, &root.join("kimbo"));

        assert_eq!(look.theme.slug, "ocean");
        assert_eq!(
            look.theme.origin,
            Origin::KimboLegacy(root.join("kimbo").join("themes").join("ocean.json"))
        );
        assert!(look.themes.iter().any(|e| e.slug == "ocean"));
        assert!(!own.exists(), "the own folder was created");
        assert_eq!(snapshot(&files), before, "today's files were changed");
        let names: Vec<_> = fs::read_dir(root.join("kimbo").join("themes"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["ocean.json"], "a file was added to today's themes");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn configured_missing_theme_is_kimbo_dark() {
        let root = temp_root("missing");
        kimbo_with(&root, "gone");
        let look = load_look(&root.join("kimbo-next"), &root.join("kimbo"));
        assert_eq!(look.theme.slug, "kimbo-dark");
        assert_eq!(look.theme.origin, Origin::Builtin);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn data_roots_are_the_two_application_support_folders() {
        let (own, kimbo) =
            data_roots_in(Some("/Users/someone".into())).expect("a HOME gives folders");
        assert_eq!(
            own,
            Path::new("/Users/someone/Library/Application Support/kimbo-next")
        );
        assert_eq!(
            kimbo,
            Path::new("/Users/someone/Library/Application Support/kimbo")
        );
    }

    /// Without a HOME there are no folders to read, so the look is the
    /// built-in one; an empty HOME would otherwise point at folders
    /// relative to wherever the app was started.
    #[test]
    fn no_home_means_no_folders() {
        assert_eq!(data_roots_in(None), None);
        assert_eq!(data_roots_in(Some("".into())), None);
    }
}
