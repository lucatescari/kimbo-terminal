//! General: window behaviour and startup. Task 8 draws the Startup
//! section's first two rows (the dialog's Tab order needs controls);
//! Task 10 adds the rest of the page.

use std::path::Path;

use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, Focusable, SharedString, Subscription, Window};

use super::{PageBody, Row, Section};
use crate::look::widgets::{Select, SelectEvent};
use crate::settings::model::{detect_shell, shell_path, OpenOnLaunch, ShellChoice};
use crate::settings::{self, model::Settings};
use crate::settings_ui::SettingsView;

const OPEN_ON_LAUNCH: &str = "Open on launch";
const DEFAULT_SHELL: &str = "Default shell";

pub(super) struct General {
    open_on_launch: Entity<Select>,
    shell: Entity<Select>,
    _subscriptions: Vec<Subscription>,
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
        ];
        General {
            open_on_launch,
            shell,
            _subscriptions: subscriptions,
        }
    }
}

impl PageBody for General {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let shell = shell_of(settings::current(cx));
        vec![Section {
            label: Some("Startup".into()),
            rows: vec![
                Row {
                    title: OPEN_ON_LAUNCH.into(),
                    description: Some("What Kimbo does when you open it.".into()),
                    control: self.open_on_launch.clone().into_any_element(),
                },
                Row {
                    title: DEFAULT_SHELL.into(),
                    description: Some(format!("Detected at {shell}").into()),
                    control: self.shell.clone().into_any_element(),
                },
            ],
        }]
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let current = settings::current(cx).clone();
        let startup: SharedString = current.prefs.startup.as_str().into();
        let shell: SharedString = detect_shell(&shell_of(&current)).as_str().into();
        self.open_on_launch
            .update(cx, |s, cx| s.set_value(startup, cx));
        self.shell.update(cx, |s, cx| s.set_value(shell, cx));
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        vec![
            (OPEN_ON_LAUNCH.into(), self.open_on_launch.focus_handle(cx)),
            (DEFAULT_SHELL.into(), self.shell.focus_handle(cx)),
        ]
    }
}
