//! Workspaces: whether Kimbo auto-detects projects, and the folders the
//! palette's Projects mode scans (`workspace.scan_dirs`), in order. Rows
//! move up and down, change through the folder picker, or go away; `Add
//! directory` picks a new one. Every change goes through the settings
//! store, so the palette's next scan uses the new list at once.

use std::cell::RefCell;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, ClickEvent, Context, FocusHandle, PathPromptOptions, Role,
    SharedString, Window,
};

use super::{PageBody, Row, Section};
use crate::look::icons::Icon;
use crate::look::metrics::{DISABLED_OPACITY, ICON_SIZE, LINE, RADIUS_ROW_TIGHT, RADIUS_SM};
use crate::look::ui::{icon, tooltip};
use crate::look::widgets::{
    button, context, density_row_pad, swallow_mouse, switch, tab_moves, ButtonKind, Press,
    BUTTON_CONTEXT,
};
use crate::look::{self, text, TokenKey};
use crate::settings::{self, model::Settings};
use crate::settings_ui::SettingsView;

const AUTO_DETECT: &str = "Auto-detect projects";
const ADD: &str = "Add directory";
const EMPTY: &str = "No scan directories.";
/// The tile at a row's left.
const TILE: f32 = 28.0;
/// The Move up / Move down buttons.
const MOVE_BUTTON: f32 = 28.0;
/// The small ghost buttons (the board's smallest size).
const ROW_BUTTON_HEIGHT: f32 = 30.0;
/// The primary `Add directory` button.
const ADD_HEIGHT: f32 = 32.0;
/// Between the tile, the text and the actions (my call).
const ROW_GAP: f32 = 12.0;
/// Between the action buttons (my call).
const ACTION_GAP: f32 = 4.0;
/// Above `Add directory` (today's 12).
const ADD_MARGIN_TOP: f32 = 12.0;

/// A row's tile letter: the first letter of the first path component
/// after a leading `~`, upper-cased; `·` when there is none (today's).
pub fn tile_letter(dir: &str) -> String {
    dir.strip_prefix('~')
        .unwrap_or(dir)
        .split('/')
        .find(|c| !c.is_empty())
        .and_then(|c| c.chars().next())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "·".to_string())
}

/// A row's title: the last path component, `~` when there is none
/// (today's).
pub fn dir_title(dir: &str) -> String {
    dir.split('/')
        .rfind(|c| !c.is_empty())
        .unwrap_or("~")
        .to_string()
}

/// What a row drew, for the test seam.
struct Shown {
    tile: String,
    title: String,
    path: String,
    up: bool,
    down: bool,
}

/// The focus handles of one row's four buttons.
struct RowFocus {
    up: FocusHandle,
    down: FocusHandle,
    change: FocusHandle,
    remove: FocusHandle,
}

pub(super) struct Workspaces {
    auto_detect_focus: FocusHandle,
    add_focus: FocusHandle,
    /// One per row drawn so far (grows with the list).
    rows_focus: Vec<RowFocus>,
    shown: RefCell<Vec<Shown>>,
}

impl Workspaces {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        Workspaces {
            auto_detect_focus: cx.focus_handle(),
            add_focus: cx.focus_handle(),
            rows_focus: Vec::new(),
            shown: RefCell::new(Vec::new()),
        }
    }

    fn row(&self, n: usize, dir: &str, count: usize, settings: &Settings, cx: &App) -> AnyElement {
        let look = look::current(cx).clone();
        let density = settings.prefs.density;
        let focus = &self.rows_focus[n];
        let (up, down) = (n > 0, n + 1 < count);
        let tile = tile_letter(dir);
        let title = dir_title(dir);
        self.shown.borrow_mut().push(Shown {
            tile: tile.clone(),
            title: title.clone(),
            path: dir.to_string(),
            up,
            down,
        });
        let path = SharedString::from(dir.to_string());
        let change_from = dir.to_string();
        let remove_at = dir.to_string();
        // Who takes the keys after Remove: this row's Remove (the next row
        // moves up into it), else the row above's, else Add directory.
        let after_remove = if n + 1 < count {
            focus.remove.clone()
        } else if n > 0 {
            self.rows_focus[n - 1].remove.clone()
        } else {
            self.add_focus.clone()
        };
        let change = button(
            SharedString::from(format!("scan-dir-{n}-change-button")),
            "Change…",
            ButtonKind::Ghost,
            ROW_BUTTON_HEIGHT,
        )
        .track_focus(&focus.change)
        .on_click(move |_, cx| {
            let from = change_from.clone();
            pick_folder("Choose", cx, move |picked, s| {
                let dirs = &mut s.config.workspace.scan_dirs;
                if let Some(ix) = dirs.iter().position(|d| *d == from) {
                    dirs[ix] = picked;
                }
            });
        });
        let remove = button(
            SharedString::from(format!("scan-dir-{n}-remove-button")),
            "Remove",
            ButtonKind::Ghost,
            ROW_BUTTON_HEIGHT,
        )
        .track_focus(&focus.remove)
        .on_click(move |window, cx| {
            let at = remove_at.clone();
            settings::update(cx, move |s| {
                s.config.workspace.scan_dirs.retain(|d| *d != at);
            });
            // The pressed button may go with its row; the keys must stay
            // in the dialog (a focus leaving it closes Settings).
            window.focus(&after_remove, cx);
        });
        div()
            .debug_selector(move || format!("scan-dir-{n}"))
            .relative()
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .py(px(density_row_pad(density)))
            .child(
                text::desc(div())
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(TILE))
                    .rounded(px(RADIUS_ROW_TIGHT))
                    .bg(look.color(TokenKey::Raised))
                    .text_color(look.color(TokenKey::Fg2))
                    .child(tile),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text::body(div())
                            .text_color(look.color(TokenKey::Fg))
                            .truncate()
                            .child(title),
                    )
                    .child(
                        text::mono_meta(div())
                            .id(SharedString::from(format!("scan-dir-{n}-path")))
                            .text_color(look.color(TokenKey::Fg3))
                            .truncate()
                            .tooltip({
                                let path = path.clone();
                                move |_, cx| tooltip(path.clone(), cx)
                            })
                            .child(path),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(ACTION_GAP))
                    .child(move_button(
                        &look,
                        n,
                        "up",
                        Icon::ChevronUp,
                        "Move up",
                        up,
                        &focus.up,
                        move |s| s.config.workspace.scan_dirs.swap(n - 1, n),
                    ))
                    .child(move_button(
                        &look,
                        n,
                        "down",
                        Icon::ChevronDown,
                        "Move down",
                        down,
                        &focus.down,
                        move |s| s.config.workspace.scan_dirs.swap(n, n + 1),
                    ))
                    .child(
                        div()
                            .debug_selector(move || format!("scan-dir-{n}-change"))
                            .child(change),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("scan-dir-{n}-remove"))
                            .child(remove),
                    ),
            )
            .when(n + 1 < count, |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(LINE))
                        .bg(look.color(TokenKey::Line)),
                )
            })
            .into_any_element()
    }
}

/// Opens the folder picker with `prompt`; a picked folder goes into the
/// settings through `apply` (stored absolute, as picked). A cancelled
/// picker changes nothing.
fn pick_folder(
    prompt: &'static str,
    cx: &mut App,
    apply: impl FnOnce(String, &mut Settings) + 'static,
) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(prompt.into()),
    });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let Ok(Ok(Some(paths))) = picked.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let path = path.to_string_lossy().into_owned();
        cx.update(|cx| settings::update(cx, move |s| apply(path, s)));
    })
    .detach();
}

/// A Move up / Move down icon button of row `n`: debug selector
/// `scan-dir-<n>-<which>`, Click, Space or Enter runs `apply`; disabled
/// it is drawn at [`DISABLED_OPACITY`], ignores input and is no tab stop.
#[allow(clippy::too_many_arguments)]
fn move_button(
    look: &look::Look,
    n: usize,
    which: &'static str,
    glyph: Icon,
    label: &'static str,
    enabled: bool,
    focus: &FocusHandle,
    apply: impl Fn(&mut Settings) + Clone + 'static,
) -> AnyElement {
    let hover = look.color(TokenKey::Hover);
    let active = look.color(TokenKey::Active);
    let mut el = div()
        .id(SharedString::from(format!("scan-dir-{n}-{which}")))
        .debug_selector(move || format!("scan-dir-{n}-{which}"))
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(MOVE_BUTTON))
        .rounded(px(RADIUS_SM))
        .child(icon(glyph, px(ICON_SIZE), look.color(TokenKey::Fg2)));
    if enabled {
        let press = apply.clone();
        el = tab_moves(
            el.track_focus(&focus.clone().tab_stop(true))
                .tab_index(0)
                .key_context(context(BUTTON_CONTEXT)),
        )
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(active))
        .on_action(move |_: &Press, _, cx| {
            let f = press.clone();
            settings::update(cx, move |s| f(s))
        })
        .on_click(move |event: &ClickEvent, _, cx| {
            if !event.is_keyboard() {
                let f = apply.clone();
                settings::update(cx, move |s| f(s))
            }
        });
    } else {
        el = el.opacity(DISABLED_OPACITY);
    }
    swallow_mouse(div().flex_none())
        .child(el)
        .into_any_element()
}

impl PageBody for Workspaces {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        let look = look::current(cx).clone();
        let dirs = current.config.workspace.scan_dirs.clone();
        while self.rows_focus.len() < dirs.len() {
            self.rows_focus.push(RowFocus {
                up: cx.focus_handle(),
                down: cx.focus_handle(),
                change: cx.focus_handle(),
                remove: cx.focus_handle(),
            });
        }
        self.shown.borrow_mut().clear();
        let auto_detect = switch(
            "workspace-auto-detect",
            current.config.workspace.auto_detect,
            false,
            AUTO_DETECT,
        )
        .track_focus(&self.auto_detect_focus)
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.config.workspace.auto_detect = on))
        .into_any_element();
        let list: AnyElement = if dirs.is_empty() {
            text::desc(div())
                .debug_selector(|| "scan-dir-empty".into())
                .py(px(density_row_pad(current.prefs.density)))
                .text_color(look.color(TokenKey::Fg3))
                .child(EMPTY)
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .children(
                    dirs.iter()
                        .enumerate()
                        .map(|(n, dir)| self.row(n, dir, dirs.len(), &current, cx)),
                )
                .into_any_element()
        };
        let add = button("scan-dir-add-button", ADD, ButtonKind::Primary, ADD_HEIGHT)
            .leading_icon(Icon::Plus)
            .track_focus(&self.add_focus)
            .on_click(|_, cx| {
                pick_folder("Add", cx, |picked, s| {
                    let dirs = &mut s.config.workspace.scan_dirs;
                    if !dirs.contains(&picked) {
                        dirs.push(picked);
                    }
                });
            });
        vec![
            Section {
                label: Some("Auto-detection".into()),
                body: None,
                footer: None,
                rows: vec![Row {
                    title: AUTO_DETECT.into(),
                    description: Some(
                        "Kimbo scans listed folders for Git repos and shows them under ⌘K → Open project…"
                            .into(),
                    ),
                    code: None,
                    control: auto_detect,
                }],
            },
            Section {
                label: Some("Scan directories".into()),
                body: Some(
                    div()
                        .flex()
                        .flex_col()
                        .child(list)
                        .child(
                            div()
                                .flex()
                                .mt(px(ADD_MARGIN_TOP))
                                .child(
                                    div()
                                        .debug_selector(|| "scan-dir-add".into())
                                        .child(add),
                                ),
                        )
                        .into_any_element(),
                ),
                footer: None,
                rows: Vec::new(),
            },
        ]
    }

    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        let mut out: Vec<(SharedString, FocusHandle)> =
            vec![(AUTO_DETECT.into(), self.auto_detect_focus.clone())];
        let count = settings::current(cx).config.workspace.scan_dirs.len();
        for (n, f) in self.rows_focus.iter().take(count).enumerate() {
            out.push((format!("scan-dir-{n}-up").into(), f.up.clone()));
            out.push((format!("scan-dir-{n}-down").into(), f.down.clone()));
            out.push((format!("scan-dir-{n}-change").into(), f.change.clone()));
            out.push((format!("scan-dir-{n}-remove").into(), f.remove.clone()));
        }
        out.push((ADD.into(), self.add_focus.clone()));
        out
    }

    /// `scan-dir-<n>`: the row's title; `-tile`, `-path`: its tile letter
    /// and full path; `-up`, `-down`: `enabled` or `disabled`.
    /// `scan-dir-empty`: the empty list's text, when it is drawn.
    fn value_shown(&self, label: &str, _cx: &App) -> Option<String> {
        let shown = self.shown.borrow();
        if label == "scan-dir-empty" {
            return shown.is_empty().then(|| EMPTY.to_string());
        }
        let rest = label.strip_prefix("scan-dir-")?;
        let (n, part) = match rest.split_once('-') {
            Some((n, part)) => (n, Some(part)),
            None => (rest, None),
        };
        let row = shown.get(n.parse::<usize>().ok()?)?;
        let state = |on: bool| if on { "enabled" } else { "disabled" }.to_string();
        match part {
            None => Some(row.title.clone()),
            Some("tile") => Some(row.tile.clone()),
            Some("path") => Some(row.path.clone()),
            Some("up") => Some(state(row.up)),
            Some("down") => Some(state(row.down)),
            Some(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_and_titles_follow_todays_rules() {
        assert_eq!(tile_letter("~/Projects"), "P");
        assert_eq!(tile_letter("/tmp/a"), "T");
        assert_eq!(tile_letter("~"), "·");
        assert_eq!(tile_letter("/"), "·");
        assert_eq!(dir_title("~/Projects"), "Projects");
        assert_eq!(dir_title("/tmp/a/"), "a");
        assert_eq!(dir_title("/"), "~");
    }
}
