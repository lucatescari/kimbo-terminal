//! `KIMBO_NEXT_SELF_TEST=1 kimbo-next --self-test <out.json> [--self-test-theme <file.json>]
//! [--self-test-catalog <dir>] [--self-test-claude <kimbo-next:// URL>]`: the
//! app as `run()` starts it (today's settings, theme and tabs from `$HOME`),
//! driven through the user's paths, then a JSON report and a quit.
//!
//! `tests/data_isolation.rs` runs it against a temporary `HOME` and checks
//! that today's files are byte for byte unchanged while Kimbo Next's own
//! folder got the writes. The window is shown but never focused, so keys
//! typed elsewhere cannot reach its shells.
//!
//! Steps, all within [`TIMEOUT`] (exit code 3 when it runs out):
//! 1. For each tab: bring it to the front, wait for its first frame, ask
//!    the shell for its folder as the tab title (OSC 2), wait for the label.
//! 2. Switch to the next installed theme through `settings::update` (the
//!    settings store saves own `config.toml`).
//! 3. Open a tab and close it again (each saves `session.json`).
//! 4. With `--self-test-theme`, import that theme file
//!    (`ThemeLibrary::import`).
//! 5. Live folder: `cd ..` in the first tab and wait for its new title.
//! 6. Bring the first tab to the front and press ⌘T (the `NewTab`
//!    action): the new tab reports its folder, then closes.
//! 7. End the third tab's shell (`exit`): its tab stays open (ruling
//!    P1-6, as today's app). Close it (`close_tab`, what ⌘⇧W runs). Split
//!    the second tab, close it and reopen it (what ⌘⇧T runs). Then
//!    bring the first tab to the front. All save the session; the
//!    self-test waits for those writes before it reports, and reads the
//!    own `config.toml` back for the theme step 2 saved.
//! 8. Open Settings with `OpenSettings` (what ⌘, runs).
//! 9. `settings::update` the font size to 15 and the toast position to top.
//! 10. Rebind `new_tab` to ⌘⌥T through `keymap::rebind` and save it as the
//!     Keybinds page does.
//! 11. Show the Kimbo page and turn on shell integration: the page writes
//!     the scripts to the own `shell/`.
//! 12. Add `$HOME/work` as a scan directory.
//! 13. Once every save landed, write an own `config.toml` change from
//!     outside the store (theme `kimbo-light`) and wait until the hot
//!     reload applied it. Then flush the settings.
//! 14. With `--self-test-catalog <dir>` (`index.json`, a community index,
//!     and `<slug>.json` per theme, served by a [`FakeCatalog`]): install
//!     the index's first theme through the gallery's install, then
//!     uninstall it. Runs between steps 7 and 8, after the theme switch
//!     was read back.
//! 15. Save every pane's scrollback as Quit does, count the own
//!     `sessions/` files, write the report, then quit through the `Quit`
//!     handler's path (which saves once more).
//!
//! With `--self-test-claude <url>` the Claude script runs instead (plan 6
//! Task 30), with Claude's environment and monitor started as `run()`
//! starts them:
//! C1. Wait for the first tab's first frame and type `claude` in it (the
//!     test puts a fake `claude` first on `PATH`).
//! C2. Wait until the pane's HUD strip shows the session, then for three
//!     more HUD ticks.
//! C3. Turn on "Show subscription plan" (a UI pref: the store writes own
//!     `ui-prefs.json`) and wait for a strip that shows the plan.
//! C4. Hand `url` to the app's URL handler as AppKit would, answer its
//!     question with Open, and wait for the new tab's folder title. The
//!     self-test never activates the app (`os::set_never_activate`), so
//!     neither the question nor the new tab brings it to the front and
//!     typing elsewhere never reaches its shells; the report says whether
//!     the app was active.
//! C5. Ask to quit (the `Quit` action) while `claude` runs in the first
//!     tab: the quit question shows; answer Cancel and check nothing
//!     closed. The report is written, then the app quits as in step 15.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp, WindowHandle};

use crate::panes::SplitDirection;
use crate::session::book::{SaveReason, SessionSaver};
use crate::session::scrollback_file::SESSIONS_DIR;
use crate::settings;
use crate::startup::Startup;
use crate::themes::catalog::{self, CatalogState, FakeCatalog};
use crate::themes::library::ThemeLibrary;
use crate::KimboWindow;

/// The whole self-test, from start to quit.
pub const TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(20);
/// A tab with no frame after this gets one drawn on purpose (a window on a
/// locked screen gets no display frames).
const FRAME_NUDGE: Duration = Duration::from_millis(500);

/// Prints the tab's physical folder as its title.
const TITLE_COMMAND: &[u8] = b"printf '\\033]2;%s\\007' \"$(pwd -P)\"\n";
/// Moves to the parent folder, then prints it as the title.
const CD_UP_COMMAND: &[u8] = b"cd .. && printf '\\033]2;%s\\007' \"$(pwd -P)\"\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfTestArgs {
    pub out: PathBuf,
    pub theme: Option<PathBuf>,
    /// A folder with `index.json` and the theme files it lists.
    pub catalog: Option<PathBuf>,
    /// The `kimbo-next://` link the Claude script opens; runs that script
    /// instead of the steps above.
    pub claude: Option<String>,
}

/// The env var that must be `1` for `--self-test` to run.
pub const ENABLE_VAR: &str = "KIMBO_NEXT_SELF_TEST";

/// Whether [`ENABLE_VAR`] is set to `1` in this process.
pub fn enabled_by_env() -> bool {
    std::env::var(ENABLE_VAR).is_ok_and(|v| v == "1")
}

/// `None` when no `--self-test` flag is given (the app or the bench). The
/// self-test drives the app by itself and writes files, so a shipped binary
/// refuses any of its flags (`--self-test`, `--self-test-theme`,
/// `--self-test-catalog`) unless `enabled` ([`enabled_by_env`]).
pub fn parse_args(enabled: bool, args: &[String]) -> Option<Result<SelfTestArgs, String>> {
    let self_test_flag = |a: &&String| {
        matches!(
            a.as_str(),
            "--self-test" | "--self-test-theme" | "--self-test-catalog" | "--self-test-claude"
        )
    };
    let flag = args.iter().find(self_test_flag)?;
    if !enabled {
        return Some(Err(format!(
            "{flag} is for the test suite and needs {ENABLE_VAR}=1"
        )));
    }
    let mut out = None;
    let mut theme = None;
    let mut catalog = None;
    let mut claude = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if flag == "--self-test-claude" {
            match it.next() {
                Some(value) if !value.starts_with("--") => claude = Some(value.clone()),
                _ => return Some(Err(format!("{flag} needs a URL"))),
            }
            continue;
        }
        let slot = match flag.as_str() {
            "--self-test" => &mut out,
            "--self-test-theme" => &mut theme,
            "--self-test-catalog" => &mut catalog,
            other => return Some(Err(format!("unknown argument with --self-test: {other}"))),
        };
        match it.next() {
            Some(value) if !value.starts_with("--") => *slot = Some(PathBuf::from(value)),
            _ => return Some(Err(format!("{flag} needs a file"))),
        }
    }
    let Some(out) = out else {
        return Some(Err("--self-test <out.json> is missing".into()));
    };
    Some(Ok(SelfTestArgs {
        out,
        theme,
        catalog,
        claude,
    }))
}

/// The [`FakeCatalog`] of `--self-test-catalog`: `dir/index.json` and, for
/// each theme it lists, `dir/<slug>.json` when present. Test input, read
/// only.
fn read_catalog(dir: &Path) -> anyhow::Result<FakeCatalog> {
    let bytes = std::fs::read(dir.join("index.json"))?;
    let index: kimbo_config::community::CommunityIndex = serde_json::from_slice(&bytes)?;
    let mut files = std::collections::HashMap::new();
    for entry in &index.themes {
        anyhow::ensure!(
            crate::data::theme_slug(&entry.slug).as_deref() == Some(entry.slug.as_str()),
            "bad slug {:?} in the self-test catalog",
            entry.slug
        );
        if let Ok(theme) = std::fs::read(dir.join(format!("{}.json", entry.slug))) {
            files.insert(entry.slug.clone(), theme);
        }
    }
    Ok(FakeCatalog {
        index: Some(index),
        files,
        ..FakeCatalog::default()
    })
}

struct Report {
    tab_titles: Vec<String>,
    startup_theme: String,
    startup_titlebar_bg: String,
    font_size: f64,
    theme_after: String,
    imported_theme: Option<String>,
    tabs_after: usize,
    moved_title: String,
    new_tab_title: String,
    tabs_final: usize,
    /// The third tab was still open after its shell exited.
    exited_tab_stayed: bool,
    /// The theme in the own `config.toml` once step 2's save landed.
    saved_theme_after_switch: String,
    settings_font_size: f64,
    settings_toast_position: String,
    settings_theme_after_reload: String,
    settings_shell_dir: String,
    /// The theme installed from `--self-test-catalog`.
    installed_theme: Option<String>,
    /// The theme then uninstalled.
    uninstalled: Option<String>,
    /// Closed tabs brought back by Reopen Closed Tab.
    reopened_tabs: usize,
    /// Files in the own `sessions/` after the quit's scrollback save.
    scrollback_files: usize,
    version: String,
}

impl Report {
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "tab_titles": self.tab_titles,
            "startup_theme": self.startup_theme,
            "startup_titlebar_bg": self.startup_titlebar_bg,
            "font_size": self.font_size,
            "theme_after": self.theme_after,
            "imported_theme": self.imported_theme,
            "tabs_after": self.tabs_after,
            "moved_title": self.moved_title,
            "new_tab_title": self.new_tab_title,
            "tabs_final": self.tabs_final,
            "exited_tab_stayed": self.exited_tab_stayed,
            "saved_theme_after_switch": self.saved_theme_after_switch,
            "settings_font_size": self.settings_font_size,
            "settings_toast_position": self.settings_toast_position,
            "settings_theme_after_reload": self.settings_theme_after_reload,
            "settings_shell_dir": self.settings_shell_dir,
            "installed_theme": self.installed_theme,
            "uninstalled": self.uninstalled,
            "reopened_tabs": self.reopened_tabs,
            "scrollback_files": self.scrollback_files,
            "version": self.version,
        })
    }
}

/// Runs the self-test; returns the process exit code (it normally ends the
/// process itself, through the app's quit).
pub fn run(args: SelfTestArgs) -> i32 {
    std::thread::spawn(|| {
        std::thread::sleep(TIMEOUT);
        eprintln!("kimbo-next: self-test still running after {TIMEOUT:?}, ending it");
        std::process::exit(3);
    });
    // Nothing in the self-test brings the app or its window to the front.
    crate::os::set_never_activate();
    crate::application().run(move |cx| {
        crate::init(cx);
        crate::install_startup(cx);
        // As `run()`: the settings hot reload watches (and only reads)
        // today's folder too.
        crate::settings::watch::start(cx);
        if !cx.has_global::<Startup>() {
            eprintln!("kimbo-next: self-test: no HOME");
            std::process::exit(1);
        }
        if let Some(dir) = &args.catalog {
            match read_catalog(dir) {
                Ok(fake) => catalog::init(cx, std::sync::Arc::new(fake)),
                Err(error) => {
                    eprintln!(
                        "kimbo-next: self-test: could not read the catalog {}: {error:#}",
                        dir.display()
                    );
                    std::process::exit(1);
                }
            }
        }
        if args.claude.is_some() {
            // As `run()`: Claude's files read from `$HOME`, its commands
            // on `$PATH`, the monitor and the branch watcher started.
            crate::claude::install(
                cx,
                crate::claude::ClaudeEnv {
                    home: crate::claude::ClaudeHome::from_env(),
                    path: std::env::var_os("PATH").unwrap_or_default(),
                    shell: std::env::var("SHELL")
                        .ok()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "/bin/zsh".into()),
                },
            );
            crate::claude::monitor::ClaudeMonitor::start(cx);
            crate::claude::lineage::start(cx);
        }
        cx.spawn(
            async move |cx: &mut AsyncApp| match run_script(&args, cx).await {
                Ok(report) => {
                    let written = serde_json::to_vec_pretty(&report)
                        .map_err(anyhow::Error::from)
                        .and_then(|bytes| Ok(std::fs::write(&args.out, bytes)?));
                    if let Err(error) = written {
                        eprintln!(
                            "kimbo-next: self-test: could not write {}: {error:#}",
                            args.out.display()
                        );
                        std::process::exit(1);
                    }
                    // Quit as the app's Quit handler does: every window's
                    // session and every pane's scrollback are saved first.
                    // (A dispatched action would wait for a frame, which a
                    // window that never takes focus may not get.)
                    cx.update(crate::quit_saving);
                }
                Err(error) => {
                    eprintln!("kimbo-next: self-test: {error:#}");
                    std::process::exit(1);
                }
            },
        )
        .detach();
    });
    0
}

/// The report of whichever script `args` asks for.
async fn run_script(args: &SelfTestArgs, cx: &mut AsyncApp) -> anyhow::Result<serde_json::Value> {
    match &args.claude {
        Some(url) => drive_claude(url, cx).await,
        None => Ok(drive(args, cx).await?.to_json()),
    }
}

/// The Claude script, steps C1 to C5 (see the module doc).
async fn drive_claude(url: &str, cx: &mut AsyncApp) -> anyhow::Result<serde_json::Value> {
    use crate::claude::monitor::ClaudeMonitor;

    let window = cx
        .update(|cx| {
            let options = gpui::WindowOptions {
                focus: false,
                ..crate::main_window_options(cx)
            };
            crate::window::open_window_with(options, cx)
        })
        .await?;
    let any: AnyWindowHandle = window.into();
    let tabs_at_start = window.read_with(cx, |root, _| root.tabs().len())?;
    anyhow::ensure!(tabs_at_start > 0, "no tab opened");

    // C1.
    window.update(cx, |root, window, cx| root.activate_tab(0, window, cx))?;
    wait_for_frame(&window, 0, cx).await?;
    let pane = window.read_with(cx, |root, _| root.tabs().panes(0).active())?;
    send(&window, 0, b"claude\n", cx)?;

    // C2.
    let strip = |cx: &mut AsyncApp| {
        cx.update(|cx| {
            ClaudeMonitor::global(cx)
                .pane(pane)
                .and_then(|p| Some((p.status.session_id.clone(), p.segments.clone()?)))
                .map(|(id, s)| (id, s.into_iter().map(|s| s.text).collect::<Vec<_>>()))
        })
    };
    let session = loop {
        if let Some((id, texts)) = strip(cx) {
            let short: String = id.chars().take(8).collect();
            if texts.contains(&short) {
                break id;
            }
        }
        cx.background_executor().timer(POLL).await;
    };
    let probes_seen = cx.update(|cx| ClaudeMonitor::global(cx).hud_probes());
    while cx.update(|cx| ClaudeMonitor::global(cx).hud_probes()) < probes_seen + 3 {
        cx.background_executor().timer(POLL).await;
    }
    let hud_ticks = cx.update(|cx| ClaudeMonitor::global(cx).hud_probes()) - probes_seen;
    let (_, hud) = strip(cx).ok_or_else(|| anyhow::anyhow!("the strip went away"))?;

    // C3.
    cx.update(|cx| settings::update(cx, |s| s.prefs.claude_hud_show_plan = true));
    let hud_with_plan = loop {
        if let Some((_, texts)) = strip(cx) {
            if texts.iter().any(|t| t.ends_with(")") && t.contains(" (")) {
                break texts;
            }
        }
        cx.background_executor().timer(POLL).await;
    };
    wait_settings_saved(cx).await;

    // C4. The link asks first; Open.
    cx.update(|cx| crate::os::handle_open_urls(vec![url.to_string()], cx));
    let asked = loop {
        let dialog = window.read_with(cx, |root, _| root.confirm().cloned())?;
        if let Some(dialog) = dialog {
            break dialog;
        }
        cx.background_executor().timer(POLL).await;
    };
    let link_question = asked.read_with(cx, |d, _| d.spec().title.to_string());
    asked.update(cx, |d, cx| d.answer(true, cx));
    while window.read_with(cx, |root, _| root.tabs().len())? != tabs_at_start + 1 {
        cx.background_executor().timer(POLL).await;
    }
    let active_after_link = cx.update(|_| crate::platform::app_is_active());
    let link_ix = tabs_at_start;
    wait_for_frame(&window, link_ix, cx).await?;
    send(&window, link_ix, TITLE_COMMAND, cx)?;
    let link_tab_title = wait_for_label(&window, link_ix, cx, |l| l.starts_with('/')).await?;

    // C5. Quit with claude running in the first tab, then Cancel.
    window.update(cx, |root, window, cx| root.activate_tab(0, window, cx))?;
    let tabs_before_quit = window.read_with(cx, |root, _| root.tabs().len())?;
    cx.update_window(any, |_, window, cx| {
        window.draw(cx).clear(cx);
        window.dispatch_action(Box::new(crate::Quit), cx)
    })?;
    let question = loop {
        let dialog = window.read_with(cx, |root, _| root.confirm().cloned())?;
        if let Some(dialog) = dialog {
            break dialog;
        }
        cx.background_executor().timer(POLL).await;
    };
    let (quit_question, quit_body) = question.read_with(cx, |d, _| {
        (d.spec().title.to_string(), d.spec().body.to_string())
    });
    question.update(cx, |d, cx| d.answer(false, cx));
    while window.read_with(cx, |root, _| root.confirm().is_some())?
        || cx.update(|cx| crate::quit_pending(cx))
    {
        cx.background_executor().timer(POLL).await;
    }
    let active_after_quit_question = cx.update(|_| crate::platform::app_is_active());
    let tabs_after_cancel = window.read_with(cx, |root, _| root.tabs().len())?;
    let claude_still_runs = cx.update(|cx| ClaudeMonitor::global(cx).pane(pane).is_some());

    while window.read_with(cx, |root, _| root.saves_pending())? {
        cx.background_executor().timer(POLL).await;
    }
    wait_settings_saved(cx).await;
    Ok(serde_json::json!({
        "session": session,
        "hud_ticks": hud_ticks,
        "hud": hud,
        "hud_with_plan": hud_with_plan,
        "link_question": link_question,
        "link_tab_title": link_tab_title,
        "active_after_link": active_after_link,
        "active_after_quit_question": active_after_quit_question,
        "tabs_before_quit": tabs_before_quit,
        "quit_question": quit_question,
        "quit_body": quit_body,
        "tabs_after_cancel": tabs_after_cancel,
        "claude_still_runs": claude_still_runs,
    }))
}

async fn drive(args: &SelfTestArgs, cx: &mut AsyncApp) -> anyhow::Result<Report> {
    let window = cx
        .update(|cx| {
            let options = gpui::WindowOptions {
                focus: false,
                ..crate::main_window_options(cx)
            };
            crate::window::open_window_with(options, cx)
        })
        .await?;

    let count = window.read_with(cx, |root, _| root.tabs().len())?;
    anyhow::ensure!(count > 0, "no tab opened");
    let mut tab_titles = Vec::new();
    for ix in 0..count {
        window.update(cx, |root, window, cx| root.activate_tab(ix, window, cx))?;
        wait_for_frame(&window, ix, cx).await?;
        send(&window, ix, TITLE_COMMAND, cx)?;
        tab_titles.push(wait_for_label(&window, ix, cx, |l| l.starts_with('/')).await?);
    }

    let (startup_theme, startup_titlebar_bg, font_size) =
        window.read_with(cx, |root, cx: &App| {
            let font = root
                .terminal()
                .map_or(0.0, |view| view.read(cx).font().size);
            // The theme's `chrome` token is its title bar colour
            // (`titleBar.background` in today's format).
            let look = crate::look::current(cx);
            (
                look.theme.name.clone(),
                look.tokens().chrome.to_hex().to_ascii_lowercase(),
                font,
            )
        })?;

    let theme_after = cx.update(switch_to_next_theme);

    window.update(cx, |root, window, cx| root.new_tab(window, cx))?;
    let opened = window.read_with(cx, |root, _| root.tabs().len())?;
    anyhow::ensure!(opened == count + 1, "the new tab did not open");
    window.update(cx, |root, window, cx| {
        root.close_tab(opened - 1, window, cx)
    })?;
    let tabs_after = window.read_with(cx, |root, _| root.tabs().len())?;

    let imported_theme = match &args.theme {
        Some(path) => Some(import_theme(path, cx)?),
        None => None,
    };

    anyhow::ensure!(tabs_after >= 3, "steps 5 and 6 need three tabs");
    send(&window, 0, CD_UP_COMMAND, cx)?;
    let before = tab_titles[0].clone();
    let moved_title =
        wait_for_label(&window, 0, cx, |l| l.starts_with('/') && *l != before).await?;

    // ⌘T with the first tab in front opens in its live folder.
    window.update(cx, |root, window, cx| root.activate_tab(0, window, cx))?;
    // A key press lands on a drawn frame; draw one so the front tab's
    // terminal is in it (gpui routes the action from its focus node).
    let any: AnyWindowHandle = window.into();
    cx.update_window(any, |_, window, cx| {
        window.draw(cx).clear(cx);
        window.dispatch_action(Box::new(crate::NewTab), cx)
    })?;
    // The action is handled on a later cycle.
    while window.read_with(cx, |root, _| root.tabs().len())? != tabs_after + 1 {
        cx.background_executor().timer(POLL).await;
    }
    let new_ix = tabs_after;
    wait_for_frame(&window, new_ix, cx).await?;
    send(&window, new_ix, TITLE_COMMAND, cx)?;
    let new_tab_title = wait_for_label(&window, new_ix, cx, |l| l.starts_with('/')).await?;
    window.update(cx, |root, window, cx| root.close_tab(new_ix, window, cx))?;

    send(&window, 2, b"exit\n", cx)?;
    // The shell ended and its view saw it (its reader is done once the
    // last output is fed).
    loop {
        let ended = window.read_with(cx, |root, cx: &App| {
            let pane = root.tabs().view(2).read(cx).pane();
            pane.state() != crate::pane::PaneState::Running && pane.reader_finished()
        })?;
        if ended {
            break;
        }
        cx.background_executor().timer(POLL).await;
    }
    cx.background_executor().timer(POLL * 5).await;
    let exited_tab_stayed = window.read_with(cx, |root, _| root.tabs().len())? == tabs_after;
    window.update(cx, |root, window, cx| root.close_tab(2, window, cx))?;
    let reopened_tabs = close_and_reopen_split(&window, 1, cx).await?;
    window.update(cx, |root, window, cx| root.activate_tab(0, window, cx))?;
    let tabs_final = window.read_with(cx, |root, _| root.tabs().len())?;
    // The close and the switch saved through the autosave; wait for those
    // writes (off the UI thread) to land before reporting and quitting.
    while window.read_with(cx, |root, _| root.saves_pending())? {
        cx.background_executor().timer(POLL).await;
    }
    // The theme switch saved through the settings store, also off the UI
    // thread.
    wait_settings_saved(cx).await;
    let saved_theme_after_switch = cx.update(|cx| {
        let data = &cx.global::<Startup>().data;
        let bytes = data
            .read_own(crate::data::CONFIG_FILE)?
            .ok_or_else(|| anyhow::anyhow!("no own config.toml after the theme switch"))?;
        let config = settings::model::parse_config(&bytes).map_err(anyhow::Error::msg)?;
        anyhow::Ok(config.theme.name)
    })?;

    let installed_theme = match &args.catalog {
        Some(_) => Some(install_and_uninstall(cx).await?),
        None => None,
    };
    let uninstalled = installed_theme.clone();

    let settings = drive_settings(&window, cx).await?;

    // The shape saves are done; then the quit's scrollback save.
    while window.read_with(cx, |root, _| root.saves_pending())? {
        cx.background_executor().timer(POLL).await;
    }
    let scrollback_files = save_scrollback(cx).await?;

    Ok(Report {
        installed_theme,
        uninstalled,
        reopened_tabs,
        scrollback_files,
        saved_theme_after_switch,
        settings_font_size: settings.font_size,
        settings_toast_position: settings.toast_position,
        settings_theme_after_reload: settings.theme_after_reload,
        settings_shell_dir: settings.shell_dir,
        moved_title,
        new_tab_title,
        tabs_final,
        exited_tab_stayed,
        tab_titles,
        startup_theme,
        startup_titlebar_bg,
        font_size: f64::from(font_size),
        theme_after,
        imported_theme,
        tabs_after,
        version: crate::version::current().version,
    })
}

struct SettingsReport {
    font_size: f64,
    toast_position: String,
    theme_after_reload: String,
    shell_dir: String,
}

/// Steps 8 to 13 (see the module doc).
async fn drive_settings(
    window: &WindowHandle<KimboWindow>,
    cx: &mut AsyncApp,
) -> anyhow::Result<SettingsReport> {
    let any: AnyWindowHandle = (*window).into();
    // 8. ⌘,'s action, routed from the focused pane as a key press is.
    cx.update_window(any, |_, window, cx| {
        window.draw(cx).clear(cx);
        window.dispatch_action(Box::new(crate::OpenSettings), cx)
    })?;
    while window.read_with(cx, |root, _| root.settings_view().is_none())? {
        cx.background_executor().timer(POLL).await;
    }

    // 9.
    cx.update(|cx| {
        settings::update(cx, |s| {
            s.config.font.size = 15.0;
            s.config.toast.position = "top".into();
        })
    });
    let (font_size, toast_position) = window.read_with(cx, |root, cx: &App| {
        let size = root
            .terminal()
            .map_or(0.0, |view| view.read(cx).font().size);
        let position = match root.toast_position() {
            crate::toast::ToastPosition::Top => "top",
            crate::toast::ToastPosition::Bottom => "bottom",
        };
        (f64::from(size), position.to_string())
    })?;

    // 10. As the Keybinds page's capture saves a chord.
    cx.update(|cx| {
        let chord = crate::keys::Chord::parse("cmd-alt-t").expect("a chord");
        crate::keys::keymap::rebind(cx, "new_tab", &chord)
            .map_err(|e| anyhow::anyhow!("rebind refused: {e}"))?;
        let bindings: std::collections::HashMap<String, String> =
            crate::keys::keymap::overrides(cx).into_iter().collect();
        settings::update(cx, move |s| s.config.keybindings.bindings = bindings);
        anyhow::Ok(())
    })?;

    // 11. The Kimbo page writes the scripts when the switch turns on.
    window.update(cx, |root, window, cx| {
        root.open_settings(Some(crate::settings_ui::SettingsPage::Kimbo), window, cx)
    })?;
    cx.update(|cx| settings::update(cx, |s| s.config.kimbo.shell_integration = true));
    let script = format!("{}/kimbo-init.zsh", settings::shell::DIR);
    loop {
        // The page follows the switch when it is drawn.
        cx.update_window(any, |_, window, cx| window.draw(cx).clear(cx))?;
        let written = cx.update(|cx| {
            cx.global::<Startup>()
                .data
                .read_own(&script)
                .is_ok_and(|b| b.is_some())
        });
        if written {
            break;
        }
        cx.background_executor().timer(POLL).await;
    }
    let shell_dir = cx.update(|cx| {
        cx.global::<Startup>()
            .data
            .own()
            .join(settings::shell::DIR)
            .display()
            .to_string()
    });

    // 12.
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("no HOME"))?;
    let work = home.join("work").display().to_string();
    cx.update(|cx| {
        settings::update(cx, move |s| {
            if !s.config.workspace.scan_dirs.contains(&work) {
                s.config.workspace.scan_dirs.push(work);
            }
        })
    });

    // 13. An edit from outside: bytes the store never wrote.
    wait_settings_saved(cx).await;
    cx.update(|cx| {
        let mut config = settings::current(cx).config.clone();
        config.theme.name = "kimbo-light".into();
        let bytes = settings::model::config_bytes(&config);
        cx.global::<Startup>()
            .data
            .write(crate::data::CONFIG_FILE, &bytes)
    })?;
    while cx.update(|cx| settings::current(cx).config.theme.name != "kimbo-light") {
        cx.background_executor().timer(POLL).await;
    }
    let theme_after_reload = cx.update(|cx| settings::current(cx).config.theme.name.clone());
    cx.update(|cx| settings::store::flush_blocking(cx));
    wait_settings_saved(cx).await;

    Ok(SettingsReport {
        font_size,
        toast_position,
        theme_after_reload,
        shell_dir,
    })
}

/// Waits until every settings save, off the UI thread, has landed.
async fn wait_settings_saved(cx: &mut AsyncApp) {
    while cx.update(|cx| settings::store::saves_pending(cx)) {
        cx.background_executor().timer(POLL).await;
    }
}

fn import_theme(path: &Path, cx: &mut AsyncApp) -> anyhow::Result<String> {
    Ok(cx.update(|cx| ThemeLibrary::import(cx, path))?)
}

/// Step 14: installs the catalog's first theme through the gallery's
/// install, then uninstalls it. Returns its slug.
async fn install_and_uninstall(cx: &mut AsyncApp) -> anyhow::Result<String> {
    cx.update(|cx| catalog::refresh(cx, true));
    let slug = loop {
        let state = cx.update(|cx| match catalog::state(cx) {
            CatalogState::Ready(index) => Some(index.themes.first().map(|e| e.slug.clone())),
            CatalogState::Offline => Some(None),
            CatalogState::Idle | CatalogState::Loading => None,
        });
        match state {
            Some(Some(slug)) => break slug,
            Some(None) => anyhow::bail!("the self-test catalog lists no theme"),
            None => cx.background_executor().timer(POLL).await,
        }
    };
    let install = cx.update(|cx| catalog::install(cx, &slug));
    install.await?;
    let listed = cx.update(|cx| ThemeLibrary::installed(cx).iter().any(|t| t.slug == slug));
    anyhow::ensure!(listed, "{slug} is not listed after its install");
    cx.update(|cx| ThemeLibrary::uninstall(cx, &slug))?;
    let listed = cx.update(|cx| ThemeLibrary::installed(cx).iter().any(|t| t.slug == slug));
    anyhow::ensure!(!listed, "{slug} is still listed after its uninstall");
    Ok(slug)
}

/// Part of step 7: splits tab `ix`, closes it, waits for its capture and
/// reopens it. Returns how many tabs came back (1; anything else fails).
async fn close_and_reopen_split(
    window: &WindowHandle<KimboWindow>,
    ix: usize,
    cx: &mut AsyncApp,
) -> anyhow::Result<usize> {
    window.update(cx, |root, window, cx| root.activate_tab(ix, window, cx))?;
    window.update(cx, |root, window, cx| {
        root.split(SplitDirection::Right, window, cx)
    })?;
    let panes = window.read_with(cx, |root, _| root.tabs().panes(ix).ids().len())?;
    anyhow::ensure!(panes == 2, "the split did not open a pane");
    // Earlier steps closed tabs too; this one goes on top of them once
    // their captures are done.
    while window.read_with(cx, |root, _| root.closed_captures_pending())? {
        cx.background_executor().timer(POLL).await;
    }
    let (before, closed_before) =
        window.read_with(cx, |root, _| (root.tabs().len(), root.closed_tab_count()))?;
    window.update(cx, |root, window, cx| root.close_tab(ix, window, cx))?;
    while window.read_with(cx, |root, _| {
        root.closed_captures_pending() || root.closed_tab_count() != closed_before + 1
    })? {
        cx.background_executor().timer(POLL).await;
    }
    window.update(cx, |root, window, cx| root.reopen_closed_tab(window, cx))?;
    let (tabs, panes, left) = window.read_with(cx, |root, _| {
        let tabs = root.tabs();
        let panes = (ix < tabs.len()).then(|| tabs.panes(ix).ids().len());
        (tabs.len(), panes, root.closed_tab_count())
    })?;
    anyhow::ensure!(
        tabs == before && panes == Some(2) && left == closed_before,
        "the reopen gave {tabs} tabs (was {before}), {panes:?} panes in tab {ix}, \
         {left} closed tabs left (was {closed_before})"
    );
    Ok(1)
}

/// Step 15: saves the session and every pane's scrollback as Quit does and
/// returns how many files the own `sessions/` then holds.
async fn save_scrollback(cx: &mut AsyncApp) -> anyhow::Result<usize> {
    cx.update(|cx| {
        crate::window::save_all_sessions(cx);
        SessionSaver::save_scrollback(cx, SaveReason::Quit);
    });
    while cx.update(|cx| SessionSaver::pending(cx)) {
        cx.background_executor().timer(POLL).await;
    }
    let files = cx.update(|cx| cx.global::<Startup>().data.list_own(SESSIONS_DIR))?;
    Ok(files.len())
}

/// Waits until tab `ix` has drawn a frame, drawing the window on purpose
/// when display frames do not come.
async fn wait_for_frame(
    window: &WindowHandle<KimboWindow>,
    ix: usize,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let mut nudge_at = Instant::now() + FRAME_NUDGE;
    loop {
        let frames = window.read_with(cx, |root, cx: &App| {
            root.tabs().view(ix).read(cx).frames_drawn()
        })?;
        if frames > 0 {
            return Ok(());
        }
        if Instant::now() >= nudge_at {
            nudge_at = Instant::now() + FRAME_NUDGE;
            let any: AnyWindowHandle = (*window).into();
            cx.update_window(any, |_, window, cx| {
                let arena = window.draw(cx);
                arena.clear(cx);
            })?;
        }
        cx.background_executor().timer(POLL).await;
    }
}

/// Types `bytes` into tab `ix`'s shell, as the user's input.
fn send(
    window: &WindowHandle<KimboWindow>,
    ix: usize,
    bytes: &[u8],
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let taken = window.update(cx, |root, _, cx| {
        root.tabs()
            .view(ix)
            .update(cx, |view, cx| view.send_input(bytes, cx))
    })?;
    anyhow::ensure!(taken, "tab {ix} refused the input");
    Ok(())
}

/// Waits until tab `ix`'s label passes `done` (a title command ran).
async fn wait_for_label(
    window: &WindowHandle<KimboWindow>,
    ix: usize,
    cx: &mut AsyncApp,
    done: impl Fn(&String) -> bool,
) -> anyhow::Result<String> {
    loop {
        let label = window.read_with(cx, |root, _| root.tabs().label(ix))?;
        if done(&label) {
            return Ok(label);
        }
        cx.background_executor().timer(POLL).await;
    }
}

/// The theme step: the installed theme after the one in use (wrapping),
/// made the configured theme through the settings, as the palette's
/// Themes mode does. Returns the slug the look then draws.
fn switch_to_next_theme(cx: &mut App) -> String {
    let current = crate::look::current(cx).theme.slug.clone();
    let slugs: Vec<String> = ThemeLibrary::installed(cx)
        .iter()
        .map(|t| t.slug.clone())
        .collect();
    if let Some(next) = slugs
        .iter()
        .position(|s| *s == current)
        .map_or(slugs.first(), |i| slugs.get((i + 1) % slugs.len()))
        .cloned()
    {
        settings::update(cx, |s| s.config.theme.name = next);
    }
    crate::look::current(cx).theme.slug.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_args_only_with_self_test() {
        assert_eq!(parse_args(true, &strings(&[])), None);
        assert_eq!(parse_args(true, &strings(&["--bench", "idle1"])), None);
        assert_eq!(
            parse_args(true, &strings(&["--self-test", "/o.json"])),
            Some(Ok(SelfTestArgs {
                out: "/o.json".into(),
                theme: None,
                catalog: None,
                claude: None
            }))
        );
        assert_eq!(
            parse_args(
                true,
                &strings(&["--self-test", "/o.json", "--self-test-theme", "/t.json"])
            ),
            Some(Ok(SelfTestArgs {
                out: "/o.json".into(),
                theme: Some("/t.json".into()),
                catalog: None,
                claude: None
            }))
        );
        assert_eq!(
            parse_args(
                true,
                &strings(&["--self-test", "/o.json", "--self-test-catalog", "/c"])
            ),
            Some(Ok(SelfTestArgs {
                out: "/o.json".into(),
                theme: None,
                catalog: Some("/c".into()),
                claude: None
            }))
        );
        assert!(matches!(
            parse_args(true, &strings(&["--self-test-catalog", "/c"])),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_args(true, &strings(&["--self-test"])),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_args(true, &strings(&["--self-test", "/o", "--bench", "x"])),
            Some(Err(_))
        ));
    }

    #[test]
    fn self_test_is_refused_unless_enabled() {
        assert_eq!(parse_args(false, &strings(&[])), None);
        assert_eq!(parse_args(false, &strings(&["--bench", "idle1"])), None);
        for args in [
            &["--self-test", "/o.json"][..],
            &["--self-test-catalog", "/c"][..],
            &["--self-test-theme", "/t.json"][..],
        ] {
            match parse_args(false, &strings(args)) {
                Some(Err(message)) => {
                    assert!(message.contains("KIMBO_NEXT_SELF_TEST=1"), "{message}")
                }
                other => panic!("expected a refusal of {args:?}, got {other:?}"),
            }
        }
    }
}
