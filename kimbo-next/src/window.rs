//! The main window: options, the `KimboWindow` root view, its tabs and its
//! handlers for the window-control and tab actions.

use gpui::prelude::*;
use gpui::{
    div, px, size, App, Bounds, Entity, FocusHandle, Result, SharedString, Subscription, Task,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions,
};

use crate::chrome::mascot::badge;
use crate::chrome::pane_head::pane_head;
use crate::chrome::status_bar::{home, status_bar_with, status_strings};
use crate::chrome::{tab_row, TitleBar};
use crate::controls::{perform, WindowControl};
use crate::look::{self, Base, Look, TokenKey};
use crate::tabs::{PaneInfo, Tabs};
use crate::term_view::TerminalView;
use crate::{
    CloseTab, CloseWindow, CycleTheme, MinimizeWindow, NewTab, NextTab, PrevTab, SelectTab1,
    SelectTab2, SelectTab3, SelectTab4, SelectTab5, SelectTab6, SelectTab7, SelectTab8, SelectTab9,
    ToggleFullscreen, ZoomWindow,
};

/// Title the window reports to the OS (Mission Control, Window menu).
const WINDOW_TITLE: &str = "Kimbo";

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
    /// Base (dark or not) vibrancy was last applied with, so a theme change
    /// that flips it re-applies the window appearance.
    vibrancy_dark: bool,
    focus_handle: FocusHandle,
    /// Test seam: shown by the pane head and status bar instead of the
    /// live values ([`Self::override_pane_info`]).
    pane_info_override: Option<PaneInfo>,
    /// The status bar's left and right text in the last frame. For tests:
    /// read through [`Self::status_text`], since the headless renderer has
    /// no text or debug bounds to read them back from.
    status_shown: Option<(String, String)>,
    _activation: Subscription,
    _look: Subscription,
    _cwd_poll: Task<()>,
}

fn is_dark(look: &Look) -> bool {
    look.base() == Base::Dark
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
        look::init(cx);
        let look = look::current(cx).clone();
        let focused = window.is_window_active();
        let title_bar = cx.new(|_| TitleBar::new(&look, focused));
        let vibrancy_dark = is_dark(&look);
        refresh_vibrancy(window, vibrancy_dark);
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            let focused = window.is_window_active();
            this.set_window_focused(focused, window, cx);
        });
        let look_changed =
            cx.observe_global_in::<Look>(window, |this, window, cx| this.apply_look(window, cx));
        let focus_handle = cx.focus_handle();
        let mut tabs = Tabs::new();
        // Keys go to the terminal in front (`new_tab` focuses it); the
        // window's own handle has focus only when there is none.
        if let Err(error) = tabs.new_tab(&look, window, cx) {
            log::error!("could not start the terminal: {error:#}");
            window.focus(&focus_handle, cx);
        }
        Self {
            title_bar,
            tabs,
            focused,
            vibrancy_dark,
            focus_handle,
            pane_info_override: None,
            status_shown: None,
            _activation: activation,
            _look: look_changed,
            _cwd_poll: Tabs::start_cwd_poll(cx),
        }
    }

    /// Pushes the current look to the title bar and every tab (hidden ones
    /// too), and re-applies vibrancy when the base flipped.
    fn apply_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = look::current(cx).clone();
        self.title_bar.update(cx, |bar, cx| bar.set_look(&look, cx));
        self.tabs
            .for_each_view(cx, |terminal, cx| terminal.set_look(&look, cx));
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
            self.vibrancy_dark = is_dark(look::current(cx));
            refresh_vibrancy(window, self.vibrancy_dark);
        }
        self.title_bar
            .update(cx, |bar, cx| bar.set_focused(focused, cx));
        cx.notify();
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

    /// Opens a tab in front (⌘T). A shell that cannot start is logged and
    /// no tab opens.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = look::current(cx).clone();
        if let Err(error) = self.tabs.new_tab(&look, window, cx) {
            log::error!("could not open a tab: {error:#}");
            window.play_system_bell();
        }
    }

    /// Closes tab `ix`; the last tab closes the window.
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.close_tab(ix, window, cx);
    }

    /// Brings tab `ix` to the front.
    pub fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(ix, window, cx);
    }

    /// Closes the tab in front (⌘W); the last tab closes the window, as
    /// does a window with no terminal.
    fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            perform(WindowControl::Close, window, cx);
        } else {
            let ix = self.tabs.active();
            self.tabs.close_tab(ix, window, cx);
        }
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// What the pane head and status bar show: the override when one is
    /// set, else the tab in front's; `None` with no terminal.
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

    /// Sets the window opacity of every window (the look is shared):
    /// [`look::set_opacity`].
    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        look::set_opacity(cx, opacity);
    }
}

impl Render for KimboWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The title shows the active tab's name. The bar is rendered after
        // this view in the same frame, so storing the name is enough.
        let name: SharedString = if self.tabs.is_empty() {
            SharedString::default()
        } else {
            self.tabs.label(self.tabs.active()).into()
        };
        self.title_bar.update(cx, |bar, _| bar.store_title(name));
        let info = self.pane_info();
        let width = window.viewport_size().width;
        self.status_shown = info
            .as_ref()
            .map(|info| status_strings(info, width, home().as_deref()));
        let look = look::current(cx);
        let row = tab_row(&self.tabs, look, &cx.entity());
        let content_background = look.color(TokenKey::Bg);
        // With one pane per tab, the pane is focused when its window is.
        let head = info
            .as_ref()
            .map(|info| pane_head(info, self.focused, look));
        let status = status_bar_with(self.status_shown.as_ref(), look);
        let mascot = badge(&look.mascot, look);
        div()
            .id("kimbo-window")
            .key_context("KimboWindow")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &CloseWindow, window, cx| {
                perform(WindowControl::Close, window, cx)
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
            .on_action(cx.listener(|_, _: &CycleTheme, _, cx| look::cycle_theme(cx)))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            .on_action(
                cx.listener(|this, _: &CloseTab, window, cx| this.close_active_tab(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextTab, window, cx| this.tabs.activate_next(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PrevTab, window, cx| this.tabs.activate_prev(window, cx)),
            )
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
            // Title bar, tab row, the pane (its head, then the terminal in
            // front), the status bar; the badge floats over them.
            .child(self.title_bar.clone())
            .child(row)
            .child(match self.tabs.active_view() {
                // The terminal paints its own background (the engine's,
                // which a program may change), at the window opacity, over
                // its padding too.
                Some(terminal) => div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(head)
                    .child(terminal.clone()),
                None => div().flex_1().bg(content_background),
            })
            .child(status)
            .children(mascot)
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
