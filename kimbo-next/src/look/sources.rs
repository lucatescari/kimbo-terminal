//! Where the look is read from: kimbo-next's own folder, then today's
//! Kimbo folder (read only, never written), then the built-ins. The folders
//! come from [`DataPaths`], the one place that names them.

use crate::themes::{list, load};
use kimbo_config::look::read_layered;

use super::Look;
use crate::data::{DataPaths, CONFIG_FILE};

/// `rel` from one of the two folders as text; a read error is logged and
/// counts as no file.
fn read_config(which: &str, read: std::io::Result<Option<Vec<u8>>>) -> Option<String> {
    match read {
        Ok(bytes) => bytes.and_then(|b| match String::from_utf8(b) {
            Ok(text) => Some(text),
            Err(error) => {
                log::warn!("{which} {CONFIG_FILE} is not UTF-8: {error}");
                None
            }
        }),
        Err(error) => {
            log::warn!("could not read {which} {CONFIG_FILE}: {error}");
            None
        }
    }
}

/// The look the settings in `data`'s two folders give: each `config.toml`
/// read (never written, never created), layered own over today's, and the
/// configured theme looked up in own `themes/`, then today's `themes/`,
/// then the built-ins (Kimbo Dark when it is nowhere). Opacity starts at
/// 1.0.
pub fn load_look(data: &DataPaths) -> Look {
    let own = read_config("own", data.read_own(CONFIG_FILE));
    let kimbo = read_config("today's", data.read_legacy(CONFIG_FILE));
    let settings = read_layered(own.as_deref(), kimbo.as_deref());
    let dirs = data.theme_dirs();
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
    use std::path::{Path, PathBuf};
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

        let look = load_look(&DataPaths::new(root.join("kimbo"), own.clone()));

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
        let look = load_look(&DataPaths::new(root.join("kimbo"), root.join("kimbo-next")));
        assert_eq!(look.theme.slug, "kimbo-dark");
        assert_eq!(look.theme.origin, Origin::Builtin);
        fs::remove_dir_all(&root).unwrap();
    }

    /// F11: the look reads through `DataPaths`, own folder first: own
    /// `config.toml` wins per key, and a theme in own `themes/` wins over
    /// today's file of the same name. Today's files stay unchanged.
    #[test]
    fn load_look_reads_own_folder_first() {
        let root = temp_root("own-first");
        let files = kimbo_with(&root, "nord");
        let before = snapshot(&files);
        let own = root.join("kimbo-next");
        fs::create_dir_all(own.join("themes")).unwrap();
        fs::write(own.join("config.toml"), "[theme]\nname = \"ocean\"\n").unwrap();
        let own_ocean = own.join("themes").join("ocean.json");
        fs::write(
            &own_ocean,
            r##"{"name":"Own Ocean","type":"dark","colors":{"terminal.background":"#102030","terminal.foreground":"#E0E0E0"}}"##,
        )
        .unwrap();

        let look = load_look(&DataPaths::new(root.join("kimbo"), own.clone()));

        assert_eq!(look.theme.slug, "ocean", "own config.toml wins");
        assert_eq!(look.theme.name, "Own Ocean", "own themes/ wins");
        assert_eq!(look.theme.origin, Origin::Own(own_ocean));
        assert_eq!(snapshot(&files), before, "today's files were changed");
        fs::remove_dir_all(&root).unwrap();
    }
}
