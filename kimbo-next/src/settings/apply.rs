//! Applying settings live: what changed between two [`Settings`] reaches
//! the shared globals (the [`Look`], [`TerminalOptions`], the
//! [`TerminalLaunch`] new panes start from, the keymap) and every window.
//! Everything not handled here is read where it is used.

use std::collections::BTreeMap;

use gpui::App;
use kimbo_config::look::{Corner, LookTheme, MascotSettings, TerminalFont};

use super::model::Settings;
use crate::data::DataPaths;
use crate::engine::CursorShape;
use crate::keys::keymap;
use crate::look::{self, Look};
use crate::term_view::{TerminalLaunch, TerminalOptions};
use crate::themes::builtin::builtin;
use crate::themes::{list, load};
use crate::toast::ToastPosition;

/// The theme `slug` from the own `themes/`, then today's, then the
/// built-ins (Kimbo Dark when it is nowhere). Without folders, the
/// built-ins only.
fn theme_for(slug: &str, data: Option<&DataPaths>) -> LookTheme {
    match data {
        Some(data) => load(slug, &data.theme_dirs()),
        None => builtin(slug)
            .or_else(|| builtin("kimbo-dark"))
            .expect("kimbo-dark is built in"),
    }
}

fn font_of(settings: &Settings) -> TerminalFont {
    let f = &settings.config.font;
    TerminalFont {
        family: f.family.clone(),
        size: f.size as f32,
        line_height: f.line_height as f32,
    }
}

fn mascot_of(settings: &Settings) -> MascotSettings {
    MascotSettings {
        enabled: settings.config.kimbo.enabled,
        corner: Corner::parse(&settings.config.kimbo.corner),
    }
}

fn opacity_of(settings: &Settings) -> f32 {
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
        glass: look::BarGlass::for_setting(settings.prefs.glass_tab_bar),
        font: font_of(settings),
        mascot: mascot_of(settings),
        themes,
        dirs,
    }
}

/// The [`TerminalOptions`] `settings` give.
pub fn terminal_options(settings: &Settings) -> TerminalOptions {
    TerminalOptions {
        cursor_shape: match settings.config.cursor.style.as_str() {
            "underline" => CursorShape::Underline,
            "bar" => CursorShape::Bar,
            _ => CursorShape::Block,
        },
        cursor_blink: settings.config.cursor.blink,
        scrollback_lines: settings.config.scrollback.lines,
        ligatures: settings.config.font.ligatures,
        transparent_black: settings.prefs.transparent_black_bg,
        shell_integration: settings.config.kimbo.shell_integration,
    }
}

/// The shell new panes start: `None` (`$SHELL`) for an empty setting.
pub(crate) fn shell_of(settings: &Settings) -> Option<String> {
    let shell = settings.config.general.default_shell.trim();
    (!shell.is_empty()).then(|| shell.to_string())
}

pub(crate) fn toast_position_of(settings: &Settings) -> ToastPosition {
    match settings.config.toast.position.as_str() {
        "top" => ToastPosition::Top,
        _ => ToastPosition::Bottom,
    }
}

/// Sets the shell and history new panes start with.
pub(crate) fn set_launch(settings: &Settings, cx: &mut App) {
    let mut launch = cx
        .try_global::<TerminalLaunch>()
        .cloned()
        .unwrap_or_default();
    launch.pane.shell = shell_of(settings);
    launch.pane.scrollback_lines = settings.config.scrollback.lines;
    cx.set_global(launch);
}

/// Applies what differs between `old` and `new`, live in every window.
pub(crate) fn apply(old: &Settings, new: &Settings, cx: &mut App) {
    let (o, n) = (&old.config, &new.config);
    let data = super::store::data(cx).cloned();
    if o.theme.name != n.theme.name {
        look::set_theme(cx, theme_for(&n.theme.name, data.as_ref()));
    }
    if font_of(old) != font_of(new) {
        look::set_font(cx, font_of(new));
    }
    if old.prefs.background_opacity != new.prefs.background_opacity {
        look::set_opacity(cx, opacity_of(new));
    }
    if old.prefs.glass_tab_bar != new.prefs.glass_tab_bar {
        look::set_glass(cx, look::BarGlass::for_setting(new.prefs.glass_tab_bar));
    }
    if mascot_of(old) != mascot_of(new) {
        look::set_mascot(cx, mascot_of(new));
    }
    if old.prefs.app_icon != new.prefs.app_icon {
        crate::app_icon::set(new.prefs.app_icon, cx);
    }
    let options = terminal_options(new);
    if terminal_options(old) != options || cx.try_global::<TerminalOptions>() != Some(&options) {
        cx.set_global(options);
    }
    if shell_of(old) != shell_of(new) || o.scrollback.lines != n.scrollback.lines {
        set_launch(new, cx);
    }
    // Per-window state (the toast position) is not pushed from here: a
    // window whose handler made this change is out of its slot, so
    // `window.update` fails for it. Every window reads the store in its
    // `SettingsStore` observer instead.
    if o.keybindings.bindings != n.keybindings.bindings {
        let wanted: BTreeMap<String, String> = n
            .keybindings
            .bindings
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // A rebind made through the keymap already applied: not twice.
        if keymap::overrides(cx) != wanted {
            keymap::install(cx, &n.keybindings.bindings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn temp(tag: &str) -> TempDir {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-apply-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    /// The classic pair resolves with and without folders; Kimbo Dark and
    /// Light are kimbo-config's built-ins as before; an unknown slug still
    /// falls back to Kimbo Dark.
    #[test]
    fn theme_for_knows_the_classic_pair_and_keeps_the_first_two() {
        let t = temp("theme-for");
        let data = DataPaths::new(t.0.join("legacy"), t.0.join("own"));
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
        let t = temp("look-for");
        let data = DataPaths::new(t.0.join("legacy"), t.0.join("own"));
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
