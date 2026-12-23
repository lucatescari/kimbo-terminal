//! Keybinds: every rebindable action with its live chord, one section per
//! category (registry order). The whole row is a button: a click, Space
//! or Enter starts a [`KeyCapture`] on it. Below, `Reset to defaults`.

use std::cell::RefCell;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, KeyDownEvent, Role,
    SharedString, Subscription, Window,
};

use super::PageBody;
use crate::keys::keymap;
use crate::keys::{Category, ACTIONS};
use crate::look::metrics::{LINE, SETTINGS_ROW_GAP};
use crate::look::ui::key_cap;
use crate::look::{self, text, TokenKey};
use crate::settings;
use crate::settings_ui::capture::{KeyCapture, PROMPT};
use crate::settings_ui::index::Entry;
use crate::settings_ui::setting::{Group, Section, Setting};
use crate::settings_ui::{SettingsPage, SettingsView};
use crate::ui::{
    button, context, density_row_pad, swallow_mouse, tab_moves, ButtonKind, Press, BUTTON_CONTEXT,
};

const RESET: &str = "Reset to defaults";
const BUTTON_HEIGHT: f32 = 32.0;
/// The gpui group of action `id`'s row, which its cap brightens with.
fn row_group(id: &str) -> SharedString {
    SharedString::from(format!("keybind-row-{id}"))
}
const CATEGORIES: [Category; 5] = [
    Category::App,
    Category::Tabs,
    Category::Panes,
    Category::Nav,
    Category::Edit,
];

const RESET_SETTING: Setting = Setting::new(RESET, "").words(&["shortcuts"]);

pub(super) fn groups() -> Vec<Group> {
    CATEGORIES
        .iter()
        .map(|category| Group::new(category.label(), &[]))
        .collect()
}

/// The actions, each a row the page draws itself.
pub(super) fn actions() -> Vec<Entry> {
    ACTIONS
        .iter()
        .map(|def| {
            let shortcut = Setting::new(def.label, "").words(&["shortcut", "key"]);
            Entry::setting(
                SettingsPage::Keybinds,
                Some(def.category.label()),
                &shortcut,
            )
        })
        .chain([Entry::setting(SettingsPage::Keybinds, None, &RESET_SETTING)])
        .collect()
}

pub(super) struct Keybinds {
    capture: Entity<KeyCapture>,
    /// One per registry action, in registry order.
    row_focus: Vec<FocusHandle>,
    reset_focus: FocusHandle,
    /// Each row as last drawn: id and what it showed at the right (the
    /// caps, or the prompt). A test seam: the headless renderer has no
    /// text.
    shown: RefCell<Vec<(&'static str, Vec<String>)>>,
    _subscriptions: Vec<Subscription>,
}

impl Keybinds {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let capture = cx.new(KeyCapture::new);
        let capture_focus = capture.read(cx).focus().clone();
        let subscriptions = vec![
            cx.observe(&capture, |_, _, cx| cx.notify()),
            // A click elsewhere ends it (the keys left the capture).
            cx.on_focus_out(&capture_focus, window, {
                let capture = capture.clone();
                move |_, _, _, cx| {
                    capture.update(cx, |c, cx| {
                        c.end(cx);
                    });
                }
            }),
            // The window stops being key: the capture ends, so the keymap
            // is live again in whatever window comes forward.
            cx.observe_window_activation(window, {
                let capture = capture.clone();
                move |_, window, cx| {
                    if !window.is_window_active() {
                        capture.update(cx, |c, cx| c.end_and_refocus(window, cx));
                    }
                }
            }),
        ];
        Keybinds {
            capture,
            row_focus: ACTIONS.iter().map(|_| cx.focus_handle()).collect(),
            reset_focus: cx.focus_handle(),
            shown: RefCell::new(Vec::new()),
            _subscriptions: subscriptions,
        }
    }

    fn row(&self, ix: usize, last: bool, cx: &mut Context<SettingsView>) -> AnyElement {
        let def = &ACTIONS[ix];
        let id = def.id;
        let look = look::current(cx).clone();
        let density = settings::current(cx).prefs.density;
        let chord = keymap::active_chord(cx, id);
        let capturing = self.capture.read(cx).capturing() == Some(id);
        let parts = chord
            .as_ref()
            .map(|c| c.display_parts())
            .unwrap_or_default();
        let aria = match (&chord, capturing) {
            (_, true) => format!("{}, {PROMPT}", def.label),
            (Some(c), false) => format!("{}, {}", def.label, c.display()),
            (None, false) => def.label.to_string(),
        };
        let right: AnyElement = if capturing {
            self.shown.borrow_mut().push((id, vec![PROMPT.to_string()]));
            let capture = self.capture.clone();
            text::desc(div())
                .id("keybind-capture")
                .debug_selector(move || format!("keybind-{id}-capture"))
                .track_focus(self.capture.read(cx).focus())
                .flex_none()
                .text_color(look.color(TokenKey::Fg3))
                .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                    capture.update(cx, |c, cx| c.key_down(event, window, cx))
                })
                .child(PROMPT)
                .into_any_element()
        } else {
            self.shown.borrow_mut().push((id, parts.clone()));
            // One cap for the whole shortcut: a column of separate caps is
            // noisy in a list this long. It brightens with the row.
            div()
                .flex_none()
                .when(!parts.is_empty(), |el| {
                    el.debug_selector(move || format!("keybind-{id}-keys"))
                        .child(key_cap(parts.concat()).hover_group(row_group(id)))
                })
                .into_any_element()
        };
        let focus = self.row_focus[ix].clone();
        let start = {
            let capture = self.capture.clone();
            let focus = focus.clone();
            move |window: &mut Window, cx: &mut App| {
                let back = focus.clone();
                capture.update(cx, |c, cx| c.start(id, back, window, cx));
            }
        };
        let click = start.clone();
        let row = div()
            .id(SharedString::from(format!("keybind-{id}")))
            .group(row_group(id))
            .debug_selector(move || format!("keybind-{id}"))
            .role(Role::Button)
            .aria_label(aria)
            // gpui gives a tracked handle no tab stop of its own.
            .track_focus(&focus.tab_stop(true))
            .tab_index(0)
            .key_context(context(BUTTON_CONTEXT))
            .on_action(move |_: &Press, window, cx| start(window, cx))
            .on_click(move |event: &ClickEvent, window, cx| {
                if !event.is_keyboard() {
                    click(window, cx)
                }
            })
            .cursor_pointer()
            .relative()
            .flex()
            .items_center()
            .gap(px(SETTINGS_ROW_GAP))
            .py(px(density_row_pad(density)))
            .child(
                text::body(div())
                    .flex_1()
                    .min_w_0()
                    .text_color(look.color(TokenKey::Fg))
                    .child(def.label),
            )
            .child(right)
            .when(!last, |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(LINE))
                        .bg(look.color(TokenKey::Line)),
                )
            });
        swallow_mouse(div())
            .child(tab_moves(row))
            .into_any_element()
    }
}

impl PageBody for Keybinds {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        self.shown.borrow_mut().clear();
        let mut sections = Vec::new();
        for category in CATEGORIES {
            let ixs: Vec<usize> = (0..ACTIONS.len())
                .filter(|&i| ACTIONS[i].category == category)
                .collect();
            let rows = ixs
                .iter()
                .enumerate()
                .map(|(n, &ix)| (ACTIONS[ix].label, self.row(ix, n + 1 == ixs.len(), cx)))
                .collect();
            sections.push(Section::new(Group::new(category.label(), &[])).items(rows));
        }
        let reset = button("keybinds-reset", RESET, ButtonKind::Ghost, BUTTON_HEIGHT)
            .track_focus(&self.reset_focus)
            .on_click(|_, cx| {
                keymap::reset(cx);
                settings::update(cx, |s| s.config.keybindings.bindings.clear());
            });
        sections.push(
            Section::unlabelled()
                .items(vec![(RESET, div().flex().child(reset).into_any_element())]),
        );
        sections
    }

    fn controls(&self, _cx: &App) -> Vec<(SharedString, FocusHandle)> {
        let mut out: Vec<(SharedString, FocusHandle)> = Vec::new();
        for category in CATEGORIES {
            for (def, focus) in ACTIONS.iter().zip(&self.row_focus) {
                if def.category == category {
                    out.push((def.label.into(), focus.clone()));
                }
            }
        }
        out.push((RESET.into(), self.reset_focus.clone()));
        out
    }

    fn leave(&mut self, cx: &mut App) {
        // Leaving the page or closing Settings ends a capture.
        self.capture.update(cx, |c, cx| {
            c.end(cx);
        });
    }

    /// `keybind-<id>`: what the row shows at the right, parts joined by a
    /// space (the caps, or the prompt while it captures).
    fn value_shown(&self, label: &str, _cx: &App) -> Option<String> {
        let id = label.strip_prefix("keybind-")?;
        self.shown
            .borrow()
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, parts)| parts.join(" "))
    }
}
