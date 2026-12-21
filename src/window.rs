//! The main window: options, the `KimboWindow` root view, its tabs and its
//! handlers for the window-control and tab actions.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    canvas, div, px, size, AnyWindowHandle, App, AsyncApp, Bounds, DispatchPhase, DisplayId,
    Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Result, ScrollEvent, SharedString, Subscription, Task,
    TitlebarOptions, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle,
    WindowOptions,
};
use kimbo_config::look::TerminalFont;

pub(crate) mod host_impl;
pub(crate) mod open_requests;
mod tab_rename_ops;
mod terminal_menu_ops;

use crate::chrome::status_bar::{home, status_bar_with, status_strings};
use crate::chrome::tab_rename::RenameHandlers;
use crate::chrome::tab_row::TabRowHandlers;
use crate::chrome::{tab_row, TitleBar};
use crate::confirm::{
    busy_now, busy_panes, copy_for, BusyPane, ConfirmCopy, ConfirmDialog, ConfirmEvent,
    ConfirmKind, ConfirmSpec,
};
use crate::controls::{perform, WindowControl};
use crate::file_drop::drop_hint;
use crate::find_bar::{CloseFind, FindBar, FindBarEvent};
use crate::look::{self, Base, Look, TokenKey};
use crate::mascot::{KimboEvent, Mascot};
use crate::palette::model::PaletteMode;
use crate::palette::{CommandPalette, PaletteEvent};
use crate::pane::Pane;
use crate::panes::render::{pane_area, DraggedDivider, FocusRing, FocusRingState, PaneOverlays};
use crate::panes::{dragged_ratio, PaneId, SplitDirection, SplitId};
use crate::session::book::{BookWindow, SaveReason, SessionBook, SessionSaver};
use crate::session::closed::{
    capture_leaves, probe_claude, ClosedTab, ClosedTabs, CLAUDE_PROBE_BUDGET,
};
use crate::session::restore::{fit_bounds, saved_bounds};
use crate::session::SessionWriter;
use crate::session::{SavedBounds, WindowEntry};
use crate::settings::{self, model::SplitTarget, store::SettingsStore};
use crate::settings_ui::{SettingsEvent, SettingsPage, SettingsView};
use crate::startup::{remap_active, Startup, MAIN_WINDOW};
use crate::tab_drag::{ease_scroll, Release, TabStrip};
use crate::tabs::{Badge, PaneInfo, TabId, Tabs};
use crate::term_view::{TerminalOptions, TerminalView};
use crate::toast::{
    self, toast_layer, Toast, ToastId, ToastInfo, ToastPosition, ToastQueue, ToastState,
};
use crate::welcome::{WelcomeEvent, WelcomeView};
use crate::whats_new::bubble::{BubbleEvent, WhatsNewBubble};
use crate::whats_new::notes::Entry;
use crate::whats_new::view::{ImageLoader, WhatsNewEvent, WhatsNewView};
use crate::QuitPending;
use crate::{
    ClearBuffer, ClosePane, CloseTab, CloseWindow, Find, FocusPaneDown, FocusPaneLeft,
    FocusPaneRight, FocusPaneUp, MinimizeWindow, NewTab, NewWindow, NextTab, OpenSettings,
    OpenSettingsAppearance, OpenSettingsFont, OpenSettingsKeybinds, PrevTab, Quit, ReopenClosedTab,
    SelectTab1, SelectTab2, SelectTab3, SelectTab4, SelectTab5, SelectTab6, SelectTab7, SelectTab8,
    SelectTab9, SplitDown, SplitRight, ToggleCommandPalette, ToggleFullscreen, ToggleProjects,
    ZoomWindow,
};

/// What the tab row's controls do on the window.
const TAB_ROW_HANDLERS: TabRowHandlers<KimboWindow> = TabRowHandlers {
    hover: |this, ix, hovered, cx| {
        if this.tabs_mut().set_hovered(ix, hovered) {
            cx.notify();
        }
    },
    press: |this, ix, x| this.press_tab(ix, x),
    rename: |this, ix, window, cx| this.start_rename(ix, window, cx),
    menu: |this, ix, at, cx| this.open_tab_menu(ix, at, cx),
    // The click that brought the window to the front closes nothing: the
    // button may only have shown under it then.
    close: |this, ix, window, cx| {
        if !this.activating_press() {
            this.request_close_tab_at(ix, window, cx);
        }
    },
    scroll: |this, right, cx| this.scroll_tabs(right, cx),
    wheel: |this, cx| {
        this.tab_wheel();
        cx.notify();
    },
    edit: RenameHandlers {
        commit: |this, window, cx| this.commit_rename(window, cx),
        cancel: |this, window, cx| this.cancel_rename(window, cx),
    },
};

/// Title the window reports to the OS before its first frame, and with no
/// tab (Mission Control, the Window menu, the Dock's window list).
const WINDOW_TITLE: &str = crate::APP_NAME;

/// Most characters of a tab label a window title shows.
pub(crate) const MAX_TITLE_LABEL_CHARS: usize = 60;

/// The title the OS shows for a window whose tab in front is labelled
/// `label`: `<label> · Kimbo`. The label comes from programs (a tab
/// title) or folder names, so it is untrusted: control and bidi characters
/// are dropped, it is cut to [`MAX_TITLE_LABEL_CHARS`] characters (an
/// ellipsis marks the cut) and an empty label gives `Kimbo` alone.
pub(crate) fn window_title(label: &str) -> String {
    let clean: String = label
        .chars()
        .filter(|c| kimbo_core::names::is_shown(*c))
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return WINDOW_TITLE.to_string();
    }
    let mut shown: String = clean.chars().take(MAX_TITLE_LABEL_CHARS).collect();
    if clean.chars().count() > MAX_TITLE_LABEL_CHARS {
        shown = format!("{}…", shown.trim_end());
    }
    format!("{shown} · {WINDOW_TITLE}")
}

/// Root view of every Kimbo window. Its colours come from the shared
/// [`Look`] global, which it observes: a theme or opacity change made
/// anywhere reaches every window.
pub struct KimboWindow {
    title_bar: Entity<TitleBar>,
    /// The terminals; the one in front is drawn under the tab row. Empty
    /// when the first shell could not be started (the error is logged and
    /// the content area stays empty).
    tabs: Tabs,
    focused: bool,
    /// Whether the last press, of any button, was the click that brought
    /// the window to the front (set by the window's capture-phase press
    /// listener, before any element sees the press).
    activating_press: bool,
    /// The window came to the front (or opened) since the last press.
    /// gpui clears its `first_mouse` flag only on a left press, so after a
    /// right click activated the window the next left press still carries
    /// it: only a press with the flag that is also the first since an
    /// activation is the activating one.
    activated_since_press: bool,
    /// The tab row's scroll position and the tab drag in progress.
    tab_strip: TabStrip,
    /// Base (dark or not) vibrancy was last applied with, so a theme change
    /// that flips it re-applies the window appearance.
    vibrancy_dark: bool,
    focus_handle: FocusHandle,
    /// Test seam: shown by the pane head and status bar instead of the
    /// live values ([`Self::override_pane_info`]).
    pane_info_override: Option<PaneInfo>,
    /// The last primary press on a divider: the start of a drag, if gpui
    /// starts one.
    divider_press: Option<DraggedDivider>,
    /// The divider being dragged (only while gpui has a drag active).
    divider_drag: Option<DraggedDivider>,
    /// Where the focused pane's outline was last drawn, to fade it when
    /// the focus moves.
    focus_ring: FocusRingState,
    /// The pane of the tab in front under a file drag from the Finder, and
    /// how many paths it carries.
    drop_target: Option<(PaneId, usize)>,
    /// The paths of the file drag in progress over this window, once a
    /// leaf saw it move (gpui keeps the drag's value to itself).
    drop_paths: Option<Vec<PathBuf>>,
    /// The drop hint as last drawn, and where its pill was laid out (test
    /// seams: the headless renderer has no text or debug bounds).
    drop_hint_shown: Option<String>,
    /// The title last given to the OS window ([`window_title`]).
    os_title: String,
    drop_hint_box: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The status bar's left and right text in the last frame. For tests:
    /// read through [`Self::status_text`], since the headless renderer has
    /// no text or debug bounds to read them back from.
    status_shown: Option<(String, String)>,
    /// Each HUD strip's texts in the last frame, by pane (test seam, read
    /// through [`Self::hud_shown`]).
    hud_shown: Rc<RefCell<HashMap<PaneId, Vec<String>>>>,
    /// `Some` with a `Startup` global: the session autosave.
    autosave: Option<Autosave>,
    /// The window's entry in the session: `main`, or `win-<n>`.
    key: String,
    /// Where the window is, as the session saves it (kept current by the
    /// bounds observer).
    bounds: Option<SavedBounds>,
    _bounds: Subscription,
    /// The command palette, while it is open; drawn over everything.
    palette: Option<Entity<CommandPalette>>,
    /// The window's subscription to the open palette's events.
    palette_events: Option<Subscription>,
    /// The Settings dialog, while it is open; drawn over the palette slot.
    settings: Option<Entity<SettingsView>>,
    /// The window's subscription to the open dialog's events.
    settings_events: Option<Subscription>,
    /// The page Settings showed last in this window (it opens there).
    settings_page: SettingsPage,
    /// The find field had the keys when Settings opened: closing Settings
    /// gives them back to it.
    settings_from_find: bool,
    /// The welcome popup, while it is up: over Settings (inside its
    /// dialog) when that is open, else over the window.
    welcome: Option<Entity<WelcomeView>>,
    /// The window's subscription to the popup's events.
    welcome_events: Option<Subscription>,
    /// The What's new dialog, while it is up (over Settings when opened
    /// from About, inside its focus tree like the welcome).
    whats_new: Option<Entity<WhatsNewView>>,
    whats_new_events: Option<Subscription>,
    /// What's new that arrived while the welcome was up: it shows when the
    /// welcome closes.
    whats_new_pending: Option<WhatsNewPending>,
    /// The What's new bubble next to the badge, while it is up, with the
    /// entries and images "Read all notes" opens the dialog with.
    whats_new_bubble: Option<(Entity<WhatsNewBubble>, Vec<Entry>, ImageLoader)>,
    whats_new_bubble_events: Option<Subscription>,
    /// Toasts that came while the bubble was up where they would meet it:
    /// they show when it closes.
    held_toasts: Vec<(ToastId, Toast)>,
    /// Called when the What's new up now is dismissed (the launch check
    /// records the version then).
    whats_new_on_close: Option<crate::whats_new::OnClose>,
    /// A confirm dialog ([`crate::confirm`]), while one is up: over
    /// everything but the toasts. Its answer goes to `confirm_answer`.
    confirm: Option<Entity<ConfirmDialog>>,
    _confirm_events: Option<Subscription>,
    /// A close request's busy check is running off the UI thread (a PTY
    /// lock was taken when it was asked): other close requests are
    /// dropped until it answers.
    close_check: bool,
    /// Panes with a command start seen since their last end: an end in
    /// any other pane (the precmd mark before each prompt) is no command.
    commands_running: std::collections::HashSet<PaneId>,
    /// The window's toasts, drawn last.
    toasts: ToastState,
    /// The look's font last pushed to the panes: a look change that keeps
    /// it (theme, opacity) leaves the panes' fonts alone.
    look_font: TerminalFont,
    /// The find bar, made at the first ⌘F and kept while closed, so its
    /// query and toggles survive.
    find_bar: Option<Entity<FindBar>>,
    find_open: bool,
    mascot: Entity<Mascot>,
    /// This window asked whether it greets (once, at its first frame).
    asked_app_start: bool,
    /// A tab's name being edited, and the open tab menu
    /// ([`crate::chrome::tab_rename`]).
    pub(crate) tab_rename: Option<crate::chrome::tab_rename::TabRename>,
    pub(crate) tab_menu: Option<crate::chrome::tab_rename::TabMenu>,
    /// The terminal's open context menu (`chrome::terminal_menu`).
    pub(crate) terminal_menu: Option<crate::chrome::terminal_menu::TerminalMenu>,
    _find_events: Option<Subscription>,
    /// Test seam: where the leaf holding the find bar was laid out.
    find_leaf_box: Rc<Cell<Option<Bounds<Pixels>>>>,
    _activation: Subscription,
    _look: Subscription,
    /// Redraws on a settings change (density, toast position, Settings).
    _settings: Subscription,
    /// Redraws when the Claude monitor changes.
    _claude: Subscription,
    _toasts_queued: Subscription,
    _mascot_events: Subscription,
    /// Pushes [`TerminalOptions`] to every view, hidden tabs too.
    _options: Subscription,
    /// The window going away, by any route, ends Settings' previews.
    _released: Subscription,
    _cwd_poll: Task<()>,
    /// The tabs closed in this window that ⌘⇧T can reopen (in memory
    /// only), and the captures of tabs still closing.
    closed: ClosedTabs,
}

/// Set once the prompt-jump hint was shown in this app run.
struct PromptHintShown;

impl gpui::Global for PromptHintShown {}

/// How often the autosave looks for changes. Tab
/// opens, closes, switches and pane closes also save at once.
pub const AUTOSAVE_EVERY: Duration = Duration::from_secs(2);

/// The change-detecting session autosave: the window's entry goes into the
/// [`SessionBook`] and `session.json` is written (by the [`SessionSaver`],
/// off the UI thread) only when it differs from the last one.
struct Autosave {
    /// The saver's `session.json` writer (shared), for the write counters.
    writer: SessionWriter,
    /// The entry recorded last and its panes' ids per tab: two tabs with
    /// the same entry that swap places change only the ids.
    last: Option<(WindowEntry, Vec<Vec<PaneId>>)>,
    /// The window is closing and its final session is written: no later
    /// autosave may overwrite it (a closed last tab must stay closed).
    closed: bool,
    _timer: Task<()>,
}

fn is_dark(look: &Look) -> bool {
    look.base() == Base::Dark
}

/// Applies behind-window vibrancy. AppKit can leave the material stuck
/// after a Cmd-Tab, so this runs on open and on every activation;
/// `apply_vibrancy` replaces the previous effect view instead of stacking
/// another. gpui's test window has
/// no AppKit handle, so the error is only logged.
fn refresh_vibrancy(window: &Window, dark: bool) {
    #[cfg(target_os = "macos")]
    if let Err(error) =
        crate::platform::apply_vibrancy(window, crate::platform::Material::default(), dark)
    {
        log::debug!("vibrancy not applied: {error:#}");
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, dark);
}

/// `KIMBO_BLUR_PROBE=1` at start: a diagnostic that lays a blurred,
/// tinted panel (`platform::scrim_probe`) over every window this process
/// opens.
fn blur_probe_requested() -> bool {
    std::env::var_os("KIMBO_BLUR_PROBE").is_some_and(|v| v == "1")
}

/// Attaches the blur probe with a 400 x 240 hole in the centre, tinted with
/// the theme's `scrim`, and sets its blur radius once AppKit has built the
/// backdrop layer (a display pass later).
fn attach_blur_probe(look: &Look, window: &mut Window, cx: &mut Context<KimboWindow>) {
    #[cfg(target_os = "macos")]
    {
        use crate::platform::scrim_probe;
        let viewport = window.viewport_size();
        let hole = size(px(400.0), px(240.0));
        let origin = gpui::point(
            (viewport.width - hole.width) / 2.0,
            (viewport.height - hole.height) / 2.0,
        );
        let tint = look.rgba(TokenKey::Scrim);
        if let Err(error) = scrim_probe::attach(window, Bounds::new(origin, hole), tint) {
            log::warn!("blur probe not attached: {error:#}");
            return;
        }
        cx.spawn_in(
            window,
            async move |_: WeakEntity<KimboWindow>, cx: &mut gpui::AsyncWindowContext| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                cx.update(|window, _| {
                    let set = scrim_probe::set_blur_radius(window, scrim_probe::RADIUS);
                    log::info!("blur probe radius set on {set} backdrop layer(s)");
                })
                .ok();
            },
        )
        .detach();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (look, window, cx);
}

/// What a new window opens with.
#[derive(Clone, PartialEq, Eq)]
enum Opening {
    /// The main window: the saved session's tabs and the session autosave
    /// (with a `Startup` global).
    Session,
    /// File > New Window: one tab in the launch's default folder and the
    /// session autosave under a free key ([`free_window_key`]).
    Fresh,
    /// A folder from Finder or a link with no window to take it
    /// (`crate::os`): like `Fresh`, its one tab in that folder.
    FreshAt(PathBuf),
    /// Saved window `n` of the [`Startup`] global (`Startup::windows`):
    /// its tabs with their split trees and scrollback, and the session
    /// autosave. Window 0 is keyed `main`.
    Restore(usize),
}

/// What a new window's tabs come from.
enum TabsPlan {
    /// One tab per folder, and the index of the tab in front.
    Dirs(Vec<Option<PathBuf>>, usize),
    /// A saved window.
    Saved {
        entry: WindowEntry,
        data: crate::data::DataPaths,
        home: Option<PathBuf>,
    },
}

impl KimboWindow {
    fn new(opening: Opening, window: &mut Window, cx: &mut Context<Self>) -> Self {
        look::init(cx);
        let look = look::current(cx).clone();
        // With a `Startup` global (the app), the restored tabs (its look is the
        // `Look` global, see `startup::install`); without one (tests, the
        // bench), one tab. A fresh window opens one tab in the default
        // folder either way.
        let startup = match &opening {
            // Without a `Startup` global too: the folder decides.
            Opening::FreshAt(dir) => Some(TabsPlan::Dirs(vec![Some(dir.clone())], 0)),
            _ => cx.try_global::<Startup>().map(|s| {
                let dirs = || -> TabsPlan {
                    let dirs: Vec<Option<PathBuf>> =
                        s.tabs.iter().map(|t| s.launch_dir(t.clone())).collect();
                    TabsPlan::Dirs(dirs, s.active)
                };
                match &opening {
                    Opening::Session => dirs(),
                    Opening::Restore(n) => match s.windows.get(*n) {
                        Some(entry) => TabsPlan::Saved {
                            entry: entry.clone(),
                            data: s.data.clone(),
                            home: s.home.clone(),
                        },
                        None => dirs(),
                    },
                    Opening::Fresh | Opening::FreshAt(_) => {
                        TabsPlan::Dirs(vec![s.launch_dir(None)], 0)
                    }
                }
            }),
        };
        let taken = SessionBook::taken_keys(cx);
        let key = match (&opening, &startup) {
            (Opening::Restore(0), _) => MAIN_WINDOW.to_string(),
            (Opening::Restore(_), Some(TabsPlan::Saved { entry, .. }))
                if is_later_window_key(&entry.key) && !taken.contains(&entry.key) =>
            {
                entry.key.clone()
            }
            _ => free_window_key(&taken),
        };
        SessionBook::claim_key(cx, &key);
        let focused = window.is_window_active();
        let title_bar = cx.new(|_| TitleBar::new(&look, focused));
        let vibrancy_dark = is_dark(&look);
        refresh_vibrancy(window, vibrancy_dark);
        let blur_probe = blur_probe_requested();
        if blur_probe {
            attach_blur_probe(&look, window, cx);
        }
        let activation = cx.observe_window_activation(window, move |this, window, cx| {
            let focused = window.is_window_active();
            this.set_window_focused(focused, window, cx);
            if focused && this.autosave.is_some() {
                SessionBook::set_focused(cx, &this.key);
            }
            if focused {
                this.refocus_dialog(window, cx);
            }
            #[cfg(target_os = "macos")]
            if blur_probe {
                crate::platform::scrim_probe::set_blur_radius(
                    window,
                    crate::platform::scrim_probe::RADIUS,
                );
            }
        });
        let look_changed =
            cx.observe_global_in::<Look>(window, |this, window, cx| this.apply_look(window, cx));
        // Per-window values follow the store here, not from `apply`'s
        // loop over windows: that loop cannot reach the window whose own
        // handler changed the settings.
        let settings_changed = cx.observe_global::<SettingsStore>(|this, cx| {
            let position = crate::settings_apply::toast_position_of(settings::current(cx));
            this.set_toast_position(position, cx);
            cx.notify();
        });
        // HUD strips and tab dots: the monitor changes only when something
        // shown changed.
        let claude_changed =
            cx.observe_global::<crate::claude::monitor::ClaudeMonitor>(|_, cx| cx.notify());
        // Toasts raised for this window anywhere, from inside its own
        // update too: taken once that update ends.
        let window_handle = window.window_handle();
        ToastQueue::register(cx, window_handle);
        let toasts_queued = cx.observe_global::<ToastQueue>(move |this, cx| {
            for (id, toast) in ToastQueue::take(cx, window_handle) {
                this.show_toast_as(id, toast, cx);
            }
        });
        let options_changed = cx.observe_global::<TerminalOptions>(|this, cx| {
            let options = cx.global::<TerminalOptions>().clone();
            this.tabs
                .for_each_view(cx, |terminal, cx| terminal.set_options(&options, cx));
        });
        // A close the OS starts (not through Kimbo's own lights or menus)
        // asks first like the red light, and saves the session too.
        let this_window = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            this_window
                .update(cx, |this, cx| this.os_close_request(window, cx))
                .unwrap_or(true)
        });
        // However the window goes (the red light, the OS, the last pane
        // exiting), an uncommitted preview of its Settings (an opacity
        // drag) must not stay in the other windows.
        let released = cx.on_release(move |this: &mut Self, cx| {
            ToastQueue::unregister(cx, window_handle);
            if let Some(view) = this.settings.take() {
                view.update(cx, |v, cx| v.leave(cx));
            }
            // The window's panes are gone for the Claude watchers.
            for ix in 0..this.tabs.len() {
                for pane in this.tabs.panes(ix).ids() {
                    crate::claude::monitor::ClaudeMonitor::forget_pane(cx, pane);
                    crate::claude::lineage::forget(cx, pane);
                }
            }
            SessionBook::release_key(cx, &this.key);
        });
        let focus_handle = cx.focus_handle();
        let mascot = cx.new(|cx| Mascot::new(window, cx));
        let mascot_events =
            cx.subscribe_in(&mascot, window, |this, _, event, window, cx| match event {
                crate::mascot::view::MascotEvent::Hidden => cx.notify(),
                crate::mascot::view::MascotEvent::OpenSettings => {
                    this.open_settings(Some(SettingsPage::Kimbo), window, cx)
                }
            });
        // The first window schedules the updater's launch check.
        crate::updater::state::window_opened(cx);
        let mut tabs = Tabs::new();
        // Keys go to the terminal in front (`new_tab_at` focuses it); the
        // window's own handle has focus only when there is none.
        let mut opened = Vec::new();
        let mut adopted = Vec::new();
        let active = match startup.unwrap_or(TabsPlan::Dirs(vec![None], 0)) {
            TabsPlan::Dirs(cwds, active) => {
                for cwd in cwds {
                    let result = tabs.new_tab_at(cwd, &look, window, cx);
                    if let Err(error) = &result {
                        log::error!("could not start the terminal: {error:#}");
                    }
                    opened.push(result.is_ok());
                }
                active
            }
            TabsPlan::Saved { entry, data, home } => {
                let mut budget = cx.global::<Startup>().restore_budget;
                let mut panes_left = cx.global::<Startup>().restore_panes_left;
                for tab in &entry.tabs {
                    // Past the launch's pane cap: the tab is dropped.
                    if panes_left == 0 {
                        crate::session::restore::note_pane_cap();
                        opened.push(false);
                        continue;
                    }
                    let restored = tabs.restore_tab(
                        tab,
                        &data,
                        home.as_deref(),
                        &mut budget,
                        &mut panes_left,
                        &look,
                        window,
                        cx,
                    );
                    match restored {
                        Ok(files) => {
                            adopted.extend(files);
                            opened.push(true);
                        }
                        // That tab opens as one default pane.
                        Err(error) => {
                            log::error!("could not restore a tab: {error:#}");
                            let result = tabs.new_tab_at(home.clone(), &look, window, cx);
                            if let Err(error) = &result {
                                log::error!("could not start the terminal: {error:#}");
                            }
                            opened.push(result.is_ok());
                        }
                    }
                }
                // Every tab past the cap: the window still gets one
                // default pane.
                if tabs.is_empty() && opened.iter().all(|o| !o) && !opened.is_empty() {
                    let result = tabs.new_tab_at(home.clone(), &look, window, cx);
                    if let Err(error) = &result {
                        log::error!("could not start the terminal: {error:#}");
                    }
                    opened = vec![result.is_ok()];
                }
                let startup = cx.global_mut::<Startup>();
                startup.restore_budget = budget;
                startup.restore_panes_left = panes_left;
                entry.active_tab
            }
        };
        let active = remap_active(&opened, active);
        if tabs.is_empty() {
            window.focus(&focus_handle, cx);
        } else if active.min(tabs.len() - 1) != tabs.active() {
            tabs.activate(active.min(tabs.len() - 1), window, cx);
        }
        let autosave = cx
            .try_global::<Startup>()
            .map(|s| s.data.clone())
            .map(|data| {
                SessionSaver::ensure(cx, data);
                let timer = cx.spawn(
                    async move |this: WeakEntity<Self>, cx: &mut AsyncApp| loop {
                        cx.background_executor().timer(AUTOSAVE_EVERY).await;
                        if this.update(cx, |this, cx| this.autosave_now(cx)).is_err() {
                            break;
                        }
                    },
                );
                Autosave {
                    writer: SessionSaver::writer(cx).expect("installed above"),
                    last: None,
                    closed: false,
                    _timer: timer,
                }
            });
        let mut this = Self {
            title_bar,
            tabs,
            focused,
            activating_press: false,
            activated_since_press: true,
            tab_strip: TabStrip::new(),
            vibrancy_dark,
            focus_handle,
            pane_info_override: None,
            divider_press: None,
            divider_drag: None,
            focus_ring: FocusRingState::default(),
            drop_target: None,
            drop_paths: None,
            drop_hint_shown: None,
            os_title: WINDOW_TITLE.to_string(),
            drop_hint_box: Rc::default(),
            status_shown: None,
            hud_shown: Rc::default(),
            autosave: None,
            key,
            bounds: saved_bounds(window.window_bounds()),
            _bounds: cx.observe_window_bounds(window, |this, window, _| {
                this.bounds = saved_bounds(window.window_bounds());
            }),
            palette: None,
            palette_events: None,
            settings: None,
            settings_events: None,
            // The first page.
            settings_page: SettingsPage::Appearance,
            settings_from_find: false,
            welcome: None,
            welcome_events: None,
            whats_new: None,
            whats_new_events: None,
            whats_new_pending: None,
            whats_new_bubble: None,
            whats_new_bubble_events: None,
            held_toasts: Vec::new(),
            whats_new_on_close: None,
            confirm: None,
            _confirm_events: None,
            close_check: false,
            commands_running: Default::default(),
            toasts: {
                let mut toasts = ToastState::new();
                toasts.position = crate::settings_apply::toast_position_of(settings::current(cx));
                toasts
            },
            look_font: look.font.clone(),
            find_bar: None,
            find_open: false,
            mascot,
            asked_app_start: false,
            tab_rename: None,
            tab_menu: None,
            terminal_menu: None,
            _find_events: None,
            find_leaf_box: Rc::default(),
            _activation: activation,
            _look: look_changed,
            _settings: settings_changed,
            _options: options_changed,
            _claude: claude_changed,
            _toasts_queued: toasts_queued,
            _mascot_events: mascot_events,
            _released: released,
            _cwd_poll: Tabs::start_cwd_poll(cx),
            closed: ClosedTabs::default(),
        };
        // A config.toml or ui-prefs.json that did not parse at launch:
        // the first window says so, once.
        for toast in settings::store::take_launch_toasts(cx) {
            this.show_toast(toast, cx);
        }
        // The restored state is the baseline: opening writes nothing; the
        // first change does.
        if let Some(autosave) = autosave {
            this.autosave = Some(autosave);
            for (id, name, raw_len) in adopted {
                SessionSaver::adopt(cx, id, name, raw_len, 0);
            }
            if let Some(entry) = this.book_window(cx) {
                this.record(entry, true, cx);
            }
            SessionBook::set_focused(cx, &this.key);
        }
        this
    }

    /// Pushes the current look to the title bar and every tab (hidden ones
    /// too), and re-applies vibrancy when the base flipped.
    fn apply_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = look::current(cx).clone();
        self.title_bar.update(cx, |bar, cx| bar.set_look(&look, cx));
        let font = (look.font != self.look_font).then(|| look.font.clone());
        self.tabs.for_each_view(cx, |terminal, cx| {
            terminal.set_look(&look, cx);
            if let Some(font) = &font {
                terminal.set_font(font, window, cx);
            }
        });
        self.look_font = look.font.clone();
        if is_dark(&look) != self.vibrancy_dark {
            self.vibrancy_dark = is_dark(&look);
            refresh_vibrancy(window, self.vibrancy_dark);
        }
        cx.notify();
    }

    /// The window became key (`true`) or stopped being key: what the
    /// activation observer runs. Re-applies vibrancy on activation, and
    /// tells the title bar. Losing focus also drops the tab hover:
    /// minimizing hides the window with the pointer still on a tab and no
    /// mouse-leave event, so the tab would come back hovered.
    pub fn set_window_focused(
        &mut self,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focused = focused;
        if !focused {
            self.tabs.clear_hover();
        }
        if focused {
            // Key again on the pane that rang: its bell badge clears.
            if self.tabs.clear_watched_bell(true) {
                cx.notify();
            }
            self.activated_since_press = true;
            self.vibrancy_dark = is_dark(look::current(cx));
            refresh_vibrancy(window, self.vibrancy_dark);
        }
        self.title_bar
            .update(cx, |bar, cx| bar.set_focused(focused, cx));
        cx.notify();
    }

    /// A press of any button, before any element sees it: notes whether
    /// it is the click that brought the window to the front. AppKit asks
    /// the view `acceptsFirstMouse:` for exactly that press and gpui flags
    /// it `first_mouse`, as it opens or later. A press of any button uses
    /// up the activation, so a flag gpui left set (it clears it only on a
    /// left press) never makes a later press activating, and the result
    /// never outlives the press it was for.
    ///
    /// Under an open dialog (Settings, the welcome, the palette) the
    /// press still uses up the activation but is never activating: no
    /// pane or tab under the dialog's scrim acts on it.
    fn note_press(&mut self, first_mouse: bool) {
        self.activating_press = first_mouse && self.activated_since_press && !self.dialog_open();
        self.activated_since_press = false;
    }

    /// Whether the last press brought the window to the front: a pane
    /// only takes the focus from it, a tab's close button ignores it.
    pub fn activating_press(&self) -> bool {
        self.activating_press
    }

    pub fn title_bar(&self) -> &Entity<TitleBar> {
        &self.title_bar
    }

    pub fn terminal(&self) -> Option<&Entity<TerminalView>> {
        self.tabs.active_view()
    }

    pub fn tab_strip(&self) -> &TabStrip {
        &self.tab_strip
    }

    /// The window's key in the session: `main`, or `win-<n>`.
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn tabs(&self) -> &Tabs {
        &self.tabs
    }

    pub fn mascot(&self) -> &Entity<Mascot> {
        &self.mascot
    }

    /// A command started or ended in pane `pane` of this window. An end
    /// counts only after a start in that pane since its last end: shells
    /// mark an end (`133;D;0`) before every prompt, the first one too,
    /// with no command run.
    pub(crate) fn on_command(
        &mut self,
        pane: PaneId,
        command: crate::engine::CommandEvent,
        cx: &mut Context<Self>,
    ) {
        let event = match command {
            crate::engine::CommandEvent::Started => {
                self.commands_running.insert(pane);
                KimboEvent::CommandStart
            }
            crate::engine::CommandEvent::Ended { exit } => {
                if !self.commands_running.remove(&pane) {
                    return;
                }
                KimboEvent::CommandEnd { exit }
            }
        };
        self.mascot_event(event, cx);
    }

    /// Sends `event` to this window's mascot.
    fn mascot_event(&self, event: KimboEvent, cx: &mut Context<Self>) {
        self.mascot.update(cx, |m, cx| m.event(event, cx));
    }

    pub(crate) fn tabs_mut(&mut self) -> &mut Tabs {
        &mut self.tabs
    }

    /// How many closed tabs ⌘⇧T can reopen in this window.
    pub fn closed_tab_count(&self) -> usize {
        self.closed.len()
    }

    /// A closed tab of this window is still being captured.
    pub fn closed_captures_pending(&self) -> bool {
        self.closed.pending() > 0
    }

    /// Test seam: sets tab `ix`'s user name and title override.
    #[doc(hidden)]
    pub fn set_tab_names(
        &mut self,
        ix: usize,
        user_name: Option<String>,
        title_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.tabs.set_names(ix, user_name, title_override);
        cx.notify();
    }

    /// Opens a tab in front (⌘T, the + button, the palette) in the focused
    /// pane's folder: its OSC 7 value, else its shell's folder, else the
    /// last one read ([`crate::panes::PaneGroup::cwd`]). With none, HOME with `Startup`
    /// (the app), else the launch's default (tests, the bench). A
    /// shell that cannot start is logged and no tab opens.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = (!self.tabs.is_empty()).then(|| {
            let panes = self.tabs.panes(self.tabs.active());
            panes.cwd(panes.active(), cx)
        });
        let focused = focused.flatten();
        let cwd = match cx.try_global::<Startup>() {
            Some(s) => s.launch_dir(focused),
            None => focused,
        };
        let before = self.tabs.len();
        self.new_tab_in(cwd, window, cx);
        if self.tabs.len() > before {
            self.mascot_event(KimboEvent::TabCreated, cx);
        }
    }

    /// Opens a tab in front in `cwd` (`None`: the launch's default
    /// folder). A shell that cannot start is logged, the bell rings and no
    /// tab opens.
    pub fn new_tab_in(
        &mut self,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let look = look::current(cx).clone();
        if let Err(error) = self.tabs.new_tab_at(cwd, &look, window, cx) {
            log::error!("could not open a tab: {error:#}");
            window.play_system_bell();
            return;
        }
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// A folder from Finder or a link (`crate::os`): a tab in front at
    /// `dir`. Under a dialog nothing opens, as a file drop there does not:
    /// the tab would take the keys the dialog holds. Returns whether a tab
    /// opened.
    pub(crate) fn open_folder_tab(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialog_open() {
            return false;
        }
        let before = self.tabs.len();
        self.new_tab_in(Some(dir), window, cx);
        let opened = self.tabs.len() > before;
        if opened {
            self.mascot_event(KimboEvent::TabCreated, cx);
        }
        opened
    }

    /// Closes tab `ix`; the last tab closes the window, and the session is
    /// saved first without that tab (the next start opens a fresh one).
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let closes_window = self.tabs.len() == 1;
        if closes_window {
            let empty = BookWindow {
                entry: WindowEntry {
                    key: self.key.clone(),
                    bounds: None,
                    active_tab: 0,
                    tabs: Vec::new(),
                },
                panes: Vec::new(),
            };
            self.save_final_session(Some(empty), cx);
        }
        if closes_window {
            self.tabs.close_tab(ix, window, cx);
            return;
        }
        if let Some(taken) = self.tabs.take_tab(ix, window, cx) {
            self.capture_closed(taken, window, cx);
        }
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// A user closed a tab (not the window's last): its panes are captured
    /// off the UI thread ([`capture_leaves`]: scrollback and the Claude
    /// probe, within [`CLAUDE_PROBE_BUDGET`]), then dropped, which ends
    /// their shells; the entry goes on the window's closed stack.
    /// A ⌘⇧T pressed meanwhile waits for it ([`ClosedTabs::request_reopen`]).
    fn capture_closed(
        &mut self,
        mut taken: crate::tabs::TakenTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seq = self.closed.begin();
        let sources = std::mem::take(&mut taken.sources);
        let capture = cx
            .background_executor()
            .spawn(async move { capture_leaves(sources, CLAUDE_PROBE_BUDGET, probe_claude) });
        cx.spawn_in(
            window,
            async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext| {
                let leaves = capture.await;
                let entry = ClosedTab {
                    shape: taken.shape.clone(),
                    leaves,
                    name: taken.name.clone(),
                    user_name: taken.user_name.clone(),
                    title_override: taken.title_override.clone(),
                    original_index: taken.index,
                    focused_leaf: taken.focused_leaf,
                };
                // The panes end here (their views drop on the UI thread).
                drop(taken);
                this.update_in(cx, |this, window, cx| {
                    this.closed.finish(seq, entry);
                    this.run_reopens(window, cx);
                    // The menu item and the key follow the stack.
                    cx.notify();
                })
                .ok();
            },
        )
        .detach();
    }

    /// ⌘⇧T: reopens the tab closed last in this window ([`Tabs::insert_tab_at`])
    /// where it was, in front. While a close is still being captured the
    /// press waits for it, so the tab closed a moment ago comes back;
    /// presses queue in order, at most one per entry. Nothing when the
    /// stack is empty and no capture runs. A tab that cannot be rebuilt
    /// goes back on the stack and the bell rings.
    pub fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed.request_reopen() {
            self.run_reopens(window, cx);
        }
    }

    /// Serves the reopens whose captures have ended.
    fn run_reopens(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut reopened = false;
        while let Some(entry) = self.closed.next_reopen() {
            let look = look::current(cx).clone();
            let home = cx.try_global::<Startup>().and_then(|s| s.home.clone());
            let result = self.tabs.insert_tab_at(
                &entry,
                entry.original_index,
                home.as_deref(),
                &look,
                window,
                cx,
            );
            if let Err(error) = result {
                log::error!("could not reopen the tab: {error:#}");
                self.closed.push_back(entry);
                window.play_system_bell();
                break;
            }
            reopened = true;
        }
        if reopened {
            self.after_focus_change(window, cx);
            self.autosave_now(cx);
        }
        cx.notify();
    }

    /// Closes pane `pane` of tab `tab` ([`Tabs::close_pane`]). A tab's
    /// last pane closes the tab through [`KimboWindow::close_tab`], so the
    /// last tab saves the session without it before the window closes.
    pub fn close_pane(
        &mut self,
        tab: usize,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.close_pane(tab, pane, window, cx) {
            self.close_tab(tab, window, cx);
            return;
        }
        self.after_focus_change(window, cx);
        // The tab's saved folder follows its focused pane, which may have
        // changed.
        self.autosave_now(cx);
    }

    /// Focuses pane `pane` of the tab in front ([`Tabs::focus_pane`]): a
    /// click in the pane. The saved folder follows the focused pane.
    /// A press on the pane that is already focused, with its view
    /// holding the keys, changes nothing: no re-render, no autosave.
    pub fn focus_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            let panes = self.tabs.panes(self.tabs.active());
            if panes.active() == pane
                && panes
                    .active_view()
                    .read(cx)
                    .focus_handle()
                    .is_focused(window)
            {
                return;
            }
        }
        self.tabs.focus_pane(pane, window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// A primary press on `split`'s divider: where a drag would start
    /// from ([`crate::panes::render`]).
    pub(crate) fn press_divider(&mut self, press: DraggedDivider) {
        self.divider_press = Some(press);
    }

    /// gpui started the drag of the divider last pressed: it is live
    /// until the button is released (anywhere, also outside the window).
    pub(crate) fn start_divider_drag(&mut self, cx: &mut Context<Self>) {
        self.divider_drag = self.divider_press.take();
        cx.notify();
    }

    /// The divider drag in progress, if any.
    pub(crate) fn divider_drag(&self, cx: &App) -> Option<&DraggedDivider> {
        self.divider_drag.as_ref().filter(|_| cx.has_active_drag())
    }

    /// The pointer moved to `pointer` in a drag of `split`'s divider, in
    /// a split `container_len` long: the split's first child takes the
    /// pointer's travel since the press, each side at least `MIN_PANE`.
    pub(crate) fn drag_divider(
        &mut self,
        split: SplitId,
        container_len: f32,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.divider_drag.as_ref().filter(|d| d.split == split) else {
            return;
        };
        let delta = match drag.direction {
            SplitDirection::Right => pointer.x - drag.start.x,
            SplitDirection::Down => pointer.y - drag.start.y,
        };
        let ratio = dragged_ratio(drag.start_ratio, container_len, f32::from(delta));
        self.tabs.set_split_ratio(split, ratio, cx);
    }

    /// Settings, the welcome popup or the command palette is open: it
    /// holds the keys, and no drop or pointer goes to a pane under it.
    pub(crate) fn dialog_open(&self) -> bool {
        self.settings.is_some()
            || self.welcome.is_some()
            || self.whats_new.is_some()
            || self.palette.is_some()
            || self.confirm.is_some()
    }

    /// The window became key with a dialog open but the keys elsewhere (a
    /// click while the window was not key focused a pane, and the dialog
    /// did not close then): the dialog takes the keys back, so they never
    /// sit in a shell hidden under it.
    fn refocus_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirm) = &self.confirm {
            if !confirm.focus_handle(cx).contains_focused(window, cx) {
                confirm.update(cx, |c, cx| c.take_keys(window, cx));
            }
        } else if let Some(palette) = &self.palette {
            let focus = palette.focus_handle(cx);
            if !focus.contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
        } else if let Some(whats_new) = &self.whats_new {
            if !whats_new.focus_handle(cx).contains_focused(window, cx) {
                whats_new.update(cx, |w, cx| w.take_keys(window, cx));
            }
        } else if let Some(welcome) = &self.welcome {
            if !welcome.focus_handle(cx).contains_focused(window, cx) {
                welcome.update(cx, |w, cx| w.take_keys(window, cx));
            }
        } else if let Some(dialog) = &self.settings {
            let focus = dialog.focus_handle(cx);
            if !focus.contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
        }
    }

    /// The pane under a file drag and the drag's path count, if any.
    pub fn drop_target(&self) -> Option<(PaneId, usize)> {
        self.drop_target
    }

    /// The drop hint's text as last drawn, if shown.
    pub fn drop_hint_shown(&self) -> Option<&str> {
        self.drop_hint_shown.as_deref()
    }

    /// Gives tab `ix` `badge` (the more urgent one stays) and redraws.
    pub fn set_tab_badge(&mut self, ix: usize, badge: Badge, cx: &mut Context<Self>) {
        if self.tabs.set_badge(ix, badge) {
            cx.notify();
        }
    }

    /// Sets the badge of pane `pane` of tab `ix` (`None` clears it) and
    /// redraws. Nothing for an unknown tab.
    pub fn set_pane_badge(
        &mut self,
        ix: usize,
        pane: PaneId,
        badge: Option<Badge>,
        cx: &mut Context<Self>,
    ) {
        if ix < self.tabs.len() {
            self.tabs.panes_mut(ix).set_pane_badge(pane, badge);
            cx.notify();
        }
    }

    /// The texts pane `pane`'s HUD strip showed in the last frame; `None`
    /// when it drew no strip.
    pub fn hud_shown(&self, pane: PaneId) -> Option<Vec<String>> {
        self.hud_shown.borrow().get(&pane).cloned()
    }

    /// Where the drop hint's pill was laid out in the last frame, if shown.
    pub fn drop_hint_bounds(&self) -> Option<Bounds<Pixels>> {
        self.drop_hint_shown.as_ref()?;
        self.drop_hint_box.get()
    }

    /// A file drag of `paths` moved: the pointer is (`inside`) or is not
    /// over pane `pane`. Re-renders only when the target changes.
    pub(crate) fn drag_files_over(
        &mut self,
        pane: PaneId,
        inside: bool,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        if self.drop_paths.is_none() {
            self.drop_paths = Some(paths.to_vec());
        }
        // Under a dialog no pane is a target (the drop ends there unused).
        if self.dialog_open() {
            if self.drop_target.take().is_some() {
                cx.notify();
            }
            return;
        }
        let next = if inside {
            Some((pane, paths.len()))
        } else if self.drop_target.is_some_and(|(p, _)| p == pane) {
            None
        } else {
            return;
        };
        if next != self.drop_target {
            self.drop_target = next;
            cx.notify();
        }
    }

    /// The button went up during a file drag: the files are dropped on the
    /// pane under the pointer, or the focused pane when the pointer is
    /// under none (tab row, status bar). Under an open dialog (Settings,
    /// the welcome, the palette) the drop goes nowhere: those hold the
    /// keys, and the pane under them is hidden. Returns whether a file
    /// drag ended here.
    ///
    /// Not through gpui's `on_drop`: it hit-tests with hover, and gpui
    /// keeps a window in keyboard mode, where nothing is hovered, until a
    /// real mouse move; a file drag sends none, so after any key press the
    /// drop would be lost.
    pub(crate) fn finish_file_drop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(paths) = self.drop_paths.take() else {
            return false;
        };
        let pane = self.drop_target.take().map(|(pane, _)| pane);
        cx.notify();
        if self.dialog_open() || self.tabs.is_empty() || paths.is_empty() {
            return true;
        }
        // A tab switched mid-drag: the target is no longer in front, so
        // the drop goes to the focused pane, as render shows it.
        let front = self.tabs.panes(self.tabs.active());
        let pane = pane.filter(|pane| front.view(*pane).is_some());
        let pane = pane.unwrap_or_else(|| self.tabs.panes(self.tabs.active()).active());
        self.tabs.drop_paths(pane, &paths, window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
        true
    }

    /// The next (`forward`) or previous pane of the tab in front
    /// ([`Tabs::focus_cycle`]): ⌘↓ and ⌘→, ⌘↑ and ⌘←.
    fn focus_cycle(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.focus_cycle(forward, window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// Closes the focused pane of the tab in front: the one entry point of
    /// ⌘W, File > Close Pane and the palette's Close pane. A tab's last
    /// pane closes the tab. When it runs a program and "Confirm before
    /// quitting" is on, asks first ([`Self::request_close`]). A window with
    /// no terminal closes.
    pub fn request_close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.request_close(CloseTarget::Window, window, cx);
            return;
        }
        let pane = self.tabs.panes(self.tabs.active()).active();
        self.request_close(CloseTarget::Pane(pane), window, cx);
    }

    /// Closes the tab in front with all its panes (⌘⇧W, the palette's
    /// Close tab), asking first when one runs a program. The last tab
    /// closes the window, as does a window with no terminal.
    pub fn request_close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.request_close(CloseTarget::Window, window, cx);
            return;
        }
        self.request_close_tab_at(self.tabs.active(), window, cx);
    }

    /// Closes tab `ix` with all its panes (its x button), asking first
    /// when one runs a program, as ⌘⇧W does.
    pub fn request_close_tab_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.id(ix);
        self.request_close(CloseTarget::Tab(tab), window, cx);
    }

    /// A close macOS starts on this window (not Kimbo's red light or
    /// menus). True lets it close now, after saving the session: nothing
    /// is busy, or "Confirm before quitting" is off. False while a
    /// question or busy check is up here (or a quit anywhere), and when
    /// it asks or checks now; a confirmed close then closes the window
    /// itself.
    fn os_close_request(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.close_blocked(cx) {
            return false;
        }
        if settings::current(cx).prefs.confirm_quit {
            let idle = {
                let app: &App = cx;
                let list = self.close_panes(CloseTarget::Window, app);
                busy_now(
                    list.iter()
                        .map(|(id, label, pane)| (*id, label.clone(), *pane)),
                )
                .is_some_and(|busy| busy.is_empty())
            };
            if !idle {
                self.request_close(CloseTarget::Window, window, cx);
                return false;
            }
        }
        let entry = self.book_window(cx);
        self.save_final_session(entry, cx);
        true
    }

    /// Closes the window (the red light, Window > Close), asking first
    /// when one of its panes runs a program. The last window then quits
    /// the app.
    pub fn request_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseTarget::Window, window, cx);
    }

    /// A close or quit is being asked or checked here, or a quit anywhere:
    /// a new request is dropped (the dialog up stays the only one).
    fn close_blocked(&self, cx: &App) -> bool {
        self.confirm.is_some() || self.close_check || crate::quit_pending(cx)
    }

    /// Closes `target`, first asking when "Confirm before quitting" is on
    /// and one of its panes runs a program.
    /// The busy check answers in this turn when every PTY lock is free
    /// ([`busy_now`]), so an idle close acts at once; otherwise it runs off
    /// the UI thread ([`busy_panes`]) and the close follows its answer.
    fn request_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_blocked(cx) {
            return;
        }
        if !settings::current(cx).prefs.confirm_quit {
            self.run_close(target, window, cx);
            return;
        }
        let found = {
            let app: &App = cx;
            let list = self.close_panes(target, app);
            match busy_now(
                list.iter()
                    .map(|(id, label, pane)| (*id, label.clone(), *pane)),
            ) {
                Some(busy) => Ok(busy),
                None => Err(busy_panes(list.into_iter(), app)),
            }
        };
        match found {
            Ok(busy) => self.decide_close(target, busy, window, cx),
            Err(check) => {
                self.close_check = true;
                cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
                    let busy = check.await;
                    this.update_in(cx, |this, window, cx| {
                        this.close_check = false;
                        if this.close_blocked(cx) {
                            return;
                        }
                        this.decide_close(target, busy, window, cx);
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// The panes `target` would close, each with its tab's label.
    fn close_panes<'a>(
        &'a self,
        target: CloseTarget,
        cx: &'a App,
    ) -> Vec<(PaneId, String, &'a Pane)> {
        let tabs: Vec<usize> = match target {
            CloseTarget::Pane(pane) => {
                let Some(ix) = self.tab_of(pane) else {
                    return Vec::new();
                };
                let label = self.tabs.label(ix);
                return self
                    .tabs
                    .panes(ix)
                    .view(pane)
                    .map(|view| (pane, label, view.read(cx).pane()))
                    .into_iter()
                    .collect();
            }
            CloseTarget::Tab(tab) => self.tabs.index_of(tab).into_iter().collect(),
            CloseTarget::Window => (0..self.tabs.len()).collect(),
        };
        let mut list = Vec::new();
        for ix in tabs {
            let label = self.tabs.label(ix);
            let group = self.tabs.panes(ix);
            for id in group.ids() {
                if let Some(view) = group.view(id) {
                    list.push((id, label.clone(), view.read(cx).pane()));
                }
            }
        }
        list
    }

    /// The tab that holds `pane`.
    fn tab_of(&self, pane: PaneId) -> Option<usize> {
        (0..self.tabs.len()).find(|ix| self.tabs.panes(*ix).view(pane).is_some())
    }

    /// The busy check answered: nothing busy closes now, else the
    /// question for `target` is asked. `Don't ask again` turns the
    /// preference off whatever the answer.
    fn decide_close(
        &mut self,
        target: CloseTarget,
        busy: Vec<BusyPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if busy.is_empty() {
            self.run_close(target, window, cx);
            return;
        }
        let kind = match target {
            CloseTarget::Pane(pane) => match self.tab_of(pane) {
                Some(ix) if self.tabs.panes(ix).len() > 1 => ConfirmKind::ClosePane,
                _ => ConfirmKind::CloseTab { busy: busy.len() },
            },
            CloseTarget::Tab(_) => ConfirmKind::CloseTab { busy: busy.len() },
            CloseTarget::Window => ConfirmKind::CloseWindow,
        };
        self.confirm_close(
            copy_for(kind, &busy),
            move |event, this, window, cx| {
                let ConfirmEvent::Decided {
                    confirmed,
                    dont_ask_again,
                } = event;
                if dont_ask_again {
                    settings::update(cx, |s| s.prefs.confirm_quit = false);
                }
                if confirmed {
                    this.run_close(target, window, cx);
                }
            },
            window,
            cx,
        );
    }

    /// Closes `target` now, if it is still there.
    fn run_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            CloseTarget::Pane(pane) => {
                if let Some(ix) = self.tab_of(pane) {
                    self.close_pane(ix, pane, window, cx);
                }
            }
            CloseTarget::Tab(tab) => {
                if let Some(ix) = self.tabs.index_of(tab) {
                    self.close_tab(ix, window, cx);
                }
            }
            CloseTarget::Window => self.close_window(window, cx),
        }
    }

    /// Quit (⌘Q, the app menu, the palette) with this window in front:
    /// asks here first when "Confirm before quitting" is on and a pane of
    /// any window runs a program (one dialog, here). Then, as before, this
    /// window saves itself, the app saves every window and the
    /// scrollback, flushes the settings, ends every shell and quits.
    fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_blocked(cx) {
            return;
        }
        if !settings::current(cx).prefs.confirm_quit {
            self.quit_now(cx);
            return;
        }
        let found = {
            let app: &App = cx;
            let list = quit_panes(Some((window.window_handle(), &*self)), app);
            match busy_now(
                list.iter()
                    .map(|(id, label, pane)| (*id, label.clone(), *pane)),
            ) {
                Some(busy) => Ok(busy),
                None => Err(busy_panes(list.into_iter(), app)),
            }
        };
        match found {
            Ok(busy) if busy.is_empty() => self.quit_now(cx),
            Ok(busy) => self.ask_quit(busy, window, cx),
            Err(check) => {
                // Held by this window: if it goes before the check
                // answers, the pending quit goes with it.
                crate::set_quit_pending(cx, QuitPending::In(window.window_handle()));
                cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
                    let busy = check.await;
                    this.update_in(cx, |this, window, cx| {
                        crate::set_quit_pending(cx, QuitPending::None);
                        if busy.is_empty() {
                            this.quit_now(cx);
                        } else {
                            this.ask_quit(busy, window, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Asks the quit question for `busy` over this window. While it shows,
    /// every close and quit request in any window is dropped. The window
    /// holds the pending quit: if it goes without an answer (a path that
    /// skips the question), Quit works again in the others.
    pub(crate) fn ask_quit(
        &mut self,
        busy: Vec<BusyPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::set_quit_pending(cx, QuitPending::In(window.window_handle()));
        let shown = self.confirm_close(
            copy_for(ConfirmKind::Quit, &busy),
            |event, this, _, cx| {
                let ConfirmEvent::Decided {
                    confirmed,
                    dont_ask_again,
                } = event;
                if dont_ask_again {
                    settings::update(cx, |s| s.prefs.confirm_quit = false);
                }
                if confirmed {
                    this.quit_now(cx);
                } else {
                    crate::set_quit_pending(cx, QuitPending::None);
                }
            },
            window,
            cx,
        );
        if !shown {
            crate::set_quit_pending(cx, QuitPending::None);
        }
    }

    /// Quits now: this window saves itself (gpui has it out, so the app
    /// cannot reach it), then [`crate::quit_saving_with`] saves the rest,
    /// ends every shell (this window's through their killers) and quits.
    fn quit_now(&mut self, cx: &mut Context<Self>) {
        self.save_session_blocking(cx);
        settings::store::flush_blocking(cx);
        let mut killers = Vec::new();
        self.tabs
            .for_each_view(cx, |view, _| killers.push(view.pane().killer()));
        crate::quit_saving_with(killers, cx);
    }

    /// Closes the window (red light, Window > Close) after saving the
    /// session, as Quit does.
    fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self.book_window(cx);
        self.save_final_session(entry, cx);
        perform(WindowControl::Close, window, cx);
    }

    /// The window as the session saves it: every tab's split tree (each
    /// pane's folder), labels and names, the tab in front, and a handle on
    /// each pane's engine for the scrollback. `None` with no tab.
    fn book_window(&self, cx: &App) -> Option<BookWindow> {
        if self.tabs.is_empty() {
            return None;
        }
        let (tabs, panes) = (0..self.tabs.len())
            .map(|ix| self.tabs.session_tab(ix, cx))
            .unzip();
        Some(BookWindow {
            entry: WindowEntry {
                key: self.key.clone(),
                bounds: self.bounds,
                active_tab: self.tabs.active(),
                tabs,
            },
            panes,
        })
    }

    /// Puts `window` in the [`SessionBook`] when it differs from the last
    /// entry recorded (or `force`), or a write failed since. False when
    /// nothing changed, the window keeps no session, or its final session
    /// is written.
    fn record(&mut self, window: BookWindow, force: bool, cx: &mut App) -> bool {
        let Some(autosave) = self.autosave.as_mut() else {
            return false;
        };
        if autosave.closed {
            return false;
        }
        if autosave.writer.take_failed() {
            autosave.last = None;
        }
        let ids: Vec<Vec<PaneId>> = window
            .panes
            .iter()
            .map(|tab| tab.iter().map(|(id, _)| *id).collect())
            .collect();
        if !force
            && autosave
                .last
                .as_ref()
                .is_some_and(|(entry, last_ids)| *entry == window.entry && *last_ids == ids)
        {
            return false;
        }
        autosave.last = Some((window.entry.clone(), ids));
        SessionBook::set_window(cx, window);
        true
    }

    /// Saves the session to `session.json` (through `DataPaths`) when it
    /// changed since the last save. The snapshot is taken here; the write runs
    /// on a background thread. Returns the write, or `None` when nothing
    /// changed, there is no tab, or no `Startup` global.
    pub(crate) fn autosave(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        let entry = self.book_window(cx)?;
        if !self.record(entry, false, cx) {
            return None;
        }
        SessionSaver::save_shape(cx)
    }

    /// Quit: puts the window as it is now in the [`SessionBook`] (the live
    /// folders of the last 2 s included). The app's Quit handler then
    /// saves the book once, scrollback included.
    pub(crate) fn save_session_blocking(&mut self, cx: &mut Context<Self>) {
        if let Some(entry) = self.book_window(cx) {
            self.record(entry, true, cx);
        }
    }

    /// The window is closing; the autosave stops so nothing written later
    /// replaces its final state. Only windows still
    /// open at quit stay in the session:
    /// - another session window stays open: the entry leaves the book and
    ///   `session.json` is rewritten without it, in the background (its
    ///   files go at that save's collection);
    /// - it is the last session window and the app keeps running (other
    ///   windows open): its entry and scrollback are saved in the
    ///   background, then frozen (names kept, panes let go);
    /// - it is the last window (the app quits next): the same save, but
    ///   waited for at most [`crate::session::book::QUIT_BUDGET`], as Quit.
    ///
    /// `window` `None` (no terminal) saves nothing.
    fn save_final_session(&mut self, window: Option<BookWindow>, cx: &mut Context<Self>) {
        let Some(autosave) = self.autosave.as_ref() else {
            return;
        };
        if autosave.closed {
            return;
        }
        let key = self.key.clone();
        if SessionBook::has_other_live(cx, &key) {
            SessionBook::remove_window(cx, &key);
            if let Some(write) = SessionSaver::save_shape(cx) {
                write.detach();
            }
        } else if let Some(window) = window {
            self.record(window, true, cx);
            let last_window = cx.windows().len() <= 1;
            if last_window {
                SessionSaver::save_scrollback(cx, SaveReason::Quit);
                SessionBook::freeze(cx, &key);
            } else {
                let save = SessionSaver::save_scrollback(cx, SaveReason::WindowClosed);
                cx.spawn(async move |_, cx: &mut AsyncApp| {
                    if let Some(save) = save {
                        save.await;
                    }
                    cx.update(|cx| SessionBook::freeze(cx, &key));
                })
                .detach();
            }
        }
        if let Some(autosave) = self.autosave.as_mut() {
            autosave.closed = true;
        }
    }

    /// [`KimboWindow::autosave`], not waited for.
    pub(crate) fn autosave_now(&mut self, cx: &mut Context<Self>) {
        if let Some(write) = self.autosave(cx) {
            write.detach();
        }
    }

    /// How many session writes ran so far (0 without a `Startup` global).
    pub fn session_writes_run(&self) -> u64 {
        self.autosave.as_ref().map_or(0, |a| a.writer.writes_run())
    }

    /// A session write is still running.
    pub fn saves_pending(&self) -> bool {
        self.autosave.as_ref().is_some_and(|a| a.writer.pending())
    }

    /// Moves tab `from` to `to` ([`Tabs::move_tab`]) and saves the
    /// session.
    pub fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if self.tabs.move_tab(from, to) {
            self.autosave_now(cx);
            cx.notify();
        }
    }

    /// A primary press on tab `ix` at `x`: a click or the start of a drag
    /// ([`crate::tab_drag`]). Under an open dialog no tab press starts:
    /// its scrim covers the tab row.
    pub(crate) fn press_tab(&mut self, ix: usize, x: f32) {
        if self.dialog_open() {
            return;
        }
        if ix < self.tabs.len() {
            let id = self.tabs.id(ix);
            self.tab_strip.press(id, x);
        }
    }

    /// Whether a tab press is held and the strip owns the pointer
    /// ([`tab_drag_catcher`]). A press still held when a dialog opened is
    /// forgotten: under Settings, the welcome or the palette the catcher
    /// never acts.
    fn tab_press_live(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.tab_strip.pressed() {
            return false;
        }
        if self.dialog_open() {
            self.tab_strip.forget();
            cx.notify();
            return false;
        }
        true
    }

    /// The pointer moved to `x` while a tab press is held (`held`: the
    /// primary button is still down). Returns whether the motion is the
    /// strip's (no element under the pointer sees it). A motion with no
    /// button held means the release was lost: the press is forgotten.
    fn tab_motion(&mut self, x: f32, held: bool, cx: &mut Context<Self>) -> bool {
        if !held {
            self.tab_strip.forget();
            cx.notify();
            return false;
        }
        if self.tab_strip.motion(x) {
            cx.notify();
        }
        if self.tab_strip.auto_scroll_speed() != 0.0 && !self.tab_strip.auto_scrolling() {
            let task = cx.spawn(async move |this: WeakEntity<KimboWindow>, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let going = this.update(cx, |this, cx| {
                    let speed = this.tab_strip.auto_scroll_speed();
                    let at = this.tab_strip.scrolled();
                    // Nothing to scroll (no overflow, or at the end): the
                    // next motion in the zone starts it again.
                    if speed == 0.0 || !this.tab_strip.set_scrolled(at + speed) {
                        this.tab_strip.auto_scroll_stopped();
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            });
            self.tab_strip.set_auto_scroll(task);
        }
        true
    }

    /// The primary button came up at height `y` while a tab press was
    /// held: a click (within the row) activates the tab, a drag moves it,
    /// a cancelled drag does nothing.
    fn tab_release(&mut self, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab_strip.release(&self.tabs, y) {
            Some(Release::Click(ix)) => self.activate_tab(ix, window, cx),
            Some(Release::Move { from, to }) => self.move_tab(from, to, cx),
            Some(Release::Nothing) | None => {}
        }
        cx.notify();
    }

    /// An overflow arrow: scrolls the tab row by one tab, over
    /// [`crate::tab_drag::ARROW_SCROLL_DURATION`] (at once with reduce
    /// motion).
    pub(crate) fn scroll_tabs(&mut self, right: bool, cx: &mut Context<Self>) {
        let Some(to) = self.tab_strip.arrow_target(right) else {
            return;
        };
        if crate::ui::motion::forced(cx) {
            self.tab_strip.set_anim(None);
            if self.tab_strip.set_scrolled(to) {
                cx.notify();
            }
            return;
        }
        let from = self.tab_strip.scrolled();
        let start = cx.background_executor().now();
        let task = cx.spawn(async move |this: WeakEntity<KimboWindow>, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(8))
                .await;
            let now = cx.background_executor().now();
            let done = this.update(cx, |this, cx| {
                let (x, done) = ease_scroll(from, to, start, now);
                this.tab_strip.set_scrolled(x);
                cx.notify();
                done
            });
            if !matches!(done, Ok(false)) {
                break;
            }
        });
        self.tab_strip.set_anim(Some(task));
    }

    /// A wheel turn over the tab strip: stops an arrow's eased scroll.
    pub(crate) fn tab_wheel(&mut self) {
        self.tab_strip.wheel();
    }

    pub fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(ix, window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// The next tab, wrapping (⌘]).
    fn activate_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_next(window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// The previous tab, wrapping (⌘[).
    fn activate_prev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_prev(window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// Closes the tab in front with all its panes (⌘⇧W); the last tab
    /// closes the window, as does a window with no terminal.
    fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close_tab(window, cx);
    }

    /// Splits the focused pane of the tab in front (⌘D right, ⌘⇧D down).
    /// A shell that cannot start is logged, the bell rings, and nothing
    /// changes.
    pub fn split(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.tabs.split_active(direction, window, cx) {
            log::error!("could not split the pane: {error:#}");
            window.play_system_bell();
            return;
        }
        self.mascot_event(KimboEvent::PaneSplit, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// A Claude branch or fork of pane `pane` (`crate::claude::lineage`):
    /// `command` runs in a split beside it (right or down, the focus
    /// staying where it was) or in a new tab in front, at the pane's
    /// folder. Under a dialog a tab does not open (it would take the keys
    /// the dialog holds). Gives whether it opened.
    pub fn open_lineage(
        &mut self,
        pane: PaneId,
        command: Vec<String>,
        target: SplitTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ix) = self.tabs.tab_of_pane(pane) else {
            return false;
        };
        let cwd = self.tabs.panes(ix).cwd(pane, cx);
        let direction = match target {
            SplitTarget::Vertical => SplitDirection::Right,
            SplitTarget::Horizontal => SplitDirection::Down,
            SplitTarget::Tab => {
                if self.dialog_open() {
                    return false;
                }
                let look = look::current(cx).clone();
                if let Err(error) =
                    self.tabs
                        .new_tab_with_command(cwd, Some(command), &look, window, cx)
                {
                    log::error!("could not open the Claude tab: {error:#}");
                    return false;
                }
                self.after_focus_change(window, cx);
                self.autosave_now(cx);
                self.mascot_event(KimboEvent::TabCreated, cx);
                return true;
            }
        };
        if let Err(error) =
            self.tabs
                .split_leaf_with_command(pane, direction, cwd, Some(command), window, cx)
        {
            log::error!("could not open the Claude split: {error:#}");
            return false;
        }
        self.autosave_now(cx);
        true
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// What the status bar (and the focused pane's head) show: the
    /// override when one is set, else the focused pane's of the tab in
    /// front; `None` with no terminal.
    pub fn pane_info(&self) -> Option<PaneInfo> {
        if let Some(info) = &self.pane_info_override {
            return Some(info.clone());
        }
        (!self.tabs.is_empty()).then(|| self.tabs.pane_info(self.tabs.active()))
    }

    /// Test seam: the pane head and status bar show `info` instead of the
    /// live values (`None`: the live values again).
    #[doc(hidden)]
    pub fn override_pane_info(&mut self, info: Option<PaneInfo>, cx: &mut Context<Self>) {
        self.pane_info_override = info;
        cx.notify();
    }

    /// The status bar's left and right text as last drawn (after the
    /// right text was cut to fit); `None` before the first frame or with
    /// no terminal.
    pub fn status_text(&self) -> Option<&(String, String)> {
        self.status_shown.as_ref()
    }

    /// A key reached a terminal in this window: its mascot counts it.
    pub(crate) fn on_typed(&mut self, cx: &mut Context<Self>) {
        self.mascot
            .update(cx, |m, cx| m.event(crate::mascot::KimboEvent::Typed, cx));
    }

    /// Shows `toast` in this window. A fifth live toast drops the oldest.
    pub fn show_toast(&mut self, toast: Toast, cx: &mut Context<Self>) -> ToastId {
        let id = toast::next_id();
        self.show_toast_as(id, toast, cx);
        id
    }

    /// Shows `toast` under `id`, from [`toast::next_id`].
    fn show_toast_as(&mut self, id: ToastId, toast: Toast, cx: &mut Context<Self>) {
        if self.whats_new_bubble.is_some()
            && self.toasts.position == ToastPosition::Bottom
            && crate::whats_new::placement::is_bottom(crate::look::current(cx).mascot.corner)
        {
            // It would show over the bubble: it waits for it to close.
            self.held_toasts.push((id, toast));
            return;
        }
        self.place_toast(id, toast, cx);
    }

    /// Shows `toast` under the id it was given.
    fn place_toast(&mut self, id: ToastId, toast: Toast, cx: &mut Context<Self>) {
        let duration = toast.duration;
        self.toasts.push_as(id, toast, |id| {
            duration.map(|duration| {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(duration).await;
                    this.update(cx, |this, cx| this.dismiss_toast(id, cx)).ok();
                })
            })
        });
        cx.notify();
    }

    /// Dismisses a toast: it plays its exit (none with reduce motion), then
    /// goes. An unknown or already leaving id does nothing; a held one is
    /// dropped before it shows.
    pub fn dismiss_toast(&mut self, id: ToastId, cx: &mut Context<Self>) {
        self.held_toasts.retain(|(held, _)| *held != id);
        let reduce = crate::ui::motion::reduced(cx);
        let Some(ix) = self
            .toasts
            .entries
            .iter()
            .position(|e| e.id == id && !e.leaving)
        else {
            return;
        };
        if reduce {
            self.toasts.entries.remove(ix);
        } else {
            let entry = &mut self.toasts.entries[ix];
            entry.leaving = true;
            entry.timer = Some(
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(toast::MOTION).await;
                    this.update(cx, |this, cx| {
                        this.toasts.entries.retain(|e| e.id != id);
                        cx.notify();
                    })
                    .ok();
                }),
            );
        }
        cx.notify();
    }

    /// The toasts that are up (not leaving), oldest first.
    pub fn toasts(&self) -> Vec<ToastInfo> {
        self.toasts.info()
    }

    /// How long each of [`Self::toasts`] shows (`None`: until clicked).
    pub fn toast_durations(&self) -> Vec<Option<std::time::Duration>> {
        self.toasts
            .entries
            .iter()
            .map(|e| e.toast.duration)
            .collect()
    }

    pub fn toast_position(&self) -> ToastPosition {
        self.toasts.position
    }

    /// Where toasts sit; those showing move at once.
    pub fn set_toast_position(&mut self, position: ToastPosition, cx: &mut Context<Self>) {
        if self.toasts.position != position {
            self.toasts.position = position;
            cx.notify();
        }
    }

    pub fn palette(&self) -> Option<&Entity<CommandPalette>> {
        self.palette.as_ref()
    }

    /// Opens the command palette in `mode` (an open one switches to it).
    /// Commands run in the focused pane of the tab in front, or on the
    /// window when it has no terminal.
    pub fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = &self.palette {
            palette.update(cx, |p, cx| p.set_mode(mode, window, cx));
            return;
        }
        // Settings (and a welcome) close first, so their focus leaving
        // does not close the palette in turn.
        self.close_settings(window, cx);
        self.close_welcome(window, cx);
        self.close_whats_new(window, cx);
        self.mascot_event(KimboEvent::PaletteOpened, cx);
        let target = self
            .tabs
            .active_view()
            .map(|view| view.read(cx).focus_handle().clone())
            .unwrap_or_else(|| self.focus_handle.clone());
        let tabs = (0..self.tabs.len())
            .map(|ix| (self.tabs.id(ix), self.tabs.label(ix)))
            .collect();
        let palette = cx.new(|cx| CommandPalette::new(mode, Some(target), tabs, window, cx));
        let events = cx.subscribe_in(&palette, window, |this, _, event, window, cx| match event {
            PaletteEvent::Dismiss => this.close_palette(window, cx),
            PaletteEvent::Run(action) => {
                // Close first, so the action runs on the pane with the
                // focus back on it. gpui defers the dispatch until after
                // this handler, so it never re-enters this view.
                let action = action.boxed_clone();
                this.close_palette(window, cx);
                window.dispatch_action(action, cx);
            }
            PaletteEvent::OpenProject(path) => {
                let path = path.clone();
                this.close_palette(window, cx);
                let before = this.tabs.len();
                this.new_tab_in(Some(path.clone()), window, cx);
                if this.tabs.len() > before {
                    this.mascot_event(KimboEvent::ProjectOpened, cx);
                }
                settings::update(cx, |s| s.prefs.last_workspace = Some(path));
            }
            PaletteEvent::ApplyTheme(slug) => {
                let slug = slug.clone();
                this.close_palette(window, cx);
                settings::update(cx, |s| s.config.theme.name = slug);
            }
            PaletteEvent::ActivateTab(id) => {
                // By identity: a tab may have closed since the palette
                // opened, moving the ones after it. A closed tab's row only
                // closes the palette.
                let ix = this.tabs.index_of(*id);
                this.close_palette(window, cx);
                if let Some(ix) = ix {
                    this.activate_tab(ix, window, cx);
                }
            }
        });
        self.palette = Some(palette);
        self.palette_events = Some(events);
        cx.notify();
    }

    /// Closes the command palette and gives the keys back to the focused
    /// pane of the tab in front (its cursor is solid again), or to the
    /// window when it has no terminal.
    pub fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_none() {
            return;
        }
        self.palette_events = None;
        match self.tabs.active_view() {
            Some(view) => {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    /// The Settings dialog, while it is open.
    pub fn settings_view(&self) -> Option<&Entity<SettingsView>> {
        self.settings.as_ref()
    }

    /// Opens Settings at `page` (`None`: the page shown last in this
    /// window), or switches an open dialog to `page`. The palette closes
    /// first; the dialog takes the keys.
    pub fn open_settings(
        &mut self,
        page: Option<SettingsPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = page.unwrap_or(self.settings_page);
        self.settings_page = page;
        if let Some(view) = &self.settings {
            view.update(cx, |v, cx| v.set_page(page, window, cx));
            return;
        }
        self.close_palette(window, cx);
        self.close_welcome(window, cx);
        self.close_whats_new(window, cx);
        self.settings_from_find = self.find_open
            && self.find_bar.as_ref().is_some_and(|bar| {
                gpui::Focusable::focus_handle(bar.read(cx), cx).contains_focused(window, cx)
            });
        self.mascot_event(KimboEvent::SettingsOpened, cx);
        let view = cx.new(|cx| SettingsView::new(page, window, cx));
        let events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            SettingsEvent::Dismiss => this.close_settings(window, cx),
            SettingsEvent::ShowWelcome => this.show_welcome(window, cx),
        });
        self.settings = Some(view);
        self.settings_events = Some(events);
        cx.notify();
    }

    /// Closes Settings and gives the keys back to the find field when it
    /// had them before Settings opened (and the bar is still open), else
    /// to the focused pane of the tab in front, or to the window when it
    /// has no terminal.
    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_none() {
            return;
        }
        // A welcome or What's new over the dialog goes with it.
        self.close_welcome(window, cx);
        self.close_whats_new(window, cx);
        let Some(view) = self.settings.take() else {
            return;
        };
        view.update(cx, |v, cx| v.leave(cx));
        self.settings_page = view.read(cx).page();
        self.settings_events = None;
        let from_find = std::mem::take(&mut self.settings_from_find);
        let find = self
            .find_bar
            .as_ref()
            .filter(|_| from_find && self.find_open)
            .map(|bar| gpui::Focusable::focus_handle(bar.read(cx), cx));
        if let Some(focus) = find {
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        match self.tabs.active_view() {
            Some(view) => {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    /// The find bar, if it was ever opened (it is kept while closed).
    pub fn find_bar(&self) -> Option<&Entity<FindBar>> {
        self.find_bar.as_ref()
    }

    /// A pane could not jump to a prompt: the first time in the app run
    /// shows the hint, later ones do nothing.
    pub(crate) fn on_prompt_jump_unavailable(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.has_global::<PromptHintShown>() {
            return;
        }
        cx.set_global(PromptHintShown);
        self.prompt_hint(window, cx);
    }

    /// The hint for a prompt jump without shell integration (a toast); a
    /// click opens Settings at the Kimbo page.
    fn prompt_hint(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let toast = Toast::info("Jump-to-prompt needs shell integration")
            .detail("Enable Kimbo shell integration in Settings to use prompt jumps.")
            .duration(Duration::from_secs(4))
            .on_click(move |window, cx| {
                // The click runs inside this window's own listener: open
                // Settings once that update ends.
                let this = this.clone();
                window.defer(cx, move |window, cx| {
                    this.update(cx, |this, cx| {
                        this.open_settings(Some(SettingsPage::Kimbo), window, cx)
                    })
                    .ok();
                });
            });
        self.show_toast(toast, cx);
    }

    pub fn find_open(&self) -> bool {
        self.find_open
    }

    /// Where the find bar's leaf was laid out in the last frame, while the
    /// bar is open (test seam: the headless renderer has no debug bounds).
    pub fn find_leaf_bounds(&self) -> Option<Bounds<Pixels>> {
        self.find_open.then(|| self.find_leaf_box.get()).flatten()
    }

    /// ⌘F: opens the find bar on the focused pane of the tab in front,
    /// with the keys in its field and its text selected (a kept query
    /// searches again at once), or closes it. From an open Settings it
    /// closes Settings and puts the keys in the field (one overlay holds
    /// the keys at a time, as the palette does).
    pub fn toggle_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            self.close_settings(window, cx);
            if self.find_open {
                if let Some(bar) = self.find_bar.clone() {
                    bar.update(cx, |bar, cx| {
                        bar.field()
                            .update(cx, |field, cx| field.select_all_text(cx));
                    });
                    let focus = gpui::Focusable::focus_handle(bar.read(cx), cx);
                    window.focus(&focus, cx);
                    cx.notify();
                }
                return;
            }
        }
        if self.find_open {
            self.close_find(window, cx);
            return;
        }
        let Some(view) = self.tabs.active_view().cloned() else {
            return;
        };
        let bar = match &self.find_bar {
            Some(bar) => bar.clone(),
            None => {
                let bar = cx.new(|cx| FindBar::new(window, cx));
                self._find_events =
                    Some(
                        cx.subscribe_in(&bar, window, |this, _, event, window, cx| match event {
                            FindBarEvent::Close => this.close_find(window, cx),
                        }),
                    );
                self.find_bar = Some(bar.clone());
                bar
            }
        };
        self.find_open = true;
        bar.update(cx, |bar, cx| {
            bar.set_target(Some(view.downgrade()), window, cx);
            bar.field()
                .update(cx, |field, cx| field.select_all_text(cx));
        });
        let focus = gpui::Focusable::focus_handle(bar.read(cx), cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Closes the find bar: its target's highlights go, and the focused
    /// pane of the tab in front gets the keys.
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        if let Some(bar) = &self.find_bar {
            bar.update(cx, |bar, cx| bar.set_target(None, window, cx));
        }
        match self.tabs.active_view() {
            Some(view) => {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    pub fn confirm(&self) -> Option<&Entity<ConfirmDialog>> {
        self.confirm.as_ref()
    }

    /// Asks `spec` in a confirm dialog over the window, which takes the
    /// keys. `answer` runs once, after the dialog closed, with whether the
    /// user confirmed. Returns false (and drops `answer`) when another
    /// dialog is up.
    pub(crate) fn ask(
        &mut self,
        spec: ConfirmSpec,
        answer: impl FnOnce(bool, &mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ask_with(
            spec,
            move |event, this, window, cx| {
                let ConfirmEvent::Decided { confirmed, .. } = event;
                answer(confirmed, this, window, cx)
            },
            window,
            cx,
        )
    }

    /// Asks a close or quit question (`copy`, Cancel the default, with
    /// `Don't ask again`) over the window. `answer` runs once, after the
    /// dialog closed, with the decision. Returns false (and drops
    /// `answer`) when another dialog is up.
    pub fn confirm_close(
        &mut self,
        copy: ConfirmCopy,
        answer: impl FnOnce(ConfirmEvent, &mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Over Settings, the welcome or the palette too: a quit must not
        // be lost because Settings is open. Only another question blocks.
        if self.confirm.is_some() {
            return false;
        }
        // They close first (as `open_palette` closes Settings): their
        // focus leaving would close them under the question and give the
        // keys to the terminal, and the question would then answer Cancel
        // as its own focus left.
        self.close_settings(window, cx);
        self.close_welcome(window, cx);
        self.close_whats_new(window, cx);
        self.close_palette(window, cx);
        self.show_confirm(ConfirmSpec::close(copy), answer, window, cx);
        true
    }

    /// [`Self::ask`], `answer` getting the whole decision.
    fn ask_with(
        &mut self,
        spec: ConfirmSpec,
        answer: impl FnOnce(ConfirmEvent, &mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialog_open() {
            return false;
        }
        self.show_confirm(spec, answer, window, cx);
        true
    }

    /// Puts up the confirm dialog for `spec`.
    fn show_confirm(
        &mut self,
        spec: ConfirmSpec,
        answer: impl FnOnce(ConfirmEvent, &mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The mascot menu and the tab menu would paint over the dialog's
        // scrim.
        self.mascot.update(cx, |m, cx| {
            m.close_menu(cx);
        });
        self.close_tab_menu(cx);
        self.close_terminal_menu(cx);
        let view = cx.new(|cx| ConfirmDialog::new(spec, window, cx));
        let mut answer = Some(answer);
        let events = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            let event = *event;
            this.close_confirm(window, cx);
            if let Some(answer) = answer.take() {
                answer(event, this, window, cx);
            }
        });
        self.confirm = Some(view);
        self._confirm_events = Some(events);
        cx.notify();
    }

    /// Closes the confirm dialog; the keys go back to the focused pane of
    /// the tab in front (or the window).
    fn close_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.take().is_none() {
            return;
        }
        self._confirm_events = None;
        // A dialog still up under the question (one that opened while it
        // showed) takes the keys back.
        if self.dialog_open() {
            self.refocus_dialog(window, cx);
            cx.notify();
            return;
        }
        match self.tabs.active_view() {
            Some(view) => {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    /// The What's new dialog, while it is up.
    pub fn whats_new(&self) -> Option<&Entity<WhatsNewView>> {
        self.whats_new.as_ref()
    }

    /// Shows What's new with `entries`, newest first (one already up
    /// stays). While the welcome is up it waits for it to close. Over an
    /// open Settings it sits inside the dialog's focus tree.
    pub fn show_whats_new(
        &mut self,
        entries: Vec<Entry>,
        images: ImageLoader,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_whats_new_then(entries, images, None, window, cx);
    }

    /// As [`Self::show_whats_new`], `on_close` called when the user
    /// dismisses it (not when another dialog or a quit closes it).
    pub fn show_whats_new_then(
        &mut self,
        entries: Vec<Entry>,
        images: ImageLoader,
        on_close: Option<crate::whats_new::OnClose>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.whats_new.is_some() || entries.is_empty() {
            return;
        }
        if self.welcome.is_some() {
            self.whats_new_pending = Some(WhatsNewPending {
                entries,
                images,
                on_close,
                bubble: false,
            });
            return;
        }
        let missed = on_close.is_some();
        let view = cx.new(|cx| WhatsNewView::new(entries, images, missed, window, cx));
        let events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            WhatsNewEvent::Dismiss => {
                if let Some(on_close) = this.whats_new_on_close.take() {
                    on_close(cx);
                }
                this.close_whats_new(window, cx);
            }
            // Not read: closed without its `on_close`.
            WhatsNewEvent::FocusLost => this.close_whats_new(window, cx),
        });
        self.whats_new_on_close = on_close;
        if let Some(dialog) = &self.settings {
            let overlay = view.clone().into();
            dialog.update(cx, |d, cx| d.set_overlay(Some(overlay), cx));
        }
        self.whats_new = Some(view);
        self.whats_new_events = Some(events);
        cx.notify();
    }

    /// Closes What's new. When it had the keys they go back to Settings if
    /// that is open, else to the focused pane of the tab in front.
    pub fn close_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.whats_new.take() else {
            return;
        };
        self.whats_new_events = None;
        self.whats_new_on_close = None;
        let had_keys = view.read(cx).focus_handle(cx).contains_focused(window, cx);
        match &self.settings {
            Some(dialog) => {
                dialog.update(cx, |d, cx| d.set_overlay(None, cx));
                if had_keys {
                    let focus = dialog.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
            }
            None if had_keys => match self.tabs.active_view() {
                Some(view) => {
                    let focus = view.read(cx).focus_handle().clone();
                    window.focus(&focus, cx);
                }
                None => window.focus(&self.focus_handle, cx),
            },
            None => {}
        }
        cx.notify();
    }

    /// The What's new bubble, while it is up.
    pub fn whats_new_bubble(&self) -> Option<&Entity<WhatsNewBubble>> {
        self.whats_new_bubble.as_ref().map(|(b, _, _)| b)
    }

    /// Shows the What's new bubble next to the badge for `entries`,
    /// newest first (nothing when it or the dialog is up already). While
    /// the welcome is up it waits for it to close. `on_close` is called
    /// when the user dismisses it, or the dialog Read all notes opens.
    pub fn show_whats_new_bubble(
        &mut self,
        entries: Vec<Entry>,
        images: ImageLoader,
        on_close: Option<crate::whats_new::OnClose>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.whats_new_bubble.is_some() || self.whats_new.is_some() || entries.is_empty() {
            return;
        }
        if self.welcome.is_some() {
            self.whats_new_pending = Some(WhatsNewPending {
                entries,
                images,
                on_close,
                bubble: true,
            });
            return;
        }
        let bubble = cx.new(|_| WhatsNewBubble::new(&entries));
        let events = cx.subscribe_in(&bubble, window, |this, _, event, window, cx| match event {
            BubbleEvent::Dismiss => this.dismiss_whats_new_bubble(cx),
            // The dialog takes over, and the record waits for it.
            BubbleEvent::ReadAll => {
                let Some((_, entries, images)) = this.close_whats_new_bubble(cx) else {
                    return;
                };
                let on_close = this.whats_new_on_close.take();
                this.show_whats_new_then(entries, images, on_close, window, cx);
            }
        });
        self.whats_new_on_close = on_close;
        self.whats_new_bubble = Some((bubble, entries, images));
        self.whats_new_bubble_events = Some(events);
        cx.notify();
    }

    /// The user closed the bubble (its OK button, a key): read.
    pub fn dismiss_whats_new_bubble(&mut self, cx: &mut Context<Self>) {
        if self.close_whats_new_bubble(cx).is_some() {
            if let Some(on_close) = self.whats_new_on_close.take() {
                on_close(cx);
            }
        }
    }

    /// A key was pressed: the bubble closes, as read, once it has been up
    /// for [`crate::whats_new::bubble::KEY_GRACE`].
    fn key_closes_whats_new_bubble(&mut self, cx: &mut Context<Self>) {
        let ready = self
            .whats_new_bubble()
            .is_some_and(|b| b.read(cx).keys_close());
        if ready {
            self.dismiss_whats_new_bubble(cx);
        }
    }

    /// Takes the bubble down, giving back its entries and images. The
    /// toasts it held show now.
    fn close_whats_new_bubble(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<WhatsNewBubble>, Vec<Entry>, ImageLoader)> {
        let up = self.whats_new_bubble.take()?;
        self.whats_new_bubble_events = None;
        for (id, toast) in std::mem::take(&mut self.held_toasts) {
            self.place_toast(id, toast, cx);
        }
        cx.notify();
        Some(up)
    }

    /// The welcome popup, while it is up.
    pub fn welcome(&self) -> Option<&Entity<WelcomeView>> {
        self.welcome.as_ref()
    }

    /// Shows the welcome popup (one already up stays). Over an open
    /// Settings it sits inside the dialog's focus tree, so Settings stays
    /// open under it.
    pub fn show_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome.is_some() {
            return;
        }
        let view = cx.new(|cx| WelcomeView::new(window, cx));
        let events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            WelcomeEvent::Dismiss { never_again } => {
                if *never_again {
                    settings::update(cx, |s| s.config.welcome.show_on_startup = false);
                }
                this.close_welcome(window, cx);
                // What's new that waited for the welcome shows now.
                if let Some(p) = this.whats_new_pending.take() {
                    if p.bubble {
                        this.show_whats_new_bubble(p.entries, p.images, p.on_close, window, cx);
                    } else {
                        this.show_whats_new_then(p.entries, p.images, p.on_close, window, cx);
                    }
                }
            }
        });
        if let Some(dialog) = &self.settings {
            let overlay = view.clone().into();
            dialog.update(cx, |d, cx| d.set_overlay(Some(overlay), cx));
        }
        self.welcome = Some(view);
        self.welcome_events = Some(events);
        cx.notify();
    }

    /// Closes the welcome popup when it is the only dialog up (the launch
    /// welcome): a folder or link that arrives then opens instead of
    /// being dropped under it. Under Settings, the palette or a question
    /// nothing changes.
    pub(crate) fn close_lone_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome.is_some()
            && self.settings.is_none()
            && self.palette.is_none()
            && self.confirm.is_none()
        {
            self.close_welcome(window, cx);
        }
    }

    /// Closes the welcome popup. When it had the keys they go back to
    /// Settings if that is open, else to the focused pane of the tab in
    /// front (or the window). When the focus already left it, it stays
    /// where it went.
    pub fn close_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.welcome.take() else {
            return;
        };
        self.welcome_events = None;
        let had_keys = view.read(cx).focus_handle(cx).contains_focused(window, cx);
        match &self.settings {
            Some(dialog) => {
                dialog.update(cx, |d, cx| d.set_overlay(None, cx));
                if had_keys {
                    let focus = dialog.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
            }
            None if had_keys => match self.tabs.active_view() {
                Some(view) => {
                    let focus = view.read(cx).focus_handle().clone();
                    window.focus(&focus, cx);
                }
                None => window.focus(&self.focus_handle, cx),
            },
            None => {}
        }
        cx.notify();
    }

    /// ⌘,: closed, open at the page shown last; open, close.
    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            self.close_settings(window, cx);
        } else {
            self.open_settings(None, window, cx);
        }
    }

    /// The focused pane or the tab in front may have changed: an open find
    /// bar moves to the focused pane, clearing the old one's
    /// highlights. A window whose last terminal went closes the bar.
    pub fn after_focus_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_open {
            return;
        }
        let Some(bar) = self.find_bar.clone() else {
            return;
        };
        let Some(view) = self.tabs.active_view().cloned() else {
            self.close_find(window, cx);
            return;
        };
        let same = bar
            .read(cx)
            .target()
            .and_then(|t| t.upgrade())
            .is_some_and(|t| t == view);
        if !same {
            bar.update(cx, |bar, cx| {
                bar.set_target(Some(view.downgrade()), window, cx)
            });
            cx.notify();
        }
    }

    /// Sets the window opacity of every window (the look is shared):
    /// [`look::set_opacity`].
    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        look::set_opacity(cx, opacity);
    }
}

impl Render for KimboWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A released drag (gpui drops it on any mouse up) ends the
        // divider's live state.
        if !cx.has_active_drag() {
            self.divider_drag = None;
            self.drop_target = None;
            self.drop_paths = None;
        }
        // Only a pane of the tab in front shows the drop target.
        let drop = self.drop_target.filter(|(pane, _)| {
            !self.dialog_open()
                && !self.tabs.is_empty()
                && self.tabs.panes(self.tabs.active()).view(*pane).is_some()
        });
        self.drop_hint_shown = drop.map(|(_, n)| drop_hint(n));
        self.drop_hint_box.set(None);
        self.find_leaf_box.set(None);
        let ring_always = settings::current(cx).prefs.pane_border_always;
        let ring = if self.tabs.is_empty() {
            FocusRing::default()
        } else {
            let ix = self.tabs.active();
            let panes = self.tabs.panes(ix);
            let animate = !crate::ui::motion::reduced(cx);
            let outlined = panes.len() > 1 || ring_always;
            self.focus_ring
                .observe(self.tabs.id(ix), panes.active(), outlined, animate)
        };
        let overlays = PaneOverlays {
            ring,
            ring_always,
            drop,
            drop_hint_box: self.drop_hint_box.clone(),
            find_bar: self
                .find_bar
                .clone()
                .filter(|_| self.find_open)
                .map(|bar| bar.into_any_element()),
            find_leaf_box: self.find_leaf_box.clone(),
            hud_shown: self.hud_shown.clone(),
        };
        // The title shows the active tab's name. The bar is rendered after
        // this view in the same frame, so storing the name is enough.
        let name: SharedString = if self.tabs.is_empty() {
            SharedString::default()
        } else {
            self.tabs.label(self.tabs.active()).into()
        };
        // The OS title (Window menu, Mission Control, Dock) follows it.
        // `set_window_title` also renames the window's Window menu item.
        let os_title = if name.is_empty() {
            WINDOW_TITLE.to_string()
        } else {
            window_title(&name)
        };
        if os_title != self.os_title {
            window.set_window_title(&os_title);
            self.os_title = os_title;
        }
        self.title_bar.update(cx, |bar, _| bar.store_title(name));
        let info = self.pane_info();
        let width = window.viewport_size().width;
        self.status_shown = info
            .as_ref()
            .map(|info| status_strings(info, width, home().as_deref()));
        let look = look::current(cx);
        let root = cx.entity();
        let row = tab_row(
            &self.tabs,
            &mut self.tab_strip,
            self.tab_rename.as_ref(),
            look,
            &root,
            TAB_ROW_HANDLERS,
            window,
            cx,
        );
        let tab_menu = crate::chrome::tab_rename::menu_overlay(
            self.tab_menu.as_ref(),
            look,
            &root,
            |id| self.tabs.index_of(id),
            |this, ix, window, cx| this.start_rename(ix, window, cx),
            |this, cx| {
                this.close_tab_menu(cx);
            },
        );
        let menu_view = self.live_terminal_menu(window, cx);
        let terminal_menu = crate::chrome::terminal_menu::overlay(
            self.terminal_menu.as_ref(),
            menu_view,
            look,
            &root,
            |this, cx| {
                this.close_terminal_menu(cx);
            },
            window,
            cx,
        );
        let panes = pane_area(
            &self.tabs,
            look,
            self.focused,
            self.pane_info_override.as_ref(),
            self.divider_drag(cx).map(|d| d.split),
            overlays,
            self.dialog_open(),
            &root,
            cx,
        );
        let status = status_bar_with(self.status_shown.as_ref(), look);
        // The badge hides while Settings is open It
        // also sits over the find bar's next and close buttons, so it steps
        // aside while the bar is open in this window.
        let mascot_shown = !self.find_open
            && self.settings.is_none()
            && look.mascot.enabled
            && !self.mascot.read(cx).hidden();
        // The What's new bubble speaks for the badge (or takes its place
        // when it is off); it hides with Settings, as the badge does.
        let quiet = self.whats_new_bubble.is_some();
        self.mascot.update(cx, |m, _| m.set_quiet(quiet));
        let bubble = self
            .whats_new_bubble
            .as_ref()
            .filter(|_| self.settings.is_none())
            .map(|(bubble, _, _)| {
                bubble.update(cx, |b, _| b.set_mascot(mascot_shown));
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(bubble.clone())
            });
        let mascot = if mascot_shown {
            Some(self.mascot.clone())
        } else {
            self.mascot.update(cx, |m, _| m.not_drawn());
            None
        };
        // Every window greets once, after its first frame.
        if !std::mem::replace(&mut self.asked_app_start, true)
            && crate::mascot::view::window_greets(cx)
        {
            let greeter = self.mascot.downgrade();
            cx.defer(move |cx| {
                greeter
                    .update(cx, |m, cx| m.event(KimboEvent::AppStart, cx))
                    .ok();
            });
        }
        div()
            .id("kimbo-window")
            .key_context("KimboWindow")
            .track_focus(&self.focus_handle)
            // Escape ends a tab drag before the terminal sees the key.
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                // A key closes the What's new bubble, as read, once it has
                // been up a moment; the key still goes on to the terminal.
                if !event.keystroke.is_modifier_key() {
                    this.key_closes_whats_new_bubble(cx);
                }
                // Any key closes the terminal menu; Escape only does that.
                if !event.keystroke.is_modifier_key()
                    && this.close_terminal_menu(cx)
                    && event.keystroke.key == "escape"
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && (this.tab_strip.cancel()
                        || this.close_tab_menu(cx)
                        || this.mascot.update(cx, |m, cx| m.close_menu(cx)))
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            // While a close or quit question shows, the window's own
            // shortcuts wait: nothing changes behind the dialog. Its own
            // keys (Tab, Enter, Space, Escape) are its actions, not these.
            .when(self.confirm.is_some(), |root| {
                macro_rules! hold {
                    ($root:expr, $($action:ty),* $(,)?) => {{
                        let root = $root;
                        $(let root = root.capture_action(
                            cx.listener(|_, _: &$action, _, cx| cx.stop_propagation()),
                        );)*
                        root
                    }};
                }
                hold!(
                    root,
                    NewTab,
                    ReopenClosedTab,
                    ClearBuffer,
                    Find,
                    CloseFind,
                    ToggleCommandPalette,
                    ToggleProjects,
                    OpenSettings,
                    OpenSettingsAppearance,
                    OpenSettingsFont,
                    OpenSettingsKeybinds,
                    SplitRight,
                    SplitDown,
                    FocusPaneUp,
                    FocusPaneLeft,
                    FocusPaneDown,
                    FocusPaneRight,
                    NextTab,
                    PrevTab,
                    SelectTab1,
                    SelectTab2,
                    SelectTab3,
                    SelectTab4,
                    SelectTab5,
                    SelectTab6,
                    SelectTab7,
                    SelectTab8,
                    SelectTab9,
                )
            })
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                this.drop_paths = None;
                if this.drop_target.take().is_some() {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.request_close_window(window, cx)
            }))
            .on_action(cx.listener(|_, _: &MinimizeWindow, window, cx| {
                perform(WindowControl::Minimize, window, cx)
            }))
            .on_action(
                cx.listener(|_, _: &ZoomWindow, window, cx| {
                    perform(WindowControl::Zoom, window, cx)
                }),
            )
            .on_action(cx.listener(|_, _: &ToggleFullscreen, window, cx| {
                perform(WindowControl::ToggleFullscreen, window, cx)
            }))
            // Asks first when a pane runs a program; then saves (a folder
            // changed in the last 2 s is not lost) and quits. The action
            // stops here: the app-level handler is for no window in front.
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.request_quit(window, cx)))
            // ⌘N with this window in front: the new one cascades from it.
            .on_action(cx.listener(|_, _: &NewWindow, window, cx| {
                let display = window.display(cx).map(|d| (d.id(), d.visible_bounds()));
                open_fresh_window_from(window.bounds(), display, cx).detach_and_log_err(cx);
            }))
            .on_action(cx.listener(|this, _: &ClearBuffer, _, cx| {
                if let Some(view) = this.tabs.active_view() {
                    view.update(cx, |view, cx| view.clear_buffer(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            // Only while this window has a closed tab or a close still
            // being captured: File > Reopen Closed Tab shows disabled
            // otherwise (gpui validates menu items with
            // `is_action_available`).
            .when(
                !self.closed.is_empty() || self.closed.pending() > 0,
                |root| {
                    root.on_action(cx.listener(|this, _: &ReopenClosedTab, window, cx| {
                        this.reopen_closed_tab(window, cx)
                    }))
                },
            )
            .on_action(cx.listener(|this, _: &Find, window, cx| this.toggle_find(window, cx)))
            // Only while the bar is open: otherwise Escape in the terminal
            // finds no handler and reaches the program.
            .when(self.find_open, |root| {
                root.on_action(
                    cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)),
                )
            })
            // ⌘K: closed, open on Commands; open in any mode, close.
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
                if this.palette.is_some() {
                    this.close_palette(window, cx);
                } else {
                    this.open_palette(PaletteMode::Commands, window, cx);
                }
            }))
            // ⌘O: closed, open on Projects; open on Projects, close; open in
            // another mode, switch to Projects.
            .on_action(cx.listener(|this, _: &ToggleProjects, window, cx| {
                let mode = this.palette.as_ref().map(|p| p.read(cx).mode());
                if mode == Some(PaletteMode::Projects) {
                    this.close_palette(window, cx);
                } else {
                    this.open_palette(PaletteMode::Projects, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.toggle_settings(window, cx)),
            )
            // Palette rows: open at the page, or switch an open dialog to it.
            .on_action(cx.listener(|this, _: &OpenSettingsAppearance, window, cx| {
                this.open_settings(Some(SettingsPage::Appearance), window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSettingsFont, window, cx| {
                this.open_settings(Some(SettingsPage::Font), window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSettingsKeybinds, window, cx| {
                this.open_settings(Some(SettingsPage::Keybinds), window, cx)
            }))
            // A held ⌘W or ⌘⇧W closes once: each repeat of the key would
            // close the next pane or tab, then the window.
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                if !crate::platform::key_is_held() {
                    this.request_close_pane(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if !crate::platform::key_is_held() {
                    this.close_active_tab(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(SplitDirection::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.split(SplitDirection::Down, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneUp, w, cx| this.focus_cycle(false, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneLeft, w, cx| this.focus_cycle(false, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneDown, w, cx| this.focus_cycle(true, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneRight, w, cx| this.focus_cycle(true, w, cx)))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.activate_next(window, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| this.activate_prev(window, cx)))
            .on_action(cx.listener(|this, _: &SelectTab1, w, cx| this.activate_tab(0, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab2, w, cx| this.activate_tab(1, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab3, w, cx| this.activate_tab(2, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab4, w, cx| this.activate_tab(3, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab5, w, cx| this.activate_tab(4, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab6, w, cx| this.activate_tab(5, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab7, w, cx| this.activate_tab(6, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab8, w, cx| this.activate_tab(7, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab9, w, cx| this.activate_tab(8, w, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // Title bar, tab row, the panes of the tab in front (each its
            // head over its terminal), the status bar; the badge floats
            // over them.
            .child(file_drop_catcher(root.clone()))
            .child(activation_catcher(root.clone()))
            .child(tab_drag_catcher(root.clone()))
            .child(self.title_bar.clone())
            .child(row)
            .child(panes)
            .child(status)
            .children(mascot)
            .children(bubble)
            .children(tab_menu)
            .children(terminal_menu)
            // Last, over everything; a child of the root so the window's
            // actions stay reachable while its field has the focus.
            .children(self.palette.clone())
            // Settings: above the palette slot (and the find bar),
            // below the toasts.
            .children(self.settings.clone())
            // The welcome, when Settings is not open (else the dialog
            // draws it).
            .children(
                self.welcome
                    .clone()
                    .filter(|_| self.settings.is_none())
                    .map(|welcome| div().absolute().top_0().left_0().size_full().child(welcome)),
            )
            .children(
                self.whats_new
                    .clone()
                    .filter(|_| self.settings.is_none())
                    .map(|view| div().absolute().top_0().left_0().size_full().child(view)),
            )
            // A confirm dialog: over Settings and the welcome.
            .children(
                self.confirm
                    .clone()
                    .map(|confirm| div().absolute().top_0().left_0().size_full().child(confirm)),
            )
            // Last of all, and deferred above the other deferred layers:
            // over the palette, Settings, the welcome (also when Settings
            // draws it) and an open listbox.
            .children(toast_layer(
                &mut self.toasts,
                window,
                cx,
                Self::dismiss_toast,
            ))
    }
}

struct WhatsNewPending {
    entries: Vec<Entry>,
    images: ImageLoader,
    on_close: Option<crate::whats_new::OnClose>,
    /// As the bubble (the launch check), else as the dialog.
    bubble: bool,
}

/// Notes, for every press, whether it is the click that brought the
/// window to the front ([`KimboWindow::activating_press`]), before
/// any element sees it: an empty element whose paint registers a
/// capture-phase mouse-down listener. Painted before the panes and the tab
/// row, so it runs first.
fn activation_catcher(root: Entity<KimboWindow>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let first_mouse = event.first_mouse;
                root.update(cx, |root, _| root.note_press(first_mouse));
            });
        },
    )
    .absolute()
    .size_0()
}

/// Owns the pointer while a tab press is held ([`crate::tab_drag`]): the
/// motion, the presses and releases of every button and the wheel (unless
/// over the strip, which it scrolls) are caught in the capture phase,
/// before any terminal (or other element) sees them, wherever the pointer
/// is. A new primary press means the held one's release was lost: the
/// held press is forgotten and the new one goes on as usual.
fn tab_drag_catcher(root: Entity<KimboWindow>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let moves = root.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture
                    || !moves.update(cx, |root, cx| root.tab_press_live(cx))
                {
                    return;
                }
                let held = event.pressed_button == Some(MouseButton::Left);
                let x = f32::from(event.position.x);
                if moves.update(cx, |root, cx| root.tab_motion(x, held, cx)) {
                    cx.stop_propagation();
                }
            });
            let downs = root.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture
                    || !downs.update(cx, |root, cx| root.tab_press_live(cx))
                {
                    return;
                }
                if event.button == MouseButton::Left {
                    downs.update(cx, |root, cx| {
                        root.tab_strip.forget();
                        cx.notify();
                    });
                } else {
                    cx.stop_propagation();
                }
            });
            let ups = root.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || !ups.update(cx, |root, cx| root.tab_press_live(cx))
                {
                    return;
                }
                if event.button == MouseButton::Left {
                    let y = f32::from(event.position.y);
                    ups.update(cx, |root, cx| root.tab_release(y, window, cx));
                }
                cx.stop_propagation();
            });
            let wheels = root.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture
                    || !wheels.update(cx, |root, cx| root.tab_press_live(cx))
                {
                    return;
                }
                if !wheels.read(cx).tab_strip.contains(event.position) {
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Ends a file drag on the button's release, wherever it is, before any
/// other handler sees it ([`KimboWindow::finish_file_drop`]): an empty
/// element whose paint registers a capture-phase mouse-up listener.
fn file_drop_catcher(root: Entity<KimboWindow>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !cx.has_active_drag() {
                    return;
                }
                if root.update(cx, |root, cx| root.finish_file_drop(window, cx)) {
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Options for the main window: titled, with a transparent title bar so the
/// content view fills the whole frame and Kimbo draws its own bar.
pub fn main_window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(900.0), px(600.0)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(WINDOW_TITLE.into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        window_min_size: Some(size(px(600.0), px(400.0))),
        // macOS 27: AppKit otherwise delays every click in the title bar
        // strip to tell single from double clicks. Kimbo drags through
        // `start_window_move` instead (see `TitleBar::bar_mouse_down`).
        app_owns_titlebar_drag: true,
        ..Default::default()
    }
}

/// Opens the main window. gpui 0.3.0 opens windows asynchronously
/// (`App::open_window` returns a `Task`), so the handle arrives through the
/// returned task once the executor runs it.
pub fn open_main_window(cx: &mut App) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    open_window_with(options, cx)
}

/// Opens the first window at launch ([`crate::run`]): the main window,
/// with the welcome popup while `welcome.show_on_startup` is on. Windows
/// from ⌘N never show it.
pub fn open_launch_window(cx: &mut App) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    // A folder or link that started the app opens in front of the
    // session; the welcome would hold the keys and keep it out.
    let welcome =
        settings::current(cx).config.welcome.show_on_startup && !crate::os::has_pending(cx);
    open_window_as(Opening::Session, welcome, options, cx)
}

/// Opens the windows the launch restores ([`crate::run`]): with saved
/// windows in the [`Startup`] global (`OpenOnLaunch::Last`), one per entry
/// in order, the first keyed `main` and showing the welcome while it is
/// on; each at its saved bounds when they still show on a display
/// ([`fit_bounds`]), else the default size centred. The window that was
/// in front last comes to the front. Without saved windows, the one
/// window of [`open_launch_window`].
pub fn open_launch_windows(cx: &mut App) -> Task<Result<Vec<WindowHandle<KimboWindow>>>> {
    let saved: Vec<WindowEntry> = cx
        .try_global::<Startup>()
        .map_or(Vec::new(), |s| s.windows.clone());
    if saved.is_empty() {
        let first = open_launch_window(cx);
        return cx.spawn(async move |_| Ok(vec![first.await?]));
    }
    let focused = cx
        .try_global::<Startup>()
        .and_then(|s| s.focused.clone())
        .and_then(|k| saved.iter().position(|w| w.key == k))
        .unwrap_or(0);
    // As in `open_launch_window`: a folder or link that started the app
    // opens in front, so no welcome holds the keys.
    let welcome =
        settings::current(cx).config.welcome.show_on_startup && !crate::os::has_pending(cx);
    let displays = display_areas(cx);
    let opening: Vec<_> = saved
        .iter()
        .enumerate()
        .map(|(n, entry)| {
            let options = restored_window_options(entry.bounds.as_ref(), &displays, cx);
            open_window_as(Opening::Restore(n), welcome && n == 0, options, cx)
        })
        .collect();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut handles = Vec::with_capacity(opening.len());
        for task in opening {
            match task.await {
                Ok(handle) => handles.push(handle),
                Err(error) => log::error!("could not open a restored window: {error:#}"),
            }
        }
        anyhow::ensure!(!handles.is_empty(), "no restored window opened");
        let front = handles.get(focused).unwrap_or(&handles[0]);
        front.update(cx, |_, window, _| window.activate_window())?;
        Ok(handles)
    })
}

/// Every display's usable area, the primary display first.
fn display_areas(cx: &App) -> Vec<(DisplayId, Bounds<Pixels>)> {
    let primary = cx.primary_display().map(|d| d.id());
    let mut areas: Vec<(DisplayId, Bounds<Pixels>)> = cx
        .displays()
        .iter()
        .map(|d| (d.id(), d.visible_bounds()))
        .collect();
    areas.sort_by_key(|(id, _)| Some(*id) != primary);
    areas
}

/// The main window's options at `saved` bounds when they fit on one of
/// `displays` (full screen again when it was), else the default ones.
fn restored_window_options(
    saved: Option<&SavedBounds>,
    displays: &[(DisplayId, Bounds<Pixels>)],
    cx: &App,
) -> WindowOptions {
    let mut options = main_window_options(cx);
    let Some(saved) = saved else {
        return options;
    };
    if let Some((id, bounds)) = fit_bounds(saved, displays) {
        options.display_id = Some(id);
        options.window_bounds = Some(if saved.fullscreen {
            WindowBounds::Fullscreen(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        });
    }
    options
}

/// Opens a fresh window (File > New Window, ⌘N, the Dock menu): one tab in
/// the launch's default folder, whatever the saved session holds, keyed
/// `win-<n>` (or `main` when free) with its own session entry. Centred:
/// used when no window is in front.
pub(crate) fn open_fresh_window(cx: &mut App) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    open_window_as(Opening::Fresh, false, options, cx)
}

/// [`open_fresh_window`] whose one tab opens at `dir` (`crate::os`).
pub(crate) fn open_fresh_window_at(
    dir: PathBuf,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    open_window_as(Opening::FreshAt(dir), false, options, cx)
}

/// How far a new window sits right of and below the window in front.
const CASCADE: Pixels = px(22.0);

/// [`open_fresh_window`] cascaded from `front` (the bounds of the window in
/// front) on its display, whose usable area (less the menu bar and the
/// Dock) is `visible`: see [`cascade_bounds`].
pub(crate) fn open_fresh_window_from(
    front: Bounds<Pixels>,
    display: Option<(DisplayId, Bounds<Pixels>)>,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    let mut options = main_window_options(cx);
    let bounds = match display {
        Some((id, visible)) => {
            options.display_id = Some(id);
            cascade_bounds(front, visible)
        }
        None => Bounds::new(front.origin + gpui::point(CASCADE, CASCADE), front.size),
    };
    options.window_bounds = Some(WindowBounds::Windowed(bounds));
    open_window_as(Opening::Fresh, false, options, cx)
}

/// Where a window cascaded from `front` goes: [`CASCADE`] right and down,
/// the same size, so the user sees the new window appear. It stays inside
/// `visible` (the display's usable area): its size is cut to fit, and once
/// the cascaded window would leave the area it starts again at the area's
/// top left.
pub(crate) fn cascade_bounds(front: Bounds<Pixels>, visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = size(
        front.size.width.min(visible.size.width),
        front.size.height.min(visible.size.height),
    );
    let mut origin = front.origin + gpui::point(CASCADE, CASCADE);
    origin.x = origin.x.max(visible.origin.x);
    origin.y = origin.y.max(visible.origin.y);
    if origin.x + size.width > visible.right() || origin.y + size.height > visible.bottom() {
        origin = visible.origin;
    }
    Bounds::new(origin, size)
}

/// `win-<n>` with `n` from 2 (what a later window is keyed), written as
/// [`free_window_key`] writes it: ASCII digits, no sign, no leading zero.
fn is_later_window_key(key: &str) -> bool {
    key.strip_prefix("win-")
        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()) && !n.starts_with('0'))
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| n >= 2)
}

/// `main` when no open or saved window has it, else `win-<n>`, the lowest
/// `n` from 2 not in `taken` (Kimbo 1's window labels, kept for its
/// sessions).
pub(crate) fn free_window_key(taken: &[String]) -> String {
    if !taken.iter().any(|k| k == MAIN_WINDOW) {
        return MAIN_WINDOW.to_string();
    }
    (2..)
        .map(|n| format!("win-{n}"))
        .find(|k| !taken.contains(k))
        .expect("a free number")
}

/// Window > Bring All to Front: activates the app and brings every window
/// forward, back to front, so the window in front stays in front. Deferred:
/// the window the menu dispatched to is out for the dispatch until then.
pub(crate) fn bring_all_to_front(cx: &mut App) {
    cx.activate(true);
    cx.defer(|cx| {
        let windows = cx.window_stack().unwrap_or_else(|| cx.windows());
        for window in windows.into_iter().rev() {
            window
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        }
    });
}

/// What a close request closes ([`KimboWindow::request_close_pane`] and
/// its siblings). Pane and tab by identity: the busy check may answer a
/// moment later, when indices have moved.
#[derive(Clone, Copy, Debug)]
enum CloseTarget {
    Pane(PaneId),
    Tab(TabId),
    Window,
}

/// Every pane of every Kimbo window, each with its tab's label, windows
/// in the order they opened. `own` is the window gpui has out for the
/// dispatch (the app cannot reach it), read through its root instead.
pub(crate) fn quit_panes<'a>(
    own: Option<(AnyWindowHandle, &'a KimboWindow)>,
    cx: &'a App,
) -> Vec<(PaneId, String, &'a Pane)> {
    let mut roots: Vec<(u64, &KimboWindow)> = Vec::new();
    if let Some((handle, root)) = own {
        roots.push((handle.window_id().as_u64(), root));
    }
    for handle in cx.windows() {
        if own.is_some_and(|(own, _)| own == handle) {
            continue;
        }
        if let Some(root) = handle
            .downcast::<KimboWindow>()
            .and_then(|w| w.read(cx).ok())
        {
            roots.push((handle.window_id().as_u64(), root));
        }
    }
    roots.sort_by_key(|(id, _)| *id);
    roots
        .into_iter()
        .flat_map(|(_, root)| root.close_panes(CloseTarget::Window, cx))
        .collect()
}

/// Ends the shell process tree of every pane in every window the app can
/// reach (Quit, after the save). The window out for a dispatch is
/// skipped: it hands its own over ([`crate::quit_saving_with`]).
pub(crate) fn kill_all_panes(cx: &mut App) {
    for window in cx.windows() {
        if let Some(window) = window.downcast::<KimboWindow>() {
            window
                .update(cx, |root, _, cx| {
                    root.tabs
                        .for_each_view(cx, |view, _| view.pane().kill_tree());
                })
                .ok();
        }
    }
}

/// Asks the quit question for `busy` in the window in front (else the
/// first Kimbo window), and brings that window (and the app) to the
/// front so the question is seen. With no window to ask in, quits.
pub(crate) fn ask_quit_in_front(busy: Vec<BusyPane>, cx: &mut App) {
    let windows = cx.window_stack().unwrap_or_else(|| cx.windows());
    let front = cx
        .active_window()
        .into_iter()
        .chain(windows)
        .find_map(|w| w.downcast::<KimboWindow>());
    let asked = front.map(|w| {
        w.update(cx, |root, window, cx| {
            root.ask_quit(busy, window, cx);
            if root.confirm.is_some() && crate::os::may_activate() {
                cx.activate(true);
                window.activate_window();
            }
        })
        .is_ok()
    });
    if asked != Some(true) {
        crate::quit_saving(cx);
    }
}

/// Saves the session of every window that owns one, now (Quit). A window
/// gpui has out for a dispatch is skipped: it saved itself first.
pub(crate) fn save_all_sessions(cx: &mut App) {
    for window in cx.windows() {
        if let Some(window) = window.downcast::<KimboWindow>() {
            window
                .update(cx, |root, _, cx| root.save_session_blocking(cx))
                .ok();
        }
    }
}

/// Opens a main window with `options` (the bench opens one that does not
/// take focus).
pub(crate) fn open_window_with(
    options: WindowOptions,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    open_window_as(Opening::Session, false, options, cx)
}

fn open_window_as(
    opening: Opening,
    welcome: bool,
    options: WindowOptions,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    cx.open_window(options, move |window, cx| {
        // The platform window exists by now; hide AppKit's own traffic
        // lights so only Kimbo's are visible.
        #[cfg(target_os = "macos")]
        window.set_native_titlebar_visibility(false);
        let root = cx.new(|cx| KimboWindow::new(opening, window, cx));
        crate::whats_new::window_opened(window.window_handle(), cx);
        if welcome {
            root.update(cx, |root, cx| root.show_welcome(window, cx));
        }
        root
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    #[test]
    fn later_window_keys_are_plain_decimal_from_two() {
        for ok in ["win-2", "win-9", "win-10", "win-4294967295"] {
            assert!(is_later_window_key(ok), "{ok}");
        }
        for bad in [
            "win-+2",
            "win-02",
            "win-0",
            "win-1",
            "win-",
            "win-2a",
            "win- 2",
            "win-٢",
            "main",
            "win-4294967296",
        ] {
            assert!(!is_later_window_key(bad), "{bad}");
        }
    }

    #[test]
    fn window_title_is_the_clean_capped_label_then_the_app() {
        let app = crate::APP_NAME;
        assert_eq!(window_title("src"), format!("src · {app}"));
        // Control and bidi characters go: a title cannot reorder or break
        // the menu item.
        assert_eq!(
            window_title("a\u{202E}b\u{2066}c\x1b[31m\u{200F}\n"),
            format!("abc[31m · {app}")
        );
        assert_eq!(window_title(" \u{202E}\t"), app);
        let long = "x".repeat(MAX_TITLE_LABEL_CHARS + 5);
        let want = format!("{}… · {app}", "x".repeat(MAX_TITLE_LABEL_CHARS));
        assert_eq!(window_title(&long), want);
        let exact = "é".repeat(MAX_TITLE_LABEL_CHARS);
        assert_eq!(window_title(&exact), format!("{exact} · {app}"));
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// A 1440 x 900 display less a 25 px menu bar and a 70 px Dock.
    const VISIBLE: (f32, f32, f32, f32) = (0.0, 25.0, 1440.0, 805.0);

    fn visible() -> Bounds<Pixels> {
        let (x, y, w, h) = VISIBLE;
        rect(x, y, w, h)
    }

    #[test]
    fn cascade_moves_right_and_down_inside_the_display() {
        let front = rect(100.0, 100.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(122.0, 122.0, 900.0, 600.0)
        );
    }

    #[test]
    fn cascade_wraps_to_the_top_left_before_leaving_the_display() {
        // Right edge: 530 + 22 + 900 = 1452 > 1440.
        let front = rect(530.0, 100.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(0.0, 25.0, 900.0, 600.0)
        );
        // Bottom edge: 220 + 22 + 600 = 842 > 830.
        let front = rect(100.0, 220.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(0.0, 25.0, 900.0, 600.0)
        );
        // Exactly touching the bottom right still fits.
        let front = rect(518.0, 208.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(540.0, 230.0, 900.0, 600.0)
        );
    }

    #[test]
    fn cascade_cuts_a_window_larger_than_the_display() {
        // A window as large as the whole display (menu bar included).
        let front = rect(0.0, 0.0, 1440.0, 900.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(0.0, 25.0, 1440.0, 805.0)
        );
    }

    #[test]
    fn cascade_from_a_window_partly_off_the_display() {
        // Dragged above and left of the usable area: the new one starts
        // inside it.
        let front = rect(-200.0, 0.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(0.0, 25.0, 900.0, 600.0)
        );
    }

    #[test]
    fn cascade_on_a_display_left_of_the_main_one() {
        let visible = rect(-1920.0, 0.0, 1920.0, 1080.0);
        let front = rect(-1800.0, 100.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible),
            rect(-1778.0, 122.0, 900.0, 600.0)
        );
    }
}
