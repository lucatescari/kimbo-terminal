//! Kimbo's terminal engine boundary.
//!
//! The app talks to a terminal emulator only through [`TerminalEngine`]:
//! it feeds PTY output in, reads rows and the cursor back for drawing, takes
//! the replies and events the program caused, and encodes the user's keys,
//! pastes and mouse into bytes for the PTY. [`KimboVtEngine`] is Kimbo's own
//! engine (`crates/kimbo-vt`); the alacritty_terminal adapter
//! (`AlacrittyEngine`, behind the `engine-alacritty` feature) is the safety
//! net, and both must pass [`conformance`]. [`EngineKind`] picks one.
//!
//! The row types are kimbo-vt's ([`RenderRow`], [`RenderCell`]), re-exported
//! here so every engine fills the same buffer. Everything else in this
//! module is Kimbo's own and carries no engine specific meaning beyond what
//! [`EngineCaps`] says an engine supports.

#[cfg(feature = "engine-alacritty")]
mod alacritty;
#[doc(hidden)]
pub mod conformance;
pub mod keys;
mod kimbo;
pub mod mouse;

#[cfg(feature = "engine-alacritty")]
pub use alacritty::{AlacrittyEngine, MIN_LINK_PRUNE};
pub use keys::{
    encode_key_legacy, encode_key_with, encode_paste_with, KeyCode, KeyInput, KeyMods,
    LegacyKeyModes, OptionAsAlt, CTRL_BRACKET_BYTES, SHIFT_ENTER_BYTES,
};
pub use kimbo::KimboVtEngine;
pub use kimbo_vt::input::{MouseFormat, MouseTracking};
pub use kimbo_vt::{
    CellText, CellWidth, Color, RenderCell, RenderRow, Rgb, RowId, Style, StyleFlags, Underline,
};
pub use mouse::encode_mouse_with;

/// Which engine a pane runs. kimbo-vt unless the app was built with the
/// `engine-alacritty` feature and started with `KIMBO_NEXT_ENGINE=alacritty`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EngineKind {
    #[default]
    KimboVt,
    /// The alacritty_terminal safety net. Only with the `engine-alacritty`
    /// feature: without it [`EngineKind::from_env_value`] never returns it.
    Alacritty,
}

impl EngineKind {
    /// The environment variable that picks the engine at startup.
    pub const ENV: &'static str = "KIMBO_NEXT_ENGINE";

    /// The engine `KIMBO_NEXT_ENGINE` asks for.
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var(Self::ENV).ok().as_deref())
    }

    /// The engine a `KIMBO_NEXT_ENGINE` value asks for: `alacritty` picks
    /// the safety net when it is built in; anything else, or no value,
    /// picks kimbo-vt (with a warning for a value it does not know or an
    /// engine not built in).
    pub fn from_env_value(value: Option<&str>) -> Self {
        match value {
            None | Some("" | "kimbo-vt") => EngineKind::KimboVt,
            Some("alacritty") if cfg!(feature = "engine-alacritty") => EngineKind::Alacritty,
            Some(other) => {
                log::warn!(
                    "{}={other}: not an engine this build has, using kimbo-vt",
                    Self::ENV
                );
                EngineKind::KimboVt
            }
        }
    }

    /// A new engine of this kind: `cols` x `rows`, keeping
    /// `scrollback_lines` of history, with the built-in dark theme.
    pub fn create(self, cols: u16, rows: u16, scrollback_lines: usize) -> Box<dyn TerminalEngine> {
        match self {
            #[cfg(feature = "engine-alacritty")]
            EngineKind::Alacritty => Box::new(AlacrittyEngine::new(cols, rows, scrollback_lines)),
            _ => Box::new(KimboVtEngine::new(cols, rows, scrollback_lines)),
        }
    }
}

/// What changed since the last [`TerminalEngine::take_damage`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineDamage {
    /// Redraw everything (scrolling, a resize, the first frame).
    Full,
    /// Active rows to redraw, top to bottom.
    Rows(Vec<u16>),
}

/// The cursor shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// The cursor as the renderer draws it, in active-area cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EngineCursor {
    pub x: u16,
    pub y: u16,
    pub visible: bool,
    pub shape: CursorShape,
    pub blinking: bool,
}

/// Which clipboard a program wrote (OSC 52).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardKind {
    Standard,
    Selection,
    Primary,
}

/// Something the program did that the app acts on. Replies to the program
/// never show up here: engines buffer those for
/// [`TerminalEngine::take_pty_output`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// The window title was set (OSC 0 and 2).
    Title(String),
    /// The shell reported its working directory (OSC 7), usually a
    /// `file://host/path` URL, unchecked. Only engines with
    /// [`EngineCaps::cwd_osc7`] raise it.
    Cwd(String),
    /// BEL.
    Bell,
    /// The program wrote a clipboard (OSC 52). Empty data clears it.
    Clipboard { kind: ClipboardKind, data: Vec<u8> },
    /// A desktop notification (OSC 9, OSC 777).
    Notification { title: String, body: String },
    /// The palette or a dynamic colour changed.
    ColorsChanged,
    /// A synchronized output hold began or ended. Read
    /// [`TerminalEngine::synchronized`] after every feed as the truth; the
    /// events do not always pair up.
    RenderHold(bool),
}

/// What an engine supports beyond the common contract. The conformance
/// suite skips exactly the checks these turn off, and says so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EngineCaps {
    /// [`RenderRow::id`] follows a row as it scrolls into history.
    pub row_ids: bool,
    /// The engine tracks OSC 133 prompt marks.
    pub prompt_marks: bool,
    /// OSC 7 raises [`EngineEvent::Cwd`].
    pub cwd_osc7: bool,
    /// [`TerminalEngine::hibernate`] compresses history.
    pub compression: bool,
}

/// The theme colours an engine answers colour queries with (OSC 4, 10, 11,
/// 12) and resolves `Color::Default` and palette indices against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineColors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// ANSI 0 to 15: the eight normal colours, then the eight bright ones.
    pub ansi: [Rgb; 16],
    /// The theme is dark (colour scheme reports, mode 2031).
    pub dark: bool,
}

impl EngineColors {
    /// The terminal colours of a resolved theme. A hex value that does not
    /// parse falls back to the built-in dark theme's colour for that slot,
    /// so a broken theme still gives a readable terminal.
    pub fn from_theme(theme: &kimbo_config::JsonResolvedTheme) -> Self {
        let fallback = Self::builtin_dark();
        Self::parse(theme, &fallback)
    }

    fn builtin_dark() -> Self {
        let theme = kimbo_config::JsonTheme::builtin("kimbo-dark")
            .expect("kimbo-dark is a built-in theme")
            .resolve();
        // The built-in theme's own hex values parse; plain black and white
        // stand in should that ever change.
        let black = Rgb::new(0, 0, 0);
        let white = Rgb::new(0xff, 0xff, 0xff);
        let base = EngineColors {
            foreground: white,
            background: black,
            cursor: white,
            ansi: [white; 16],
            dark: true,
        };
        Self::parse(&theme, &base)
    }

    fn parse(theme: &kimbo_config::JsonResolvedTheme, fallback: &EngineColors) -> Self {
        let hex = |s: &str, or: Rgb| {
            kimbo_config::theme::parse_hex(s)
                .map(|(r, g, b)| Rgb::new(r, g, b))
                .unwrap_or(or)
        };
        let names = [
            &theme.ansi_black,
            &theme.ansi_red,
            &theme.ansi_green,
            &theme.ansi_yellow,
            &theme.ansi_blue,
            &theme.ansi_magenta,
            &theme.ansi_cyan,
            &theme.ansi_white,
            &theme.ansi_bright_black,
            &theme.ansi_bright_red,
            &theme.ansi_bright_green,
            &theme.ansi_bright_yellow,
            &theme.ansi_bright_blue,
            &theme.ansi_bright_magenta,
            &theme.ansi_bright_cyan,
            &theme.ansi_bright_white,
        ];
        let mut ansi = fallback.ansi;
        for (slot, name) in ansi.iter_mut().zip(names) {
            *slot = hex(name, *slot);
        }
        EngineColors {
            foreground: hex(&theme.foreground, fallback.foreground),
            background: hex(&theme.background, fallback.background),
            cursor: hex(&theme.cursor, fallback.cursor),
            ansi,
            dark: !theme.theme_type.eq_ignore_ascii_case("light"),
        }
    }
}

impl Default for EngineColors {
    /// The built-in `kimbo-dark` theme.
    fn default() -> Self {
        Self::builtin_dark()
    }
}

/// The colours in effect: what [`TerminalEngine::colors`] returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineResolvedColors {
    /// `Color::Default` as a foreground (OSC 10 or the theme's).
    pub foreground: Rgb,
    /// `Color::Default` as a background (OSC 11 or the theme's).
    pub background: Rgb,
    /// The cursor (OSC 12 or the theme's).
    pub cursor: Rgb,
    /// `Color::Palette(n)`: the theme's 16 ANSI colours, then xterm's
    /// 6x6x6 cube and greyscale ramp, with any OSC 4 changes.
    pub palette: [Rgb; 256],
}

/// What the mouse did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseAction {
    #[default]
    Press,
    Release,
    Motion,
}

/// A mouse button or a scroll wheel direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

/// A mouse event for the program, as the view hands it over. The view owns
/// the policy around it (Shift bypasses reporting, motion only on a cell
/// change); the engine only encodes what the program's mouse mode asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MouseInput {
    pub action: MouseAction,
    /// The button pressed or released, or held during motion; `None` for
    /// motion with no button held.
    pub button: Option<MouseButton>,
    pub mods: KeyMods,
    /// Position in pixels from the top left of the grid (padding already
    /// taken off). It may lie outside the grid during a drag.
    pub x: f32,
    pub y: f32,
    /// A button is held, counting this event's own press.
    pub any_button_pressed: bool,
}

/// A terminal emulator as the app uses it. Implementations share nothing
/// between instances.
///
/// The app's duties: drain [`Self::take_pty_output`] into the PTY after
/// every call, not only after [`Self::feed`], since other calls make
/// replies too ([`Self::resize`] sends the mode 2048 size report,
/// [`Self::set_theme_colors`] the mode 2031 colour scheme report, and an
/// engine may finish a timed out synchronized update inside a read); drain
/// [`Self::drain_events`] after every [`Self::feed`] (engines buffer both
/// without a cap, because dropping a reply would break the program that
/// asked); and call [`Self::set_theme_colors`] and [`Self::resize`] with
/// the real cell size before the first PTY read. `Pane` does the draining
/// for every lock of its engine.
pub trait TerminalEngine: Send {
    /// Process program output. Input may be split anywhere.
    fn feed(&mut self, bytes: &[u8]);
    /// Change the grid size and the cell size in pixels (size reports).
    /// Call it on a font change too.
    fn resize(&mut self, cols: u16, rows: u16, cell_px: (u16, u16));
    /// `(cols, rows)`.
    fn size(&self) -> (u16, u16);
    /// What changed since the last call.
    fn take_damage(&mut self) -> EngineDamage;
    /// Read row `y` into `out`: `0` is the top of the screen, negative rows
    /// are history (`-1` the newest). `false` leaves `out` as it was, for a
    /// row outside history and screen.
    ///
    /// Cell colours are unresolved (`Color::Default`, palette index or
    /// direct): resolve them with [`Self::colors`].
    /// [`RenderCell::hyperlink`] ids are engine specific: they name one link
    /// within this engine only (kimbo-vt keeps them per screen), mean
    /// nothing to another engine, and an engine without link support fills
    /// `None`. Compare them only with ids read from the same engine.
    fn read_row(&self, y: isize, out: &mut RenderRow) -> bool;
    /// Rows of history above the screen.
    fn history_len(&self) -> usize;
    fn cursor(&self) -> EngineCursor;
    /// Bytes to write back to the program (query replies).
    fn take_pty_output(&mut self) -> Vec<u8>;
    /// Append the events raised since the last call, oldest first.
    fn drain_events(&mut self, out: &mut Vec<EngineEvent>);
    /// A synchronized output hold (mode 2026) is in progress.
    fn synchronized(&self) -> bool;
    /// End the synchronized output hold in progress: the renderer's
    /// timeout (1 s, Ghostty's `sync_reset_ms`) ran out. What the program
    /// wrote during the hold is on the grid afterwards, and its next
    /// `CSI ? 2026 h` begins a new hold. Raises no `RenderHold(false)`:
    /// the caller is the renderer, which knows.
    fn end_synchronized(&mut self);
    /// Append the bytes for a key press. Returns whether it wrote any.
    fn encode_key(&self, key: &KeyInput, out: &mut Vec<u8>) -> bool;
    /// Append a paste, bracketed when the program asked for it.
    fn encode_paste(&self, text: &str, out: &mut Vec<u8>);
    /// Append a mouse report, if the program's mouse mode asks for this
    /// event. Returns whether it wrote any.
    fn encode_mouse(&self, ev: &MouseInput, out: &mut Vec<u8>) -> bool;
    /// The mouse tracking mode and report format the program set. The
    /// view forgets its motion dedup cell when this changes.
    fn mouse_mode(&self) -> (MouseTracking, MouseFormat);
    /// The wheel should send arrow keys: the alternate screen is active
    /// and the program left alternate scroll (mode 1007, on by default)
    /// on. Consulted only when no mouse mode takes the wheel (xterm's
    /// `alternateScroll`, as Ghostty does).
    fn alternate_scroll(&self) -> bool;
    /// The theme's default colours and ANSI palette.
    ///
    /// A theme change replaces the defaults only: a colour the program set
    /// (OSC 4 palette entry, OSC 10 foreground, 11 background, 12 cursor)
    /// stays in effect until the program resets it (OSC 104, 110, 111,
    /// 112), as in xterm and Ghostty. Every engine must keep this; the
    /// conformance check `colors_follow_theme_then_program` enforces it.
    fn set_theme_colors(&mut self, colors: &EngineColors);
    /// The colours in effect, to resolve cell colours with: the theme's
    /// unless a program changed them (OSC 4, 10, 11, 12). Re-read after
    /// [`EngineEvent::ColorsChanged`].
    fn colors(&self) -> EngineResolvedColors;
    /// The pane can be seen (not a hidden tab, not minimised).
    fn set_visible(&mut self, visible: bool);
    /// Shrink a hidden, idle pane. Returns the bytes saved (0 for an
    /// engine without [`EngineCaps::compression`]).
    fn hibernate(&mut self) -> usize;
    /// Bytes the grid and its history hold.
    fn memory_bytes(&self) -> usize;
    fn capabilities(&self) -> EngineCaps;
}
