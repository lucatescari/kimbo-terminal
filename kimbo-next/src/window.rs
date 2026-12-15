//! The main window: options, the `KimboWindow` root view, its tabs and its
//! handlers for the window-control and tab actions.

use std::path::PathBuf;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    div, px, size, App, AsyncApp, Bounds, Entity, FocusHandle, Hsla, Result, Rgba, Subscription,
    Task, TitlebarOptions, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds,
    WindowHandle, WindowOptions,
};
use kimbo_config::{JsonResolvedTheme, JsonTheme};

use crate::chrome::TitleBar;
use crate::controls::{perform, WindowControl};
use crate::startup::{remap_active, SessionWriter, Startup, MAIN_WINDOW};
use crate::tabs::Tabs;
use crate::term_view::TerminalView;
use crate::{
    CloseTab, CloseWindow, CycleTheme, MinimizeWindow, NewTab, NextTab, PrevTab, Quit, SelectTab1,
    SelectTab2, SelectTab3, SelectTab4, SelectTab5, SelectTab6, SelectTab7, SelectTab8, SelectTab9,
    ToggleFullscreen, ZoomWindow,
};

/// Title the window reports to the OS (Mission Control, Window menu).
const WINDOW_TITLE: &str = crate::APP_NAME;
/// Theme for the spike.
const DEFAULT_THEME: &str = "kimbo-dark";

fn builtin_theme(name: &str) -> JsonResolvedTheme {
    JsonTheme::builtin(name)
        .unwrap_or_else(|| panic!("built-in theme {name} is missing"))
        .resolve()
}

/// Root view of every Kimbo window.
pub struct KimboWindow {
    title_bar: Entity<TitleBar>,
    /// The terminals; the one in front is drawn under the title bar. Empty
    /// when the first shell could not be started (the error is logged and
    /// the content area stays empty).
    tabs: Tabs,
    focused: bool,
    theme: JsonResolvedTheme,
    opacity: f32,
    /// Theme type (dark or not) vibrancy was last applied with, so a theme
    /// change that flips it re-applies the window appearance.
    vibrancy_dark: bool,
    focus_handle: FocusHandle,
    /// `Some` with a `Startup` global: the session autosave.
    autosave: Option<Autosave>,
    _activation: Subscription,
}

/// How often the autosave looks for changes (today's Kimbo: 2 s). Tab
/// opens, closes, switches and shell exits also save at once.
pub const AUTOSAVE_EVERY: Duration = Duration::from_secs(2);

/// The window's tabs as last saved: folders, labels, and the tab in front.
type SessionShape = (Vec<kimbo_config::bridge::TabSession>, usize);

/// The change-detecting session autosave: a snapshot is written only when
/// it differs from the last one, off the UI thread.
struct Autosave {
    writer: SessionWriter,
    last: Option<SessionShape>,
    /// The window is closing and its final session is written: no later
    /// autosave may overwrite it (a closed last tab must stay closed).
    closed: bool,
    _timer: Task<()>,
}

fn is_dark(theme: &JsonResolvedTheme) -> bool {
    theme.theme_type != "light"
}

/// Applies behind-window vibrancy. The Tauri app re-applies it on every
/// focus because AppKit can leave the material stuck after a Cmd-Tab, so
/// this runs on open and on every activation; `apply_vibrancy` replaces the
/// previous effect view instead of stacking another. gpui's test window has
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

impl KimboWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // With a `Startup` global (the app), today's theme and tabs; without
        // one (tests, the bench), one tab in kimbo-dark.
        let startup = cx.try_global::<Startup>().map(|s| {
            let dirs: Vec<Option<PathBuf>> =
                s.tabs.iter().map(|t| s.launch_dir(t.clone())).collect();
            (s.theme.clone(), dirs, s.active)
        });
        let theme = startup
            .as_ref()
            .map_or_else(|| builtin_theme(DEFAULT_THEME), |s| s.0.clone());
        let opacity = 1.0;
        let focused = window.is_window_active();
        let title_bar = cx.new(|_| TitleBar::new(theme.clone(), opacity, focused));
        let vibrancy_dark = is_dark(&theme);
        refresh_vibrancy(window, vibrancy_dark);
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            this.focused = window.is_window_active();
            if this.focused {
                this.vibrancy_dark = is_dark(&this.theme);
                refresh_vibrancy(window, this.vibrancy_dark);
            }
            let focused = this.focused;
            this.title_bar
                .update(cx, |bar, cx| bar.set_focused(focused, cx));
            cx.notify();
        });
        // A close the OS starts (not through Kimbo's own lights or menus)
        // saves the session too.
        let this_window = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = this_window.update(cx, |this, cx| {
                let shape = this.session_shape(cx);
                this.save_final_session(shape);
            });
            true
        });
        let focus_handle = cx.focus_handle();
        let mut tabs = Tabs::new();
        let (cwds, active) = startup.map_or((vec![None], 0), |s| (s.1, s.2));
        // Keys go to the terminal in front (`new_tab_at` focuses it); the
        // window's own handle has focus only when there is none.
        let mut opened = Vec::with_capacity(cwds.len());
        for cwd in cwds {
            let result = tabs.new_tab_at(cwd, &theme, opacity, window, cx);
            if let Err(error) = &result {
                log::error!("could not start the terminal: {error:#}");
            }
            opened.push(result.is_ok());
        }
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
                let timer = cx.spawn(
                    async move |this: WeakEntity<Self>, cx: &mut AsyncApp| loop {
                        cx.background_executor().timer(AUTOSAVE_EVERY).await;
                        if this.update(cx, |this, cx| this.autosave_now(cx)).is_err() {
                            break;
                        }
                    },
                );
                Autosave {
                    writer: SessionWriter::new(data),
                    last: None,
                    closed: false,
                    _timer: timer,
                }
            });
        let mut this = Self {
            title_bar,
            tabs,
            focused,
            theme,
            opacity,
            vibrancy_dark,
            focus_handle,
            autosave: None,
            _activation: activation,
        };
        // The restored state is the baseline: opening writes nothing; the
        // first change does.
        if let Some(mut autosave) = autosave {
            autosave.last = this.session_shape(cx);
            this.autosave = Some(autosave);
        }
        this
    }

    pub fn title_bar(&self) -> &Entity<TitleBar> {
        &self.title_bar
    }

    /// The terminal in front.
    pub fn terminal(&self) -> Option<&Entity<TerminalView>> {
        self.tabs.active_view()
    }

    pub fn tabs(&self) -> &Tabs {
        &self.tabs
    }

    pub(crate) fn tabs_mut(&mut self) -> &mut Tabs {
        &mut self.tabs
    }

    /// Opens a tab in front (⌘T), in the front tab's folder (see below). A
    /// shell that cannot start is logged and no tab opens.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // With `Startup`, as in today's Kimbo: the front tab's live folder,
        // else HOME. Without it, the launch's default (tests, the bench).
        let cwd = cx.try_global::<Startup>().and_then(|s| {
            let front = self.tabs.live_cwd(self.tabs.active(), cx);
            s.launch_dir(front)
        });
        if let Err(error) = self
            .tabs
            .new_tab_at(cwd, &self.theme, self.opacity, window, cx)
        {
            log::error!("could not open a tab: {error:#}");
            window.play_system_bell();
            return;
        }
        self.autosave_now(cx);
    }

    /// Closes tab `ix`; the last tab closes the window, and the session is
    /// saved first without that tab (the next start opens a fresh one).
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let closes_window = self.tabs.len() == 1;
        if closes_window {
            self.save_final_session(Some((Vec::new(), 0)));
        }
        self.tabs.close_tab(ix, window, cx);
        if !closes_window {
            self.autosave_now(cx);
        }
    }

    /// Closes the window (red light, Window > Close) after saving the
    /// session, as Quit does.
    fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shape = self.session_shape(cx);
        self.save_final_session(shape);
        perform(WindowControl::Close, window, cx);
    }

    /// The tabs as the session saves them: each tab's folder (see
    /// [`Tabs::session_cwds`]), its label, and the tab in front. `None`
    /// with no tab.
    fn session_shape(&self, cx: &App) -> Option<SessionShape> {
        if self.tabs.is_empty() {
            return None;
        }
        let tabs = self
            .tabs
            .session_cwds(cx)
            .into_iter()
            .enumerate()
            .map(|(ix, cwd)| kimbo_config::bridge::TabSession {
                cwd: cwd.map(|p| p.display().to_string()).unwrap_or_default(),
                name: self.tabs.label(ix),
                user_name: None,
            })
            .collect();
        Some((tabs, self.tabs.active()))
    }

    /// Saves the session to Kimbo Next's own `session.json` (through
    /// `DataPaths`, never today's file) when it changed since the last
    /// save. The snapshot is taken here; the write runs on a background
    /// thread. Returns the write, or `None` when nothing changed, there is
    /// no tab, or no `Startup` global.
    pub(crate) fn autosave(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        let (writer, seq, session) = self.next_save(false, cx)?;
        Some(
            cx.background_executor()
                .spawn(async move { writer.write(seq, &session) }),
        )
    }

    /// The write the session owes, if any: takes its number and records the
    /// snapshot as saved. A snapshot whose write failed is owed again;
    /// `force` writes even an unchanged one.
    fn next_save(
        &mut self,
        force: bool,
        cx: &App,
    ) -> Option<(SessionWriter, u64, kimbo_config::bridge::BridgeSession)> {
        let shape = self.session_shape(cx)?;
        self.next_save_of(shape, force)
    }

    /// [`KimboWindow::next_save`] for a given snapshot. Nothing once the
    /// window's final session is written.
    fn next_save_of(
        &mut self,
        shape: SessionShape,
        force: bool,
    ) -> Option<(SessionWriter, u64, kimbo_config::bridge::BridgeSession)> {
        let autosave = self.autosave.as_mut()?;
        if autosave.closed {
            return None;
        }
        if autosave.writer.take_failed() {
            autosave.last = None;
        }
        if !force && autosave.last.as_ref() == Some(&shape) {
            return None;
        }
        autosave.last = Some(shape.clone());
        let writer = autosave.writer.clone();
        let seq = writer.issue();
        let (tabs, active_index) = shape;
        let saved_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let session = kimbo_config::bridge::BridgeSession {
            version: 1,
            windows: [(
                MAIN_WINDOW.to_string(),
                kimbo_config::bridge::WindowSession {
                    tabs,
                    active_index,
                    saved_at,
                },
            )]
            .into_iter()
            .collect(),
        };
        Some((writer, seq, session))
    }

    /// Saves the session now, on this thread (Quit): whatever changed since
    /// the last save, including the live folders of the last 2 s. A write
    /// still running finishes first (the writer's lock); the newest wins.
    pub(crate) fn save_session_blocking(&mut self, cx: &mut Context<Self>) {
        // A write queued but not yet run counts as not saved: this one
        // (the newest) lands first and the queued one is then skipped.
        let queued = self.saves_pending();
        if let Some((writer, seq, session)) = self.next_save(queued, cx) {
            writer.write(seq, &session);
        }
    }

    /// The window is closing: writes `shape` now, on this thread (`None`
    /// writes nothing, a window with no terminal), and stops the autosave
    /// so nothing written later replaces it.
    fn save_final_session(&mut self, shape: Option<SessionShape>) {
        if let Some(shape) = shape {
            let queued = self.saves_pending();
            if let Some((writer, seq, session)) = self.next_save_of(shape, queued) {
                writer.write(seq, &session);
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

    /// Brings tab `ix` to the front.
    pub fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(ix, window, cx);
        self.autosave_now(cx);
    }

    /// The next tab, wrapping (⌃Tab).
    fn activate_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_next(window, cx);
        self.autosave_now(cx);
    }

    /// The previous tab, wrapping (⌃⇧Tab).
    fn activate_prev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_prev(window, cx);
        self.autosave_now(cx);
    }

    /// Closes the tab in front (⌘W); the last tab closes the window, as
    /// does a window with no terminal.
    fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.close_window(window, cx);
        } else {
            let ix = self.tabs.active();
            self.close_tab(ix, window, cx);
        }
    }

    pub fn theme(&self) -> &JsonResolvedTheme {
        &self.theme
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Recolours the window in place, no restart.
    pub fn set_theme(&mut self, theme: JsonResolvedTheme, cx: &mut Context<Self>) {
        self.title_bar
            .update(cx, |bar, cx| bar.set_theme(theme.clone(), cx));
        self.tabs
            .for_each_view(cx, |terminal, cx| terminal.set_theme(&theme, cx));
        self.theme = theme;
        cx.notify();
    }

    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        let opacity = opacity.clamp(0.0, 1.0);
        self.opacity = opacity;
        self.title_bar
            .update(cx, |bar, cx| bar.set_opacity(opacity, cx));
        self.tabs
            .for_each_view(cx, |terminal, cx| terminal.set_opacity(opacity, cx));
        cx.notify();
    }

    /// Debug key (⌘⇧T): next built-in theme. Only `BUILTIN_JSON_NAMES` with
    /// `JsonTheme::builtin`. With a `Startup` global the new theme's key
    /// (e.g. "kimbo-light") is saved to Kimbo Next's own `config.toml`.
    /// Returns that key.
    pub(crate) fn cycle_theme(&mut self, cx: &mut Context<Self>) -> &'static str {
        let names = kimbo_config::theme::BUILTIN_JSON_NAMES;
        let current = names
            .iter()
            .position(|n| builtin_theme(n).name == self.theme.name);
        let next = current.map_or(0, |i| (i + 1) % names.len());
        let key = names[next];
        self.set_theme(builtin_theme(key), cx);
        if cx.has_global::<Startup>() {
            let startup = cx.global_mut::<Startup>();
            startup.config.theme.name = key.to_string();
            if let Err(error) = startup.data.save_config(&startup.config) {
                log::warn!("could not save the theme: {error:#}");
            }
        }
        key
    }

    fn content_background(&self) -> Hsla {
        let (r, g, b) = kimbo_config::theme::parse_hex(&self.theme.background).unwrap_or((0, 0, 0));
        Rgba {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
            a: self.opacity,
        }
        .into()
    }
}

impl Render for KimboWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `set_theme` has no `Window`; a theme that flips dark and light
        // re-applies the window appearance on the next frame.
        if is_dark(&self.theme) != self.vibrancy_dark {
            self.vibrancy_dark = is_dark(&self.theme);
            refresh_vibrancy(window, self.vibrancy_dark);
        }
        div()
            .id("kimbo-window")
            .key_context("KimboWindow")
            .track_focus(&self.focus_handle)
            .on_action(
                cx.listener(|this, _: &CloseWindow, window, cx| this.close_window(window, cx)),
            )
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
            // Save before the app-level handler quits: a folder changed in
            // the last 2 s is not lost. The action then bubbles up.
            .on_action(cx.listener(|this, _: &Quit, _, cx| {
                this.save_session_blocking(cx);
                cx.propagate();
            }))
            .on_action(cx.listener(|this, _: &CycleTheme, _, cx| {
                this.cycle_theme(cx);
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            .on_action(
                cx.listener(|this, _: &CloseTab, window, cx| this.close_active_tab(window, cx)),
            )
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
            .size_full()
            .flex()
            .flex_col()
            // The tab strip lies over the bar, right of the lights.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(self.title_bar.clone())
                    .children(self.tabs.strip(&self.theme, &cx.entity())),
            )
            .child(match self.tabs.active_view() {
                // The terminal paints its own background (the engine's,
                // which a program may change), at the window opacity.
                Some(terminal) => div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(terminal.clone()),
                None => div().flex_1().bg(self.content_background()),
            })
    }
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

/// Opens a main window with `options` (the bench opens one that does not
/// take focus).
pub(crate) fn open_window_with(
    options: WindowOptions,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    cx.open_window(options, |window, cx| {
        // The platform window exists by now; hide AppKit's own traffic
        // lights so only Kimbo's are visible.
        #[cfg(target_os = "macos")]
        window.set_native_titlebar_visibility(false);
        cx.new(|cx| KimboWindow::new(window, cx))
    })
}
