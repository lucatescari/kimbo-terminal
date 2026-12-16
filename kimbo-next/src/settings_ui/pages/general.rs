//! General: window behaviour and startup (today's General page).
//! Startup, Window and Bell; every row is live.

use std::path::Path;

use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, Focusable, SharedString, Subscription, Window};

use super::{PageBody, Row, Section};
use crate::look;
use crate::look::widgets::{button, switch, ButtonKind, Select, SelectEvent, Slider, SliderEvent};
use crate::settings::model::{detect_shell, shell_path, OpenOnLaunch, ShellChoice};
use crate::settings::{self, model::Settings};
use crate::settings_ui::{SettingsEvent, SettingsView};

const OPEN_ON_LAUNCH: &str = "Open on launch";
const DEFAULT_SHELL: &str = "Default shell";
const CONFIRM_QUIT: &str = "Confirm before quitting with active panes";
const SHOW_WELCOME: &str = "Show welcome on startup";
const PREVIEW_WELCOME: &str = "Preview welcome popup";
const OPACITY: &str = "Background opacity";
const TRANSPARENT_BLACK: &str = "Transparent black background";
const BELL_VISUAL: &str = "Flash on bell";
const BELL_SOUND: &str = "Play sound on bell";
/// The board's secondary button height.
const BUTTON_HEIGHT: f32 = 32.0;

pub(super) struct General {
    open_on_launch: Entity<Select>,
    shell: Entity<Select>,
    opacity: Entity<Slider>,
    preview_focus: FocusHandle,
    confirm_quit_focus: FocusHandle,
    show_welcome_focus: FocusHandle,
    transparent_black_focus: FocusHandle,
    bell_visual_focus: FocusHandle,
    bell_sound_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

fn percent(v: f64) -> String {
    format!("{v}%")
}

/// The shell new panes start: the stored one, else `$SHELL`, else zsh.
fn shell_of(settings: &Settings) -> String {
    let stored = settings.config.general.default_shell.trim();
    if !stored.is_empty() {
        return stored.to_string();
    }
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/zsh".into())
}

fn options(pairs: &[(&'static str, &'static str)]) -> Vec<(SharedString, SharedString)> {
    pairs
        .iter()
        .map(|(v, l)| (SharedString::from(*v), SharedString::from(*l)))
        .collect()
}

impl General {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let current = settings::current(cx).clone();
        let open_on_launch = cx.new(|cx| {
            Select::new(
                OPEN_ON_LAUNCH,
                options(&[
                    ("last", "Restore last session"),
                    ("home", "Home directory"),
                    ("workspace", "Last workspace"),
                ]),
                current.prefs.startup.as_str().into(),
                cx,
            )
        });
        let shell = cx.new(|cx| {
            Select::new(
                DEFAULT_SHELL,
                options(&[
                    ("zsh", "zsh"),
                    ("bash", "bash"),
                    ("fish", "fish"),
                    ("nushell", "nushell"),
                ]),
                detect_shell(&shell_of(&current)).as_str().into(),
                cx,
            )
        });
        let opacity = cx.new(|cx| {
            Slider::new(
                OPACITY,
                0.0,
                100.0,
                1.0,
                f64::from(current.prefs.background_opacity),
                percent,
                cx,
            )
        });
        let subscriptions = vec![
            cx.subscribe(&open_on_launch, |_, _, event: &SelectEvent, cx| {
                let SelectEvent::Changed(value) = event;
                if let Some(startup) = OpenOnLaunch::parse(value) {
                    settings::update(cx, |s| s.prefs.startup = startup);
                }
            }),
            cx.subscribe(&shell, |_, _, event: &SelectEvent, cx| {
                let SelectEvent::Changed(value) = event;
                if let Some(choice) = ShellChoice::parse(value) {
                    let path = shell_path(choice, Path::exists);
                    settings::update(cx, |s| s.config.general.default_shell = path);
                }
            }),
            // Live on every move (the shared look, every window), saved
            // once on release.
            cx.subscribe(&opacity, |_, _, event: &SliderEvent, cx| match *event {
                SliderEvent::Changed(v) => look::set_opacity(cx, (v / 100.0) as f32),
                SliderEvent::Committed(v) => {
                    settings::update(cx, |s| s.prefs.background_opacity = v.round() as u8)
                }
            }),
        ];
        General {
            open_on_launch,
            shell,
            opacity,
            preview_focus: cx.focus_handle(),
            confirm_quit_focus: cx.focus_handle(),
            show_welcome_focus: cx.focus_handle(),
            transparent_black_focus: cx.focus_handle(),
            bell_visual_focus: cx.focus_handle(),
            bell_sound_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }
}

/// A switch row's control that saves through `set`.
fn setting_switch(
    id: &'static str,
    label: &'static str,
    on: bool,
    focus: &FocusHandle,
    set: fn(&mut Settings, bool),
) -> gpui::AnyElement {
    switch(id, on, false, label)
        .track_focus(focus)
        .on_toggle(move |on, _, cx| settings::update(cx, |s| set(s, on)))
        .into_any_element()
}

fn row(title: &'static str, description: &'static str, control: gpui::AnyElement) -> Row {
    Row {
        title: title.into(),
        description: Some(description.into()),
        code: None,
        control,
    }
}

impl PageBody for General {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        let shell = shell_of(&current);
        let view = cx.entity().downgrade();
        let preview = button(
            "general-show-welcome",
            "Show welcome",
            ButtonKind::Secondary,
            BUTTON_HEIGHT,
        )
        .track_focus(&self.preview_focus)
        .on_click(move |_, cx| {
            // Settings stays open under the popup.
            let _ = view.update(cx, |_, cx| cx.emit(SettingsEvent::ShowWelcome));
        })
        .into_any_element();
        vec![
            Section {
                label: Some("Startup".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(
                        OPEN_ON_LAUNCH,
                        "What Kimbo does when you open it.",
                        self.open_on_launch.clone().into_any_element(),
                    ),
                    Row {
                        title: DEFAULT_SHELL.into(),
                        description: Some("Detected at ".into()),
                        code: Some(shell.into()),
                        control: self.shell.clone().into_any_element(),
                    },
                    row(
                        CONFIRM_QUIT,
                        "Asks before closing a window with running processes.",
                        setting_switch(
                            "general-confirm-quit",
                            CONFIRM_QUIT,
                            current.prefs.confirm_quit,
                            &self.confirm_quit_focus,
                            |s, on| s.prefs.confirm_quit = on,
                        ),
                    ),
                    row(
                        SHOW_WELCOME,
                        "Show the keyboard-shortcut intro when Kimbo launches.",
                        setting_switch(
                            "general-show-welcome-on-startup",
                            SHOW_WELCOME,
                            current.config.welcome.show_on_startup,
                            &self.show_welcome_focus,
                            |s, on| s.config.welcome.show_on_startup = on,
                        ),
                    ),
                    row(PREVIEW_WELCOME, "Opens the first-run popup right now.", preview),
                ],
            },
            Section {
                label: Some("Window".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(
                        OPACITY,
                        "Lower values make the window translucent.",
                        self.opacity.clone().into_any_element(),
                    ),
                    row(
                        TRANSPARENT_BLACK,
                        "CLI tools that print on black render against the window instead of solid dark blocks.",
                        setting_switch(
                            "general-transparent-black",
                            TRANSPARENT_BLACK,
                            current.prefs.transparent_black_bg,
                            &self.transparent_black_focus,
                            |s, on| s.prefs.transparent_black_bg = on,
                        ),
                    ),
                ],
            },
            Section {
                label: Some("Bell".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(
                        BELL_VISUAL,
                        "Briefly flash the pane when a BEL character (0x07) is received.",
                        setting_switch(
                            "general-bell-visual",
                            BELL_VISUAL,
                            current.prefs.bell_visual,
                            &self.bell_visual_focus,
                            |s, on| s.prefs.bell_visual = on,
                        ),
                    ),
                    row(
                        BELL_SOUND,
                        "Play a short beep when a BEL character is received.",
                        setting_switch(
                            "general-bell-sound",
                            BELL_SOUND,
                            current.prefs.bell_sound,
                            &self.bell_sound_focus,
                            |s, on| s.prefs.bell_sound = on,
                        ),
                    ),
                ],
            },
        ]
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let current = settings::current(cx).clone();
        let startup: SharedString = current.prefs.startup.as_str().into();
        let shell: SharedString = detect_shell(&shell_of(&current)).as_str().into();
        self.open_on_launch
            .update(cx, |s, cx| s.set_value(startup, cx));
        self.shell.update(cx, |s, cx| s.set_value(shell, cx));
        // A running drag keeps the value under the pointer.
        let opacity = f64::from(current.prefs.background_opacity);
        self.opacity.update(cx, |s, cx| {
            if !s.dragging() {
                s.set_value(opacity, cx)
            }
        });
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        vec![
            (OPEN_ON_LAUNCH.into(), self.open_on_launch.focus_handle(cx)),
            (DEFAULT_SHELL.into(), self.shell.focus_handle(cx)),
            (CONFIRM_QUIT.into(), self.confirm_quit_focus.clone()),
            (SHOW_WELCOME.into(), self.show_welcome_focus.clone()),
            (PREVIEW_WELCOME.into(), self.preview_focus.clone()),
            (OPACITY.into(), self.opacity.focus_handle(cx)),
            (
                TRANSPARENT_BLACK.into(),
                self.transparent_black_focus.clone(),
            ),
            (BELL_VISUAL.into(), self.bell_visual_focus.clone()),
            (BELL_SOUND.into(), self.bell_sound_focus.clone()),
        ]
    }

    fn leave(&mut self, cx: &mut App) {
        // A drag cut short (no release) previewed an opacity that was
        // never saved: the saved one comes back in every window.
        if !self.opacity.read(cx).dragging() {
            return;
        }
        let saved = settings::current(cx).prefs.background_opacity;
        self.opacity
            .update(cx, |s, cx| s.cancel_drag(f64::from(saved), cx));
        look::set_opacity(cx, f32::from(saved) / 100.0);
    }

    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            OPACITY => Some(self.opacity.read(cx).shown()),
            _ => None,
        }
    }
}
