//! Advanced: history, the config file and the reset, the command
//! line tool (`crate::cli`: installed only on a click here), and the crash
//! report opt-in (`crate::telemetry`, read at launch, so turning it on says
//! it takes effect after a restart; turning it off closes the client now). Scrollback applies live to every
//! pane in every window through the settings store.

use gpui::prelude::*;
use gpui::{
    div, App, AsyncApp, ClipboardItem, Context, Entity, FocusHandle, Focusable, PromptLevel,
    SharedString, Subscription, Window,
};

use std::cell::RefCell;
use std::rc::Rc;

use super::PageBody;
use crate::cli::{show::CLAUDE_LINE, CliPaths, CliStatus, CLI_NAME};
use crate::data::{DataPaths, CONFIG_FILE};
use crate::notice::{self, Toast};
use crate::settings::model::SCROLLBACK;
use crate::settings::{self};
use crate::settings_ui::setting::{Group, Row, Section, Setting};
use crate::settings_ui::SettingsView;
use crate::ui::{button, switch, ButtonKind, NumberField, NumberFieldEvent};

const SCROLLBACK_LABEL: Setting = Setting::new(
    "Scrollback lines",
    "How many lines Kimbo keeps in memory per pane.",
)
.words(&["history", "buffer", "memory"]);
const CONFIG: Setting = Setting::new("Config file", "").words(&["toml", "edit", "settings"]);
const RESET: Setting = Setting::new(
    "Reset all settings",
    "Clears your preferences and applies the defaults.",
)
.words(&["defaults", "clear"]);
const CRASH: Setting = Setting::new("Send anonymous crash reports", "Opt-in. Sends reports of internal app errors to Sentry. No command output, no terminal content, no machine name. Turning it on takes effect after a restart. Turning it off takes effect at once.").words(&["telemetry", "sentry", "privacy"]);
const CLI_ROW: Setting = Setting::new(
    "Command line tool",
    "Open folders in Kimbo from any terminal.",
)
.words(&["CLI", "terminal", "install"]);
const CLAUDE_SHOWS: Setting = Setting::new(
    "Let Claude show you files",
    "With the command line tool installed, kimbo show <file.md> puts a Markdown file beside the terminal. Copy this instruction into your CLAUDE.md, and Claude does it when a plan or a report is ready.",
)
.words(&["markdown", "reader", "plan", "kimbo show", "copy"]);

const PERFORMANCE_GROUP: Group = Group::new("Performance", &[&SCROLLBACK_LABEL]);
const CONFIG_GROUP: Group = Group::new("Config", &[&CONFIG, &RESET]);
const CLI_GROUP: Group = Group::new("Command line", &[&CLI_ROW, &CLAUDE_SHOWS]);
const PRIVACY_GROUP: Group = Group::new("Privacy", &[&CRASH]);

pub(super) const GROUPS: &[Group] = &[PERFORMANCE_GROUP, CONFIG_GROUP, CLI_GROUP, PRIVACY_GROUP];
/// The toast after the crash report switch turns on.
const RESTART_NOTE: &str = "Takes effect after a restart.";
const RESTART_NOTE_FOR: std::time::Duration = std::time::Duration::from_millis(2500);
const COPIED_NOTE: &str = "Copied. Paste it into your CLAUDE.md.";
const COPIED_NOTE_FOR: std::time::Duration = std::time::Duration::from_millis(2500);
const BUTTON_HEIGHT: f32 = 32.0;
/// The data folder under the home folder, as [`DataPaths::for_home`]
/// makes it: what the Config file row shows after `~/`.
const DATA_UNDER_HOME: &str = "Library/Application Support/kimbo";

/// The config.toml with `~` for the home folder.
fn shown_path(data: Option<&DataPaths>) -> String {
    let fallback = format!("~/{DATA_UNDER_HOME}/{CONFIG_FILE}");
    let Some(data) = data else {
        return fallback;
    };
    let Some(path) = data.path(CONFIG_FILE) else {
        return fallback;
    };
    let home = data
        .dir()
        .ancestors()
        .nth(3)
        .filter(|home| home.join(DATA_UNDER_HOME) == data.dir());
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
    }
}

/// Open in editor: writes the config.toml from the current settings
/// when it does not exist yet (off the UI thread, through the store's
/// ordered writer), then opens it with the system's editor. A failed
/// write shows an error toast in `window`.
fn open_in_editor(window: &mut Window, cx: &mut App) {
    let Some(data) = settings::data(cx).cloned() else {
        return;
    };
    let Some(path) = data.path(CONFIG_FILE) else {
        return;
    };
    let written = settings::store::materialise_config(cx);
    let handle = window.window_handle();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let written = written.await;
        cx.update(|cx| match written {
            Ok(()) => cx.open_with_system(&path),
            Err(error) => {
                let toast = Toast::error("Couldn't open config in editor")
                    .detail(format!("{}\n{error}", path.display()));
                notice::show_in(cx, Some(handle), toast);
            }
        })
    })
    .detach();
}

/// Reset…: asks first; `Reset` puts every setting back to its default,
/// both files rewritten and applied live.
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
    notice::show_in(cx, Some(window.window_handle()), toast);
}

fn copy_claude_line(window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(CLAUDE_LINE.to_owned()));
    let toast = Toast::info(COPIED_NOTE).duration(COPIED_NOTE_FOR);
    notice::show_in(cx, Some(window.window_handle()), toast);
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
    let handle = window.window_handle();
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
            view.update(cx, |_, cx| cx.notify()).ok();
            if let Err(error) = result {
                let message = if install {
                    "Couldn't install the command line tool"
                } else {
                    "Couldn't uninstall the command line tool"
                };
                let toast = Toast::error(message).detail(error.to_string());
                notice::show_in(cx, Some(handle), toast);
            }
        })
    })
    .detach();
}

pub(super) struct Advanced {
    scrollback: Entity<NumberField>,
    cli: Rc<RefCell<CliRow>>,
    cli_focus: FocusHandle,
    claude_shows_focus: FocusHandle,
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
                SCROLLBACK_LABEL.title,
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
            claude_shows_focus: cx.focus_handle(),
            crash_focus: cx.focus_handle(),
            open_focus: cx.focus_handle(),
            reset_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }
}

impl PageBody for Advanced {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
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
            CRASH.title,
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
        let claude_shows = button(
            "advanced-claude-shows",
            "Copy instruction",
            ButtonKind::Secondary,
            BUTTON_HEIGHT,
        )
        .track_focus(&self.claude_shows_focus)
        .on_click(copy_claude_line)
        .into_any_element();
        vec![
            Section::new(PERFORMANCE_GROUP)
                .rows(vec![Row::new(&SCROLLBACK_LABEL, self.scrollback.clone())]),
            Section::new(CONFIG_GROUP).rows(vec![
                Row::new(&CONFIG, open).code(shown_path(settings::data(cx))),
                Row::new(&RESET, reset),
            ]),
            Section::new(CLI_GROUP).rows(vec![
                Row::new(&CLI_ROW, cli_control)
                    .describe(Some(
                        format!(
                            "Open folders in {} from any terminal with {CLI_NAME} <folder>.",
                            crate::APP_NAME
                        )
                        .into(),
                    ))
                    .code(paths.status_text(cli_status)),
                Row::new(&CLAUDE_SHOWS, claude_shows),
            ]),
            Section::new(PRIVACY_GROUP).rows(vec![Row::new(&CRASH, crash)]),
        ]
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let lines = settings::current(cx).config.scrollback.lines;
        self.scrollback
            .update(cx, |n, cx| n.set_value(lines as f64, cx));
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        vec![
            (
                SCROLLBACK_LABEL.title.into(),
                self.scrollback.focus_handle(cx),
            ),
            ("Open in editor".into(), self.open_focus.clone()),
            ("Reset…".into(), self.reset_focus.clone()),
        ]
        .into_iter()
        .chain(
            (self.cli.borrow().status != CliStatus::Foreign)
                .then(|| (CLI_ROW.title.into(), self.cli_focus.clone())),
        )
        .chain([
            (CLAUDE_SHOWS.title.into(), self.claude_shows_focus.clone()),
            (CRASH.title.into(), self.crash_focus.clone()),
        ])
        .collect()
    }

    /// `Scrollback lines`: the field's text. `Config file`: the path the
    /// row shows.
    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            label if SCROLLBACK_LABEL.is(label) => Some(self.scrollback.read(cx).text(cx)),
            label if CONFIG.is(label) => Some(shown_path(settings::data(cx))),
            label if CLI_ROW.is(label) => {
                Some(CliPaths::of(cx).status_text(self.cli.borrow().status))
            }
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
        let want = "~/Library/Application Support/kimbo/config.toml";
        assert_eq!(shown_path(Some(&data)), want);
        assert_eq!(shown_path(None), want);
        let elsewhere = DataPaths::new(PathBuf::from("/b/kimbo"));
        assert_eq!(shown_path(Some(&elsewhere)), "/b/kimbo/config.toml");
    }
}
