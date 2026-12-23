//! General: startup and the bell (the Window rows are on
//! Appearance). Every row is live.

use std::path::Path;

use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, Focusable, SharedString, Subscription, Window};

use super::PageBody;
use crate::settings::model::{detect_shell, shell_path, OpenOnLaunch, ShellChoice};
use crate::settings::{self, model::Settings};
use crate::settings_ui::setting::{Group, Row, Section, Setting};
use crate::settings_ui::{SettingsEvent, SettingsView};
use crate::ui::{button, switch, ButtonKind, Select, SelectEvent};

const OPEN_ON_LAUNCH: Setting = Setting::new("Open on launch", "What Kimbo does when you open it.")
    .words(&["startup", "restore", "session", "tabs"]);
const DEFAULT_SHELL: Setting =
    Setting::new("Default shell", "Detected at ").words(&["zsh", "bash", "fish", "nushell"]);
const CONFIRM_QUIT: Setting = Setting::new(
    "Confirm before quitting with active panes",
    "Asks before closing a window with running processes.",
)
.words(&["close", "exit", "warn"]);
const SHOW_WELCOME: Setting = Setting::new(
    "Show welcome on startup",
    "Show the keyboard-shortcut intro when Kimbo launches.",
)
.words(&["intro", "tour"]);
const PREVIEW_WELCOME: Setting = Setting::new(
    "Preview welcome popup",
    "Opens the first-run popup right now.",
)
.words(&["intro", "tour"]);
const BELL_VISUAL: Setting = Setting::new(
    "Flash on bell",
    "Briefly flash the pane when a BEL character (0x07) is received.",
)
.words(&["blink", "alert"]);
const BELL_SOUND: Setting = Setting::new(
    "Play sound on bell",
    "Play a short beep when a BEL character is received.",
)
.words(&["mute", "beep", "audio", "alert"]);
const NOTIFY_PROGRAMS: Setting = Setting::new(
    "Notifications from programs",
    "When a program in a pane you are not looking at sends one, such as a build that is done.",
)
.words(&["alerts", "messages", "OSC"]);
const PROGRAMS_COPY: Setting = Setting::new("Let programs copy to the clipboard", "For tmux, Vim and other programs, also over SSH. Kimbo tells you when a pane you are not looking at copies.").words(&["OSC 52", "paste"]);
const OPTION_AS_ALT: Setting = Setting::new("Option key sends Alt", "For shortcuts like ⌥B and ⌥F in your shell, Vim or Emacs. Option then no longer types characters such as @ or €.").words(&["meta", "keyboard"]);
const CONFIRM_PASTE: Setting = Setting::new(
    "Ask before pasting several lines",
    "Only when the program in the pane would run each line right away.",
)
.words(&["warn", "clipboard", "multiline"]);
const MARKDOWN_READER: Setting = Setting::new(
    "Read Markdown files in Kimbo",
    "⌘-click a Markdown file to read it beside the terminal. Off, it opens in your default app.",
)
.words(&["md", "viewer", "preview", "document"]);

const BELL_GROUP: Group = Group::new(
    "Bell and notifications",
    &[&BELL_VISUAL, &BELL_SOUND, &NOTIFY_PROGRAMS, &PROGRAMS_COPY],
);
const KEYBOARD_GROUP: Group = Group::new("Keyboard", &[&OPTION_AS_ALT, &CONFIRM_PASTE]);
const FILES_GROUP: Group = Group::new("Files", &[&MARKDOWN_READER]);
const STARTUP_GROUP: Group = Group::new(
    "Startup",
    &[
        &OPEN_ON_LAUNCH,
        &DEFAULT_SHELL,
        &CONFIRM_QUIT,
        &SHOW_WELCOME,
        &PREVIEW_WELCOME,
    ],
);

pub(super) const GROUPS: &[Group] = &[STARTUP_GROUP, BELL_GROUP, KEYBOARD_GROUP, FILES_GROUP];
const BUTTON_HEIGHT: f32 = 32.0;

pub(super) struct General {
    open_on_launch: Entity<Select>,
    shell: Entity<Select>,
    preview_focus: FocusHandle,
    confirm_quit_focus: FocusHandle,
    show_welcome_focus: FocusHandle,
    bell_visual_focus: FocusHandle,
    bell_sound_focus: FocusHandle,
    notify_programs_focus: FocusHandle,
    programs_copy_focus: FocusHandle,
    option_as_alt_focus: FocusHandle,
    confirm_paste_focus: FocusHandle,
    markdown_reader_focus: FocusHandle,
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
                OPEN_ON_LAUNCH.title,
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
                DEFAULT_SHELL.title,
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
            preview_focus: cx.focus_handle(),
            confirm_quit_focus: cx.focus_handle(),
            show_welcome_focus: cx.focus_handle(),
            bell_visual_focus: cx.focus_handle(),
            bell_sound_focus: cx.focus_handle(),
            notify_programs_focus: cx.focus_handle(),
            programs_copy_focus: cx.focus_handle(),
            option_as_alt_focus: cx.focus_handle(),
            confirm_paste_focus: cx.focus_handle(),
            markdown_reader_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }
}

impl General {
    fn bell(&self, current: &Settings) -> Section {
        Section::new(BELL_GROUP).rows(vec![
            Row::new(
                &BELL_VISUAL,
                setting_switch(
                    "general-bell-visual",
                    BELL_VISUAL.title,
                    current.prefs.bell_visual,
                    &self.bell_visual_focus,
                    |s, on| s.prefs.bell_visual = on,
                ),
            ),
            Row::new(
                &BELL_SOUND,
                setting_switch(
                    "general-bell-sound",
                    BELL_SOUND.title,
                    current.prefs.bell_sound,
                    &self.bell_sound_focus,
                    |s, on| s.prefs.bell_sound = on,
                ),
            ),
            Row::new(
                &NOTIFY_PROGRAMS,
                setting_switch(
                    "general-notify-programs",
                    NOTIFY_PROGRAMS.title,
                    current.prefs.notify_programs,
                    &self.notify_programs_focus,
                    |s, on| s.prefs.notify_programs = on,
                ),
            ),
            Row::new(
                &PROGRAMS_COPY,
                setting_switch(
                    "general-programs-copy",
                    PROGRAMS_COPY.title,
                    current.prefs.programs_copy,
                    &self.programs_copy_focus,
                    |s, on| s.prefs.programs_copy = on,
                ),
            ),
        ])
    }

    fn keyboard(&self, current: &Settings) -> Section {
        Section::new(KEYBOARD_GROUP).rows(vec![
            Row::new(
                &OPTION_AS_ALT,
                setting_switch(
                    "general-option-as-alt",
                    OPTION_AS_ALT.title,
                    current.prefs.option_as_alt,
                    &self.option_as_alt_focus,
                    |s, on| s.prefs.option_as_alt = on,
                ),
            ),
            Row::new(
                &CONFIRM_PASTE,
                setting_switch(
                    "general-confirm-paste",
                    CONFIRM_PASTE.title,
                    current.prefs.confirm_paste,
                    &self.confirm_paste_focus,
                    |s, on| s.prefs.confirm_paste = on,
                ),
            ),
        ])
    }
}

impl General {
    fn files(&self, current: &Settings) -> Section {
        Section::new(FILES_GROUP).rows(vec![Row::new(
            &MARKDOWN_READER,
            setting_switch(
                "general-markdown-reader",
                MARKDOWN_READER.title,
                current.prefs.markdown_reader,
                &self.markdown_reader_focus,
                |s, on| s.prefs.markdown_reader = on,
            ),
        )])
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
            view.update(cx, |_, cx| cx.emit(SettingsEvent::ShowWelcome))
                .ok();
        })
        .into_any_element();
        vec![
            Section::new(STARTUP_GROUP).rows(vec![
                Row::new(&OPEN_ON_LAUNCH, self.open_on_launch.clone()),
                Row::new(&DEFAULT_SHELL, self.shell.clone()).code(shell),
                Row::new(
                    &CONFIRM_QUIT,
                    setting_switch(
                        "general-confirm-quit",
                        CONFIRM_QUIT.title,
                        current.prefs.confirm_quit,
                        &self.confirm_quit_focus,
                        |s, on| s.prefs.confirm_quit = on,
                    ),
                ),
                Row::new(
                    &SHOW_WELCOME,
                    setting_switch(
                        "general-show-welcome-on-startup",
                        SHOW_WELCOME.title,
                        current.config.welcome.show_on_startup,
                        &self.show_welcome_focus,
                        |s, on| s.config.welcome.show_on_startup = on,
                    ),
                ),
                Row::new(&PREVIEW_WELCOME, preview),
            ]),
            self.bell(&current),
            self.keyboard(&current),
            self.files(&current),
        ]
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
            (
                OPEN_ON_LAUNCH.title.into(),
                self.open_on_launch.focus_handle(cx),
            ),
            (DEFAULT_SHELL.title.into(), self.shell.focus_handle(cx)),
            (CONFIRM_QUIT.title.into(), self.confirm_quit_focus.clone()),
            (SHOW_WELCOME.title.into(), self.show_welcome_focus.clone()),
            (PREVIEW_WELCOME.title.into(), self.preview_focus.clone()),
            (BELL_VISUAL.title.into(), self.bell_visual_focus.clone()),
            (BELL_SOUND.title.into(), self.bell_sound_focus.clone()),
            (
                NOTIFY_PROGRAMS.title.into(),
                self.notify_programs_focus.clone(),
            ),
            (PROGRAMS_COPY.title.into(), self.programs_copy_focus.clone()),
            (OPTION_AS_ALT.title.into(), self.option_as_alt_focus.clone()),
            (CONFIRM_PASTE.title.into(), self.confirm_paste_focus.clone()),
            (
                MARKDOWN_READER.title.into(),
                self.markdown_reader_focus.clone(),
            ),
        ]
    }
}
