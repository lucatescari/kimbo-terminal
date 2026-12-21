//! Applying settings live (the shell's composition of settings with the
//! look, terminal, keymap, toasts and Dock icon): what changed between two [`Settings`] reaches
//! the shared globals (the [`Look`], [`TerminalOptions`], the
//! [`TerminalLaunch`] new panes start from, the keymap) and every window.
//! Everything not handled here is read where it is used.

use std::collections::BTreeMap;

use gpui::App;

use crate::data::DataPaths;
use crate::keys::keymap;
use crate::look;
use crate::look::sources::{font_of, look_for, mascot_of, opacity_of, theme_for};
use crate::settings::model::Settings;
use crate::settings::store;
use crate::term_view::{TerminalLaunch, TerminalOptions};
use crate::toast::ToastPosition;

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

/// Installs the settings store from `data`, registers [`apply`] as what
/// applies a change, and applies the loaded settings at launch: the
/// [`Look`], the [`TerminalOptions`], the shell and history new panes
/// start with, the keymap and the app icon (Light or Dark; Automatic
/// leaves it to macOS).
pub fn install(cx: &mut App, data: Option<DataPaths>) -> crate::settings::model::Loaded {
    store::set_applier(cx, apply);
    let loaded = store::install(cx, data.clone());
    let settings = &loaded.settings;
    look::install(cx, look_for(settings, data.as_ref()));
    cx.set_global(TerminalOptions::from_settings(settings));
    set_launch(settings, cx);
    keymap::install(cx, &settings.config.keybindings.bindings);
    crate::app_icon::apply_at_launch(settings.prefs.app_icon, cx);
    loaded
}

/// Applies what differs between `old` and `new`, live in every window.
pub(crate) fn apply(old: &Settings, new: &Settings, cx: &mut App) {
    let (o, n) = (&old.config, &new.config);
    let data = store::data(cx).cloned();
    if o.theme.name != n.theme.name {
        look::set_theme(cx, theme_for(&n.theme.name, data.as_ref()));
    }
    if font_of(old) != font_of(new) {
        look::set_font(cx, font_of(new));
    }
    if old.prefs.background_opacity != new.prefs.background_opacity {
        look::set_opacity(cx, opacity_of(new));
    }
    if mascot_of(old) != mascot_of(new) {
        look::set_mascot(cx, mascot_of(new));
    }
    if old.prefs.app_icon != new.prefs.app_icon {
        crate::app_icon::set(new.prefs.app_icon, cx);
    }
    let options = TerminalOptions::from_settings(new);
    if TerminalOptions::from_settings(old) != options
        || cx.try_global::<TerminalOptions>() != Some(&options)
    {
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
