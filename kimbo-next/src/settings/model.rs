//! The settings model: today's `config.toml` and `ui-prefs.json` as typed,
//! normalised values. Pure logic, no gpui.

use std::path::{Path, PathBuf};

use kimbo_config::look::{GEIST_MONO, JETBRAINS_MONO};
use kimbo_config::AppConfig;
use serde_json::{json, Map, Value};

use crate::data::{DataPaths, Source, CONFIG_FILE, UI_PREFS_FILE};

/// (min, max, step).
pub const FONT_SIZE: (f64, f64, f64) = (8.0, 40.0, 0.5);
pub const LINE_HEIGHT: (f64, f64, f64) = (1.0, 2.5, 0.05);
pub const SCROLLBACK: (usize, usize, usize) = (1000, 200_000, 1000);
pub const OPACITY: (u8, u8, u8) = (0, 100, 1);

const DEFAULT_SIZE: f64 = 12.5;
const DEFAULT_LINE_HEIGHT: f64 = 1.6;
const DEFAULT_THEME: &str = "kimbo-dark";

macro_rules! choice {
    ($name:ident { $($v:ident => $s:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($v),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            pub fn as_str(self) -> &'static str {
                match self { $($name::$v => $s),+ }
            }
            pub fn parse(s: &str) -> Option<Self> {
                match s { $($s => Some($name::$v),)+ _ => None }
            }
        }
    };
}

choice!(Density { Compact => "compact", Comfortable => "comfortable", Roomy => "roomy" });
choice!(OpenOnLaunch { Last => "last", Home => "home", Workspace => "workspace" });
choice!(SplitTarget { Vertical => "vertical", Horizontal => "horizontal", Tab => "tab" });
choice!(ThemePickerMode { All => "all", Dark => "dark", Light => "light" });
choice!(ShellChoice { Zsh => "zsh", Bash => "bash", Fish => "fish", Nushell => "nushell" });
choice!(Tri { Unset => "unset", On => "on", Off => "off", Dismissed => "dismissed" });
choice!(AppIcon { Automatic => "automatic", Light => "light", Dark => "dark" });

#[derive(Clone, Debug, PartialEq)]
pub struct UiPrefs {
    pub density: Density,
    pub confirm_quit: bool,
    pub background_opacity: u8,
    pub startup: OpenOnLaunch,
    pub transparent_black_bg: bool,
    pub claude_hud_enabled: bool,
    pub claude_hud_extended: bool,
    pub claude_hud_show_plan: bool,
    pub claude_auto_split_branches: bool,
    pub claude_split_target: SplitTarget,
    pub claude_rate_limits_enabled: Tri,
    pub notify_on_stop: Tri,
    pub notify_on_permission: Tri,
    pub notify_sound_enabled: bool,
    pub bell_visual: bool,
    pub bell_sound: bool,
    pub theme_picker_mode: ThemePickerMode,
    pub last_workspace: Option<PathBuf>,
    /// The mascot's skin id (`kimboSkin`, Kimbo Next only). Kept as
    /// written: an id this build does not know draws the default skin
    /// (`mascot::skin::skin`) but is not overwritten.
    pub kimbo_skin: String,
    /// The Dock icon (`appIcon`, Kimbo Next only): Automatic leaves it to
    /// macOS (the bundle's icon follows the Mac's appearance); Light and
    /// Dark set the running app's icon (`crate::app_icon`).
    pub app_icon: AppIcon,
    /// Outline the focused pane even when it is its tab's only pane
    /// (`paneBorderAlways`, Kimbo Next only). Off: the outline shows only
    /// in a split, as in today's app.
    pub pane_border_always: bool,
    /// Each tab only as wide as its number, name, dot and close button
    /// need, never wider than the shared width (`tabsFitTitles`, Kimbo
    /// Next only). Off: every tab is as wide as the others.
    pub tabs_fit_titles: bool,
    /// The title bar and tab row on Liquid Glass (macOS 26+), or a light
    /// `chrome` tint over the window's vibrancy before that
    /// (`glassTabBar`, Kimbo Next only; `look::BarGlass`). Off: they are
    /// as opaque as the window.
    pub glass_tab_bar: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs {
            density: Density::Comfortable,
            confirm_quit: true,
            background_opacity: 100,
            startup: OpenOnLaunch::Last,
            transparent_black_bg: true,
            claude_hud_enabled: true,
            claude_hud_extended: false,
            claude_hud_show_plan: false,
            claude_auto_split_branches: true,
            claude_split_target: SplitTarget::Vertical,
            claude_rate_limits_enabled: Tri::Unset,
            notify_on_stop: Tri::Unset,
            notify_on_permission: Tri::Unset,
            notify_sound_enabled: false,
            bell_visual: true,
            bell_sound: false,
            theme_picker_mode: ThemePickerMode::All,
            last_workspace: None,
            kimbo_skin: crate::mascot::skin::DEFAULT_SKIN.into(),
            app_icon: AppIcon::Automatic,
            pane_border_always: false,
            tabs_fit_titles: false,
            glass_tab_bar: false,
        }
    }
}

pub fn normalize_prefs(prefs: &mut UiPrefs) {
    prefs.background_opacity = prefs.background_opacity.clamp(OPACITY.0, OPACITY.1);
    if prefs
        .last_workspace
        .as_ref()
        .is_some_and(|p| !p.is_absolute())
    {
        prefs.last_workspace = None;
    }
}

fn tri_from(v: &Value) -> Option<Tri> {
    match v {
        Value::Bool(true) => Some(Tri::On),
        Value::Bool(false) => Some(Tri::Off),
        Value::String(s) if s == "dismissed" => Some(Tri::Dismissed),
        _ => None,
    }
}

/// Every key [`prefs_to_json`] can write. A key not listed here is the
/// user's or another Kimbo's (today's `tabStyle`, say) and is kept as it is
/// when the file is written ([`prefs_bytes`]).
pub const PREF_KEYS: &[&str] = &[
    "density",
    "confirmQuit",
    "backgroundOpacity",
    "startup",
    "transparentBlackBg",
    "claudeHudEnabled",
    "claudeHudExtended",
    "claudeHudShowPlan",
    "claudeAutoSplitBranches",
    "claudeSplitTarget",
    "claudeRateLimitsEnabled",
    "notifyOnStop",
    "notifyOnPermission",
    "notifySoundEnabled",
    "bellVisual",
    "bellSound",
    "themePickerMode",
    "lastWorkspace",
    "kimboSkin",
    "appIcon",
];

/// Today's app writes `ui-prefs.json` as `{"version":1,"prefs":{...}}`
/// (its JSON bridge in kimbo_config); Kimbo Next's own file is the
/// prefs object itself. The prefs object of either.
fn prefs_object(o: &Map<String, Value>) -> &Map<String, Value> {
    match (o.get("version"), o.get("prefs")) {
        (Some(Value::Number(_)), Some(Value::Object(inner))) => inner,
        _ => o,
    }
}

/// Not an object or not JSON: defaults and the error text. Otherwise each
/// known key is read on its own, from today's wrapped file too.
pub fn prefs_from_json(bytes: &[u8]) -> (UiPrefs, Option<String>) {
    let mut p = UiPrefs::default();
    let v: Value = match serde_json::from_slice(bytes) {
        Ok(v) => v,
        Err(e) => return (p, Some(e.to_string())),
    };
    let Some(o) = v.as_object() else {
        return (p, Some("ui-prefs.json is not a JSON object".into()));
    };
    let o = prefs_object(o);
    let b = |k: &str, d: bool| o.get(k).and_then(Value::as_bool).unwrap_or(d);
    let e = |k: &str| o.get(k).and_then(Value::as_str);
    let tri = |k: &str| o.get(k).and_then(tri_from).unwrap_or(Tri::Unset);
    let d = UiPrefs::default();
    p.density = e("density").and_then(Density::parse).unwrap_or(d.density);
    p.confirm_quit = b("confirmQuit", d.confirm_quit);
    if let Some(n) = o.get("backgroundOpacity").and_then(Value::as_f64) {
        p.background_opacity = n.round().clamp(OPACITY.0 as f64, OPACITY.1 as f64) as u8;
    }
    p.startup = e("startup")
        .and_then(OpenOnLaunch::parse)
        .unwrap_or(d.startup);
    p.transparent_black_bg = b("transparentBlackBg", d.transparent_black_bg);
    p.claude_hud_enabled = b("claudeHudEnabled", d.claude_hud_enabled);
    p.claude_hud_extended = b("claudeHudExtended", d.claude_hud_extended);
    p.claude_hud_show_plan = b("claudeHudShowPlan", d.claude_hud_show_plan);
    p.claude_auto_split_branches = b("claudeAutoSplitBranches", d.claude_auto_split_branches);
    p.claude_split_target = e("claudeSplitTarget")
        .and_then(SplitTarget::parse)
        .unwrap_or(d.claude_split_target);
    p.claude_rate_limits_enabled = tri("claudeRateLimitsEnabled");
    p.notify_on_stop = tri("notifyOnStop");
    p.notify_on_permission = tri("notifyOnPermission");
    p.notify_sound_enabled = b("notifySoundEnabled", d.notify_sound_enabled);
    p.bell_visual = b("bellVisual", d.bell_visual);
    p.bell_sound = b("bellSound", d.bell_sound);
    p.theme_picker_mode = e("themePickerMode")
        .and_then(ThemePickerMode::parse)
        .unwrap_or(d.theme_picker_mode);
    p.last_workspace = e("lastWorkspace").map(PathBuf::from);
    if let Some(skin) = e("kimboSkin").filter(|s| !s.is_empty()) {
        p.kimbo_skin = skin.into();
    }
    p.app_icon = e("appIcon").and_then(AppIcon::parse).unwrap_or(d.app_icon);
    p.pane_border_always = b("paneBorderAlways", d.pane_border_always);
    p.tabs_fit_titles = b("tabsFitTitles", d.tabs_fit_titles);
    p.glass_tab_bar = b("glassTabBar", d.glass_tab_bar);
    normalize_prefs(&mut p);
    (p, None)
}

pub fn prefs_to_json(prefs: &UiPrefs) -> Vec<u8> {
    let mut o = Map::new();
    o.insert("density".into(), json!(prefs.density.as_str()));
    o.insert("confirmQuit".into(), json!(prefs.confirm_quit));
    o.insert("backgroundOpacity".into(), json!(prefs.background_opacity));
    o.insert("startup".into(), json!(prefs.startup.as_str()));
    o.insert(
        "transparentBlackBg".into(),
        json!(prefs.transparent_black_bg),
    );
    o.insert("claudeHudEnabled".into(), json!(prefs.claude_hud_enabled));
    o.insert("claudeHudExtended".into(), json!(prefs.claude_hud_extended));
    o.insert(
        "claudeHudShowPlan".into(),
        json!(prefs.claude_hud_show_plan),
    );
    o.insert(
        "claudeAutoSplitBranches".into(),
        json!(prefs.claude_auto_split_branches),
    );
    o.insert(
        "claudeSplitTarget".into(),
        json!(prefs.claude_split_target.as_str()),
    );
    for (key, tri) in [
        ("claudeRateLimitsEnabled", prefs.claude_rate_limits_enabled),
        ("notifyOnStop", prefs.notify_on_stop),
        ("notifyOnPermission", prefs.notify_on_permission),
    ] {
        match tri {
            Tri::Unset => {}
            Tri::On => {
                o.insert(key.into(), json!(true));
            }
            Tri::Off => {
                o.insert(key.into(), json!(false));
            }
            Tri::Dismissed => {
                o.insert(key.into(), json!("dismissed"));
            }
        }
    }
    o.insert(
        "notifySoundEnabled".into(),
        json!(prefs.notify_sound_enabled),
    );
    o.insert("bellVisual".into(), json!(prefs.bell_visual));
    o.insert("bellSound".into(), json!(prefs.bell_sound));
    o.insert(
        "themePickerMode".into(),
        json!(prefs.theme_picker_mode.as_str()),
    );
    if let Some(w) = &prefs.last_workspace {
        o.insert("lastWorkspace".into(), json!(w.to_string_lossy()));
    }
    o.insert("kimboSkin".into(), json!(prefs.kimbo_skin));
    o.insert("appIcon".into(), json!(prefs.app_icon.as_str()));
    o.insert("paneBorderAlways".into(), json!(prefs.pane_border_always));
    o.insert("tabsFitTitles".into(), json!(prefs.tabs_fit_titles));
    o.insert("glassTabBar".into(), json!(prefs.glass_tab_bar));
    serde_json::to_vec_pretty(&Value::Object(o)).unwrap_or_default()
}

/// The bytes to write for `ui-prefs.json`: the prefs laid over `base`
/// (the file as it was read or last written), so keys this build does not
/// know stay, and today's wrapped shape (`{"version":1,"prefs":{...}}`)
/// stays wrapped. Without a usable base: the crossover build writes
/// today's wrapped shape (it owns today's file), the preview the prefs
/// object itself.
pub fn prefs_bytes(prefs: &UiPrefs, base: Option<&[u8]>) -> Vec<u8> {
    let known = match serde_json::from_slice::<Value>(&prefs_to_json(prefs)) {
        Ok(Value::Object(m)) => m,
        _ => return prefs_to_json(prefs),
    };
    let merge = |mut into: Map<String, Value>| {
        into.retain(|k, _| !PREF_KEYS.contains(&k.as_str()));
        into.extend(known.clone());
        into
    };
    let base = base.and_then(|b| match serde_json::from_slice::<Value>(b) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    });
    let out = match base {
        Some(mut outer)
            if matches!(
                (outer.get("version"), outer.get("prefs")),
                (Some(Value::Number(_)), Some(Value::Object(_)))
            ) =>
        {
            let inner = match outer.remove("prefs") {
                Some(Value::Object(m)) => m,
                _ => Map::new(),
            };
            outer.insert("prefs".into(), Value::Object(merge(inner)));
            Value::Object(outer)
        }
        Some(flat) => Value::Object(merge(flat)),
        None if cfg!(feature = "crossover") => json!({ "version": 1, "prefs": known }),
        None => Value::Object(known),
    };
    serde_json::to_vec_pretty(&out).unwrap_or_else(|_| prefs_to_json(prefs))
}

/// The bytes to write for `config.toml`: every key of `config` laid over
/// `base` (the file as it was read or last written), section by section,
/// so a key or section this build does not know stays. Without a base
/// that parses: [`config_bytes`].
pub fn config_file_bytes(config: &AppConfig, base: Option<&[u8]>) -> Vec<u8> {
    let base = base
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|t| t.parse::<toml::Table>().ok());
    let (Some(mut base), Ok(toml::Value::Table(new))) = (base, toml::Value::try_from(config))
    else {
        return config_bytes(config);
    };
    for (section, value) in new {
        match (base.get_mut(&section), value) {
            (Some(toml::Value::Table(old)), toml::Value::Table(keys)) => old.extend(keys),
            (_, value) => {
                base.insert(section, value);
            }
        }
    }
    toml::to_string_pretty(&base)
        .map(String::into_bytes)
        .unwrap_or_else(|_| config_bytes(config))
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub config: AppConfig,
    pub prefs: UiPrefs,
}

impl PartialEq for Settings {
    fn eq(&self, other: &Self) -> bool {
        config_bytes(&self.config) == config_bytes(&other.config) && self.prefs == other.prefs
    }
}

impl Settings {
    /// Today's defaults with the 1c font, normalised.
    pub fn defaults() -> Settings {
        let mut config = AppConfig::default();
        config.font.family = GEIST_MONO.into();
        config.font.size = DEFAULT_SIZE;
        config.font.line_height = DEFAULT_LINE_HEIGHT;
        config.theme.name = DEFAULT_THEME.into();
        normalize(&mut config);
        Settings {
            config,
            prefs: UiPrefs::default(),
        }
    }
}

fn clamp_f(v: f64, (min, max, _): (f64, f64, f64), default: f64) -> f64 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        default
    }
}

fn enum_or(v: &mut String, allowed: &[&str], default: &str) {
    if !allowed.contains(&v.as_str()) {
        *v = default.into();
    }
}

pub fn normalize(config: &mut AppConfig) {
    let f = &mut config.font;
    if f.family.trim().is_empty() {
        f.family = GEIST_MONO.into();
    }
    f.size = clamp_f(f.size, FONT_SIZE, DEFAULT_SIZE);
    f.line_height = clamp_f(f.line_height, LINE_HEIGHT, DEFAULT_LINE_HEIGHT);
    if config.theme.name.trim().is_empty() {
        config.theme.name = DEFAULT_THEME.into();
    }
    config.scrollback.lines = config.scrollback.lines.clamp(SCROLLBACK.0, SCROLLBACK.1);
    enum_or(
        &mut config.cursor.style,
        &["block", "underline", "bar"],
        "block",
    );
    enum_or(&mut config.toast.position, &["bottom", "top"], "bottom");
    enum_or(
        &mut config.kimbo.corner,
        &["bottom_right", "bottom_left", "top_right", "top_left"],
        "bottom_right",
    );
    enum_or(
        &mut config.updates.channel,
        &["stable", "unstable"],
        "stable",
    );
    let mut seen: Vec<String> = Vec::new();
    for d in std::mem::take(&mut config.workspace.scan_dirs) {
        if !d.is_empty() && !seen.contains(&d) {
            seen.push(d);
        }
    }
    config.workspace.scan_dirs = seen;
}

/// The 1c rule: a config that did not come from kimbo-next's own folder
/// counts today's old font defaults as never chosen, field by field.
pub fn adopt_font(config: &mut AppConfig, from_own: bool) {
    if from_own {
        return;
    }
    let f = &mut config.font;
    if f.family == JETBRAINS_MONO {
        f.family = GEIST_MONO.into();
    }
    if f.size == 14.0 {
        f.size = DEFAULT_SIZE;
    }
    if f.line_height == 1.2 {
        f.line_height = DEFAULT_LINE_HEIGHT;
    }
}

pub struct Loaded {
    pub settings: Settings,
    pub config_source: Option<Source>,
    pub config_error: Option<String>,
    pub prefs_error: Option<String>,
    pub config_raw: Option<Vec<u8>>,
    pub prefs_raw: Option<Vec<u8>>,
}

fn from_value(v: &toml::Value) -> Option<AppConfig> {
    v.clone().try_into().ok()
}

/// The defaults with every key of `file` that deserialises laid over them;
/// a key of the wrong type keeps its default (unknown keys are ignored).
fn config_from_toml(file: &toml::Table) -> AppConfig {
    let mut acc = toml::Value::try_from(Settings::defaults().config)
        .unwrap_or_else(|_| toml::Value::Table(Default::default()));
    for (section, value) in file {
        let Some(keys) = value.as_table() else {
            continue;
        };
        for (key, v) in keys {
            let mut trial = acc.clone();
            let Some(t) = trial
                .as_table_mut()
                .and_then(|t| t.get_mut(section))
                .and_then(toml::Value::as_table_mut)
            else {
                continue;
            };
            t.insert(key.clone(), v.clone());
            if from_value(&trial).is_some() {
                acc = trial;
            }
        }
    }
    from_value(&acc).unwrap_or_else(|| Settings::defaults().config)
}

/// A `config.toml`'s bytes as settings (each key laid over the defaults,
/// not yet normalised), or the error text with its line when the file is
/// not UTF-8 or not TOML.
pub fn parse_config(bytes: &[u8]) -> Result<AppConfig, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let table = text.parse::<toml::Table>().map_err(|e| e.to_string())?;
    Ok(config_from_toml(&table))
}

pub fn load(data: &DataPaths) -> Loaded {
    let mut out = Loaded {
        settings: Settings::defaults(),
        config_source: None,
        config_error: None,
        prefs_error: None,
        config_raw: None,
        prefs_raw: None,
    };
    match data.read_with_source(CONFIG_FILE) {
        Ok(Some((bytes, source))) => {
            out.config_source = Some(source);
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
    adopt_font(
        &mut out.settings.config,
        out.config_source == Some(Source::Own),
    );
    normalize(&mut out.settings.config);
    out
}

pub fn config_bytes(config: &AppConfig) -> Vec<u8> {
    toml::to_string_pretty(config)
        .unwrap_or_default()
        .into_bytes()
}

/// Today's `detectShell`.
pub fn detect_shell(path: &str) -> ShellChoice {
    if path.ends_with("fish") {
        ShellChoice::Fish
    } else if path.ends_with("bash") {
        ShellChoice::Bash
    } else if path.ends_with("nushell") || path.ends_with("nu") {
        ShellChoice::Nushell
    } else {
        ShellChoice::Zsh
    }
}

/// A bare name is resolved on `PATH` when the pane starts.
pub fn shell_path(choice: ShellChoice, exists: impl Fn(&Path) -> bool) -> String {
    let first = |paths: [&str; 2], bare: &str| {
        paths
            .into_iter()
            .find(|p| exists(Path::new(p)))
            .unwrap_or(bare)
            .to_string()
    };
    match choice {
        ShellChoice::Zsh => "/bin/zsh".into(),
        ShellChoice::Bash => "/bin/bash".into(),
        ShellChoice::Fish => first(["/opt/homebrew/bin/fish", "/usr/local/bin/fish"], "fish"),
        ShellChoice::Nushell => first(["/opt/homebrew/bin/nu", "/usr/local/bin/nu"], "nu"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn setup(tag: &str) -> (TempDir, DataPaths, PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-model-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let legacy = dir.join("legacy");
        let own = dir.join("own");
        fs::create_dir_all(&legacy).unwrap();
        fs::create_dir_all(&own).unwrap();
        let p = DataPaths::new(legacy.clone(), own.clone());
        (TempDir(dir), p, legacy, own)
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
    fn glass_tab_bar_defaults_off_and_round_trips() {
        assert!(!UiPrefs::default().glass_tab_bar);
        assert!(!prefs_from_json(b"{}").0.glass_tab_bar);
        assert!(!prefs_from_json(br#"{"glassTabBar": 1}"#).0.glass_tab_bar);
        let p = prefs_from_json(br#"{"glassTabBar": true}"#).0;
        assert!(p.glass_tab_bar);
        let v: Value = serde_json::from_slice(&prefs_to_json(&p)).unwrap();
        assert_eq!(v["glassTabBar"], true, "camelCase key");
        assert!(prefs_from_json(&prefs_to_json(&p)).0.glass_tab_bar);
    }

    #[test]
    fn tabs_fit_titles_defaults_off_and_round_trips() {
        assert!(!UiPrefs::default().tabs_fit_titles);
        assert!(!prefs_from_json(b"{}").0.tabs_fit_titles);
        let p = prefs_from_json(br#"{"tabsFitTitles": true}"#).0;
        assert!(p.tabs_fit_titles);
        let v: Value = serde_json::from_slice(&prefs_to_json(&p)).unwrap();
        assert_eq!(v["tabsFitTitles"], true, "camelCase key");
    }

    #[test]
    fn pane_border_always_defaults_off_and_round_trips() {
        assert!(!UiPrefs::default().pane_border_always);
        assert!(!prefs_from_json(b"{}").0.pane_border_always);
        assert!(
            !prefs_from_json(br#"{"paneBorderAlways": "yes"}"#)
                .0
                .pane_border_always
        );
        let p = prefs_from_json(br#"{"paneBorderAlways": true}"#).0;
        assert!(p.pane_border_always);
        let v: Value = serde_json::from_slice(&prefs_to_json(&p)).unwrap();
        assert_eq!(v["paneBorderAlways"], true, "camelCase key");
        assert!(prefs_from_json(&prefs_to_json(&p)).0.pane_border_always);
    }

    #[test]
    fn app_icon_defaults_to_automatic_and_round_trips() {
        assert_eq!(UiPrefs::default().app_icon, AppIcon::Automatic);
        assert_eq!(prefs_from_json(b"{}").0.app_icon, AppIcon::Automatic);
        for bad in [
            r#"{"appIcon": "blue"}"#,
            r#"{"appIcon": 1}"#,
            r#"{"appIcon": "Dark"}"#,
        ] {
            assert_eq!(
                prefs_from_json(bad.as_bytes()).0.app_icon,
                AppIcon::Automatic,
                "{bad}: the default"
            );
        }
        let v: Value = serde_json::from_slice(&prefs_to_json(&UiPrefs::default())).unwrap();
        assert_eq!(v["appIcon"], "automatic", "camelCase key, default written");
        for icon in AppIcon::ALL.iter().copied() {
            let p = UiPrefs {
                app_icon: icon,
                ..UiPrefs::default()
            };
            let v: Value = serde_json::from_slice(&prefs_to_json(&p)).unwrap();
            assert_eq!(v["appIcon"], icon.as_str());
            assert_eq!(prefs_from_json(&prefs_to_json(&p)).0, p);
        }
        let (p, _) = prefs_from_json(br#"{"appIcon": "dark"}"#);
        assert_eq!(p.app_icon, AppIcon::Dark);
    }

    #[test]
    fn todays_files_load_as_settings() {
        let (_t, p, legacy, _own) = setup("todays");
        fs::write(
            legacy.join("config.toml"),
            "[font]\nfamily=\"Fira Code\"\nsize=13.0\n[toast]\nposition=\"top\"\n[keybindings.bindings]\nnew_tab=\"cmd-alt-t\"\n",
        )
        .unwrap();
        fs::write(
            legacy.join("ui-prefs.json"),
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
        assert_eq!(l.config_source, Some(Source::Legacy));
        assert!(l.config_error.is_none() && l.prefs_error.is_none());
    }

    fn font_of(l: &Loaded) -> (String, f64, f64) {
        let f = &l.settings.config.font;
        (f.family.clone(), f.size, f.line_height)
    }

    #[test]
    fn todays_default_font_becomes_geist() {
        let old = "[font]\nfamily=\"JetBrains Mono\"\nsize=14.0\nline_height=1.2\n";
        let (_t, p, legacy, _o) = setup("font-legacy");
        fs::write(legacy.join("config.toml"), old).unwrap();
        assert_eq!(font_of(&load(&p)), ("Geist Mono".into(), 12.5, 1.6));
        fs::write(
            legacy.join("config.toml"),
            "[font]\nfamily=\"JetBrains Mono\"\nsize=16\n",
        )
        .unwrap();
        assert_eq!(font_of(&load(&p)), ("Geist Mono".into(), 16.0, 1.6));

        let (_t, p, _l, own) = setup("font-own");
        fs::write(own.join("config.toml"), old).unwrap();
        assert_eq!(font_of(&load(&p)), ("JetBrains Mono".into(), 14.0, 1.2));

        let (_t, p, _l, _o) = setup("font-none");
        let l = load(&p);
        assert_eq!(font_of(&l), ("Geist Mono".into(), 12.5, 1.6));
        assert_eq!(l.config_source, None);
    }

    #[test]
    fn bad_values_are_normalised() {
        let (_t, p, _l, own) = setup("bad");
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
        let (_t, p, _l, own) = setup("broken");
        fs::write(own.join("config.toml"), "not toml [[").unwrap();
        fs::write(own.join("ui-prefs.json"), "[1,2").unwrap();
        let l = load(&p);
        assert_eq!(l.settings, Settings::defaults());
        assert!(l.config_error.as_deref().unwrap().contains("line 1"));
        assert!(l.prefs_error.is_some());
        assert_eq!(l.config_raw.as_deref(), Some(&b"not toml [["[..]));
    }

    #[test]
    fn prefs_round_trip_in_todays_format() {
        let p = UiPrefs {
            density: Density::Roomy,
            background_opacity: 70,
            notify_on_stop: Tri::Dismissed,
            notify_on_permission: Tri::On,
            claude_rate_limits_enabled: Tri::Unset,
            last_workspace: Some(PathBuf::from("/tmp/proj")),
            ..UiPrefs::default()
        };
        let v: serde_json::Value = serde_json::from_slice(&prefs_to_json(&p)).unwrap();
        assert_eq!(v["density"], "roomy");
        assert_eq!(v["backgroundOpacity"], 70);
        assert_eq!(v["notifyOnStop"], "dismissed");
        assert_eq!(v["notifyOnPermission"], true);
        assert_eq!(v["lastWorkspace"], "/tmp/proj");
        assert!(v.get("tabStyle").is_none());
        assert!(v.get("claudeRateLimitsEnabled").is_none());
        assert_eq!(prefs_from_json(&prefs_to_json(&p)).0, p);
        assert_eq!(prefs_from_json(b"[1]").0, UiPrefs::default());
        assert!(prefs_from_json(b"[1]").1.is_some());
    }

    #[test]
    fn defaults_match_todays_and_1c() {
        let s = Settings::defaults();
        let c = &s.config;
        assert_eq!(
            (c.font.family.as_str(), c.font.size, c.font.line_height),
            ("Geist Mono", 12.5, 1.6)
        );
        assert!(c.font.ligatures);
        assert_eq!(c.theme.name, "kimbo-dark");
        assert_eq!(c.scrollback.lines, 10_000);
        assert_eq!(c.cursor.style, "block");
        assert!(c.cursor.blink);
        assert_eq!(c.toast.position, "bottom");
        assert!(c.welcome.show_on_startup);
        assert!(!c.telemetry.enabled);
        let u = &s.prefs;
        assert_eq!(u.density, Density::Comfortable);
        assert!(u.confirm_quit);
        assert_eq!(u.background_opacity, 100);
        assert_eq!(u.startup, OpenOnLaunch::Last);
        assert!(u.transparent_black_bg && u.claude_hud_enabled && u.claude_auto_split_branches);
        assert!(!u.claude_hud_extended && !u.claude_hud_show_plan);
        assert_eq!(u.claude_split_target, SplitTarget::Vertical);
        assert_eq!(u.claude_rate_limits_enabled, Tri::Unset);
        assert!(!u.notify_sound_enabled && u.bell_visual && !u.bell_sound);
        assert_eq!(u.theme_picker_mode, ThemePickerMode::All);
        assert_eq!(u.last_workspace, None);
    }

    #[test]
    fn shells_detect_and_resolve() {
        assert_eq!(detect_shell("/opt/homebrew/bin/fish"), ShellChoice::Fish);
        assert_eq!(detect_shell("/usr/local/bin/nu"), ShellChoice::Nushell);
        assert_eq!(detect_shell("/bin/bash"), ShellChoice::Bash);
        assert_eq!(detect_shell(""), ShellChoice::Zsh);
        let fish = |p: &Path| p == Path::new("/opt/homebrew/bin/fish");
        assert_eq!(
            shell_path(ShellChoice::Fish, fish),
            "/opt/homebrew/bin/fish"
        );
        assert_eq!(shell_path(ShellChoice::Fish, |_| false), "fish");
        assert_eq!(shell_path(ShellChoice::Zsh, |_| false), "/bin/zsh");
        assert_eq!(shell_path(ShellChoice::Nushell, |_| false), "nu");
        assert_eq!(ShellChoice::parse("nushell"), Some(ShellChoice::Nushell));
        assert_eq!(Density::parse("nope"), None);
    }

    /// Today's app writes `ui-prefs.json` wrapped
    /// (`{"version":1,"prefs":{...}}`, kimbo_config::bridge); its prefs
    /// are read, not ignored.
    #[test]
    fn todays_wrapped_ui_prefs_are_read() {
        let today = br#"{"version":1,"prefs":{"density":"compact","claudeHudShowPlan":true,"tabStyle":"chevron","notifyOnStop":false}}"#;
        let (p, err) = prefs_from_json(today);
        assert_eq!(err, None);
        assert_eq!(p.density, Density::Compact);
        assert!(p.claude_hud_show_plan);
        assert_eq!(p.notify_on_stop, Tri::Off);
    }

    /// A save keeps the keys this build does not know, and today's wrapped
    /// shape, so today's app still reads its file after a rollback.
    #[test]
    fn prefs_bytes_keep_unknown_keys_and_todays_shape() {
        let today = br#"{"version":1,"prefs":{"density":"compact","tabStyle":"chevron","notifyOnStop":true}}"#;
        let mut p = prefs_from_json(today).0;
        p.density = Density::Roomy;
        p.notify_on_stop = Tri::Unset;
        let out: Value = serde_json::from_slice(&prefs_bytes(&p, Some(today))).unwrap();
        assert_eq!(out["version"], 1);
        assert_eq!(out["prefs"]["tabStyle"], "chevron", "unknown key kept");
        assert_eq!(out["prefs"]["density"], "roomy");
        assert!(
            out["prefs"].get("notifyOnStop").is_none(),
            "unset is dropped"
        );
        assert!(out.get("density").is_none(), "nothing leaks to the top");
        assert_eq!(prefs_from_json(&prefs_bytes(&p, Some(today))).0, p);

        let flat = br#"{"density":"compact","sidebar":true}"#;
        let out: Value = serde_json::from_slice(&prefs_bytes(&p, Some(flat))).unwrap();
        assert_eq!(out["sidebar"], true);
        assert_eq!(out["density"], "roomy");
        assert!(out.get("prefs").is_none());

        let fresh: Value = serde_json::from_slice(&prefs_bytes(&p, None)).unwrap();
        if cfg!(feature = "crossover") {
            assert_eq!(fresh["version"], 1);
            assert_eq!(fresh["prefs"]["density"], "roomy");
        } else {
            assert_eq!(fresh["density"], "roomy");
        }
        let broken: Value = serde_json::from_slice(&prefs_bytes(&p, Some(b"not json"))).unwrap();
        assert_eq!(prefs_from_json(&serde_json::to_vec(&broken).unwrap()).0, p);
    }

    /// A config save keeps unknown keys and sections and changes the
    /// known ones; the result parses as today's AppConfig.
    #[test]
    fn config_file_bytes_keep_unknown_keys() {
        let base = b"future_section = { a = 1 }\n\n[theme]\nname = \"nord\"\nfuture_key = \"x\"\n\n[font]\nsize = 15.0\n";
        let mut config = parse_config(base).unwrap();
        config.theme.name = "kimbo-light".into();
        let out = config_file_bytes(&config, Some(base));
        let table: toml::Table = std::str::from_utf8(&out).unwrap().parse().unwrap();
        assert_eq!(table["theme"]["name"].as_str(), Some("kimbo-light"));
        assert_eq!(table["theme"]["future_key"].as_str(), Some("x"));
        assert_eq!(table["future_section"]["a"].as_integer(), Some(1));
        assert_eq!(table["font"]["size"].as_float(), Some(15.0));
        let back: AppConfig = toml::from_str(std::str::from_utf8(&out).unwrap()).unwrap();
        assert_eq!(config_bytes(&back), config_bytes(&config));
        assert_eq!(config_file_bytes(&config, None), config_bytes(&config));
        assert_eq!(
            config_file_bytes(&config, Some(b"[[[")),
            config_bytes(&config)
        );
    }
}
