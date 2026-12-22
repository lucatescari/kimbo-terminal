//! Kimbo: the mascot badge (shown or not, its corner), its skin
//! (Choose your Kimbo, new in Kimbo 2) and the shell integration
//! switch. Turning the integration on writes the three
//! scripts to the data folder off the UI thread, then shows the line
//! to add to the shell's rc file with a Copy button.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    HighlightStyle, SharedString, StyledText, Subscription, WeakEntity, Window,
};

use super::{appearance, PageBody, Row, Section};
use crate::look::icons::Icon;
use crate::look::metrics::RADIUS_CARD;
use crate::look::skin::{self, Picture};
use crate::look::{self, text, TokenKey};
use crate::settings::{self, model::Settings, shell};
use crate::settings_ui::SettingsView;
use crate::ui::{button, selectable_card, switch, ButtonKind, Select, SelectEvent};

const SHOW: &str = "Show Kimbo";
const RESTS: &str = "Rest when idle";
const CORNER: &str = "Corner";
const SHELL: &str = "Enable shell integration";
/// The skin picker's section (new in Kimbo 2).
pub(super) const SKIN_SECTION: &str = "Choose your Kimbo";
/// A skin card's picture box (the mascot contained in it).
const SKIN_PICTURE: (f32, f32) = (96.0, 83.0);
const COPY: &str = "Copy";
const COPIED: &str = "Copied";
const COPY_FAILED: &str = "Copy failed";
/// How long the Copy button reads `Copied`.
pub(super) const COPIED_FOR: Duration = Duration::from_millis(1500);
const PARAGRAPH: &str = "Lets Kimbo react to command success (happy) and failure (sad), show live status, and pick up cwd changes.";
const BUTTON_HEIGHT: f32 = 32.0;
const CODE_PAD_Y: f32 = 12.0;
const CODE_PAD_X: f32 = 14.0;
const CODE_GAP: f32 = 8.0;
const CODE_MARGIN_TOP: f32 = 4.0;
const PARAGRAPH_MARGIN_BOTTOM: f32 = 4.0;

/// The scripts' install, while the integration is on.
#[derive(Default)]
struct Install {
    /// Bumped on every start, so a write that finishes after the switch
    /// went off (or on again) is ignored.
    generation: u64,
    running: bool,
    /// The folder written, or the error's text.
    result: Option<Result<PathBuf, String>>,
}

#[derive(Default)]
struct CopyState {
    generation: u64,
    /// `None`: the button reads Copy.
    shown: Option<&'static str>,
}

#[derive(Default)]
struct State {
    install: Install,
    copy: CopyState,
}

pub(super) struct Kimbo {
    corner: Entity<Select>,
    show_focus: FocusHandle,
    rests_focus: FocusHandle,
    /// One focus handle per skin card, in [`skin::all`]'s order.
    skin_focus: Vec<FocusHandle>,
    shell_focus: FocusHandle,
    copy_focus: FocusHandle,
    state: Rc<RefCell<State>>,
    _subscriptions: Vec<Subscription>,
}

fn options(pairs: &[(&'static str, &'static str)]) -> Vec<(SharedString, SharedString)> {
    pairs
        .iter()
        .map(|(v, l)| (SharedString::from(*v), SharedString::from(*l)))
        .collect()
}

/// The shell new panes start.
fn shell_path(settings: &Settings) -> String {
    let stored = settings.config.general.default_shell.trim();
    if stored.is_empty() {
        "/bin/zsh".into()
    } else {
        stored.into()
    }
}

impl Kimbo {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let current = settings::current(cx).clone();
        let corner = cx.new(|cx| {
            Select::new(
                CORNER,
                options(&[
                    ("bottom_right", "Bottom right"),
                    ("bottom_left", "Bottom left"),
                    ("top_right", "Top right"),
                    ("top_left", "Top left"),
                ]),
                current.config.kimbo.corner.clone().into(),
                cx,
            )
        });
        let subscriptions = vec![cx.subscribe(&corner, |_, _, event: &SelectEvent, cx| {
            let SelectEvent::Changed(value) = event;
            let value = value.to_string();
            settings::update(cx, |s| s.config.kimbo.corner = value);
        })];
        let mut page = Kimbo {
            corner,
            show_focus: cx.focus_handle(),
            rests_focus: cx.focus_handle(),
            skin_focus: skin::all().iter().map(|_| cx.focus_handle()).collect(),
            shell_focus: cx.focus_handle(),
            copy_focus: cx.focus_handle(),
            state: Rc::default(),
            _subscriptions: subscriptions,
        };
        page.follow_switch(cx);
        page
    }

    /// Starts the scripts' install when the integration is on and it has
    /// not run yet; forgets it when the integration is off.
    fn follow_switch(&mut self, cx: &mut Context<SettingsView>) {
        let on = settings::current(cx).config.kimbo.shell_integration;
        let mut state = self.state.borrow_mut();
        if !on {
            state.install.generation += 1;
            state.install.running = false;
            state.install.result = None;
            return;
        }
        if state.install.running || state.install.result.is_some() {
            return;
        }
        state.install.generation += 1;
        state.install.running = true;
        let generation = state.install.generation;
        drop(state);
        let data = settings::data(cx).cloned();
        let shared = self.state.clone();
        cx.spawn(async move |view: WeakEntity<SettingsView>, cx| {
            // File I/O never runs on the UI thread.
            let result = cx
                .background_spawn(async move {
                    match data {
                        Some(data) => shell::write_scripts(&data).map_err(|e| format!("{e:#}")),
                        None => Err("no data folder".to_string()),
                    }
                })
                .await;
            {
                let mut state = shared.borrow_mut();
                if state.install.generation != generation {
                    return;
                }
                state.install.running = false;
                state.install.result = Some(result);
            }
            view.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// The source line, once the scripts are written.
    fn source_line(&self, cx: &App) -> Option<String> {
        let state = self.state.borrow();
        let Some(Ok(dir)) = &state.install.result else {
            return None;
        };
        Some(shell::source_line(dir, &shell_path(settings::current(cx))))
    }

    fn hint(&self, cx: &App) -> Option<String> {
        self.source_line(cx)?;
        Some(format!(
            "Add this line to your shell rc (detected: {})",
            shell::script_for(&shell_path(settings::current(cx)))
        ))
    }

    fn error(&self) -> Option<String> {
        match &self.state.borrow().install.result {
            Some(Err(e)) => Some(format!("Failed to install shell scripts: {e}")),
            _ => None,
        }
    }

    fn copy_label(&self) -> &'static str {
        self.state.borrow().copy.shown.unwrap_or(COPY)
    }

    /// The code block under the switch, or the install's error.
    fn footer(&self, cx: &mut Context<SettingsView>) -> Option<gpui::AnyElement> {
        let look = look::current(cx).clone();
        if let Some(error) = self.error() {
            return Some(
                text::desc(div())
                    .debug_selector(|| "shell-error".into())
                    .mt(px(CODE_MARGIN_TOP))
                    .text_color(look.color(TokenKey::Red))
                    .child(error)
                    .into_any_element(),
            );
        }
        let line = self.source_line(cx)?;
        let hint = self.hint(cx)?;
        let view = cx.entity().downgrade();
        let state = self.state.clone();
        let copied_line = line.clone();
        let copy = button(
            "kimbo-copy",
            self.copy_label(),
            ButtonKind::Secondary,
            BUTTON_HEIGHT,
        )
        .leading_icon(Icon::Copy)
        .track_focus(&self.copy_focus)
        .on_click(move |_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied_line.clone()));
            let ok = cx
                .read_from_clipboard()
                .and_then(|c| c.text())
                .is_some_and(|t| t == copied_line);
            let generation = {
                let mut s = state.borrow_mut();
                s.copy.generation += 1;
                s.copy.shown = Some(if ok { COPIED } else { COPY_FAILED });
                s.copy.generation
            };
            view.update(cx, |_, cx| cx.notify()).ok();
            let state = state.clone();
            let view = view.clone();
            cx.spawn(async move |cx: &mut gpui::AsyncApp| {
                cx.background_executor().timer(COPIED_FOR).await;
                {
                    let mut s = state.borrow_mut();
                    if s.copy.generation != generation {
                        return;
                    }
                    s.copy.shown = None;
                }
                view.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        });
        Some(
            div()
                .id("shell-code")
                .debug_selector(|| "shell-code".into())
                .flex()
                .flex_col()
                .gap(px(CODE_GAP))
                .mt(px(CODE_MARGIN_TOP))
                .py(px(CODE_PAD_Y))
                .px(px(CODE_PAD_X))
                .rounded(px(RADIUS_CARD))
                .bg(look.color(TokenKey::Raised))
                .child(
                    text::desc(div())
                        .text_color(look.color(TokenKey::Fg2))
                        .child(hint),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(CODE_GAP))
                        .child(
                            text::mono(div())
                                .flex_1()
                                .min_w_0()
                                .text_color(look.color(TokenKey::Fg))
                                .child(line),
                        )
                        .child(copy),
                )
                .into_any_element(),
        )
    }
}

/// The paragraph with `happy` in `green` and `sad` in `red`.
fn paragraph(cx: &App) -> gpui::AnyElement {
    let look = look::current(cx);
    // The words inside "(happy)" and "(sad)".
    let colour = |word: &str, token: TokenKey| {
        let start = PARAGRAPH
            .find(&format!("({word})"))
            .expect("the word is in the paragraph")
            + 1;
        (
            start..start + word.len(),
            HighlightStyle {
                color: Some(look.color(token)),
                ..Default::default()
            },
        )
    };
    let highlights = vec![
        colour("happy", TokenKey::Green),
        colour("sad", TokenKey::Red),
    ];
    text::desc(div())
        .debug_selector(|| "shell-paragraph".into())
        .mb(px(PARAGRAPH_MARGIN_BOTTOM))
        .text_color(look.color(TokenKey::Fg2))
        .child(StyledText::new(PARAGRAPH).with_highlights(highlights))
        .into_any_element()
}

/// The skin cards: the kit's selectable card, as the theme cards (same
/// grid, ring, badge and motion), each skin's normal picture as its media
/// and its name as its title. Picking saves `kimboSkin`, and the mascot in
/// every window takes it on its next frame.
fn skin_cards(selected: &str, focus: &[FocusHandle], cx: &App) -> AnyElement {
    let look = look::current(cx).clone();
    let selected = skin::skin(selected).id;
    gpui::div()
        .id("skin-cards")
        .role(gpui::Role::RadioGroup)
        .aria_label(SKIN_SECTION)
        .grid()
        .grid_cols(appearance::GRID_COLUMNS)
        .gap(gpui::px(appearance::GRID_GAP))
        .children(skin::all().into_iter().zip(focus).map(|(s, focus)| {
            let id = s.id;
            selectable_card(format!("skin-card:{id}"), s.name, s.name)
                .selected(id == selected, format!("skin-active:{id}"))
                .media(
                    gpui::div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(gpui::px(appearance::PREVIEW_HEIGHT))
                        .rounded_t(gpui::px(appearance::PREVIEW_RADIUS))
                        .bg(look.color(TokenKey::Raised))
                        .border_b(gpui::px(crate::look::metrics::LINE))
                        .border_color(look.color(TokenKey::Line))
                        .child(
                            gpui::img(s.path(Picture::Normal))
                                .w(gpui::px(SKIN_PICTURE.0))
                                .h(gpui::px(SKIN_PICTURE.1))
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .track_focus(focus)
                .on_pick(move |_, cx| settings::update(cx, |st| st.prefs.kimbo_skin = id.into()))
        }))
        .into_any_element()
}

impl PageBody for Kimbo {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        while self.skin_focus.len() < skin::all().len() {
            self.skin_focus.push(cx.focus_handle());
        }
        let show = switch("kimbo-enabled", current.config.kimbo.enabled, false, SHOW)
            .track_focus(&self.show_focus)
            .on_toggle(|on, _, cx| settings::update(cx, |s| s.config.kimbo.enabled = on))
            .into_any_element();
        let integration = switch(
            "kimbo-shell-integration",
            current.config.kimbo.shell_integration,
            false,
            SHELL,
        )
        .track_focus(&self.shell_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.config.kimbo.shell_integration = on))
        .into_any_element();
        let rests = switch("kimbo-rests", current.prefs.kimbo_rests, false, RESTS)
            .track_focus(&self.rests_focus)
            .on_toggle(|on, _, cx| settings::update(cx, |s| s.prefs.kimbo_rests = on))
            .into_any_element();
        let footer = self.footer(cx);
        vec![
            Section {
                label: Some("Widget".into()),
                body: None,
                rows: vec![
                    Row {
                        title: SHOW.into(),
                        description: Some(
                            "Hides the mascot without disabling the Kimbo system (shell integration, events)."
                                .into(),
                        ),
                        code: None,
                        control: show,
                    },
                    Row {
                        title: RESTS.into(),
                        description: Some(
                            "After two minutes without typing, Kimbo falls asleep and lies still, which saves battery. Off: Kimbo keeps moving."
                                .into(),
                        ),
                        code: None,
                        control: rests,
                    },
                    Row {
                        title: CORNER.into(),
                        description: Some("Where Kimbo docks inside the focused pane.".into()),
                        code: None,
                        control: self.corner.clone().into_any_element(),
                    },
                ],
                footer: None,
            },
            Section {
                label: Some(SKIN_SECTION.into()),
                body: Some(skin_cards(&current.prefs.kimbo_skin, &self.skin_focus, cx)),
                footer: None,
                rows: Vec::new(),
            },
            Section {
                label: Some("Shell integration".into()),
                body: Some(paragraph(cx)),
                rows: vec![Row {
                    title: SHELL.into(),
                    description: None,
                    code: None,
                    control: integration,
                }],
                footer,
            },
        ]
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let corner: SharedString = settings::current(cx).config.kimbo.corner.clone().into();
        self.corner.update(cx, |s, cx| s.set_value(corner, cx));
        self.follow_switch(cx);
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        let mut out = vec![
            (SHOW.into(), self.show_focus.clone()),
            (RESTS.into(), self.rests_focus.clone()),
            (CORNER.into(), self.corner.focus_handle(cx)),
        ];
        out.extend(
            skin::all()
                .into_iter()
                .zip(&self.skin_focus)
                .map(|(s, f)| (SharedString::from(s.name), f.clone())),
        );
        out.push((SHELL.into(), self.shell_focus.clone()));
        if self.source_line(cx).is_some() {
            out.push((COPY.into(), self.copy_focus.clone()));
        }
        out
    }

    /// `Corner`: the select's value. `shell-source`, `shell-hint`: the
    /// code block's line and hint; `shell-copy`: the Copy button's text;
    /// `shell-error`: the failed install's message.
    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            CORNER => Some(self.corner.read(cx).value().to_string()),
            SKIN_SECTION => Some(
                skin::skin(&settings::current(cx).prefs.kimbo_skin)
                    .name
                    .into(),
            ),
            "shell-source" => self.source_line(cx),
            "shell-hint" => self.hint(cx),
            "shell-copy" => self.source_line(cx).map(|_| self.copy_label().to_string()),
            "shell-error" => self.error(),
            _ => None,
        }
    }
}
