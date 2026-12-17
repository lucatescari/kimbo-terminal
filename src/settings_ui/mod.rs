//! The Settings dialog (⌘,): a per-window view over the window's content,
//! with the nav on the left and the page on the right (today's modal and
//! the board).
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
//! Mouse: the scrim covers the window. A press and release on it within
//! 4 px closes the dialog; moving further with the button down moves the
//! window instead (today's backdrop drags the window). Nothing beneath
//! sees a press, a move or the wheel.

pub mod capture;
pub mod pages;

use gpui::prelude::*;
use gpui::{
    actions, anchored, deferred, div, point, px, AnyElement, AnyView, App, Context, EventEmitter,
    FocusHandle, Focusable, FontWeight, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Role, ScrollEvent, ScrollHandle, SharedString, Subscription,
    Window,
};

use crate::controls::{perform, WindowControl};
use crate::look::metrics::{
    LINE, RADIUS_DIALOG, RADIUS_PILL, SETTINGS_HEIGHT, SETTINGS_NAV_WIDTH,
    SETTINGS_ROW_STACK_BELOW, SETTINGS_WIDTH,
};
use crate::look::ui::{floating_layer, key_cap};
use crate::look::widgets::{self, nav_item, section_label, settings_row_code, Probe};
use crate::look::{self, text, Icon, TokenKey};
use crate::settings::{self, store::SettingsStore};
use pages::PageBody;

/// The key context of the dialog's bindings
/// ([`crate::keys::keymap`]'s `fixed_bindings`).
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
    vec![
        KeyBinding::new("escape", Dismiss, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", FocusNext, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrev, Some(KEY_CONTEXT)),
        KeyBinding::new("backspace", RemoveTheme, Some(THEME_CARD_CONTEXT)),
        KeyBinding::new("delete", RemoveTheme, Some(THEME_CARD_CONTEXT)),
    ]
}

/// How far the pointer may travel between a press and a release on the
/// scrim for it to count as a click (further is a window drag).
pub const SCRIM_CLICK_SLOP: f32 = 4.0;
/// The dialog keeps this far from the window's edges in a small window.
pub const DIALOG_MARGIN: f32 = 16.0;

const NAV_PAD_TOP: f32 = 20.0;
const NAV_PAD_X: f32 = 12.0;
const NAV_PAD_BOTTOM: f32 = 16.0;
const NAV_GAP: f32 = 2.0;
const NAV_HEAD_PAD_X: f32 = 10.0;
const NAV_HEAD_PAD_BOTTOM: f32 = 12.0;
const CLOSE_HEIGHT: f32 = 36.0;
const CLOSE_GAP: f32 = 8.0;
const CONTENT_PAD_Y: f32 = 32.0;
const CONTENT_PAD_X: f32 = 40.0;
const DESCRIPTION_MARGIN_TOP: f32 = 4.0;
const DESCRIPTION_MARGIN_BOTTOM: f32 = 24.0;
const SECTION_GAP: f32 = 28.0;

/// The dialog's size in a window `w` x `h`: 920 x 640, less in a window
/// too small for that with [`DIALOG_MARGIN`] around it.
pub fn dialog_size(w: f32, h: f32) -> (f32, f32) {
    (
        SETTINGS_WIDTH.min(w - 2.0 * DIALOG_MARGIN).max(0.0),
        SETTINGS_HEIGHT.min(h - 2.0 * DIALOG_MARGIN).max(0.0),
    )
}

/// The nine pages, in the nav's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    General,
    Appearance,
    Font,
    Workspaces,
    Keybinds,
    Kimbo,
    ClaudeCode,
    Advanced,
    About,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 9] = [
        SettingsPage::General,
        SettingsPage::Appearance,
        SettingsPage::Font,
        SettingsPage::Workspaces,
        SettingsPage::Keybinds,
        SettingsPage::Kimbo,
        SettingsPage::ClaudeCode,
        SettingsPage::Advanced,
        SettingsPage::About,
    ];

    /// The nav item's label.
    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::General => "General",
            SettingsPage::Appearance => "Appearance",
            SettingsPage::Font => "Font",
            SettingsPage::Workspaces => "Workspaces",
            SettingsPage::Keybinds => "Keybinds",
            SettingsPage::Kimbo => "Kimbo",
            SettingsPage::ClaudeCode => "Claude Code",
            SettingsPage::Advanced => "Advanced",
            SettingsPage::About => "About",
        }
    }

    /// The nav item's icon (the board's).
    pub fn icon(self) -> Icon {
        match self {
            SettingsPage::General => Icon::SlidersVertical,
            SettingsPage::Appearance => Icon::Theme,
            SettingsPage::Font => Icon::Type,
            SettingsPage::Workspaces => Icon::Layers,
            SettingsPage::Keybinds => Icon::Keyboard,
            SettingsPage::Kimbo => Icon::KimboTerminal,
            SettingsPage::ClaudeCode => Icon::Spark,
            SettingsPage::Advanced => Icon::Code,
            SettingsPage::About => Icon::InfoCircle,
        }
    }

    /// The page's heading (the label, except Kimbo's).
    pub fn title(self) -> &'static str {
        match self {
            SettingsPage::Kimbo => "Kimbo widget",
            other => other.label(),
        }
    }

    /// The line under the heading (About has none).
    pub fn description(self) -> Option<&'static str> {
        Some(match self {
            SettingsPage::General => "Window behaviour and startup preferences.",
            SettingsPage::Appearance => "Themes, window chrome and notifications.",
            SettingsPage::Font => "Controls the terminal font only.",
            SettingsPage::Workspaces => {
                "Group tabs by project. Auto-detection scans the directories below."
            }
            SettingsPage::Keybinds => {
                "Click any shortcut to rebind it. Every shortcut must include ⌘."
            }
            SettingsPage::Kimbo => {
                "The tiny helper overlay that reacts to your shell and surfaces agent activity."
            }
            SettingsPage::ClaudeCode => {
                "Surface session info from claude in the pane chrome while it's running. All data is local, read from ~/.claude/ or claude auth status."
            }
            SettingsPage::Advanced => {
                "Experimental flags and low-level behavior. Handle with care."
            }
            SettingsPage::About => return None,
        })
    }

    /// The parts of the description drawn in Geist Mono (Claude Code's
    /// `claude`, `~/.claude/` and `claude auth status`).
    pub fn description_code(self) -> &'static [&'static str] {
        match self {
            SettingsPage::ClaudeCode => &["claude auth status", "~/.claude/", "claude"],
            _ => &[],
        }
    }

    /// Test lookup key of the page's nav item.
    pub fn nav_selector(self) -> String {
        format!(
            "settings-nav-{}",
            self.label().to_lowercase().replace(' ', "-")
        )
    }
}

/// Test lookup key of the page's row `ix` (in order, across sections).
pub fn row_selector(ix: usize) -> String {
    format!("settings-row-{ix}")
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
        // did not move, so the dialog takes the keys back (ruling S14-1).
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

    /// The page heading as last drawn.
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

    /// Test seam: the focus handle of the page control labelled `label`.
    #[doc(hidden)]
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

    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let density = settings::current(cx).prefs.density;
        let items: Vec<AnyElement> = SettingsPage::ALL
            .iter()
            .map(|&page| {
                let selector = page.nav_selector();
                nav_item(
                    SharedString::from(selector.clone()),
                    page.icon(),
                    page.label(),
                    page == self.page,
                    density,
                )
                // `nav_item`'s `Role::Tab`, not `Link`: AccessKit's macOS
                // adapter drops `selected` on links, and VoiceOver must
                // hear which page is current.
                .debug_selector({
                    let selector = selector.clone();
                    move || selector.clone()
                })
                .probe(selector.clone())
                .on_click(cx.listener(move |this, _, window, cx| this.set_page(page, window, cx)))
                .into_any_element()
            })
            .collect();
        let close = div()
            .id("settings-close")
            .debug_selector(|| "settings-close".into())
            .probe("settings-close")
            .role(Role::Button)
            .aria_label("Close")
            .track_focus(&self.close_focus)
            .tab_index(0)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(CLOSE_GAP))
            .h(px(CLOSE_HEIGHT))
            .rounded(px(RADIUS_PILL))
            .hover(|s| s.bg(look.color(TokenKey::Hover)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(RADIUS_PILL))
                    .border(px(LINE))
                    .border_color(look.color(TokenKey::LineStrong)),
            )
            .child(
                text::desc(div())
                    .text_color(look.color(TokenKey::Fg2))
                    .child("Close"),
            )
            .child(key_cap("esc"))
            .cursor(crate::ui::cursor::control(false))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Dismiss)));
        div()
            .id("settings-nav")
            .debug_selector(|| "settings-nav".into())
            .probe("settings-nav")
            .role(Role::Navigation)
            .aria_label("Settings sections")
            // After the page's controls in the Tab order; itself no stop.
            .tab_index(1)
            .tab_stop(false)
            .tab_group()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(SETTINGS_NAV_WIDTH))
            .h_full()
            .min_h_0()
            .pt(px(NAV_PAD_TOP))
            .px(px(NAV_PAD_X))
            .pb(px(NAV_PAD_BOTTOM))
            // gpui clips the dialog's children to a square, not to its
            // rounded corners: the nav's fill takes the dialog's inner
            // curve on its left, or its corners show square.
            .rounded_l(px(RADIUS_DIALOG - LINE))
            .bg(look.color(TokenKey::Chrome))
            .border_r(px(LINE))
            .border_color(look.color(TokenKey::Line))
            .child(
                text::desc(div())
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .px(px(NAV_HEAD_PAD_X))
                    .pb(px(NAV_HEAD_PAD_BOTTOM))
                    .text_color(look.color(TokenKey::Fg2))
                    .child("Settings"),
            )
            // The items scroll above the pinned Close button when the
            // dialog is short.
            .child(
                div()
                    .id("settings-nav-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(NAV_GAP))
                    .overflow_y_scroll()
                    .track_scroll(&self.nav_scroll)
                    .children(items),
            )
            .child(div().flex_none().h(px(NAV_GAP)))
            .child(close)
    }

    fn content(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let stacked = rows_stack(width);
        let density = settings::current(cx).prefs.density;
        let title = self.page.title();
        self.heading_shown = title.into();
        let mut row_ix = 0;
        let sections = self.body.sections(cx);
        self.rows_shown = sections
            .iter()
            .flat_map(|s| &s.rows)
            .map(|r| {
                let description = match (&r.description, &r.code) {
                    (Some(d), Some(c)) => Some(format!("{d}{c}").into()),
                    (d, c) => d.clone().or_else(|| c.clone()),
                };
                (r.title.clone(), description)
            })
            .collect();
        self.sections_shown = sections.iter().filter_map(|s| s.label.clone()).collect();
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            text::heading(div())
                .id("settings-heading")
                .role(Role::Heading)
                .aria_level(1)
                .aria_label(title)
                .text_color(look.color(TokenKey::Fg))
                .child(title)
                .into_any_element(),
        );
        if let Some(description) = self.page.description() {
            // Word by word, so the code spans wrap with the text.
            let words = description_words(description, self.page.description_code());
            children.push(
                text::body(div())
                    .debug_selector(|| "settings-description".into())
                    .mt(px(DESCRIPTION_MARGIN_TOP))
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .text_color(look.color(TokenKey::Fg2))
                    .children(words.into_iter().map(|(word, code)| {
                        if code {
                            text::mono(div())
                                .text_color(look.color(TokenKey::Fg))
                                .child(word)
                                .into_any_element()
                        } else {
                            div().child(word).into_any_element()
                        }
                    }))
                    .into_any_element(),
            );
        }
        children.push(div().h(px(DESCRIPTION_MARGIN_BOTTOM)).into_any_element());
        for (s, section) in sections.into_iter().enumerate() {
            let count = section.rows.len();
            let mut el = div()
                .flex()
                .flex_col()
                .when(s > 0, |el| el.mt(px(SECTION_GAP)));
            if let Some(label) = section.label {
                el = el.child(section_label(label));
            }
            if let Some(body) = section.body {
                el = el.child(body);
            }
            for (r, row) in section.rows.into_iter().enumerate() {
                let ix = row_ix;
                row_ix += 1;
                el = el.child(
                    settings_row_code(
                        row.title,
                        row.description,
                        row.code,
                        row.control,
                        r + 1 == count,
                        density,
                        stacked,
                    )
                    .debug_selector(move || row_selector(ix))
                    .probe(row_selector(ix)),
                );
            }
            if let Some(footer) = section.footer {
                el = el.child(footer);
            }
            children.push(el.into_any_element());
        }
        div()
            .id("settings-content")
            .debug_selector(|| "settings-content".into())
            .probe_scrolling("settings-content", &self.content_scroll)
            // First in the Tab order.
            .tab_group()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.content_scroll)
            .py(px(CONTENT_PAD_Y))
            .px(px(CONTENT_PAD_X))
            // An inner column that never shrinks: in the scrolling column a
            // long page (Keybinds) otherwise squeezed its children to fit,
            // and the gap under the description went to zero.
            .child(div().flex().flex_col().flex_none().children(children))
    }
}

/// Whether a dialog `width` wide stacks its rows: its content (the
/// dialog less the nav and the content's side padding) is narrower than
/// [`SETTINGS_ROW_STACK_BELOW`].
pub fn rows_stack(width: f32) -> bool {
    width - SETTINGS_NAV_WIDTH - 2.0 * CONTENT_PAD_X < SETTINGS_ROW_STACK_BELOW
}

/// `description` cut into the pieces it wraps at, each with whether it is
/// one of `code` (a code span stays whole). A piece keeps its trailing
/// space, so the pieces drawn side by side read as the sentence.
pub fn description_words(description: &str, code: &[&str]) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut rest = description;
    while !rest.is_empty() {
        // The next code span: the earliest match, the longest at a tie.
        let next = code
            .iter()
            .filter_map(|c| rest.find(c).map(|at| (at, *c)))
            .min_by_key(|(at, c)| (*at, std::cmp::Reverse(c.len())));
        let (plain, span) = match next {
            Some((at, c)) => (&rest[..at], Some(c)),
            None => (rest, None),
        };
        for word in plain.split_inclusive(' ') {
            out.push((word.to_string(), false));
        }
        let Some(c) = span else { break };
        rest = &rest[plain.len() + c.len()..];
        // The text right after the span (a "." or a space) stays with it.
        let tail = rest.find(' ').map_or(rest.len(), |i| i + 1);
        out.push((c.to_string(), true));
        if tail > 0 {
            out.push((rest[..tail].to_string(), false));
        }
        rest = &rest[tail..];
    }
    out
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
        div()
            .id("settings-overlay")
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
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.scrim_up(e, cx)),
            )
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(
                cx.listener(|this, e: &MouseMoveEvent, window, cx| this.scrim_move(e, window, cx)),
            )
            // The page scrolls first (it is deeper); the terminal never.
            .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
            .child(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_stack_only_in_a_narrow_dialog() {
        // 920 wide: 620 of content, rows side by side.
        assert!(!rows_stack(dialog_size(1280.0, 800.0).0));
        // The narrowest window: 568 wide, 268 of content, rows stacked.
        assert!(rows_stack(dialog_size(600.0, 400.0).0));
        assert!(!rows_stack(220.0 + 80.0 + 440.0));
        assert!(rows_stack(220.0 + 80.0 + 439.0));
    }

    #[test]
    fn dialog_size_fits_the_window() {
        assert_eq!(dialog_size(1280.0, 800.0), (920.0, 640.0));
        assert_eq!(dialog_size(600.0, 400.0), (568.0, 368.0));
    }

    #[test]
    fn pages_in_order_with_labels_and_selectors() {
        let labels: Vec<&str> = SettingsPage::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(
            labels,
            [
                "General",
                "Appearance",
                "Font",
                "Workspaces",
                "Keybinds",
                "Kimbo",
                "Claude Code",
                "Advanced",
                "About"
            ]
        );
        assert_eq!(
            SettingsPage::ClaudeCode.nav_selector(),
            "settings-nav-claude-code"
        );
        assert_eq!(SettingsPage::Kimbo.title(), "Kimbo widget");
        assert_eq!(SettingsPage::About.description(), None);
    }

    #[test]
    fn description_words_keep_code_spans_whole() {
        let page = SettingsPage::ClaudeCode;
        let words = description_words(page.description().unwrap(), page.description_code());
        let code: Vec<&str> = words
            .iter()
            .filter(|(_, c)| *c)
            .map(|(w, _)| w.as_str())
            .collect();
        assert_eq!(code, ["claude", "~/.claude/", "claude auth status"]);
        let joined: String = words.iter().map(|(w, _)| w.as_str()).collect();
        assert_eq!(joined, page.description().unwrap());
        assert_eq!(
            description_words("a b", &[]),
            [("a ".to_string(), false), ("b".to_string(), false)]
        );
    }
}
