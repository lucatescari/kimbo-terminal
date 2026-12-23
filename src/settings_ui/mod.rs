//! The Settings dialog (⌘,): a per-window view over the window's content,
//! with the nav on the left and the page on the right.
//!
//! Like the palette it never changes anything on the window itself: it
//! asks its window to close it through [`SettingsEvent`]. Its pages read
//! and write the shared settings store, so every window's dialog shows the
//! same values.
//!
//! Keys: the dialog holds the focus while it is open, so typing never
//! reaches a terminal. Escape closes it unless a deeper context took the
//! key (an open listbox, a number field with text to put back). Tab and
//! Shift-Tab move through the page's controls, then the nav and the Close
//! button, and never leave the dialog. The focus leaving the dialog while
//! the window is key (a command key that focuses a terminal, ⌘K) closes
//! it, so a terminal never has the keys under an open dialog.
//!
//! ⌘F goes to the search ([`search`]) at the top of the nav, which finds
//! every setting ([`index`]) and leads to it ([`reveal`]). Escape there
//! empties the field first.
//!
//! Mouse: the scrim covers the window. A press and release on it within
//! 4 px closes the dialog; moving further with the button down moves the
//! window instead. Nothing beneath
//! sees a press, a move or the wheel.

pub mod capture;
mod content;
mod index;
mod nav;
mod page;
pub mod pages;
mod reveal;
mod search;
mod setting;

use gpui::prelude::*;
use gpui::{
    actions, anchored, deferred, div, point, px, AnyView, App, Context, EventEmitter, FocusHandle,
    Focusable, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Role, ScrollHandle, SharedString, Subscription, Window,
};

use crate::controls::{perform, WindowControl};
use crate::look::metrics::{LINE, RADIUS_DIALOG, SETTINGS_HEIGHT, SETTINGS_WIDTH};
use crate::look::ui::floating_layer;
use crate::look::{self, TokenKey};
use crate::settings::store::SettingsStore;
use crate::ui::{self as widgets, Probe};
use pages::PageBody;
use reveal::Mark;
use search::Search;

pub use content::{description_words, row_selector, rows_stack};
pub use page::SettingsPage;

/// The key context of the dialog's bindings
/// ([`key_bindings`]).
pub const KEY_CONTEXT: &str = "SettingsDialog";

actions!(
    settings,
    [
        /// Close the dialog (escape).
        Dismiss,
        /// The next control of the dialog, wrapping inside it (tab).
        FocusNext,
        /// The previous control, wrapping inside it (shift-tab).
        FocusPrev,
        /// Arm, then confirm, removing the focused own theme card
        /// (delete, backspace).
        RemoveTheme,
    ]
);

/// The key context of a theme card that can be uninstalled.
pub const THEME_CARD_CONTEXT: &str = "RemovableThemeCard";

/// The dialog's bindings, under [`KEY_CONTEXT`].
pub fn key_bindings() -> Vec<KeyBinding> {
    let mut bindings = vec![
        KeyBinding::new("escape", Dismiss, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", FocusNext, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrev, Some(KEY_CONTEXT)),
        KeyBinding::new("backspace", RemoveTheme, Some(THEME_CARD_CONTEXT)),
        KeyBinding::new("delete", RemoveTheme, Some(THEME_CARD_CONTEXT)),
    ];
    bindings.extend(search::key_bindings());
    bindings
}

/// How far the pointer may travel between a press and a release on the
/// scrim for it to count as a click (further is a window drag).
pub const SCRIM_CLICK_SLOP: f32 = 4.0;
/// The dialog keeps this far from the window's edges in a small window.
pub const DIALOG_MARGIN: f32 = 16.0;

/// The dialog's size in a window `w` x `h`: 920 x 640, less in a window
/// too small for that with [`DIALOG_MARGIN`] around it.
pub fn dialog_size(w: f32, h: f32) -> (f32, f32) {
    (
        SETTINGS_WIDTH.min(w - 2.0 * DIALOG_MARGIN).max(0.0),
        SETTINGS_HEIGHT.min(h - 2.0 * DIALOG_MARGIN).max(0.0),
    )
}

/// What the dialog asks its window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsEvent {
    /// Close the dialog.
    Dismiss,
    /// Show the welcome popup over the dialog.
    ShowWelcome,
}

/// The Settings dialog of one window.
pub struct SettingsView {
    page: SettingsPage,
    body: Box<dyn PageBody>,
    focus: FocusHandle,
    /// The Close button's tab stop.
    close_focus: FocusHandle,
    content_scroll: ScrollHandle,
    nav_scroll: ScrollHandle,
    search: Search,
    /// The place a search result led to, for a moment.
    mark: Option<Mark>,
    /// How many places were marked.
    marks: usize,
    /// Where a primary press on the scrim landed, until its release or
    /// until the pointer moved far enough to drag the window.
    scrim_press: Option<Point<Pixels>>,
    /// A popup the window shows over the dialog (the welcome), drawn
    /// inside the dialog's focus tree so its keys do not count as the
    /// focus leaving the dialog.
    overlay: Option<AnyView>,
    /// The heading as last drawn (for tests: the headless renderer has no
    /// text to read back).
    heading_shown: SharedString,
    /// The rows as last drawn: title and description (code included).
    rows_shown: Vec<(SharedString, Option<SharedString>)>,
    /// The section labels as last drawn.
    sections_shown: Vec<SharedString>,
    /// The scrim and dialog entering.
    modal: widgets::ModalMotion,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    /// Opens at `page` and takes the keys.
    pub fn new(page: SettingsPage, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        // The focus leaving the dialog while the window is key (a command
        // key focused a terminal, the palette opened) closes it. A window
        // that stops being key keeps it, as the palette does.
        // A focused control that vanished (its row removed by another
        // window or a hot reload) leaves the focus on nothing: the focus
        // did not move, so the dialog takes the keys back.
        let focus_out = cx.on_focus_out(&focus, window, |this, event, window, cx| {
            if !window.is_window_active() {
                return;
            }
            let now = window.focused(cx);
            let vanished = match &now {
                None => true,
                Some(now) => event.blurred.upgrade().as_ref() == Some(now),
            };
            if vanished {
                window.focus(&this.focus, cx);
            } else {
                cx.emit(SettingsEvent::Dismiss)
            }
        });
        // The pages' controls show the store's values, whichever window
        // changed them.
        let store = cx.observe_global::<SettingsStore>(|this: &mut Self, cx| {
            this.body.sync(cx);
            cx.notify();
        });
        window.focus(&focus, cx);
        let body = pages::build(page, window, cx);
        SettingsView {
            page,
            body,
            focus,
            // A tracked handle keeps its own tab stop flag (gpui applies
            // `tab_index` only to the handles it makes itself).
            close_focus: cx.focus_handle().tab_stop(true),
            content_scroll: ScrollHandle::new(),
            nav_scroll: ScrollHandle::new(),
            search: Search::new(cx),
            mark: None,
            marks: 0,
            scrim_press: None,
            overlay: None,
            heading_shown: SharedString::default(),
            rows_shown: Vec::new(),
            sections_shown: Vec::new(),
            modal: widgets::ModalMotion::new(),
            _subscriptions: vec![focus_out, store],
        }
    }

    pub fn page(&self) -> SettingsPage {
        self.page
    }

    /// Shows `page` from its top. The dialog keeps the keys.
    pub fn set_page(&mut self, page: SettingsPage, window: &mut Window, cx: &mut Context<Self>) {
        if page != self.page {
            // Ends any preview, and a running key capture (Keybinds).
            self.body.leave(cx);
            self.page = page;
            self.body = pages::build(page, window, cx);
            // A control of the old page may have had the keys; they stay
            // in the dialog.
            if !self.focus.is_focused(window) {
                window.focus(&self.focus, cx);
            }
        }
        self.mark = None;
        self.content_scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    /// Shows `overlay` over the dialog (`None` removes it). While it is
    /// there, Tab belongs to it, not to the dialog's controls.
    pub fn set_overlay(&mut self, overlay: Option<AnyView>, cx: &mut Context<Self>) {
        self.overlay = overlay;
        cx.notify();
    }

    /// The dialog is closing: the page undoes any uncommitted preview.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.body.leave(cx);
    }

    pub fn heading_shown(&self) -> SharedString {
        self.heading_shown.clone()
    }

    /// The page's rows as last drawn: title and description (with the
    /// code after it).
    pub fn rows_shown(&self) -> &[(SharedString, Option<SharedString>)] {
        &self.rows_shown
    }

    /// The page's section labels as last drawn.
    pub fn sections_shown(&self) -> &[SharedString] {
        &self.sections_shown
    }

    /// The text the page control labelled `label` shows.
    pub fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        self.body.value_shown(label, cx)
    }

    /// The Close button has the keys.
    pub fn close_focused(&self, window: &Window) -> bool {
        self.close_focus.is_focused(window)
    }

    /// The label of the page control that has the keys, if any.
    pub fn focused_control(&self, window: &Window, cx: &App) -> Option<SharedString> {
        self.body
            .controls(cx)
            .into_iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(label, _)| label)
    }

    /// The focus handle of the page control labelled `label`.
    pub fn control_focus(&self, label: &str, cx: &App) -> Option<FocusHandle> {
        self.body
            .controls(cx)
            .into_iter()
            .find(|(l, _)| l.as_ref() == label)
            .map(|(_, handle)| handle)
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::Dismiss);
    }

    /// Moves the focus to the next (`forward`) or previous tab stop of the
    /// window that lies inside the dialog, wrapping inside it.
    fn cycle_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let start = window.focused(cx);
        // Each step visits one tab stop of the window; a full loop ends it.
        for _ in 0..1024 {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
            let now = window.focused(cx);
            if self.focus.contains_focused(window, cx) && !self.focus.is_focused(window) {
                return;
            }
            if now.is_none() || now == start {
                break;
            }
        }
        window.focus(&self.focus, cx);
    }

    fn scrim_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.scrim_press = Some(event.position);
        cx.stop_propagation();
    }

    fn scrim_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(press) = self.scrim_press {
            if event.pressed_button != Some(MouseButton::Left) {
                self.scrim_press = None;
            } else if distance(press, event.position) > SCRIM_CLICK_SLOP {
                self.scrim_press = None;
                perform(WindowControl::StartMove, window, cx);
            }
        }
        cx.stop_propagation();
    }

    fn scrim_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Some(press) = self.scrim_press.take() {
            if distance(press, event.position) <= SCRIM_CLICK_SLOP {
                cx.emit(SettingsEvent::Dismiss);
            }
        }
        cx.stop_propagation();
    }
}

fn distance(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    let dx = f32::from(a.x - b.x);
    let dy = f32::from(a.y - b.y);
    (dx * dx + dy * dy).sqrt()
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = self.modal.presence(window, cx);
        let look = look::current(cx).clone();
        let viewport = window.viewport_size();
        let (w, h) = dialog_size(f32::from(viewport.width), f32::from(viewport.height));
        let nav = self.nav(cx);
        self.body.before_draw(window, cx);
        let content = self.content(w, cx);
        let dialog = floating_layer(
            &look,
            div()
                .id("settings-dialog")
                .debug_selector(|| "settings-dialog".into())
                .probe_bordered("settings-dialog", LINE)
                .role(Role::Dialog)
                .aria_label("Settings")
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                .on_action(cx.listener(Self::dismiss))
                .on_action(cx.listener(|this, _: &crate::actions::Find, window, cx| {
                    if this.overlay.is_none() {
                        this.focus_search(window, cx)
                    }
                }))
                .on_action(
                    cx.listener(|this, _: &FocusNext, window, cx| {
                        this.cycle_focus(true, window, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &FocusPrev, window, cx| {
                    this.cycle_focus(false, window, cx)
                }))
                // A widget's own Tab moves through the whole window; inside
                // the dialog it stays inside.
                // (An overlay over the dialog handles its own Tab.)
                .capture_action(cx.listener(|this, _: &widgets::FocusNext, window, cx| {
                    if this.overlay.is_none() {
                        cx.stop_propagation();
                        this.cycle_focus(true, window, cx)
                    }
                }))
                .capture_action(cx.listener(|this, _: &widgets::FocusPrev, window, cx| {
                    if this.overlay.is_none() {
                        cx.stop_propagation();
                        this.cycle_focus(false, window, cx)
                    }
                }))
                .flex()
                .flex_row()
                .flex_none()
                .w(px(w))
                .h(px(h))
                .overflow_hidden()
                .rounded(px(RADIUS_DIALOG))
                .bg(look.color(TokenKey::Surface)),
        )
        // A press inside stays inside: the scrim must not take it as the
        // start of a click or a drag, and nothing beneath may see it.
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .child(nav)
        .child(content)
        // The overlay covers the window from its top left; deferred,
        // so the dialog's clipping does not cut it, and still inside
        // the dialog's dispatch tree (keys and focus).
        .children(self.overlay.clone().map(|overlay| {
            deferred(anchored().position(point(px(0.0), px(0.0))).child(overlay)).with_priority(2)
        }));
        let dialog = widgets::dialog_card(dialog, presence);
        // The scrim over the whole window: nothing under it (terminal,
        // title bar, tab row) sees the pointer while the dialog is open.
        crate::ui::keep_from_beneath(div().id("settings-overlay"))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(widgets::scrim(&look, presence))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| this.scrim_down(e, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.scrim_up(e, cx)),
            )
            .on_mouse_move(
                cx.listener(|this, e: &MouseMoveEvent, window, cx| this.scrim_move(e, window, cx)),
            )
            // The page scrolls first (it is deeper); the terminal never.
            .child(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_size_fits_the_window() {
        assert_eq!(dialog_size(1280.0, 800.0), (920.0, 640.0));
        assert_eq!(dialog_size(600.0, 400.0), (568.0, 368.0));
    }
}
