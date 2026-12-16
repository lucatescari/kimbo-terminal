//! Advanced: history, cursor, the config file and the reset, the command
//! line tool (`crate::cli`: installed only on a click here), and the crash
//! report opt-in (`crate::telemetry`, read at launch, so turning it on says
//! it takes effect after a restart; turning it off closes the client now). Scrollback and cursor apply live to every
//! pane in every window through the settings store.

use gpui::prelude::*;
use gpui::{
    div, AnyElement, App, AsyncApp, Context, Entity, FocusHandle, Focusable, PromptLevel,
    SharedString, Subscription, Window,
};

use std::cell::RefCell;
use std::rc::Rc;

use super::{PageBody, Row, Section};
use crate::cli::{CliPaths, CliStatus, CLI_NAME};
use crate::data::{DataPaths, CONFIG_FILE};
use crate::look::widgets::{button, chips, switch, ButtonKind, NumberField, NumberFieldEvent};
use crate::settings::model::SCROLLBACK;
use crate::settings::{self};
use crate::settings_ui::SettingsView;
use crate::toast::{self, Toast};
use crate::window::KimboWindow;

const SCROLLBACK_LABEL: &str = "Scrollback lines";
const CURSOR_STYLE: &str = "Cursor style";
const CURSOR_BLINK: &str = "Cursor blink";
const CONFIG: &str = "Config file";
const RESET: &str = "Reset all settings";
const CRASH: &str = "Send anonymous crash reports";
const CLI_ROW: &str = "Command line tool";
/// The toast after the crash report switch turns on.
const RESTART_NOTE: &str = "Takes effect after a restart.";
const RESTART_NOTE_FOR: std::time::Duration = std::time::Duration::from_millis(2500);
/// The board's secondary button height.
const BUTTON_HEIGHT: f32 = 32.0;
/// The own folder under the home folder, as [`DataPaths::for_home`] makes
/// it: what the Config file row shows after `~/` (today's folder in the
/// crossover build).
const OWN_UNDER_HOME: &str = if cfg!(feature = "crossover") {
    "Library/Application Support/kimbo"
} else {
    "Library/Application Support/kimbo-next"
};

/// The cursor styles, as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Block,
    Underline,
    Bar,
}

impl Style {
    fn of(stored: &str) -> Style {
        match stored {
            "underline" => Style::Underline,
            "bar" => Style::Bar,
            _ => Style::Block,
        }
    }

    fn stored(self) -> &'static str {
        match self {
            Style::Block => "block",
            Style::Underline => "underline",
            Style::Bar => "bar",
        }
    }
}

/// The own config.toml with `~` for the home folder.
fn shown_path(data: Option<&DataPaths>) -> String {
    let fallback = format!("~/{OWN_UNDER_HOME}/{CONFIG_FILE}");
    let Some(data) = data else {
        return fallback;
    };
    let Some(path) = data.own_path(CONFIG_FILE) else {
        return fallback;
    };
    let home = data
        .own()
        .ancestors()
        .nth(3)
        .filter(|home| home.join(OWN_UNDER_HOME) == data.own());
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
    }
}

/// Open in editor: writes the own config.toml from the current settings
/// when it does not exist yet (off the UI thread, through the store's
/// ordered writer), then opens it with the system's editor. A failed
/// write shows an error toast in `window`.
fn open_in_editor(window: &mut Window, cx: &mut App) {
    let Some(data) = settings::data(cx).cloned() else {
        return;
    };
    let Some(path) = data.own_path(CONFIG_FILE) else {
        return;
    };
    let written = settings::store::materialise_config(cx);
    let handle = window.window_handle().downcast::<KimboWindow>();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let written = written.await;
        cx.update(|cx| match written {
            Ok(()) => cx.open_with_system(&path),
            Err(error) => {
                let toast = Toast::error("Couldn't open config in editor")
                    .detail(format!("{}\n{error}", path.display()));
                let shown = handle.and_then(|h| {
                    h.update(cx, |root, _, cx| root.show_toast(toast.clone(), cx))
                        .ok()
                });
                if shown.is_none() {
                    toast::show(cx, toast);
                }
            }
        })
    })
    .detach();
}

/// Reset…: asks first; `Reset` puts every setting back to its default,
/// both own files rewritten and applied live.
fn ask_reset(window: &mut Window, cx: &mut App) {
    let answer = window.prompt(
        PromptLevel::Warning,
        "Reset all settings to defaults?",
        Some("This cannot be undone."),
        &["Reset", "Cancel"],
        cx,
    );
    cx.spawn(async move |cx: &mut AsyncApp| {
        if answer.await == Ok(0) {
            cx.update(settings::store::reset);
        }
    })
    .detach();
}

/// The crash report switch turned on: says when it applies, in this window.
fn restart_note(window: &mut Window, cx: &mut App) {
    let toast = Toast::info(RESTART_NOTE).duration(RESTART_NOTE_FOR);
    if let Some(Some(root)) = window.root::<KimboWindow>() {
        root.update(cx, |root, cx| root.show_toast(toast, cx));
    } else {
        toast::show(cx, toast);
    }
}

/// The command line row: what is at the link's place, and whether an
/// install or uninstall is running.
struct CliRow {
    status: CliStatus,
    busy: bool,
}

/// Install (or Uninstall): runs off the UI thread (it may wait for the
/// administrator prompt), then shows the new status; a failure shows an
/// error toast in `window`.
fn cli_action(
    install: bool,
    row: Rc<RefCell<CliRow>>,
    view: gpui::WeakEntity<SettingsView>,
    window: &mut Window,
    cx: &mut App,
) {
    if std::mem::replace(&mut row.borrow_mut().busy, true) {
        return;
    }
    let paths = CliPaths::of(cx);
    let handle = window.window_handle().downcast::<KimboWindow>();
    let work = cx.background_spawn(async move {
        let result = if install {
            paths.install().map(|_| ())
        } else {
            paths.uninstall()
        };
        (result, paths.status())
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let (result, status) = work.await;
        cx.update(|cx| {
            {
                let mut row = row.borrow_mut();
                row.status = status;
                row.busy = false;
            }
            let _ = view.update(cx, |_, cx| cx.notify());
            if let Err(error) = result {
                let message = if install {
                    "Couldn't install the command line tool"
                } else {
                    "Couldn't uninstall the command line tool"
                };
                let toast = Toast::error(message).detail(error.to_string());
                let shown = handle.and_then(|h| {
                    h.update(cx, |root, _, cx| root.show_toast(toast.clone(), cx))
                        .ok()
                });
                if shown.is_none() {
                    toast::show(cx, toast);
                }
            }
        })
    })
    .detach();
}

pub(super) struct Advanced {
    scrollback: Entity<NumberField>,
    cli: Rc<RefCell<CliRow>>,
    cli_focus: FocusHandle,
    blink_focus: FocusHandle,
    crash_focus: FocusHandle,
    open_focus: FocusHandle,
    reset_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Advanced {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let lines = settings::current(cx).config.scrollback.lines;
        let (min, max, step) = SCROLLBACK;
        let scrollback = cx.new(|cx| {
            NumberField::new(
                SCROLLBACK_LABEL,
                min as f64,
                max as f64,
                step as f64,
                lines as f64,
                0,
                cx,
            )
        });
        let subscriptions =
            vec![
                cx.subscribe(&scrollback, |_, _, event: &NumberFieldEvent, cx| {
                    let NumberFieldEvent::Committed(v) = *event;
                    settings::update(cx, |s| s.config.scrollback.lines = v.round() as usize);
                }),
            ];
        Advanced {
            scrollback,
            cli: Rc::new(RefCell::new(CliRow {
                status: CliPaths::of(cx).status(),
                busy: false,
            })),
            cli_focus: cx.focus_handle(),
            blink_focus: cx.focus_handle(),
            crash_focus: cx.focus_handle(),
            open_focus: cx.focus_handle(),
            reset_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }
}

fn row(title: &'static str, description: Option<&'static str>, control: AnyElement) -> Row {
    Row {
        title: title.into(),
        description: description.map(Into::into),
        code: None,
        control,
    }
}

impl PageBody for Advanced {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        let style = chips(
            "advanced-cursor-style",
            &[
                (Style::Block, "Block"),
                (Style::Underline, "Underline"),
                (Style::Bar, "Bar"),
            ],
            Style::of(&current.config.cursor.style),
        )
        .aria_label(CURSOR_STYLE)
        .on_select(|style, _, cx| {
            settings::update(cx, |s| s.config.cursor.style = style.stored().into())
        })
        .into_any_element();
        let blink = switch(
            "advanced-cursor-blink",
            current.config.cursor.blink,
            false,
            CURSOR_BLINK,
        )
        .track_focus(&self.blink_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.config.cursor.blink = on))
        .into_any_element();
        let open = button(
            "advanced-open-config",
            "Open in editor",
            ButtonKind::Secondary,
            BUTTON_HEIGHT,
        )
        .track_focus(&self.open_focus)
        .on_click(open_in_editor)
        .into_any_element();
        let reset = button(
            "advanced-reset",
            "Reset…",
            ButtonKind::Danger,
            BUTTON_HEIGHT,
        )
        .track_focus(&self.reset_focus)
        .on_click(ask_reset)
        .into_any_element();
        let crash = switch(
            "advanced-crash-reports",
            current.config.telemetry.enabled,
            false,
            CRASH,
        )
        .track_focus(&self.crash_focus)
        .on_toggle(|on, window, cx| {
            settings::update(cx, |s| s.config.telemetry.enabled = on);
            if on {
                restart_note(window, cx);
            } else {
                crate::telemetry::turn_off();
            }
        })
        .into_any_element();
        let paths = CliPaths::of(cx);
        let cli_status = self.cli.borrow().status;
        let cli_control = match cli_status {
            CliStatus::Foreign => div().into_any_element(),
            status => {
                let install = status == CliStatus::Missing;
                let row = self.cli.clone();
                let view = cx.entity().downgrade();
                button(
                    "advanced-cli",
                    if install { "Install" } else { "Uninstall" },
                    ButtonKind::Secondary,
                    BUTTON_HEIGHT,
                )
                .disabled(self.cli.borrow().busy)
                .track_focus(&self.cli_focus)
                .on_click(move |window, cx| {
                    cli_action(install, row.clone(), view.clone(), window, cx)
                })
                .into_any_element()
            }
        };
        vec![
            Section {
                label: Some("Performance".into()),
                body: None,
                footer: None,
                rows: vec![row(
                    SCROLLBACK_LABEL,
                    Some("How many lines Kimbo keeps in memory per pane."),
                    self.scrollback.clone().into_any_element(),
                )],
            },
            Section {
                label: Some("Cursor".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(CURSOR_STYLE, None, style),
                    row(CURSOR_BLINK, None, blink),
                ],
            },
            Section {
                label: Some("Config".into()),
                body: None,
                footer: None,
                rows: vec![
                    Row {
                        title: CONFIG.into(),
                        description: None,
                        code: Some(shown_path(settings::data(cx)).into()),
                        control: open,
                    },
                    row(
                        RESET,
                        Some("Clears your preferences and applies the defaults."),
                        reset,
                    ),
                ],
            },
            Section {
                label: Some("Command line".into()),
                body: None,
                footer: None,
                rows: vec![Row {
                    title: CLI_ROW.into(),
                    description: Some(
                        format!(
                            "Open folders in {} from any terminal with {CLI_NAME} <folder>.",
                            crate::APP_NAME
                        )
                        .into(),
                    ),
                    code: Some(paths.status_text(cli_status).into()),
                    control: cli_control,
                }],
            },
            Section {
                label: Some("Privacy".into()),
                body: None,
                footer: None,
                rows: vec![row(
                    CRASH,
                    Some("Opt-in. Sends reports of internal app errors to Sentry. No command output, no terminal content, no machine name. Turning it on takes effect after a restart. Turning it off takes effect at once."),
                    crash,
                )],
            },
        ]
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let lines = settings::current(cx).config.scrollback.lines;
        self.scrollback
            .update(cx, |n, cx| n.set_value(lines as f64, cx));
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        vec![
            (SCROLLBACK_LABEL.into(), self.scrollback.focus_handle(cx)),
            (CURSOR_BLINK.into(), self.blink_focus.clone()),
            ("Open in editor".into(), self.open_focus.clone()),
            ("Reset…".into(), self.reset_focus.clone()),
        ]
        .into_iter()
        .chain(
            (self.cli.borrow().status != CliStatus::Foreign)
                .then(|| (CLI_ROW.into(), self.cli_focus.clone())),
        )
        .chain([(CRASH.into(), self.crash_focus.clone())])
        .collect()
    }

    /// `Scrollback lines`: the field's text. `Config file`: the path the
    /// row shows.
    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            SCROLLBACK_LABEL => Some(self.scrollback.read(cx).text(cx)),
            CONFIG => Some(shown_path(settings::data(cx))),
            CLI_ROW => Some(CliPaths::of(cx).status_text(self.cli.borrow().status)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn config_path_is_shown_under_the_home_folder() {
        let data = DataPaths::for_home(std::path::Path::new("/Users/someone"));
        let folder = if cfg!(feature = "crossover") {
            "kimbo"
        } else {
            "kimbo-next"
        };
        let want = format!("~/Library/Application Support/{folder}/config.toml");
        assert_eq!(shown_path(Some(&data)), want);
        assert_eq!(shown_path(None), want);
        let elsewhere = DataPaths::new(PathBuf::from("/a/kimbo"), PathBuf::from("/b/next"));
        assert_eq!(shown_path(Some(&elsewhere)), "/b/next/config.toml");
    }

    #[test]
    fn cursor_styles_round_trip() {
        for style in [Style::Block, Style::Underline, Style::Bar] {
            assert_eq!(Style::of(style.stored()), style);
        }
        assert_eq!(Style::of("nonsense"), Style::Block);
    }
}
