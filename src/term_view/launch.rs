//! What a terminal starts with: how its shell is launched and the options
//! every view follows.

use crate::engine::{CursorShape, EngineColors, OptionAsAlt};
use crate::look::cell_font::CellMetrics;
use crate::look::fonts::installed_families;
use crate::look::Look;
use crate::pane::{Pane, PaneOptions};
use gpui::{App, Global, Window};
use kimbo_config::look::TerminalFont;

/// How a new window starts its terminal: the pane options (shell, size,
/// scrollback) and the font. Without this gpui global a window runs the
/// user's login shell with the default font. Tests install one that runs
/// `/bin/sh` with an empty `ENV` and a temporary `HOME`.
#[derive(Clone, Debug)]
pub struct TerminalLaunch {
    pub pane: PaneOptions,
    /// `None`: the font of the current [`Look`].
    pub font: Option<TerminalFont>,
    /// The grid follows the window's content area (the default). Off, the
    /// pane keeps `pane.cols` x `pane.rows`: for tests that draw a fixed
    /// grid.
    pub fit_to_window: bool,
}

impl Default for TerminalLaunch {
    fn default() -> Self {
        TerminalLaunch {
            pane: PaneOptions::default(),
            font: None,
            fit_to_window: true,
        }
    }
}

impl Global for TerminalLaunch {}

/// How every terminal draws and keeps its grid: the cursor, history,
/// ligatures, whether ANSI black is drawn as the transparent default
/// background, and whether prompt jumps work. One gpui global; each window pushes a change to every view
/// it holds ([`TerminalView::set_options`]), hidden tabs too.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalOptions {
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub scrollback_lines: usize,
    pub ligatures: bool,
    pub transparent_black: bool,
    /// Prompt jumps (⌘⇧↑, ⌘⇧↓) work: the Kimbo page's shell integration.
    pub shell_integration: bool,
    /// Whether Option sends Alt or types characters.
    pub option_as_alt: OptionAsAlt,
    /// Ask before a paste that presses Return in the program.
    pub confirm_paste: bool,
}

impl TerminalOptions {
    /// The options `settings` give.
    pub fn from_settings(settings: &crate::settings::model::Settings) -> Self {
        TerminalOptions {
            cursor_shape: match settings.config.cursor.style.as_str() {
                "underline" => CursorShape::Underline,
                "bar" => CursorShape::Bar,
                _ => CursorShape::Block,
            },
            cursor_blink: settings.config.cursor.blink,
            scrollback_lines: settings.config.scrollback.lines,
            ligatures: settings.config.font.ligatures,
            transparent_black: settings.prefs.transparent_black_bg,
            shell_integration: settings.config.kimbo.shell_integration,
            option_as_alt: if settings.prefs.option_as_alt {
                OptionAsAlt::Both
            } else {
                OptionAsAlt::None
            },
            confirm_paste: settings.prefs.confirm_paste,
        }
    }
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self::from_settings(&crate::settings::model::Settings::defaults())
    }
}

impl Global for TerminalOptions {}

/// Opens a pane for a new tab or split from the [`TerminalLaunch`] global (or the
/// defaults), with its cell size measured for `window`, in `cwd` when given
/// (else the launch's folder). Returns the pane, its font (the launch's,
/// else `look`'s) and the shell the launch names (`None`: `$SHELL`).
///
/// The engine gets `look`'s terminal colours before the pane starts reading
/// the PTY, so a program that asks for them at once (OSC 10, 11) is
/// answered with the theme's, not the engine's defaults.
///
/// `grid` is the size the pane starts at (`None`: the launch's). A split
/// passes the grid its half will hold, so the shell starts at that size
/// rather than being resized on the first frame. `command`: an argv the
/// shell runs first, single-quoted for `sh -c` by `kimbo_terminal` (a
/// Claude branch's `claude --resume <id>`), the shell taking over once it
/// exits.
pub(crate) fn spawn_pane_with(
    window: &Window,
    look: &Look,
    cx: &App,
    cwd: Option<std::path::PathBuf>,
    grid: Option<(u16, u16)>,
    command: Option<Vec<String>>,
) -> anyhow::Result<(Pane, TerminalFont, Option<String>)> {
    spawn_pane_preloaded(window, look, cx, cwd, grid, None, command)
}

/// [`spawn_pane_with`], the engine fed `preload` before the shell starts
/// ([`PaneOptions::preload`]).
pub(crate) fn spawn_pane_preloaded(
    window: &Window,
    look: &Look,
    cx: &App,
    cwd: Option<std::path::PathBuf>,
    grid: Option<(u16, u16)>,
    preload: Option<Vec<u8>>,
    command: Option<Vec<String>>,
) -> anyhow::Result<(Pane, TerminalFont, Option<String>)> {
    let launch = cx
        .try_global::<TerminalLaunch>()
        .cloned()
        .unwrap_or_default();
    let font = launch.font.unwrap_or_else(|| look.font.clone());
    let metrics = CellMetrics::measure(
        window.text_system(),
        &installed_families(cx),
        &font,
        window.scale_factor(),
    );
    let mut options = launch.pane;
    options.cell_px = metrics.cell_px();
    if cwd.is_some() {
        options.cwd = cwd;
    }
    if let Some((cols, rows)) = grid {
        options.cols = cols.max(1);
        options.rows = rows.max(1);
    }
    options.preload = preload;
    if command.is_some() {
        options.command = command;
        options.command_interactive = true;
    }
    let shell = options.shell.clone();
    let mut engine = options.create_engine();
    engine.set_theme_colors(&EngineColors::from_tokens(look.tokens(), look.base()));
    let pane = Pane::spawn(engine, options)?;
    Ok((pane, font, shell))
}
