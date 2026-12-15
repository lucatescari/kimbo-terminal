//! Where Kimbo Next keeps its data.
//!
//! Kimbo Next reads the files today's Kimbo wrote (the `legacy` folder, the
//! Tauri app's config dir) and writes only to its own folder (`own`).
//!
//! The rule: reads go through [`DataPaths::read`], which prefers `own` and
//! falls back to `legacy`. Writes go only through [`DataPaths::write`], which
//! always lands under `own`. There is no API that writes to `legacy`, and
//! `scripts/check-data-rule.sh` fails the build on the calls that would
//! (the shipping app's own config save and install helpers, the notify
//! socket, the Claude settings hooks). Never touch `~/.kimbo`, `~/.claude`
//! or `~/Library/WebKit/com.kimbo.terminal` from here.

use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use kimbo_config::look::ThemeDirs;
use kimbo_config::{AppConfig, JsonTheme};

use crate::session::{self, SessionFile};

pub const CONFIG_FILE: &str = "config.toml";
pub const SESSION_FILE: &str = "session.json";
pub const UI_PREFS_FILE: &str = "ui-prefs.json";
pub const THEMES_DIR: &str = "themes";

#[cfg(test)]
thread_local! {
    /// Test hook: the next [`DataPaths::write`] on this thread fails after
    /// the temp file is written and before the rename.
    pub static FAIL_BEFORE_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Debug)]
pub struct DataPaths {
    legacy: PathBuf,
    own: PathBuf,
}

fn valid_rel(rel: &str) -> bool {
    !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn invalid(rel: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("bad relative path {rel:?}"),
    )
}

/// `root/rel` (`None`: not there).
fn read_in(root: &Path, rel: &str) -> io::Result<Option<Vec<u8>>> {
    if !valid_rel(rel) {
        return Err(invalid(rel));
    }
    match fs::read(root.join(rel)) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Canonical form of `p`, or of its nearest existing ancestor with the
/// missing tail re-appended.
fn canonical_or_ancestor(p: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut cur = p;
    loop {
        if let Ok(c) = fs::canonicalize(cur) {
            return tail.iter().rev().fold(c, |acc, t| acc.join(t));
        }
        match (cur.file_name(), cur.parent()) {
            (Some(n), Some(parent)) => {
                tail.push(n.to_owned());
                cur = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
}

impl DataPaths {
    pub fn new(legacy: PathBuf, own: PathBuf) -> Self {
        Self { legacy, own }
    }

    pub fn from_home(home: &Path) -> Self {
        let base = home.join("Library/Application Support");
        Self::new(base.join("kimbo"), base.join("kimbo-next"))
    }

    /// From `$HOME`; never from a platform config-dir lookup.
    pub fn from_env() -> Option<Self> {
        Self::from_home_var(std::env::var_os("HOME"))
    }

    /// [`DataPaths::from_home`] for a `HOME` value; `None` when it is unset
    /// or empty (an empty HOME would point at folders relative to wherever
    /// the app was started).
    pub fn from_home_var(home: Option<std::ffi::OsString>) -> Option<Self> {
        let home = home.filter(|h| !h.is_empty())?;
        Some(Self::from_home(Path::new(&home)))
    }

    pub fn legacy(&self) -> &Path {
        &self.legacy
    }

    pub fn own(&self) -> &Path {
        &self.own
    }

    /// The file from `own` if it exists, else from `legacy`, else `None`.
    pub fn read(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        match self.read_own(rel)? {
            Some(b) => Ok(Some(b)),
            None => self.read_legacy(rel),
        }
    }

    /// The file from `own` only (`None`: not there). For settings that
    /// layer the two folders key by key.
    pub fn read_own(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        read_in(&self.own, rel)
    }

    /// The file from `legacy` only (`None`: not there). Read only.
    pub fn read_legacy(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        read_in(&self.legacy, rel)
    }

    /// Where the look's theme files are: `own/themes` first, then
    /// `legacy/themes` (read only).
    pub fn theme_dirs(&self) -> ThemeDirs {
        ThemeDirs {
            own: self.own.join(THEMES_DIR),
            kimbo: Some(self.legacy.join(THEMES_DIR)),
        }
    }

    /// Writes `bytes` to `own/rel` through a temp file and a rename.
    pub fn write(&self, rel: &str, bytes: &[u8]) -> Result<()> {
        if !valid_rel(rel) {
            bail!("bad relative path {rel:?}");
        }
        let legacy = canonical_or_ancestor(&self.legacy);
        if canonical_or_ancestor(&self.own).starts_with(&legacy) {
            bail!("own data dir resolves into the legacy data dir");
        }
        let dest = self.own.join(rel);
        let dir = dest.parent().context("no parent dir")?;
        let name = dest
            .file_name()
            .context("no file name")?
            .to_string_lossy()
            .into_owned();
        // A subfolder of `own` may be a symlink into `legacy` (for example
        // own/themes pointing at legacy/themes). Check where the parent
        // really is before creating anything, and again once it exists.
        if canonical_or_ancestor(dir).starts_with(&legacy) {
            bail!("{rel:?} resolves into the legacy data dir");
        }
        fs::create_dir_all(dir).context("could not create the data dir")?;
        if canonical_or_ancestor(dir).starts_with(&legacy) {
            bail!("{rel:?} resolves into the legacy data dir");
        }
        let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let result = (|| -> Result<()> {
            let mut f = fs::File::create(&tmp).context("could not create the temp file")?;
            f.write_all(bytes)?;
            f.sync_all()?;
            drop(f);
            #[cfg(test)]
            if FAIL_BEFORE_RENAME.with(|c| c.replace(false)) {
                bail!("test hook: failed before the rename");
            }
            fs::rename(&tmp, &dest).with_context(|| format!("rename to {name}"))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    // MERGE(plan 3): plan 3 also adds own_path; keep one
    /// `own/rel` as a path. Only inside Kimbo Next's own folder: a name
    /// with `..`, a leading `/` or an empty part is refused. Never legacy.
    pub fn own_path(&self, rel: &str) -> io::Result<PathBuf> {
        if !valid_rel(rel) {
            return Err(invalid(rel));
        }
        Ok(self.own.join(rel))
    }

    /// Refuses when a folder on the way to `own/rel` (the last part
    /// included when `include_last`) is a symlink, or resolves outside
    /// the own folder.
    fn refuse_symlinked(&self, rel: &str, include_last: bool) -> io::Result<()> {
        let parts: Vec<_> = Path::new(rel).components().collect();
        let upto = if include_last {
            parts.len()
        } else {
            parts.len().saturating_sub(1)
        };
        let mut cur = self.own.clone();
        for c in &parts[..upto] {
            cur.push(c);
            match fs::symlink_metadata(&cur) {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("{rel:?} goes through a symlink"),
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(e),
            }
        }
        if !canonical_or_ancestor(&cur).starts_with(canonical_or_ancestor(&self.own)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{rel:?} resolves outside the own data dir"),
            ));
        }
        Ok(())
    }

    /// The file names (not folders) directly inside `own/dir`; empty when
    /// the folder is not there. Own folder only.
    pub fn list_own(&self, dir: &str) -> io::Result<Vec<String>> {
        let path = self.own_path(dir)?;
        self.refuse_symlinked(dir, true)?;
        let entries = match fs::read_dir(path) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut names = Vec::new();
        for e in entries {
            let e = e?;
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                if let Ok(n) = e.file_name().into_string() {
                    names.push(n);
                }
            }
        }
        names.sort();
        Ok(names)
    }

    /// Deletes the file `own/rel` (already gone is fine). Own folder only;
    /// today's folder is never touched.
    pub fn remove_own(&self, rel: &str) -> io::Result<()> {
        let path = self.own_path(rel)?;
        self.refuse_symlinked(rel, false)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Validates `src` as a theme and copies its bytes to `own/themes`.
    /// Returns the theme's name (the sanitized file stem).
    pub fn import_theme(&self, src: &Path) -> Result<String> {
        let bytes = fs::read(src).with_context(|| format!("could not read {}", src.display()))?;
        serde_json::from_slice::<JsonTheme>(&bytes).context("not a valid theme file")?;
        let raw = src.file_stem().and_then(|s| s.to_str()).unwrap_or("theme");
        // A slug the theme loader lists (`kimbo_config::look::list`):
        // letters, digits, `-` and `_`. Anything else (dots, spaces,
        // separators) becomes `-`, and runs of `-` collapse to one.
        let mut stem = String::new();
        for c in raw.chars() {
            let c = if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            };
            if !(c == '-' && (stem.is_empty() || stem.ends_with('-'))) {
                stem.push(c);
            }
        }
        if stem.trim_end_matches('-').is_empty() {
            stem = "theme".into();
        }
        self.write(&format!("{THEMES_DIR}/{stem}.json"), &bytes)?;
        Ok(stem)
    }

    pub fn load_config(&self) -> AppConfig {
        let parsed = match self.read(CONFIG_FILE) {
            Ok(Some(b)) => String::from_utf8(b)
                .map_err(|e| e.to_string())
                .and_then(|s| toml::from_str::<AppConfig>(&s).map_err(|e| e.to_string())),
            Ok(None) => return AppConfig::default(),
            Err(e) => Err(e.to_string()),
        };
        parsed.unwrap_or_else(|e| {
            log::warn!("config.toml unreadable, using defaults: {e}");
            AppConfig::default()
        })
    }

    /// Saves `slug` as the theme in `own/config.toml`. The file keeps its
    /// own keys and takes today's other settings along, except today's old
    /// font defaults, which still count as never chosen
    /// ([`kimbo_config::look::own_config_with_theme`]). Today's file is
    /// only read.
    pub fn save_theme(&self, slug: &str) -> Result<()> {
        let text = |bytes: Option<Vec<u8>>| bytes.and_then(|b| String::from_utf8(b).ok());
        let own = text(self.read_own(CONFIG_FILE)?);
        let legacy = text(self.read_legacy(CONFIG_FILE)?);
        let config =
            kimbo_config::look::own_config_with_theme(own.as_deref(), legacy.as_deref(), slug);
        self.write(CONFIG_FILE, config.as_bytes())
    }

    pub fn save_config(&self, config: &AppConfig) -> Result<()> {
        self.write(CONFIG_FILE, toml::to_string_pretty(config)?.as_bytes())
    }

    /// The saved session: own `session.json`, else today's (v1, read
    /// only), sanitised ([`session::parse`]).
    pub fn load_session(&self) -> Option<SessionFile> {
        session::parse(&self.read(SESSION_FILE).ok()??)
    }

    /// Writes the session to own `session.json` only.
    pub fn save_session(&self, session: &SessionFile) -> Result<()> {
        self.write(SESSION_FILE, &session::to_bytes(session))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            std::env::temp_dir().join(format!("kimbo-next-data-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    fn setup(tag: &str) -> (TempDir, DataPaths, PathBuf, PathBuf) {
        let t = temp(tag);
        let legacy = t.0.join("legacy");
        let own = t.0.join("own");
        fs::create_dir_all(&legacy).unwrap();
        let p = DataPaths::new(legacy.clone(), own.clone());
        (t, p, legacy, own)
    }
    fn theme_json(name: &str) -> String {
        let mut t = JsonTheme::builtin("kimbo-dark").unwrap();
        t.name = name.into();
        serde_json::to_string(&t).unwrap()
    }

    #[test]
    fn own_path_list_and_remove_stay_in_own() {
        let (_t, p, legacy, own) = setup("ownapi");
        fs::write(legacy.join("keep.txt"), "L").unwrap();
        for bad in ["", "../x", "/etc/x", "a/../b"] {
            assert!(p.own_path(bad).is_err(), "{bad:?}");
            assert!(p.remove_own(bad).is_err(), "{bad:?}");
            assert!(p.list_own(bad).is_err(), "{bad:?}");
        }
        assert_eq!(p.list_own("d").unwrap(), Vec::<String>::new());
        p.write("d/b.txt", b"1").unwrap();
        p.write("d/a.txt", b"2").unwrap();
        assert_eq!(p.list_own("d").unwrap(), vec!["a.txt", "b.txt"]);
        p.remove_own("d/a.txt").unwrap();
        p.remove_own("d/a.txt").unwrap();
        assert_eq!(p.list_own("d").unwrap(), vec!["b.txt"]);
        assert!(own.join("d/b.txt").exists());
        assert_eq!(fs::read(legacy.join("keep.txt")).unwrap(), b"L");
    }

    #[test]
    fn list_and_remove_refuse_a_symlinked_folder() {
        let (t, p, _l, own) = setup("ownlink");
        let outside = t.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("x.ksb"), "keep").unwrap();
        fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(&outside, own.join("sessions")).unwrap();
        assert!(p.list_own("sessions").is_err());
        assert!(p.remove_own("sessions/x.ksb").is_err());
        assert_eq!(fs::read(outside.join("x.ksb")).unwrap(), b"keep");
    }

    #[test]
    fn write_rejects_parent_and_absolute_paths() {
        let (_t, p, legacy, own) = setup("reject");
        for rel in ["", "../x", "/etc/x", "themes/../../x", "a/../../b"] {
            assert!(p.write(rel, b"x").is_err(), "{rel:?}");
        }
        assert_eq!(fs::read_dir(&legacy).unwrap().count(), 0);
        assert!(!own.exists());
    }

    #[test]
    fn write_goes_under_own_atomically() {
        let (_t, p, _l, own) = setup("atomic");
        p.write("themes/a.json", b"{}").unwrap();
        assert_eq!(fs::read(own.join("themes/a.json")).unwrap(), b"{}");
        for e in fs::read_dir(own.join("themes")).unwrap() {
            assert!(!e.unwrap().file_name().to_string_lossy().ends_with(".tmp"));
        }
    }

    #[test]
    fn read_prefers_own_then_legacy() {
        let (_t, p, legacy, own) = setup("read");
        fs::write(legacy.join("config.toml"), "L").unwrap();
        assert_eq!(p.read("config.toml").unwrap(), Some(b"L".to_vec()));
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("config.toml"), "O").unwrap();
        assert_eq!(p.read("config.toml").unwrap(), Some(b"O".to_vec()));
        assert_eq!(p.read("nope.json").unwrap(), None);
        assert_eq!(
            p.read("../x").unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn corrupt_legacy_files_give_defaults_and_stay_untouched() {
        let (_t, p, legacy, own) = setup("corrupt");
        fs::write(legacy.join("config.toml"), "not toml [[[").unwrap();
        fs::write(legacy.join("session.json"), "{").unwrap();
        assert_eq!(p.load_config().theme.name, AppConfig::default().theme.name);
        assert!(p.load_session().is_none());
        assert_eq!(
            fs::read(legacy.join("config.toml")).unwrap(),
            b"not toml [[["
        );
        assert_eq!(fs::read(legacy.join("session.json")).unwrap(), b"{");
        assert!(!own.exists());
    }

    #[test]
    fn save_config_writes_only_own() {
        let (_t, p, legacy, own) = setup("saveconfig");
        let orig = "[theme]\nname = \"legacy-theme\"\n";
        fs::write(legacy.join("config.toml"), orig).unwrap();
        let mut cfg = p.load_config();
        assert_eq!(cfg.theme.name, "legacy-theme");
        cfg.theme.name = "kimbo-light".into();
        p.save_config(&cfg).unwrap();
        let parsed: AppConfig =
            toml::from_str(&fs::read_to_string(own.join("config.toml")).unwrap()).unwrap();
        assert_eq!(parsed.theme.name, "kimbo-light");
        assert_eq!(
            fs::read_to_string(legacy.join("config.toml")).unwrap(),
            orig
        );
        assert_eq!(p.load_config().theme.name, "kimbo-light");
    }

    /// The theme switch lands in own `config.toml` only. Today's chosen
    /// settings come along, today's old font defaults do not (they still
    /// read as never chosen, so the look keeps Geist Mono), and own keys
    /// win over today's.
    #[test]
    fn save_theme_writes_only_own_and_keeps_old_defaults_unchosen() {
        use kimbo_config::look::read_layered;
        let (_t, p, legacy, own) = setup("savetheme");
        let orig = "[theme]\nname = \"legacy-theme\"\n\n[font]\nfamily = \"JetBrains Mono\"\nsize = 17.0\nline_height = 1.2\n\n[kimbo]\ncorner = \"top_left\"\n";
        fs::write(legacy.join("config.toml"), orig).unwrap();
        p.save_theme("kimbo-light").unwrap();

        assert_eq!(
            fs::read_to_string(legacy.join("config.toml")).unwrap(),
            orig
        );
        let own_text = fs::read_to_string(own.join("config.toml")).unwrap();
        let parsed: AppConfig = toml::from_str(&own_text).unwrap();
        assert_eq!(parsed.theme.name, "kimbo-light");
        assert_eq!(parsed.font.size, 17.0, "a chosen value came along");
        let look = read_layered(Some(&own_text), Some(orig));
        assert_eq!(look.theme, "kimbo-light");
        assert_eq!(
            look.font.family, "Geist Mono",
            "an old default stays unchosen"
        );
        assert_eq!(look.font.size, 17.0);
        assert_eq!(look.font.line_height, 1.6, "an old default stays unchosen");
        assert_eq!(look.mascot.corner, kimbo_config::look::Corner::TopLeft);

        // A second switch keeps what own already holds.
        fs::write(own.join("config.toml"), "[font]\nsize = 20.0\n").unwrap();
        p.save_theme("ocean").unwrap();
        let own_text = fs::read_to_string(own.join("config.toml")).unwrap();
        let look = read_layered(Some(&own_text), Some(orig));
        assert_eq!(look.theme, "ocean");
        assert_eq!(look.font.size, 20.0, "own keys win over today's");
        assert_eq!(
            fs::read_to_string(legacy.join("config.toml")).unwrap(),
            orig
        );
    }

    #[test]
    fn from_home_var_is_the_two_application_support_folders() {
        let p =
            DataPaths::from_home_var(Some("/Users/someone".into())).expect("a HOME gives folders");
        assert_eq!(
            p.own(),
            Path::new("/Users/someone/Library/Application Support/kimbo-next")
        );
        assert_eq!(
            p.legacy(),
            Path::new("/Users/someone/Library/Application Support/kimbo")
        );
        let dirs = p.theme_dirs();
        assert_eq!(dirs.own, p.own().join("themes"));
        assert_eq!(dirs.kimbo, Some(p.legacy().join("themes")));
    }

    /// Without a HOME there are no folders to read, so the look is the
    /// built-in one; an empty HOME would otherwise point at folders
    /// relative to wherever the app was started.
    #[test]
    fn no_home_means_no_folders() {
        assert!(DataPaths::from_home_var(None).is_none());
        assert!(DataPaths::from_home_var(Some("".into())).is_none());
    }

    #[test]
    fn save_session_round_trips_under_own() {
        let (_t, p, legacy, own) = setup("session");
        let s = SessionFile {
            version: 2,
            windows: Vec::new(),
            saved_at: 0,
        };
        p.save_session(&s).unwrap();
        assert!(own.join("session.json").exists());
        assert_eq!(p.load_session(), Some(s));
        assert_eq!(fs::read_dir(&legacy).unwrap().count(), 0);
    }

    #[test]
    fn write_refuses_when_own_resolves_into_legacy() {
        let (t, _p, legacy, _o) = setup("symlink");
        let link = t.0.join("link");
        std::os::unix::fs::symlink(&legacy, &link).unwrap();
        let p = DataPaths::new(legacy.clone(), link);
        assert!(p.write("config.toml", b"x").is_err());
        assert!(!legacy.join("config.toml").exists());
    }

    #[test]
    fn write_refuses_a_subfolder_symlinked_into_legacy() {
        let (_t, p, legacy, own) = setup("subsymlink");
        fs::create_dir_all(legacy.join("themes")).unwrap();
        fs::write(legacy.join("themes/a.json"), "legacy").unwrap();
        fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(legacy.join("themes"), own.join("themes")).unwrap();
        assert!(p.write("themes/a.json", b"own").is_err());
        assert!(p.write("themes/new.json", b"own").is_err());
        assert!(p.write("themes/deeper/b.json", b"own").is_err());
        assert_eq!(fs::read(legacy.join("themes/a.json")).unwrap(), b"legacy");
        let left: Vec<_> = fs::read_dir(legacy.join("themes"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("a.json")]);
        // Ordinary writes beside the link still work.
        p.write("config.toml", b"x").unwrap();
        assert_eq!(fs::read(own.join("config.toml")).unwrap(), b"x");
    }

    #[test]
    fn import_theme_makes_a_slug_the_theme_loader_lists() {
        let (t, p, _l, own) = setup("dotdot");
        let dir = t.0.join("in");
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("my...theme..x.json");
        fs::write(&src, theme_json("Dots")).unwrap();
        let stem = p.import_theme(&src).unwrap();
        assert_eq!(stem, "my-theme-x");
        assert!(own.join("themes/my-theme-x.json").exists());
        let dirs = p.theme_dirs();
        assert!(kimbo_config::look::list(&dirs)
            .iter()
            .any(|e| e.slug == stem));
        assert_eq!(kimbo_config::look::load(&stem, &dirs).name, "Dots");
    }

    #[test]
    fn import_theme_copies_into_own_themes() {
        let (t, p, _l, own) = setup("import");
        let dir = t.0.join("in");
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("My Theme.json");
        let body = theme_json("Mine");
        fs::write(&src, &body).unwrap();
        let stem = p.import_theme(&src).unwrap();
        assert_eq!(stem, "My-Theme");
        assert_eq!(
            fs::read(own.join("themes/My-Theme.json")).unwrap(),
            body.as_bytes()
        );
        let bad = dir.join("bad.json");
        fs::write(&bad, "{nope").unwrap();
        assert!(p.import_theme(&bad).is_err());
        assert!(!own.join("themes/bad.json").exists());
    }
}
