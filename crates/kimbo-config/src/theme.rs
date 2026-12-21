use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A VS Code-style JSON theme with a flat `colors` map.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonTheme {
    pub name: String,
    #[serde(rename = "type")]
    pub theme_type: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub version: String,
    pub colors: HashMap<String, String>,
}

impl JsonTheme {
    /// A built-in theme by name (`kimbo-dark` or `kimbo-light`).
    pub fn builtin(name: &str) -> Option<Self> {
        let json_str = match name {
            "kimbo-dark" => include_str!("themes/kimbo-dark.json"),
            "kimbo-light" => include_str!("themes/kimbo-light.json"),
            _ => return None,
        };
        serde_json::from_str(json_str).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn background(theme: &JsonTheme) -> Option<&str> {
        theme.colors.get("terminal.background").map(String::as_str)
    }

    #[test]
    fn parses_a_json_theme() {
        let json = r##"{ "name": "Test", "type": "dark", "colors": { "terminal.background": "#0a0a1a", "terminal.foreground": "#e0e0e0" } }"##;
        let theme: JsonTheme = serde_json::from_str(json).unwrap();
        assert_eq!(theme.name, "Test");
        assert_eq!(background(&theme), Some("#0a0a1a"));
        assert_eq!(
            theme.colors.get("terminal.foreground").map(String::as_str),
            Some("#e0e0e0")
        );
    }

    #[test]
    fn builtin_kimbo_dark() {
        let theme = JsonTheme::builtin("kimbo-dark").expect("builtin should exist");
        assert_eq!(theme.name, "Kimbo Dark");
        assert_eq!(theme.author, "lucatescari");
        assert_eq!(theme.version, "1.0.0");
        assert_eq!(background(&theme), Some("#1a1a1a"));
    }

    #[test]
    fn builtin_kimbo_light() {
        let theme = JsonTheme::builtin("kimbo-light").expect("builtin should exist");
        assert_eq!(theme.name, "Kimbo Light");
        assert_eq!(theme.theme_type, "light");
        assert_eq!(theme.author, "lucatescari");
        assert_eq!(background(&theme), Some("#f5f2eb"));
    }

    #[test]
    fn catppuccin_is_not_builtin() {
        assert!(JsonTheme::builtin("catppuccin-mocha").is_none());
        assert!(JsonTheme::builtin("catppuccin-latte").is_none());
    }

    #[test]
    fn author_and_version_parse() {
        let json = r##"{
            "name": "Test",
            "type": "dark",
            "author": "someuser",
            "version": "2.0.0",
            "colors": { "terminal.background": "#000000" }
        }"##;
        let theme: JsonTheme = serde_json::from_str(json).unwrap();
        assert_eq!(theme.author, "someuser");
        assert_eq!(theme.version, "2.0.0");
    }

    #[test]
    fn author_and_version_default_when_missing() {
        let json = r##"{
            "name": "Test",
            "type": "dark",
            "colors": { "terminal.background": "#000000" }
        }"##;
        let theme: JsonTheme = serde_json::from_str(json).unwrap();
        assert_eq!(theme.author, "");
        assert_eq!(theme.version, "");
    }
}
