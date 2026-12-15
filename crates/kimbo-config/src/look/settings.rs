//! Layered settings: kimbo-next's own `config.toml` wins per key over today's
//! Kimbo `config.toml`, and today's old default font counts as never chosen.

pub const GEIST_MONO: &str = "Geist Mono";
pub const GEIST: &str = "Geist";

#[derive(Clone, Debug, PartialEq)]
pub struct TerminalFont {
    pub family: String,
    pub size: f32,
    pub line_height: f32,
}

impl Default for TerminalFont {
    fn default() -> Self {
        TerminalFont {
            family: GEIST_MONO.to_string(),
            size: 12.5,
            line_height: 1.6,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

impl Corner {
    /// Unknown text is `BottomRight`.
    pub fn parse(s: &str) -> Corner {
        match s {
            "bottom_left" => Corner::BottomLeft,
            "top_right" => Corner::TopRight,
            "top_left" => Corner::TopLeft,
            _ => Corner::BottomRight,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MascotSettings {
    pub enabled: bool,
    pub corner: Corner,
}

impl Default for MascotSettings {
    fn default() -> Self {
        MascotSettings {
            enabled: true,
            corner: Corner::BottomRight,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LookSettings {
    pub theme: String,
    pub font: TerminalFont,
    pub mascot: MascotSettings,
}

/// The family the Tauri app defaulted to.
pub const JETBRAINS_MONO: &str = "JetBrains Mono";
const OLD_FAMILY: &str = JETBRAINS_MONO;
const OLD_SIZE: f64 = 14.0;
const OLD_LINE_HEIGHT: f64 = 1.2;

fn parse_toml(text: Option<&str>, which: &str) -> Option<toml::Value> {
    match toml::from_str::<toml::Value>(text?) {
        Ok(v) => Some(v),
        Err(e) => {
            log::warn!("ignoring {which} config.toml: {e}");
            None
        }
    }
}

fn get<'a>(v: &'a Option<toml::Value>, table: &str, key: &str) -> Option<&'a toml::Value> {
    v.as_ref()?.get(table)?.get(key)
}

/// A TOML float or integer as f64.
fn num(v: &toml::Value) -> Option<f64> {
    match v {
        toml::Value::Float(f) => Some(*f),
        toml::Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

/// Arguments are the two `config.toml` texts; no I/O. Each key comes from
/// `own` if it sets it, else from `kimbo`. Only a value that came from the
/// kimbo file is checked against the old defaults, which count as never
/// chosen. Every field is then validated and falls back on its own.
pub fn read_layered(own: Option<&str>, kimbo: Option<&str>) -> LookSettings {
    let own = parse_toml(own, "kimbo-next");
    let kimbo = parse_toml(kimbo, "kimbo");
    let pick = |table: &str, key: &str| -> Option<(&toml::Value, bool)> {
        get(&own, table, key)
            .map(|v| (v, false))
            .or_else(|| get(&kimbo, table, key).map(|v| (v, true)))
    };
    let default = TerminalFont::default();

    let theme = pick("theme", "name")
        .and_then(|(v, _)| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("kimbo-dark")
        .to_string();

    let family = pick("font", "family")
        .and_then(|(v, from_kimbo)| {
            let s = v.as_str()?;
            (!(from_kimbo && s == OLD_FAMILY) && !s.is_empty()).then(|| s.to_string())
        })
        .unwrap_or(default.family);
    let size = pick("font", "size")
        .and_then(|(v, from_kimbo)| {
            let n = num(v)?;
            (!(from_kimbo && n == OLD_SIZE) && (6.0..=72.0).contains(&n)).then_some(n as f32)
        })
        .unwrap_or(default.size);
    let line_height = pick("font", "line_height")
        .and_then(|(v, from_kimbo)| {
            let n = num(v)?;
            (!(from_kimbo && n == OLD_LINE_HEIGHT) && (0.8..=3.0).contains(&n)).then_some(n as f32)
        })
        .unwrap_or(default.line_height);

    let mascot_default = MascotSettings::default();
    let enabled = pick("kimbo", "enabled")
        .and_then(|(v, _)| v.as_bool())
        .unwrap_or(mascot_default.enabled);
    let corner = pick("kimbo", "corner")
        .and_then(|(v, _)| v.as_str())
        .map_or(mascot_default.corner, Corner::parse);

    LookSettings {
        theme,
        font: TerminalFont {
            family,
            size,
            line_height,
        },
        mascot: MascotSettings { enabled, corner },
    }
}

/// Whether `value` for `[table] key`, read from today's file, is one of
/// today's old defaults, which count as never chosen.
fn is_old_default(table: &str, key: &str, value: &toml::Value) -> bool {
    table == "font"
        && match key {
            "family" => value.as_str() == Some(OLD_FAMILY),
            "size" => num(value) == Some(OLD_SIZE),
            "line_height" => num(value) == Some(OLD_LINE_HEIGHT),
            _ => false,
        }
}

/// The text kimbo-next's own `config.toml` should hold after the user
/// picks `theme`. Arguments are the two current texts; no I/O.
///
/// Own keys stay. Today's keys own does not set come along, except today's
/// old font defaults: copied into the own file they would count as chosen
/// ([`read_layered`] checks old defaults only in today's file). Then
/// `[theme] name` is `theme`. Reading the result with [`read_layered`]
/// gives the same settings as before, with the new theme.
pub fn own_config_with_theme(own: Option<&str>, kimbo: Option<&str>, theme: &str) -> String {
    use toml::{map::Map, Value};
    let mut out = match parse_toml(own, "kimbo-next") {
        Some(Value::Table(t)) => t,
        _ => Map::new(),
    };
    if let Some(Value::Table(kimbo)) = parse_toml(kimbo, "kimbo") {
        for (name, value) in kimbo {
            match value {
                Value::Table(theirs) => {
                    let kept: Map<String, Value> = theirs
                        .into_iter()
                        .filter(|(key, v)| !is_old_default(&name, key, v))
                        .collect();
                    match out.get_mut(&name) {
                        Some(Value::Table(mine)) => {
                            for (key, v) in kept {
                                mine.entry(key).or_insert(v);
                            }
                        }
                        // Own sets something else under that name: own wins.
                        Some(_) => {}
                        None if kept.is_empty() => {}
                        None => {
                            out.insert(name, Value::Table(kept));
                        }
                    }
                }
                other => {
                    out.entry(name).or_insert(other);
                }
            }
        }
    }
    if !matches!(out.get("theme"), Some(Value::Table(_))) {
        out.insert("theme".into(), Value::Table(Map::new()));
    }
    if let Some(Value::Table(t)) = out.get_mut("theme") {
        t.insert("name".into(), Value::String(theme.into()));
    }
    toml::to_string(&Value::Table(out)).unwrap_or_else(|e| {
        log::warn!("could not write config.toml: {e}");
        format!("[theme]\nname = {}\n", Value::String(theme.into()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font(family: &str, size: f32, line_height: f32) -> TerminalFont {
        TerminalFont {
            family: family.to_string(),
            size,
            line_height,
        }
    }

    #[test]
    fn own_config_with_theme_keeps_settings_and_old_defaults_unchosen() {
        let kimbo = "[theme]\nname = \"nord\"\n[font]\nfamily = \"JetBrains Mono\"\nsize = 14.0\nline_height = 1.2\n[kimbo]\ncorner = \"top_left\"\n";
        let before = read_layered(None, Some(kimbo));
        let own = own_config_with_theme(None, Some(kimbo), "ocean");
        let after = read_layered(Some(&own), Some(kimbo));
        assert_eq!(after.theme, "ocean");
        assert_eq!(after.font, before.font, "old defaults stay unchosen");
        assert_eq!(after.font, TerminalFont::default());
        assert_eq!(after.mascot, before.mascot);
        // The own file holds no old default, and today's file alone gives
        // the same look as both.
        assert!(!own.contains("JetBrains Mono"), "{own}");
        assert_eq!(read_layered(Some(&own), None), after);

        // Chosen values from today's file come along; own keys win.
        let kimbo = "[font]\nfamily = \"Fira Code\"\nsize = 16.0\n";
        let own = own_config_with_theme(Some("[font]\nsize = 20.0\n"), Some(kimbo), "nord");
        let s = read_layered(Some(&own), None);
        assert_eq!(s.theme, "nord");
        assert_eq!(s.font.family, "Fira Code");
        assert_eq!(s.font.size, 20.0);

        // Unreadable texts: just the theme.
        let own = own_config_with_theme(Some("not toml [[["), Some("[[["), "kimbo-light");
        assert_eq!(read_layered(Some(&own), None).theme, "kimbo-light");
        // A non-table `theme` in own is replaced.
        let own = own_config_with_theme(Some("theme = 3\n"), None, "kimbo-light");
        assert_eq!(read_layered(Some(&own), None).theme, "kimbo-light");
    }

    #[test]
    fn old_defaults_become_geist_mono() {
        let kimbo = "[font]\nfamily = \"JetBrains Mono\"\nsize = 14.0\nline_height = 1.2\n";
        let s = read_layered(None, Some(kimbo));
        assert_eq!(s.font, font("Geist Mono", 12.5, 1.6));
    }

    #[test]
    fn chosen_values_are_kept_field_by_field() {
        let kimbo = "[font]\nfamily = \"JetBrains Mono\"\nsize = 16.0\nline_height = 1.2\n";
        assert_eq!(
            read_layered(None, Some(kimbo)).font,
            font("Geist Mono", 16.0, 1.6)
        );
        let kimbo = "[font]\nfamily = \"Fira Code\"\nsize = 14.0\nline_height = 1.2\n";
        assert_eq!(
            read_layered(None, Some(kimbo)).font,
            font("Fira Code", 12.5, 1.6)
        );
    }

    #[test]
    fn own_file_wins_per_key() {
        let own = "[theme]\nname = \"ocean\"";
        let kimbo = "[theme]\nname = \"nord\"\n[font]\nsize = 18.0";
        let s = read_layered(Some(own), Some(kimbo));
        assert_eq!(s.theme, "ocean");
        assert_eq!(s.font.size, 18.0);
        // Own values are deliberate, never mapped: 14.0 stays 14.0.
        let s = read_layered(Some("[font]\nsize = 14.0"), Some("[font]\nsize = 18.0"));
        assert_eq!(s.font.size, 14.0);
        let s = read_layered(Some("[font]\nfamily = \"JetBrains Mono\""), None);
        assert_eq!(s.font.family, "JetBrains Mono");
    }

    #[test]
    fn integers_count_as_floats() {
        let s = read_layered(None, Some("[font]\nsize = 16\nline_height = 2"));
        assert_eq!(s.font.size, 16.0);
        assert_eq!(s.font.line_height, 2.0);
    }

    #[test]
    fn mascot_settings_layer() {
        let kimbo = "[kimbo]\nenabled = false\ncorner = \"top_left\"";
        let s = read_layered(None, Some(kimbo));
        assert!(!s.mascot.enabled);
        assert_eq!(s.mascot.corner, Corner::TopLeft);
        let s = read_layered(Some("[kimbo]\nenabled = true"), Some(kimbo));
        assert!(s.mascot.enabled);
        assert_eq!(s.mascot.corner, Corner::TopLeft);
    }

    #[test]
    fn missing_files_give_defaults() {
        assert_eq!(
            read_layered(None, None),
            LookSettings {
                theme: "kimbo-dark".to_string(),
                font: TerminalFont::default(),
                mascot: MascotSettings::default(),
            }
        );
    }

    #[test]
    fn bad_config_values_fall_back_per_field() {
        let kimbo =
            "[font]\nfamily = \"\"\nsize = 0.0\nline_height = nan\n[kimbo]\ncorner = \"middle\"";
        let s = read_layered(None, Some(kimbo));
        assert_eq!(s.font, TerminalFont::default());
        assert_eq!(s.mascot.corner, Corner::BottomRight);
        for size in ["-3.0", "400.0"] {
            let s = read_layered(None, Some(&format!("[font]\nsize = {size}")));
            assert_eq!(s.font.size, 12.5, "{size}");
        }
        for lh in ["0.5", "3.5"] {
            let s = read_layered(None, Some(&format!("[font]\nline_height = {lh}")));
            assert_eq!(s.font.line_height, 1.6, "{lh}");
        }
        let s = read_layered(None, Some("not toml [[["));
        assert_eq!(s, read_layered(None, None));
        // A bad own text does not hide a good kimbo text.
        let s = read_layered(Some("not toml [[["), Some("[theme]\nname = \"nord\""));
        assert_eq!(s.theme, "nord");
    }
}
