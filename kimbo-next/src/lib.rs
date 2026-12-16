//! Kimbo on GPUI. Every GPUI call stays behind Kimbo's own modules so GPUI
//! upgrades are batched in one place.

pub mod app_icon;
pub mod bell;
pub mod bench;
pub mod chrome;
pub mod claude;
pub mod cli;
pub mod confirm;
mod controls;
#[cfg(feature = "crossover")]
pub mod crossover;
pub mod data;
pub mod engine;
pub mod file_drop;
pub mod find_bar;
pub mod images;
pub mod keys;
pub mod links;
pub mod look;
pub mod mascot;
mod menus;
pub mod os;
pub mod palette;
pub mod pane;
pub mod panes;
pub mod platform;
pub mod self_test;
pub mod session;
pub mod settings;
pub mod settings_ui;
pub mod startup;
pub mod tab_drag;
pub mod tabs;
pub mod telemetry;
pub mod term_view;
pub mod text;
pub mod themes;
pub mod toast;
pub mod ui;
pub mod updater;
pub mod version;
pub mod welcome;
pub mod whats_new;
mod window;

use gpui::{actions, App, Application, QuitMode, TaskExt as _};

pub use controls::{WindowControl, WindowControls};
pub use menus::{app_menus, APP_NAME, USER_AGENT};
pub use tabs::{PaneInfo, TabId, Tabs};
pub use term_view::{TerminalEvent, TerminalLaunch, TerminalView};
pub use window::{
    main_window_options, open_launch_window, open_launch_windows, open_main_window, KimboWindow,
    AUTOSAVE_EVERY,
};

actions!(
    kimbo,
    [
        /// Close the window and all its tabs (red light, Window > Close).
        CloseWindow,
        /// Open a tab in front (File > New Tab, ⌘T).
        NewTab,
        /// Close the focused pane; a tab's last pane closes the tab, and
        /// the window with its last tab (File > Close Pane, ⌘W).
        ClosePane,
        /// Close the tab in front with all its panes, and the window with
        /// its last tab (File > Close Tab, ⌘⇧W).
        CloseTab,
        /// The next tab, wrapping (Window > Show Next Tab, ⌘]).
        NextTab,
        /// The previous tab, wrapping (Window > Show Previous Tab, ⌘[).
        PrevTab,
        /// Tabs one to nine (⌘1 to ⌘9).
        SelectTab1,
        SelectTab2,
        SelectTab3,
        SelectTab4,
        SelectTab5,
        SelectTab6,
        SelectTab7,
        SelectTab8,
        SelectTab9,
        /// Minimize the window to the Dock (yellow light, Window > Minimize, ⌘M).
        MinimizeWindow,
        /// Zoom the window (green light, Window > Zoom).
        ZoomWindow,
        /// Enter or leave native fullscreen (Window > Enter Full Screen, ⌃⌘F).
        ToggleFullscreen,
        /// Quit the app (the app menu's Quit item, ⌘Q).
        Quit,
        /// Split the focused pane: a new pane to its right
        /// (View > Split Right, ⌘D).
        SplitRight,
        /// Split the focused pane: a new pane below it
        /// (View > Split Down, ⌘⇧D).
        SplitDown,
        /// Focus the previous pane of the tab in front, in tree order,
        /// wrapping (⌘↑). Today's app ignores the direction: ⌘↑ and ⌘← go
        /// back, ⌘↓ and ⌘→ forward.
        FocusPaneUp,
        /// The next pane, wrapping (⌘↓).
        FocusPaneDown,
        /// The previous pane, wrapping (⌘←).
        FocusPaneLeft,
        /// The next pane, wrapping (⌘→).
        FocusPaneRight,
        /// Paste the clipboard into the focused terminal (⌘V).
        Paste,
        /// Open a new window with no session (File > New Window, ⌘N).
        NewWindow,
        /// Reopen the last closed tab (File > Reopen Closed Tab, ⌘⇧T).
        /// No handler yet: the closed-tabs block adds it.
        ReopenClosedTab,
        /// Show or hide the command palette (⌘K).
        ToggleCommandPalette,
        /// Show or hide the projects palette (⌘O).
        ToggleProjects,
        /// Show or hide Settings (Kimbo > Settings..., ⌘,).
        OpenSettings,
        /// Open Settings on Appearance, or switch to it (palette entry).
        OpenSettingsAppearance,
        /// Open Settings on Font, or switch to it (palette entry).
        OpenSettingsFont,
        /// Open Settings on Keybinds, or switch to it (palette entry).
        OpenSettingsKeybinds,
        /// Show or hide the find bar of the focused pane (⌘F).
        Find,
        /// Clear the terminal buffer (⌘L).
        ClearBuffer,
        /// Scroll to the previous shell prompt (⌘⇧↑). No handler yet: the
        /// shell integration block adds it.
        JumpToPrevPrompt,
        /// Scroll to the next shell prompt (⌘⇧↓). No handler yet: the shell
        /// integration block adds it.
        JumpToNextPrompt,
        /// Copy the focused terminal's selection (Edit > Copy, ⌘C).
        Copy,
        /// Select the focused terminal's whole buffer (Edit > Select All, ⌘A).
        SelectAll,
        /// Show the About panel (Kimbo > About).
        About,
        /// Bring every Kimbo window forward, the one in front staying in
        /// front (Window > Bring All to Front).
        BringAllToFront
    ]
);

/// Tests install this to count Quit requests: gpui's test platform ignores
/// `App::quit`, so nothing else shows that the app asked to quit.
#[derive(Default)]
pub struct QuitRequests(pub usize);

impl gpui::Global for QuitRequests {}

/// Registers Kimbo's key bindings, the global Quit, New Window and About
/// handlers, the menu bar and the Dock menu. Call once per app, before
/// opening windows.
///
/// The bindings come from [`keys::keymap`] (today's defaults, plus the
/// user's overrides when [`run`] installed them first). The menu items take
/// their shortcuts from the keymap (gpui looks the action up when it builds
/// each `NSMenuItem`), so ⌘Q, ⌘T, ⌘W, ⌘⇧W, ⌘D, ⌘⇧D, ⌘M and ⌃⌘F stay on the
/// menu items. Without them those keys would fall through to macOS
/// defaults. ⌘W is Close Pane and ⌘⇧W Close Tab (File menu); a tab's last
/// pane closes the tab, and the last tab the window. Window > Close
/// (CloseWindow) has no key of its own.
///
/// Installs the built-in [`look::Look`] unless one is set already, so tests
/// and `--bench` never read the user's files; [`run`] then installs the
/// user's look through [`install_startup`].
pub fn init(cx: &mut App) {
    look::fonts::register(cx);
    look::init(cx);
    themes::library::ThemeLibrary::init_builtin(cx);
    // Offline until `run` installs the real catalog: tests and `--bench`
    // never reach the network.
    themes::catalog::init_offline(cx);
    // Quit with no Kimbo window in front (a window in front handles it
    // itself, `KimboWindow::request_quit`, and stops it there).
    cx.on_action(|_: &Quit, cx| request_quit_app(cx));
    // File > New Window, ⌘N and the Dock menu with no window in front: a
    // fresh window, no session, centred. With a window in front its own
    // handler opens it cascaded from that window.
    cx.on_action(|_: &NewWindow, cx| window::open_fresh_window(cx).detach_and_log_err(cx));
    cx.on_action(|_: &About, _| platform::show_about_panel());
    cx.on_action(|_: &BringAllToFront, cx| window::bring_all_to_front(cx));
    // Who posts system notifications (gpui's platforms that need it;
    // macOS takes the bundle's). A click on Claude's focuses its pane.
    cx.set_app_identity(cli::BUNDLE_ID, APP_NAME);
    cx.on_system_notification_response(claude::notify::on_system_notification_response);
    // The keymap: today's defaults with the user's overrides, then the
    // menu bar built from it.
    keys::keymap::init(cx);
    cx.set_dock_menu(menus::dock_menu());
    // AppKit only on the main thread; gpui's test platform runs tests on
    // worker threads, where there is no composition to end.
    #[cfg(target_os = "macos")]
    if objc2::MainThreadMarker::new().is_some() {
        platform::end_composition_on_command_keys();
    }
}

/// A quit is being asked (its busy check runs or its dialog shows): every
/// other close and quit request, in any window, is dropped meanwhile.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub(crate) enum QuitPending {
    #[default]
    None,
    /// The busy check or the question runs in this window. It ends with
    /// the window, however the window goes.
    In(gpui::AnyWindowHandle),
    /// The app-level busy check runs (no Kimbo window was in front).
    App,
    /// The quit is decided and under way: the app is ending, so nothing
    /// asks or quits again.
    Quitting,
}

impl gpui::Global for QuitPending {}

/// A quit question is up or its busy check runs (in a window still open).
pub(crate) fn quit_pending(cx: &App) -> bool {
    match cx.try_global::<QuitPending>().copied().unwrap_or_default() {
        QuitPending::None => false,
        QuitPending::In(window) => cx.windows().contains(&window),
        QuitPending::App | QuitPending::Quitting => true,
    }
}

pub(crate) fn set_quit_pending(cx: &mut App, pending: QuitPending) {
    cx.set_global(pending);
}

/// Quit with no Kimbo window in front: asks first in the window in front
/// when "Confirm before quitting" is on and a pane runs a program, then
/// quits ([`quit_saving`]).
fn request_quit_app(cx: &mut App) {
    if quit_pending(cx) {
        return;
    }
    if !settings::current(cx).prefs.confirm_quit {
        quit_saving(cx);
        return;
    }
    let found = {
        let app: &App = cx;
        let list = window::quit_panes(None, app);
        match confirm::busy_now(list.iter().map(|(id, l, p)| (*id, l.clone(), *p))) {
            Some(busy) => Ok(busy),
            None => Err(confirm::busy_panes(list.into_iter(), app)),
        }
    };
    match found {
        Ok(busy) if busy.is_empty() => quit_saving(cx),
        Ok(busy) => window::ask_quit_in_front(busy, cx),
        Err(check) => {
            set_quit_pending(cx, QuitPending::App);
            cx.spawn(async move |cx: &mut gpui::AsyncApp| {
                let busy = check.await;
                cx.update(|cx| {
                    set_quit_pending(cx, QuitPending::None);
                    if busy.is_empty() {
                        quit_saving(cx);
                    } else {
                        window::ask_quit_in_front(busy, cx);
                    }
                });
            })
            .detach();
        }
    }
}

/// Quits with nothing handed over: [`quit_saving_with`].
pub(crate) fn quit_saving(cx: &mut App) {
    quit_saving_with(Vec::new(), cx);
}

/// What Quit does once it is decided (and the window it was dispatched
/// to, if any, saved itself): saves every window's session and the
/// scrollback, flushes the settings, then ends every shell's process
/// tree (`killers`: those of the window gpui has out, which the app
/// cannot reach) and quits.
pub(crate) fn quit_saving_with(killers: Vec<kimbo_terminal::PtyKiller>, cx: &mut App) {
    save_for_exit(cx);
    window::kill_all_panes(cx);
    for killer in killers {
        killer.kill_tree();
    }
    if cx.has_global::<QuitRequests>() {
        cx.global_mut::<QuitRequests>().0 += 1;
    }
    set_quit_pending(cx, QuitPending::Quitting);
    cx.quit();
}

/// The app is about to end (Quit, or the crossover restart into a new
/// bundle): saves every window's session and every pane's scrollback,
/// and flushes the settings.
pub(crate) fn save_for_exit(cx: &mut App) {
    // The notify socket goes first, so the next Kimbo (a restart into an
    // update) can bind it.
    #[cfg(feature = "crossover")]
    crossover::notify_socket::stop(cx);
    // Every window that owns a session saves it, whichever is in front: a
    // fresh window (⌘N) may hold the focus while the main window has
    // changes from the last autosave interval. The window Quit was
    // dispatched to is busy here (gpui has it out for the dispatch) and
    // saved itself already.
    window::save_all_sessions(cx);
    // One save of the whole book, scrollback included (at most
    // `QUIT_BUDGET`).
    session::book::SessionSaver::save_scrollback(cx, session::book::SaveReason::Quit);
    settings::store::flush_blocking(cx);
}

/// The gpui application Kimbo runs in. It quits when its last window
/// closes, as the Tauri app does. gpui's default on macOS is
/// `QuitMode::Explicit`, which would leave a running app with no window and
/// no way back to one after the red light.
pub fn application() -> Application {
    gpui_platform::application()
        .with_assets(look::KimboAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
}

/// Installs the settings store from `$HOME` ([`settings::store::install`]:
/// the settings, look, terminal options and keymap), then the
/// [`startup::Startup`] global (the tabs to open), makes its look the
/// shared one ([`startup::install`]) and installs the
/// [`themes::library::ThemeLibrary`] over the same folders. Without `$HOME` the store holds the
/// defaults and saves nothing, and there is no `Startup`. Call after
/// [`init`], before opening the main window.
pub fn install_startup(cx: &mut App) {
    let data = data::DataPaths::from_env();
    settings::store::install(cx, data.clone());
    let Some(data) = data else {
        return;
    };
    // Temp files a crash or a kill left in own `sessions/`.
    session::restore::sweep_stale_tmp(&data, std::time::SystemTime::now());
    let startup = startup::Startup::load(data.clone(), settings::current(cx));
    startup::install(cx, startup);
    // After the startup look: the library gives it its theme list.
    themes::library::ThemeLibrary::init(cx, data);
}

/// Claude's side as the app runs it, for `run()` and the self-test alike:
/// Claude's files read from `$HOME`, its commands on `$PATH` (with
/// `$SHELL`), the HUD monitor (strips and tab dots for every window,
/// polled off the UI thread) and the branch watcher (branches and forks
/// open beside their pane). The crossover writers (notify socket,
/// installer) are started by `run()` only. Call after
/// [`install_startup`].
pub(crate) fn start_claude(cx: &mut App) {
    claude::install(
        cx,
        claude::ClaudeEnv {
            home: claude::ClaudeHome::from_env(),
            path: std::env::var_os("PATH").unwrap_or_default(),
            shell: std::env::var("SHELL")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "/bin/zsh".into()),
        },
    );
    claude::monitor::ClaudeMonitor::start(cx);
    claude::lineage::start(cx);
}

/// Starts the app and opens the main window. Blocks until the app quits.
/// The look and tabs come from kimbo-next's folder and today's Kimbo folder
/// (read only), through [`data::DataPaths`].
pub fn run() {
    let build = version::current();
    log::info!(
        "{} {} ({})",
        APP_NAME,
        build.version,
        build.build_id.as_deref().unwrap_or("no build id")
    );
    let app = application();
    // Folders from Finder and the Dock, `kimbo-next://` links
    // ([`os`]); they can arrive before the first window.
    let opens = os::register(&app);
    app.run(move |cx| {
        os::begin_launch(cx);
        init(cx);
        cx.set_global(links::open::PathResolver::from_env());
        install_startup(cx);
        start_claude(cx);
        // Claude's hook events on today's socket (crossover build only).
        #[cfg(feature = "crossover")]
        crossover::notify_socket::start(cx);
        // Claude's hooks and statusLine: the wrappers rewritten, and the
        // first Claude session installs them (crossover build only).
        #[cfg(feature = "crossover")]
        crossover::claude_install::start_from_bundle(cx);
        // The bell's beep reaches the speaker in the app only.
        bell::enable_sound(cx);
        claude::notify::enable_sound(cx);
        themes::catalog::init(cx, std::sync::Arc::new(themes::catalog::HttpCatalog::new()));
        // Edits of config.toml and ui-prefs.json apply live.
        settings::watch::start(cx);
        if let Some(source) = palette::projects::ProjectSource::from_env() {
            cx.set_global(source);
        }
        // The updater reads GitHub and the user's caches folder only here:
        // tests install their own environment or none.
        if let Some(env) = updater::UpdaterEnv::production() {
            updater::state::install(cx, env);
        }
        if let Some(env) = whats_new::WhatsNewEnv::production() {
            whats_new::install(cx, env);
        }
        // Every saved window (`OpenOnLaunch::Last`), else one; the first
        // shows the welcome while it is on. Then the folders and links that
        // started the app open in front of them.
        // At a cold launch AppKit hands over the URLs before this runs:
        // they are waiting already, so the launch sees them.
        opens.drain(cx);
        os::launch(cx).detach();
        opens.start(cx);
        cx.activate(true);
    });
}
