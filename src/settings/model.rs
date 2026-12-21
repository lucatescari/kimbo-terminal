//! Reading the settings files from Kimbo's data folder. The model itself
//! (types, parsing, normalising) is `kimbo_core::settings`, re-exported here.

use crate::data::{DataPaths, CONFIG_FILE, UI_PREFS_FILE};
pub use kimbo_core::settings::*;

/// The settings in `data`'s files; defaults for a file that is missing or
/// broken, with the reason for a broken one.
pub fn load(data: &DataPaths) -> Loaded {
    let mut out = Loaded {
        settings: Settings::defaults(),
        config_error: None,
        prefs_error: None,
        config_raw: None,
        prefs_raw: None,
    };
    match data.read(CONFIG_FILE) {
        Ok(Some(bytes)) => {
            match parse_config(&bytes) {
                Ok(config) => out.settings.config = config,
                Err(e) => out.config_error = Some(e),
            }
            out.config_raw = Some(bytes);
        }
        Ok(None) => {}
        Err(e) => out.config_error = Some(e.to_string()),
    }
    match data.read(UI_PREFS_FILE) {
        Ok(Some(bytes)) => {
            let (prefs, err) = prefs_from_json(&bytes);
            out.settings.prefs = prefs;
            out.prefs_error = err;
            out.prefs_raw = Some(bytes);
        }
        Ok(None) => {}
        Err(e) => out.prefs_error = Some(e.to_string()),
    }
    normalize(&mut out.settings.config);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kimbo_config::look::GEIST_MONO;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }
    fn setup(tag: &str) -> (TempDir, DataPaths, PathBuf) {
        let dir = std::env::temp_dir().join(format!("kimbo-model-{}-{tag}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        let own = dir.join("kimbo");
        fs::create_dir_all(&own).unwrap();
        let p = DataPaths::new(own.clone());
        (TempDir(dir), p, own)
    }

    #[test]
    fn kimbo_skin_defaults_to_classic_and_round_trips() {
        assert_eq!(UiPrefs::default().kimbo_skin, "classic");
        let (p, _) = prefs_from_json(b"{}");
        assert_eq!(p.kimbo_skin, "classic", "missing: the default");
        let (p, _) = prefs_from_json(br#"{"kimboSkin": ""}"#);
        assert_eq!(p.kimbo_skin, "classic", "empty: the default");
        // An id this build does not know is kept (a newer build may know
        // it); the mascot draws the default skin for it.
        let (p, _) = prefs_from_json(br#"{"kimboSkin": "space"}"#);
        assert_eq!(p.kimbo_skin, "space");
        assert_eq!(crate::mascot::skin::skin(&p.kimbo_skin).id, "classic");
        let (back, _) = prefs_from_json(&prefs_to_json(&p));
        assert_eq!(back.kimbo_skin, "space");
    }

    #[test]
    fn todays_files_load_as_settings() {
        let (_t, p, own) = setup("todays");
        fs::write(
            own.join("config.toml"),
            "[font]\nfamily=\"Fira Code\"\nsize=13.0\n[toast]\nposition=\"top\"\n[keybindings.bindings]\nnew_tab=\"cmd-alt-t\"\n",
        )
        .unwrap();
        fs::write(
            own.join("ui-prefs.json"),
            r##"{"density":"roomy","backgroundOpacity":80,"bellSound":true,"notifyOnStop":"dismissed","tabStyle":"pill","accent":"#fff"}"##,
        )
        .unwrap();
        let l = load(&p);
        assert_eq!(l.settings.config.font.family, "Fira Code");
        assert_eq!(l.settings.config.font.size, 13.0);
        assert_eq!(l.settings.config.toast.position, "top");
        assert_eq!(
            l.settings
                .config
                .keybindings
                .bindings
                .get("new_tab")
                .map(String::as_str),
            Some("cmd-alt-t")
        );
        assert_eq!(l.settings.prefs.density, Density::Roomy);
        assert_eq!(l.settings.prefs.background_opacity, 80);
        assert!(l.settings.prefs.bell_sound);
        assert_eq!(l.settings.prefs.notify_on_stop, Tri::Dismissed);
        assert!(l.config_error.is_none() && l.prefs_error.is_none());
    }

    fn font_of(l: &Loaded) -> (String, f64, f64) {
        let f = &l.settings.config.font;
        (f.family.clone(), f.size, f.line_height)
    }

    /// The file's font is what the user chose, Kimbo 1's old defaults
    /// included; without a file the font is the default one.
    #[test]
    fn the_files_font_is_kept() {
        let old = "[font]\nfamily=\"JetBrains Mono\"\nsize=14.0\nline_height=1.2\n";
        let (_t, p, own) = setup("font-file");
        fs::write(own.join("config.toml"), old).unwrap();
        assert_eq!(
            font_of(&load(&p)),
            (kimbo_config::look::JETBRAINS_MONO.into(), 14.0, 1.2)
        );

        let (_t, p, _o) = setup("font-none");
        let l = load(&p);
        assert_eq!(font_of(&l), (GEIST_MONO.into(), 12.5, 1.6));
        assert!(l.config_raw.is_none());
    }

    #[test]
    fn bad_values_are_normalised() {
        let (_t, p, own) = setup("bad");
        fs::write(
            own.join("config.toml"),
            r#"[font]
    family = ""
    size = 99
    line_height = 9
    [theme]
    name = ""
    [scrollback]
    lines = 10000000
    [cursor]
    style = "beam"
    [toast]
    position = "middle"
    [kimbo]
    corner = "centre"
    [updates]
    channel = "beta"
    [workspace]
    scan_dirs = ["~/a", "", "~/a", "~/b"]
    "#,
        )
        .unwrap();
        fs::write(
            own.join("ui-prefs.json"),
            r#"{"backgroundOpacity":250,"density":"huge","startup":7,"claudeSplitTarget":"left"}"#,
        )
        .unwrap();
        let l = load(&p);
        let c = &l.settings.config;
        assert_eq!(c.font.family, "Geist Mono");
        assert_eq!(c.font.size, 40.0);
        assert_eq!(c.font.line_height, 2.5);
        assert_eq!(c.theme.name, "kimbo-dark");
        assert_eq!(c.scrollback.lines, 200_000);
        assert_eq!(c.cursor.style, "block");
        assert_eq!(c.toast.position, "bottom");
        assert_eq!(c.kimbo.corner, "bottom_right");
        assert_eq!(c.updates.channel, "stable");
        assert_eq!(c.workspace.scan_dirs, vec!["~/a", "~/b"]);
        let pr = &l.settings.prefs;
        assert_eq!(pr.background_opacity, 100);
        assert_eq!(pr.density, Density::Comfortable);
        assert_eq!(pr.startup, OpenOnLaunch::Last);
        assert_eq!(pr.claude_split_target, SplitTarget::Vertical);

        fs::write(
            own.join("config.toml"),
            "[font]\nsize = -3\nligatures = \"yes\"\n[scrollback]\nlines = 5\n",
        )
        .unwrap();
        let c = load(&p).settings.config;
        assert_eq!(c.font.size, 8.0);
        assert!(c.font.ligatures, "wrong type takes the default");
        assert_eq!(c.scrollback.lines, 1000);
        assert_eq!(c.font.line_height, 1.6);
    }

    #[test]
    fn broken_files_give_defaults_and_say_why() {
        let (_t, p, own) = setup("broken");
        fs::write(own.join("config.toml"), "not toml [[").unwrap();
        fs::write(own.join("ui-prefs.json"), "[1,2").unwrap();
        let l = load(&p);
        assert_eq!(l.settings, Settings::defaults());
        assert!(l.config_error.as_deref().unwrap().contains("line 1"));
        assert!(l.prefs_error.is_some());
        assert_eq!(l.config_raw.as_deref(), Some(&b"not toml [["[..]));
    }
}
