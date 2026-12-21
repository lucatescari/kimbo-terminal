//! The `KimboWindow` root view: its state, how it is built and what it
//! gives out. What it does sits in the modules below, one per topic.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{AsyncApp, Bounds, Entity, FocusHandle, Pixels, Subscription, Task, WeakEntity, Window};
use kimbo_config::look::TerminalFont;

mod background;
mod closing;
pub(crate) mod host_impl;
pub(crate) mod open_requests;
mod opening;
mod overlays;
mod pane_ops;
mod render;
mod saving;
mod tab_ops;
mod tab_rename_ops;
mod terminal_menu_ops;
mod toasts;

use background::{attach_blur_probe, blur_probe_requested, refresh_vibrancy};
pub(crate) use closing::{ask_quit_in_front, kill_all_panes, quit_panes};
use opening::is_later_window_key;
pub(crate) use opening::{
    bring_all_to_front, free_window_key, open_fresh_window, open_fresh_window_at, open_window_with,
};
pub use opening::{main_window_options, open_launch_window, open_launch_windows, open_main_window};
pub(crate) use saving::save_all_sessions;

use crate::chrome::TitleBar;
use crate::confirm::ConfirmDialog;
use crate::find_bar::FindBar;
use crate::look::{self, Base, Look};
use crate::mascot::{KimboEvent, Mascot};
use crate::palette::CommandPalette;
use crate::panes::render::{DraggedDivider, FocusRingState};
use crate::panes::PaneId;
use crate::session::book::{SessionBook, SessionSaver};
use crate::session::closed::ClosedTabs;
use crate::session::restore::saved_bounds;
use crate::session::SessionWriter;
use crate::session::{SavedBounds, WindowEntry};
use crate::settings::{self, store::SettingsStore};
use crate::settings_ui::{SettingsPage, SettingsView};
use crate::startup::{remap_active, Startup, MAIN_WINDOW};
use crate::tab_drag::TabStrip;
use crate::tabs::{PaneInfo, Tabs};
use crate::term_view::{TerminalOptions, TerminalView};
use crate::toast::{Toast, ToastId, ToastQueue, ToastState};
use crate::welcome::WelcomeView;
use crate::whats_new::bubble::WhatsNewBubble;
use crate::whats_new::notes::Entry;
use crate::whats_new::view::{ImageLoader, WhatsNewView};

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

struct WhatsNewPending {
    entries: Vec<Entry>,
    images: ImageLoader,
    on_close: Option<crate::whats_new::OnClose>,
    /// As the bubble (the launch check), else as the dialog.
    bubble: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
