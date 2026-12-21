//! Where the look is read from: Kimbo's data folder (read only here),
//! then the built-ins. The folders
//! come from [`crate::data::DataPaths`], the one place that names them; the
//! settings come from the settings model ([`look_for`]).

use kimbo_config::look::{Corner, LookTheme, MascotSettings, TerminalFont};

use crate::data::DataPaths;
use crate::look::Look;
use crate::settings::model::Settings;
use crate::themes::builtin::builtin;
use crate::themes::{list, load};

/// The theme `slug` from the data folder's `themes/`, then the
/// built-ins (Kimbo Dark when it is nowhere). Without folders, the
/// built-ins only.
pub(crate) fn theme_for(slug: &str, data: Option<&DataPaths>) -> LookTheme {
    match data {
        Some(data) => load(slug, &data.theme_dirs()),
        None => builtin(slug)
            .or_else(|| builtin("kimbo-dark"))
            .expect("kimbo-dark is built in"),
    }
}

pub(crate) fn font_of(settings: &Settings) -> TerminalFont {
    let f = &settings.config.font;
    TerminalFont {
        family: f.family.clone(),
        size: f.size as f32,
        line_height: f.line_height as f32,
    }
}

pub(crate) fn mascot_of(settings: &Settings) -> MascotSettings {
    MascotSettings {
        enabled: settings.config.kimbo.enabled,
        corner: Corner::parse(&settings.config.kimbo.corner),
    }
}

pub(crate) fn opacity_of(settings: &Settings) -> f32 {
    f32::from(settings.prefs.background_opacity) / 100.0
}

/// The look `settings` give: the configured theme ([`theme_for`]), the
/// theme list of the folders (the built-ins without), the font, the mascot
/// and the window opacity from the prefs.
pub fn look_for(settings: &Settings, data: Option<&DataPaths>) -> Look {
    let (themes, dirs) = match data {
        Some(data) => {
            let dirs = data.theme_dirs();
            (list(&dirs), Some(dirs))
        }
        None => (Look::builtin_default().themes, None),
    };
    Look {
        theme: theme_for(&settings.config.theme.name, data),
        opacity: opacity_of(settings),
        font: font_of(settings),
        mascot: mascot_of(settings),
        themes,
        dirs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::DataPaths;
    use kimbo_config::look::Origin;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    /// The look the settings in `data`'s folders give.
    fn load_look(data: &DataPaths) -> crate::look::Look {
        look_for(&crate::settings::model::load(data).settings, Some(data))
    }

    /// A fresh, empty temporary folder for one test.
    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kimbo-sources-{}-{tag}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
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
    fn load_look_reads_the_folder_read_only() {
        let root = temp_root("read-only");
        let files = kimbo_with(&root, "ocean");
        let before = snapshot(&files);

        let look = load_look(&DataPaths::new(root.join("kimbo")));

        assert_eq!(look.theme.slug, "ocean");
        assert_eq!(
            look.theme.origin,
            Origin::Own(root.join("kimbo").join("themes").join("ocean.json"))
        );
        assert!(look.themes.iter().any(|e| e.slug == "ocean"));
        assert_eq!(snapshot(&files), before, "the files were changed");
        let names: Vec<_> = fs::read_dir(root.join("kimbo").join("themes"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["ocean.json"], "a file was added to themes/");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn configured_missing_theme_is_kimbo_dark() {
        let root = temp_root("missing");
        kimbo_with(&root, "gone");
        let look = load_look(&DataPaths::new(root.join("kimbo")));
        assert_eq!(look.theme.slug, "kimbo-dark");
        assert_eq!(look.theme.origin, Origin::Builtin);
        fs::remove_dir_all(&root).unwrap();
    }

    struct ApplyTempDir(PathBuf);
    impl Drop for ApplyTempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }
    fn apply_temp(tag: &str) -> ApplyTempDir {
        let dir = std::env::temp_dir().join(format!("kimbo-apply-{}-{tag}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        ApplyTempDir(dir)
    }

    /// The classic pair resolves with and without folders; Kimbo Dark and
    /// Light are kimbo-config's built-ins as before; an unknown slug still
    /// falls back to Kimbo Dark.
    #[test]
    fn theme_for_knows_the_classic_pair_and_keeps_the_first_two() {
        let t = apply_temp("theme-for");
        let data = DataPaths::new(t.0.join("kimbo"));
        for d in [None, Some(&data)] {
            for slug in ["kimbo-dark", "kimbo-light"] {
                assert_eq!(
                    theme_for(slug, d),
                    kimbo_config::look::builtin(slug).unwrap(),
                    "{slug} with folders: {}",
                    d.is_some()
                );
            }
            for slug in ["kimbo-classic-dark", "kimbo-classic-light"] {
                assert_eq!(theme_for(slug, d).slug, slug);
            }
            assert_eq!(theme_for("nope", d).slug, "kimbo-dark");
        }
    }

    /// The theme list look_for gives (with folders) holds the classic pair
    /// after the first two, as the built-in list does without folders.
    #[test]
    fn look_for_lists_the_classic_pair() {
        let t = apply_temp("look-for");
        let data = DataPaths::new(t.0.join("kimbo"));
        let settings = Settings::defaults();
        for d in [None, Some(&data)] {
            let slugs: Vec<_> = look_for(&settings, d)
                .themes
                .into_iter()
                .map(|e| e.slug)
                .collect();
            assert_eq!(slugs, crate::themes::builtin::BUILTIN_SLUGS);
        }
    }
}
