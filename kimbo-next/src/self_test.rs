//! `KIMBO_NEXT_SELF_TEST=1 kimbo-next --self-test <out.json> [--self-test-theme <file.json>]`: the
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
//! 4. With `--self-test-theme`, import that theme file.
//! 5. Live folder: `cd ..` in the first tab and wait for its new title.
//! 6. Bring the first tab to the front and press ⌘T (the `NewTab`
//!    action): the new tab reports its folder, then closes.
//! 7. End the third tab's shell (`exit`): its tab stays open (ruling
//!    P1-6, as today's app). Close it (`close_tab`, what ⌘⇧W runs), then
//!    bring the first tab to the front. Both save the session; the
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
//!     reload applied it. Then flush the settings and quit.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp, WindowHandle};

use crate::settings;
use crate::startup::Startup;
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
}

/// The env var that must be `1` for `--self-test` to run.
pub const ENABLE_VAR: &str = "KIMBO_NEXT_SELF_TEST";

/// Whether [`ENABLE_VAR`] is set to `1` in this process.
pub fn enabled_by_env() -> bool {
    std::env::var(ENABLE_VAR).is_ok_and(|v| v == "1")
}

/// `None` when `--self-test` is absent (the app or the bench). The self-test
/// drives the app by itself and writes files, so a shipped binary refuses it
/// unless `enabled` ([`enabled_by_env`]).
pub fn parse_args(enabled: bool, args: &[String]) -> Option<Result<SelfTestArgs, String>> {
    if !args.iter().any(|a| a == "--self-test") {
        return None;
    }
    if !enabled {
        return Some(Err(format!(
            "--self-test is for the test suite and needs {ENABLE_VAR}=1"
        )));
    }
    let mut out = None;
    let mut theme = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let slot = match flag.as_str() {
            "--self-test" => &mut out,
            "--self-test-theme" => &mut theme,
            other => return Some(Err(format!("unknown argument with --self-test: {other}"))),
        };
        match it.next() {
            Some(value) if !value.starts_with("--") => *slot = Some(PathBuf::from(value)),
            _ => return Some(Err(format!("{flag} needs a file"))),
        }
    }
    let out = out.expect("--self-test is present");
    Some(Ok(SelfTestArgs { out, theme }))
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
        cx.spawn(
            async move |cx: &mut AsyncApp| match drive(&args, cx).await {
                Ok(report) => {
                    let written = serde_json::to_vec_pretty(&report.to_json())
                        .map_err(anyhow::Error::from)
                        .and_then(|bytes| Ok(std::fs::write(&args.out, bytes)?));
                    if let Err(error) = written {
                        eprintln!(
                            "kimbo-next: self-test: could not write {}: {error:#}",
                            args.out.display()
                        );
                        std::process::exit(1);
                    }
                    cx.update(|cx| cx.quit());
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

    let settings = drive_settings(&window, cx).await?;

    Ok(Report {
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
    Ok(cx.update(|cx| cx.global::<Startup>().data.import_theme(path))?)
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
                theme: None
            }))
        );
        assert_eq!(
            parse_args(
                true,
                &strings(&["--self-test", "/o.json", "--self-test-theme", "/t.json"])
            ),
            Some(Ok(SelfTestArgs {
                out: "/o.json".into(),
                theme: Some("/t.json".into())
            }))
        );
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
        let refused = parse_args(false, &strings(&["--self-test", "/o.json"]));
        match refused {
            Some(Err(message)) => assert!(message.contains("KIMBO_NEXT_SELF_TEST=1"), "{message}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}
