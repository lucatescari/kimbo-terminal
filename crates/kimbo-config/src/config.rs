use serde::{Deserialize, Serialize};

use crate::keybindings::KeybindingSet;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub general: GeneralConfig,
    pub font: FontConfig,
    pub theme: ThemeConfig,
    pub scrollback: ScrollbackConfig,
    pub cursor: CursorConfig,
    pub keybindings: KeybindingSet,
    pub workspace: WorkspaceConfig,
    pub kimbo: KimboConfig,
    pub updates: UpdatesConfig,
    pub welcome: WelcomeConfig,
    pub telemetry: TelemetryConfig,
    pub toast: ToastConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub default_shell: String,
    pub default_layout: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FontConfig {
    pub family: String,
    pub size: f64,
    pub line_height: f64,
    pub ligatures: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrollbackConfig {
    pub lines: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CursorConfig {
    pub style: String,
    pub blink: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceConfig {
    pub auto_detect: bool,
    pub scan_dirs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KimboConfig {
    pub enabled: bool,
    pub corner: String,
    pub shell_integration: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    pub auto_check: bool,
    /// Release channel: "stable" (default) or "unstable" (preview builds).
    pub channel: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToastConfig {
    /// Where toasts appear in the window: "bottom" (default) or "top".
    /// Unknown values count as "bottom".
    pub position: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WelcomeConfig {
    pub show_on_startup: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetryConfig {
    /// Opt-in anonymous crash/error reporting to Sentry. OFF by default.
    /// Lives in config.toml so it can be read at startup, before any window
    /// opens, to decide whether to initialize Sentry. Takes effect on the
    /// next launch.
    pub enabled: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        let default_shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
        Self {
            default_shell,
            default_layout: "single".to_string(),
        }
    }
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: "JetBrains Mono".to_string(),
            size: 14.0,
            line_height: 1.2,
            ligatures: true,
        }
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            name: "kimbo-dark".to_string(),
        }
    }
}

impl Default for ScrollbackConfig {
    fn default() -> Self {
        Self { lines: 10_000 }
    }
}

impl Default for CursorConfig {
    fn default() -> Self {
        Self {
            style: "block".to_string(),
            blink: true,
        }
    }
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self {
            auto_detect: true,
            scan_dirs: vec!["~/Projects".to_string()],
        }
    }
}

impl Default for KimboConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            corner: "bottom_right".to_string(),
            shell_integration: false,
        }
    }
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            channel: "stable".to_string(),
        }
    }
}

impl Default for ToastConfig {
    fn default() -> Self {
        Self {
            position: "bottom".to_string(),
        }
    }
}

impl Default for WelcomeConfig {
    fn default() -> Self {
        Self {
            show_on_startup: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = AppConfig::default();
        assert_eq!(config.font.family, "JetBrains Mono");
        assert_eq!(config.font.size, 14.0);
        assert_eq!(config.font.line_height, 1.2);
        assert!(config.font.ligatures);
        assert_eq!(config.theme.name, "kimbo-dark");
        assert_eq!(config.scrollback.lines, 10_000);
        assert_eq!(config.cursor.style, "block");
        assert!(config.cursor.blink);
        assert_eq!(config.general.default_layout, "single");
        assert!(config.workspace.auto_detect);
        assert_eq!(config.workspace.scan_dirs, vec!["~/Projects"]);
        assert!(config.kimbo.enabled);
        assert_eq!(config.kimbo.corner, "bottom_right");
        assert!(!config.telemetry.enabled);
    }

    #[test]
    fn test_default_toast_position_is_bottom() {
        let config = AppConfig::default();
        assert_eq!(config.toast.position, "bottom");
    }

    #[test]
    fn test_config_without_toast_section_uses_default() {
        // A config.toml written before this feature existed has no [toast]
        // section; #[serde(default)] must fill it in rather than fail to parse.
        let toml_src = r#"
[theme]
name = "kimbo-dark"
"#;
        let config: AppConfig = toml::from_str(toml_src).expect("should parse");
        assert_eq!(config.toast.position, "bottom");
    }

    #[test]
    fn test_parse_minimal_toml() {
        let toml_str = r#"
[font]
size = 16.0
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.font.size, 16.0);
        assert_eq!(config.font.family, "JetBrains Mono");
        assert_eq!(config.theme.name, "kimbo-dark");
        assert_eq!(config.scrollback.lines, 10_000);
    }

    #[test]
    fn test_parse_full_toml() {
        let toml_str = r#"
[general]
default_shell = "/bin/bash"
default_layout = "split"

[font]
family = "Fira Code"
size = 12.0
line_height = 1.4
ligatures = false

[theme]
name = "catppuccin-latte"

[scrollback]
lines = 5000

[cursor]
style = "underline"
blink = false

[workspace]
auto_detect = false
scan_dirs = ["~/Code", "~/Work"]
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.general.default_shell, "/bin/bash");
        assert_eq!(config.general.default_layout, "split");
        assert_eq!(config.font.family, "Fira Code");
        assert_eq!(config.font.size, 12.0);
        assert_eq!(config.font.line_height, 1.4);
        assert!(!config.font.ligatures);
        assert_eq!(config.theme.name, "catppuccin-latte");
        assert_eq!(config.scrollback.lines, 5000);
        assert_eq!(config.cursor.style, "underline");
        assert!(!config.cursor.blink);
        assert!(!config.workspace.auto_detect);
        assert_eq!(config.workspace.scan_dirs, vec!["~/Code", "~/Work"]);
    }

    #[test]
    fn test_roundtrip_serialize() {
        let config = AppConfig::default();
        let toml_str = toml::to_string_pretty(&config).unwrap();
        let parsed: AppConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.font.family, config.font.family);
        assert_eq!(parsed.font.size, config.font.size);
        assert_eq!(parsed.theme.name, config.theme.name);
        assert_eq!(parsed.scrollback.lines, config.scrollback.lines);
        assert_eq!(parsed.cursor.style, config.cursor.style);
        assert_eq!(parsed.cursor.blink, config.cursor.blink);
    }

    #[test]
    fn test_default_kimbo_config() {
        let config = AppConfig::default();
        assert!(config.kimbo.enabled);
        assert_eq!(config.kimbo.corner, "bottom_right");
        assert!(!config.kimbo.shell_integration);
    }

    #[test]
    fn test_parse_kimbo_toml() {
        let toml_str = r#"
[kimbo]
enabled = false
corner = "top_left"
shell_integration = true
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert!(!config.kimbo.enabled);
        assert_eq!(config.kimbo.corner, "top_left");
        assert!(config.kimbo.shell_integration);
    }

    #[test]
    fn test_kimbo_config_missing_uses_defaults() {
        let toml_str = r#"
[font]
size = 16.0
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert!(config.kimbo.enabled);
        assert_eq!(config.kimbo.corner, "bottom_right");
    }

    #[test]
    fn test_default_updates_config() {
        let config = AppConfig::default();
        assert!(config.updates.auto_check);
    }

    #[test]
    fn test_parse_updates_toml() {
        let toml_str = r#"
[updates]
auto_check = false
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert!(!config.updates.auto_check);
    }

    #[test]
    fn test_updates_config_missing_uses_defaults() {
        let toml_str = r#"
[font]
size = 16.0
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert!(config.updates.auto_check);
    }

    #[test]
    fn test_default_updates_channel_is_stable() {
        let config = AppConfig::default();
        assert_eq!(config.updates.channel, "stable");
    }

    #[test]
    fn test_parse_updates_channel_toml() {
        let toml = r#"
[updates]
auto_check = true
channel = "unstable"
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.updates.channel, "unstable");
    }

    #[test]
    fn test_updates_channel_missing_uses_default() {
        let toml = r#"
[updates]
auto_check = false
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.updates.channel, "stable");
        assert!(!config.updates.auto_check);
    }

    #[test]
    fn test_default_welcome_config() {
        let config = AppConfig::default();
        assert!(config.welcome.show_on_startup);
    }

    #[test]
    fn test_parse_welcome_toml() {
        let toml_str = r#"
[welcome]
show_on_startup = false
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert!(!config.welcome.show_on_startup);
    }

    #[test]
    fn test_welcome_config_missing_uses_defaults() {
        let toml_str = r#"
[font]
size = 16.0
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert!(config.welcome.show_on_startup);
    }
}
