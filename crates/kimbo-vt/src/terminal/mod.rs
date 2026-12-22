// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! The terminal: a screen, a cursor and the operations escape sequences
//! perform on them.
//!
//! [`Terminal`] is the engine's public API. It owns a [`Parser`] and a
//! [`Core`]; [`Terminal::feed`] runs the parser with the core as its sink
//! (the dispatch lives in [`crate::stream`]).
//!
//! Coordinates: the cursor is always inside the grid (`x < cols`,
//! `y < rows`). Every operation clamps its arguments to the grid before it
//! touches storage, which panics on out-of-range indices. Ranges passed to
//! storage are clamped the same way, so one rule holds at this boundary:
//! clamp first, never rely on storage to clamp.
//!
//! Every edit that could split a two-column character clears the orphaned
//! half as Ghostty does.
//!
//! Layout: `cursor` (movement, tab stops and saved state), `edit` (erase,
//! insert, delete), `scroll` (regions, index, scrolling), `screen` (the two
//! screens, mode effects, resets), `modes`, `charsets` and `tabstops` (their
//! data), `sgr` (the SGR walk), `palette` and `osc_color` (colours and their
//! OSCs), `print` (printing, widths and clusters), this file (resize,
//! damage, snapshots). Resize and reflow of the grid live in
//! `storage::reflow`. The rest: `osc`, `dcs` and `kitty` (those protocols),
//! `reports` (query replies), `input` (input state), `terminfo` and
//! `x11_colors` (lookup tables).

mod charsets;
mod cursor;
mod dcs;
mod edit;
mod input;
mod kitty;
mod modes;
mod osc;
mod osc_color;
pub mod palette;
mod print;
pub(crate) mod reports;
mod screen;
mod scroll;
pub(crate) mod sgr;
mod tabstops;
mod terminfo;
mod x11_colors;

#[cfg(test)]
mod kitty_tests;
#[cfg(test)]
mod mode_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod unicode_tests;

pub use cursor::{CursorState, CursorStyle};
pub use input::PromptClickMove;
pub use modes::{mode_from_int, Mode, Modes};
pub use osc::MAX_IMAGE_PARTS;
pub use palette::{Palette, Rgb};
pub use reports::{ColorScheme, DeviceAttributes, StatusDisplay, SYNC_OUTPUT_TIMEOUT};

pub(crate) use charsets::{ActiveSlot, Charset, Slot};
pub(crate) use cursor::ProtectedMode;
use cursor::TABSTOP_INTERVAL;
use screen::Screen;
use scroll::Region;
use tabstops::Tabstops;

use crate::dump::{DumpCell, DumpRow, GridDump};
use crate::event::{Event, MouseShape};
use crate::kitty::FILE_BYTES_PER_FEED;
use crate::osc::{Click, ClickEvents, Redraw};
use crate::parser::Parser;
use crate::storage::cell::{CellContent, SemanticContent, Wide};
use crate::storage::page::Hyperlink;
use crate::storage::row::{RowId, RowRef};

/// Row ids of the alternate screen start here, the primary's at 0, so an
/// id names a row of one screen (see [`crate::links`]).
pub(crate) const ALT_FIRST_ID: RowId = RowId(1 << 63);

/// How a click at the shell prompt may move the cursor (Ghostty's
/// `SemanticClick`), from the last OSC 133 `A` or `N` that said: the
/// `click_events=` option wins over `cl=`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PromptClick {
    /// Clicks do not move the cursor.
    #[default]
    None,
    /// The shell takes mouse click reports (`click_events=1` or `2`).
    ClickEvents(ClickEvents),
    /// The terminal may send cursor keys (`cl=`).
    Cl(Click),
}

/// Terminal settings that are fixed at creation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Lines of history kept above the screen.
    pub scrollback_lines: usize,
    /// How the width of a grapheme cluster is found (Ghostty's
    /// `grapheme-width-method`). The default, as in Ghostty, is
    /// [`GraphemeWidthMethod::Unicode`].
    pub grapheme_width_method: GraphemeWidthMethod,
    /// Whether the shell redraws its prompt after a resize, so the engine
    /// clears an OSC 133 prompt the cursor is at before the shell draws it
    /// again (Ghostty's `flags.shell_redraws_prompt`). A shell overrides it
    /// with OSC 133 `A;redraw=`. The default is [`Redraw::False`], as in
    /// libghostty-vt, whose embedders may not install a shell integration
    /// that redraws; the Ghostty app, which does, starts with
    /// [`Redraw::True`]. As in Ghostty, a reset (RIS) sets it to
    /// [`Redraw::True`] whatever this says.
    pub shell_redraws_prompt: Redraw,
    /// What ENQ (0x05) answers (Ghostty's `enquiry` effect). The default is
    /// empty, as with Ghostty, so ENQ gets no reply. An answerback of 256
    /// bytes or more is never sent, as in Ghostty.
    pub answerback: Vec<u8>,
    /// The XTVERSION name and version. `None` answers `kimbo-vt <version>`
    /// (a recorded difference from libghostty's `libghostty`).
    pub xtversion: Option<String>,
    /// DA1, DA2 and DA3 (Ghostty's `device_attributes` effect and its
    /// defaults).
    pub device_attributes: DeviceAttributes,
    /// Answer `CSI 21 t` with the window title (Ghostty's `title_report`,
    /// off by default: a program that sets a title and reads it back can
    /// inject input).
    pub title_report: bool,
    /// Kitty graphics may read image files the program names (`t=f`,
    /// `t=t`), as the Ghostty app allows; off by default, as in
    /// libghostty-vt, whose embedders may not want file reads.
    pub kitty_graphics_files: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            scrollback_lines: 10_000,
            grapheme_width_method: GraphemeWidthMethod::Unicode,
            shell_redraws_prompt: Redraw::False,
            answerback: Vec::new(),
            xtversion: None,
            device_attributes: DeviceAttributes::default(),
            title_report: false,
            kitty_graphics_files: false,
        }
    }
}

/// How the width of a grapheme cluster is found, Ghostty's
/// `grapheme-width-method`. It sets the default of mode 2027 (grapheme
/// clustering), which a program may still change; a reset (RIS) returns to
/// this default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GraphemeWidthMethod {
    /// Mode 2027 on: codepoints that form one grapheme cluster share a
    /// cell, and the cluster's width follows the Unicode rules (an emoji
    /// sequence is one wide cell, VS16 widens, VS15 narrows).
    #[default]
    Unicode,
    /// Mode 2027 off: every codepoint with a width takes its own cells, and
    /// zero-width codepoints attach to the cell before them (wcwidth-style).
    Legacy,
}

/// What changed on screen since the last [`Terminal::take_damage`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Damage {
    /// Redraw everything: rows moved (scrolling), the size changed, or
    /// nothing has been drawn yet.
    Full,
    /// Active rows to redraw, top to bottom.
    Rows(Vec<u16>),
}

/// A terminal emulator: feed it program output, read back the grid.
///
/// Instances share nothing; each owns its parser, screen and buffers.
pub struct Terminal {
    parser: Parser,
    pub(crate) core: Core,
}

impl std::fmt::Debug for Terminal {
    /// The size and screen only: the grid is far too large to print.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("size", &self.size())
            .field("alt_screen", &self.alt_screen_active())
            .finish_non_exhaustive()
    }
}

impl Terminal {
    /// A blank terminal of `cols` x `rows`. A zero dimension is taken as 1.
    pub fn new(cols: u16, rows: u16, config: Config) -> Self {
        Terminal {
            parser: Parser::new(),
            core: Core::new(cols, rows, config),
        }
    }

    /// Process program output. Input may be split anywhere, even inside an
    /// escape sequence or a UTF-8 character.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.refill_file_bytes();
        self.parser.advance(bytes, &mut self.core);
        self.core.prune_links();
    }

    /// Lets image files a program names (kitty graphics `t=f`, `t=t`) give
    /// [`FILE_BYTES_PER_FEED`] bytes again. [`Terminal::feed`] does so
    /// itself; a caller of [`Terminal::feed_pausing`] does it once for each
    /// read of program output, however many calls that takes.
    pub fn refill_file_bytes(&mut self) {
        self.core.kitty_file_bytes = FILE_BYTES_PER_FEED;
    }

    /// Change the size. A zero dimension is ignored, as Ghostty rejects it.
    /// Soft-wrapped lines of the primary screen are reflowed to the new
    /// width while wraparound is on; the cursor follows its text (see
    /// `storage::reflow`).
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cell = self.core.reports.cell_px;
        self.core.resize(cols, rows, Some(cell));
    }

    /// Resize like [`Terminal::resize`], and tell the engine the size of a
    /// cell in pixels, which size reports and the pixel size of the grid
    /// use. Ghostty's `Terminal.resize` takes the same optional cell size;
    /// the C API of libghostty-vt always passes one.
    pub fn resize_with_cell_size(
        &mut self,
        cols: u16,
        rows: u16,
        cell_width: u32,
        cell_height: u32,
    ) {
        self.core
            .resize(cols, rows, Some((cell_width, cell_height)));
    }

    /// Set the size of a cell in pixels (the font's cell, scaled for the
    /// display). Ghostty reads it from its embedder when a program asks
    /// (`CSI 14 t`, `CSI 16 t`, mode 2048); here the embedder says it once
    /// at startup. Until it is set, size reports say 0 pixels. When the font
    /// changes, call [`Terminal::resize_with_cell_size`] instead: like
    /// Ghostty's `Handler.resize` it also sends the mode 2048 report to a
    /// program that asked for it, which this setter does not.
    pub fn set_cell_pixel_size(&mut self, width: u16, height: u16) {
        self.core
            .set_pixel_size((u32::from(width), u32::from(height)));
    }

    /// The size of the grid in pixels, `(width, height)`: columns times the
    /// cell width and rows times the cell height, saturating (Ghostty's
    /// `width_px` and `height_px`).
    pub fn pixel_size(&self) -> (u32, u32) {
        (self.core.reports.width_px, self.core.reports.height_px)
    }

    /// Tell the engine the colour scheme of the app. Until it is set a
    /// `CSI ? 996 n` query is ignored, as in Ghostty without a
    /// `color_scheme` effect. When the scheme changes while the program has
    /// mode 2031 set, the program gets an unsolicited report. The first
    /// call counts as a change from "not set", so the embedder should call
    /// it before spawning the shell, or a program that already set mode 2031
    /// gets a report it did not ask for.
    pub fn set_color_scheme(&mut self, scheme: ColorScheme) {
        self.core.set_color_scheme(scheme);
    }

    /// The colour scheme set with [`Terminal::set_color_scheme`].
    pub fn color_scheme(&self) -> Option<ColorScheme> {
        self.core.reports.color_scheme
    }

    /// Tell the engine whether the terminal can be seen (not occluded or
    /// minimised). It starts visible. When it changes while the program has
    /// mode 2033 set, the program gets a report; `CSI ? 998 n` asks for it.
    pub fn set_visible(&mut self, visible: bool) {
        self.core.set_visible(visible);
    }

    /// Whether a synchronized output hold (mode 2026) is in progress. The
    /// renderer keeps showing the last frame while this is true; the engine
    /// keeps processing bytes, so the grid may already hold part of the
    /// frame being drawn. [`Event::RenderHold`] marks most transitions, but
    /// DECCOLM and [`Terminal::end_synchronized_output`] end a hold without
    /// one: read this after every feed. The renderer owns the safety
    /// timeout, [`SYNC_OUTPUT_TIMEOUT`].
    pub fn synchronized(&self) -> bool {
        self.core.modes.get(Mode::SynchronizedOutput)
    }

    /// Clear buffer (an app action such as Kimbo's Cmd+L, not an escape
    /// sequence), as xterm.js `Terminal.clear()`: the cursor's row becomes
    /// the top row of the active screen, its other rows and all its history
    /// are erased, and the cursor keeps its column. A no-op with the cursor
    /// on row 0 and no history. Damages the whole screen.
    pub fn clear_buffer(&mut self) {
        self.core.clear_buffer();
        self.core.prune_links();
    }

    /// End a synchronized output hold that ran out of time (Ghostty's
    /// `Termio.resetSynchronizedOutput`). The mode is reset without an event:
    /// the caller is the renderer, which knows.
    pub fn end_synchronized_output(&mut self) {
        self.core.modes.set(Mode::SynchronizedOutput, false);
    }

    /// The alternate screen is the active one (modes 47, 1047, 1049;
    /// Ghostty's `screens.active_key == .alternate`).
    pub fn alt_screen_active(&self) -> bool {
        self.core.alt_active
    }

    /// The active status display (DECSASD). While it is the status line,
    /// printing is dropped, as Ghostty drops it.
    pub fn status_display(&self) -> StatusDisplay {
        self.core.reports.status_display
    }

    /// Events raised since the last call, oldest first.
    pub fn drain_events(&mut self) -> std::vec::Drain<'_, Event> {
        self.core.events.drain(..)
    }

    /// Bytes the terminal must write back to the program (query replies).
    pub fn take_pty_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.core.pty_out)
    }

    pub fn cursor(&self) -> CursorState {
        self.core.cursor_state()
    }

    /// The grid's size as `(cols, rows)`: what it was created or resized
    /// to, or what DECCOLM (mode 3) set.
    pub fn size(&self) -> (u16, u16) {
        (self.core.cols(), self.core.rows())
    }

    /// The cursor shape and blink a program gets until it sends DECSCUSR,
    /// and what `CSI 0 SP q`, DECSTR and RIS return to (Ghostty's
    /// `cursor-style` and `cursor-style-blink`). A new terminal starts
    /// with a steady block. A cursor the program set stays as it is.
    pub fn set_cursor_default(&mut self, style: CursorStyle, blinking: bool) {
        self.core.cursor_default = (style, blinking);
        if !self.core.cursor_by_program {
            self.core.reset_cursor_style();
        }
    }

    /// Change how many lines of history the primary screen keeps. A
    /// smaller limit drops the oldest history at once (the newest rows
    /// stay); a larger one keeps what is there. The alternate screen keeps
    /// none either way.
    pub fn set_scrollback_lines(&mut self, lines: usize) {
        let core = &mut self.core;
        let primary = if core.alt_active {
            core.other.as_mut()
        } else {
            Some(&mut core.screen)
        };
        if let Some(primary) = primary {
            primary.pages.set_scrollback_lines(lines);
        }
        // Rows of history went away: redraw from scratch.
        core.full_damage = true;
        core.prune_links();
    }

    /// The colour palette and the dynamic colours (OSC 4, 10, 11, 12).
    pub fn palette(&self) -> &Palette {
        &self.core.palette
    }

    /// Replace the default palette (a theme). Entries a program changed with
    /// OSC 4 keep their value; the others take the new default.
    pub fn set_default_palette(&mut self, colors: [Rgb; 256]) {
        self.core.palette.change_default(colors);
    }

    /// The default foreground colour, used while OSC 10 has not set one.
    pub fn set_default_foreground(&mut self, color: Option<Rgb>) {
        self.core.palette.foreground.default = color;
    }

    /// The default background colour, used while OSC 11 has not set one.
    pub fn set_default_background(&mut self, color: Option<Rgb>) {
        self.core.palette.background.default = color;
    }

    /// The default cursor colour, used while OSC 12 has not set one.
    pub fn set_default_cursor_color(&mut self, color: Option<Rgb>) {
        self.core.palette.cursor.default = color;
    }

    pub fn modes(&self) -> &Modes {
        &self.core.modes
    }

    /// The window title (OSC 0 and 2), empty until a program sets one.
    pub fn title(&self) -> &str {
        &self.core.title
    }

    /// The working directory the shell last reported (OSC 7, OSC 9;9,
    /// OSC 1337 `CurrentDir`), as it sent it: usually a `file://` URL.
    pub fn cwd(&self) -> Option<&str> {
        self.core.cwd.as_deref()
    }

    /// The mouse pointer shape a program asked for (OSC 22).
    pub fn mouse_shape(&self) -> MouseShape {
        self.core.mouse_shape
    }

    /// Whether the cursor is at a shell prompt or its input (Ghostty's
    /// `cursorIsAtPrompt`): never on the alternate screen; otherwise when
    /// the cursor's row is marked as a prompt or the cursor writes prompt
    /// or input.
    pub fn cursor_is_at_prompt(&self) -> bool {
        self.core.cursor_is_at_prompt()
    }

    /// What the cursor is writing, as OSC 133 marked it.
    pub fn cursor_semantic_content(&self) -> SemanticContent {
        self.core.screen.cursor.semantic_content
    }

    /// How a click at the prompt may move the cursor (OSC 133 options).
    pub fn prompt_click(&self) -> PromptClick {
        self.core.screen.prompt_click
    }

    /// The OSC 8 link on active cell `(x, y)` as stored, implicit id
    /// included, if any. Out-of-range coordinates have none. The app reads
    /// links with [`Terminal::hyperlink_at`], by row id, and the renderer
    /// with [`Terminal::read_row`]. For the ported Ghostty tests, which
    /// check implicit ids; not part of the API.
    #[doc(hidden)]
    pub fn active_hyperlink(&self, x: u16, y: u16) -> Option<&Hyperlink> {
        if x >= self.core.cols() || y >= self.core.rows() {
            return None;
        }
        self.core.active_row(y).hyperlink(x)
    }

    /// Distinct OSC 8 links stored in the active screen's pages.
    pub fn hyperlink_count(&self) -> usize {
        self.core.screen.pages.hyperlink_count()
    }

    /// Checks the storage's reference counts against its cells and panics
    /// if they disagree. For tests; it walks every cell.
    #[doc(hidden)]
    pub fn assert_consistent(&self) {
        self.core.screen.pages.assert_refs_consistent();
        if let Some(other) = &self.core.other {
            other.pages.assert_refs_consistent();
        }
    }

    /// Rows whose content changed since the last call, plus the rows the
    /// cursor left and entered if it changed rows. The cursor is not drawn
    /// into the grid; read it with [`Terminal::cursor`].
    pub fn take_damage(&mut self) -> Damage {
        self.core.take_damage()
    }

    /// Compresses cold scrollback: every page of history with no row in
    /// the active area, on both screens. Returns the bytes saved (the drop
    /// in [`Self::memory_bytes`]). The app calls it when a tab is hidden
    /// and idle; nothing compresses on its own.
    ///
    /// Every read works on compressed history as before. Ids, positions
    /// and prompt marks decode nothing; reading a row's cells (row text,
    /// links, [`Self::dump`]) decodes the page holding it and keeps the
    /// decoded copy, so one hover over old history costs about one page
    /// (41 KiB at 80 columns) and a full dump decodes everything, until
    /// the next call drops those copies again (cheaply: the compressed
    /// bytes are kept). Writing to a compressed page decodes it for good;
    /// output only ever writes to the newest history row. Evicting a
    /// compressed page frees it without decoding. Also frees the spare
    /// page kept for the next page of output. See
    /// `storage::compress`.
    pub fn compress_cold(&mut self) -> usize {
        let before = self.memory_bytes();
        self.core.screen.pages.compress_cold();
        if let Some(other) = &mut self.core.other {
            other.pages.compress_cold();
        }
        before.saturating_sub(self.memory_bytes())
    }

    /// Drops the decoded copies reads left of compressed history, without
    /// compressing anything: for a caller that just read all of it.
    pub fn drop_decoded(&mut self) {
        self.core.screen.pages.drop_decoded();
        if let Some(other) = &mut self.core.other {
            other.pages.drop_decoded();
        }
    }

    /// A snapshot of the whole terminal in plain values.
    pub fn dump(&self) -> GridDump {
        self.core.dump()
    }

    /// Bytes allocated for the grid and its scrollback of both screens, the
    /// kitty graphics storage, the link table and the OSC, APC and
    /// multipart image data being received.
    /// The event and reply buffers are not counted.
    pub fn memory_bytes(&self) -> usize {
        self.core.osc.memory_bytes()
            + self.core.multipart.as_ref().map_or(0, |m| m.memory_bytes())
            + self.core.apc.memory_bytes()
            + self.core.screen.kitty.memory_bytes()
            + self
                .core
                .other
                .as_ref()
                .map_or(0, |screen| screen.kitty.memory_bytes())
            + self.core.lock_links().memory_bytes()
            + self.core.screen.pages.memory_bytes()
            + self
                .core
                .other
                .as_ref()
                .map_or(0, |screen| screen.pages.memory_bytes())
    }
}

/// The terminal state and its operations: what the stream dispatch calls.
pub(crate) struct Core {
    /// The active screen.
    pub(crate) screen: Screen,
    /// The other screen: the alternate while the primary is active, the
    /// primary while the alternate is. The alternate is created the first
    /// time it is entered and then kept (its content survives leaving it)
    /// until a full reset.
    pub(crate) other: Option<Screen>,
    pub(crate) alt_active: bool,
    /// The first row id of the next alternate screen made.
    alt_next_id: RowId,
    pub(crate) modes: Modes,
    pub(crate) palette: Palette,
    tabstops: Tabstops,
    pub(crate) events: Vec<Event>,
    pub(crate) pty_out: Vec<u8>,
    /// What replies need beyond the grid (see `reports`).
    pub(crate) reports: reports::Reports,
    /// The OSC being received (see `stream`).
    pub(crate) osc: crate::osc::Parser,
    /// The OSC 1337 multipart image being received (see `osc`).
    pub(crate) multipart: Option<Box<osc::Multipart>>,
    /// The token of an inline image whose height the app measures:
    /// [`Terminal::feed_pausing`] takes no output until
    /// [`Terminal::advance_for_image`] answers.
    pub(crate) image_hold: Option<u64>,
    /// The token of the last inline image raised (0 before the first).
    /// Never reset, so a token is never reused.
    pub(crate) last_image_token: u64,
    /// The rows of the newest inline images (at most
    /// [`osc::MAX_IMAGE_SPANS`]), so a full clear of one of their rows reports
    /// them gone ([`Event::ImagesCleared`]).
    pub(crate) image_spans: std::collections::VecDeque<osc::ImageSpan>,
    /// Set while [`Terminal::feed_pausing`] runs: only then does an image
    /// sized in pixels, percent or `auto` start a hold.
    pub(crate) pause_for_images: bool,
    /// The DCS being received (see `dcs`).
    pub(crate) dcs: dcs::DcsState,
    /// The APC being received (see `kitty`).
    pub(crate) apc: kitty::Apc,
    /// Kitty graphics may read files ([`Config::kitty_graphics_files`]).
    pub(crate) kitty_files: bool,
    /// The bytes image files may still give in this feed.
    pub(crate) kitty_file_bytes: usize,
    /// The scrolling region (DECSTBM and DECSLRM), inclusive; the whole
    /// screen unless set.
    region: Region,
    /// Printing needs no per-character mode work: no pending single shift,
    /// GL holds an unmapped set, the status display is the main one, insert
    /// mode is off and autowrap is on. Kept up to date by [`Core::update_print_path`]; the print path reads
    /// only this.
    print_plain: bool,
    /// The last character printed (before any charset mapping), for REP.
    previous_char: Option<char>,
    /// Scratch cells for the print batch, kept to reuse the allocation.
    batch: Vec<crate::storage::cell::Cell>,
    /// Rows moved or the size changed since the last `take_damage`.
    full_damage: bool,
    /// Cursor row at the last `take_damage`.
    damage_cursor_y: u16,
    title: String,
    cwd: Option<String>,
    pub(crate) mouse_shape: MouseShape,
    /// Whether the shell redraws its prompt after a resize (OSC 133
    /// `redraw=`; Ghostty's `flags.shell_redraws_prompt`).
    pub(crate) shell_redraws_prompt: Redraw,
    /// A program reported its status (OSC 7501) since the last reset.
    status_reported: bool,
    /// What the input encoders read besides the modes (see `input`).
    pub(crate) input: input::InputFlags,
    /// The cursor shape and blink a program gets until it sends DECSCUSR,
    /// and what `CSI 0 SP q`, DECSTR and RIS return to (the embedder's
    /// setting, [`Terminal::set_cursor_default`]).
    pub(crate) cursor_default: (CursorStyle, bool),
    /// The program set the cursor with DECSCUSR (other than 0): a new
    /// default leaves it alone.
    pub(crate) cursor_by_program: bool,
    /// The OSC 8 links reads have met, by their terminal-wide ids (see
    /// `render`).
    pub(crate) links: std::sync::Mutex<crate::render::LinkTable>,
    /// Name comparisons XTGETTCAP lookups made, for the tests that keep
    /// a long request from scanning the capability table per key.
    #[cfg(test)]
    pub(crate) xtgettcap_comparisons: usize,
}

impl Core {
    fn new(cols: u16, rows: u16, config: Config) -> Self {
        let (cols, rows) = (cols.max(1), rows.max(1));
        let mut modes = Modes::default();
        modes.set_default(
            Mode::GraphemeCluster,
            config.grapheme_width_method == GraphemeWidthMethod::Unicode,
        );
        Core {
            screen: Screen::new(cols, rows, config.scrollback_lines, RowId(0)),
            other: None,
            alt_next_id: ALT_FIRST_ID,
            alt_active: false,
            modes,
            palette: Palette::default(),
            tabstops: Tabstops::new(usize::from(cols), TABSTOP_INTERVAL),
            events: Vec::new(),
            pty_out: Vec::new(),
            reports: reports::Reports::new(&config),
            osc: crate::osc::Parser::new(),
            multipart: None,
            image_hold: None,
            last_image_token: 0,
            image_spans: std::collections::VecDeque::new(),
            pause_for_images: false,
            dcs: dcs::DcsState::default(),
            apc: kitty::Apc::Idle,
            kitty_files: config.kitty_graphics_files,
            kitty_file_bytes: FILE_BYTES_PER_FEED,
            region: Region::full(cols, rows),
            print_plain: true,
            previous_char: None,
            batch: Vec::new(),
            full_damage: true,
            damage_cursor_y: 0,
            title: String::new(),
            cwd: None,
            mouse_shape: MouseShape::Text,
            shell_redraws_prompt: config.shell_redraws_prompt,
            status_reported: false,
            input: input::InputFlags::default(),
            cursor_default: (CursorStyle::Block, false),
            cursor_by_program: false,
            links: Default::default(),
            #[cfg(test)]
            xtgettcap_comparisons: 0,
        }
    }

    /// Recompute [`Core::print_plain`]. Call after anything that changes
    /// the charsets, insert mode or autowrap, or switches screens.
    #[inline]
    pub(crate) fn update_print_path(&mut self) {
        self.print_plain = self.screen.charset.is_plain()
            && self.reports.status_display == StatusDisplay::Main
            && !self.modes.get(Mode::Insert)
            && self.modes.get(Mode::Wraparound);
    }

    pub(crate) fn cursor_state(&self) -> CursorState {
        CursorState {
            x: self.screen.cursor.x,
            y: self.screen.cursor.y,
            visible: self.modes.get(Mode::CursorVisible),
            style: self.screen.cursor.shape,
            blinking: self.modes.get(Mode::CursorBlinking),
        }
    }

    fn cols(&self) -> u16 {
        self.screen.pages.cols()
    }

    fn rows(&self) -> u16 {
        self.screen.pages.rows()
    }

    /// The rows of the screen whose row ids start like `id`'s: the
    /// primary's, or the alternate's if it exists. An id resolves on the
    /// screen that made it, active or not.
    pub(crate) fn pages_for(&self, id: RowId) -> Option<&crate::storage::page_list::PageList> {
        let alt_id = id >= ALT_FIRST_ID;
        if alt_id == self.alt_active {
            Some(&self.screen.pages)
        } else {
            self.other.as_ref().map(|screen| &screen.pages)
        }
    }

    /// Row `y` of the screen.
    pub(crate) fn active_row(&self, y: u16) -> RowRef<'_> {
        let first = self.screen.pages.scrollback_rows();
        self.screen.pages.row(first + usize::from(y))
    }

    // Controls.

    pub(crate) fn bell(&mut self) {
        self.events.push(Event::Bell);
    }

    /// LF, VT and FF: an index, and with linefeed mode (20) on, a carriage
    /// return too.
    pub(crate) fn linefeed(&mut self) {
        self.index();
        if self.modes.get(Mode::Linefeed) {
            self.carriage_return();
        }
    }

    pub(crate) fn backspace(&mut self) {
        self.cursor_left(1);
    }

    // Size, damage and snapshots.

    /// Resize both screens (Ghostty's `Terminal.resize`). The primary
    /// reflows soft-wrapped lines while wraparound (mode 7) is on; the
    /// alternate never reflows and keeps no scrollback. Tab stops go back
    /// to the default when the width changes, the scrolling region is
    /// reset, and synchronized output ends.
    pub(crate) fn resize(&mut self, cols: u16, rows: u16, cell: Option<(u32, u32)>) {
        if cols == 0 || rows == 0 {
            return;
        }
        // Pixel geometry and synchronized output are updated on every
        // valid resize, including one that leaves the grid as it is.
        if let Some(cell) = cell {
            self.reports.cell_px = cell;
            self.reports.width_px = u32::from(cols).saturating_mul(cell.0);
            self.reports.height_px = u32::from(rows).saturating_mul(cell.1);
        }
        self.end_synchronized_with_event();
        self.resize_grid(cols, rows);
        // Mode 2048: a program that asked for size reports hears the new
        // size, when the embedder gave the cell size.
        if let Some(cell) = cell {
            if self.modes.get(Mode::InBandSizeReports) {
                self.report_mode_2048(cols, rows, cell);
            }
        }
    }

    pub(crate) fn resize_grid(&mut self, cols: u16, rows: u16) {
        if cols == self.cols() && rows == self.rows() {
            return;
        }
        if cols != self.cols() {
            self.tabstops.resize(usize::from(cols));
            self.tabstops.reset(TABSTOP_INTERVAL);
        }
        let wraparound = self.modes.get(Mode::Wraparound);
        // Only the primary screen reflows and redraws prompts.
        let (redraw, alt_redraw) = (self.shell_redraws_prompt, Redraw::False);
        self.screen.resize(
            cols,
            rows,
            wraparound && !self.alt_active,
            if self.alt_active { alt_redraw } else { redraw },
        );
        if let Some(other) = &mut self.other {
            other.resize(
                cols,
                rows,
                wraparound && self.alt_active,
                if self.alt_active { redraw } else { alt_redraw },
            );
        }
        self.region = Region::full(cols, rows);
        self.full_damage = true;
    }

    fn take_damage(&mut self) -> Damage {
        let rows = self.rows();
        let damage = if self.full_damage {
            Damage::Full
        } else {
            let first = self.screen.pages.scrollback_rows();
            let mut changed: Vec<u16> = (0..rows)
                .filter(|&y| self.screen.pages.row(first + usize::from(y)).meta().dirty)
                .collect();
            if self.screen.cursor.y != self.damage_cursor_y {
                // The cursor's old row may be outside the screen after a
                // resize, but a resize forces full damage.
                changed.push(self.damage_cursor_y);
                changed.push(self.screen.cursor.y);
                changed.sort_unstable();
                changed.dedup();
            }
            Damage::Rows(changed)
        };
        for y in 0..rows {
            self.screen.pages.active_row_mut(y).clear_dirty();
        }
        self.full_damage = false;
        self.damage_cursor_y = self.screen.cursor.y;
        damage
    }

    fn dump(&self) -> GridDump {
        let first_active = self.screen.pages.scrollback_rows();
        let rows: Vec<DumpRow> = (0..self.screen.pages.total_rows())
            .map(|y| dump_row(&self.screen.pages.row(y)))
            .collect();
        let mut scrollback = rows;
        let active = scrollback.split_off(first_active);
        GridDump {
            cols: self.cols(),
            rows: self.rows(),
            active,
            scrollback,
            cursor: self.cursor_state(),
            alt_screen: self.alt_active,
            title: self.title.clone(),
            cwd: self.cwd.clone(),
            palette: self.palette.colors().to_vec(),
            foreground: self.palette.foreground(),
            background: self.palette.background(),
            cursor_color: self.palette.cursor(),
            cursor_hyperlink: self.screen.cursor.hyperlink.as_ref().map(|h| h.uri.clone()),
            cursor_hyperlink_id: self
                .screen
                .cursor
                .hyperlink
                .as_ref()
                .and_then(|h| explicit_id(&h.id)),
        }
    }
}

/// A link's explicit id, for the dump.
fn explicit_id(id: &crate::storage::page::HyperlinkId) -> Option<String> {
    match id {
        crate::storage::page::HyperlinkId::Explicit(s) => Some(s.clone()),
        crate::storage::page::HyperlinkId::Implicit(_) => None,
    }
}

fn dump_row(row: &RowRef<'_>) -> DumpRow {
    let cells = row
        .cells()
        .iter()
        .enumerate()
        .map(|(x, cell)| {
            let text = match cell.content() {
                CellContent::Empty => String::new(),
                CellContent::Char(c) => c.to_string(),
                CellContent::Grapheme(g) => row.grapheme(g).iter().collect(),
            };
            // No id for a cell without text (see `dump`).
            let link_id = row
                .hyperlink(x as u16)
                .filter(|_| !text.is_empty())
                .and_then(|h| explicit_id(&h.id));
            let width = match cell.wide() {
                Wide::Narrow => 1,
                Wide::Wide => 2,
                Wide::SpacerTail | Wide::SpacerHead => 0,
            };
            DumpCell {
                text,
                width,
                style: *row.style(cell.style_id()),
                hyperlink: row.hyperlink(x as u16).map(|h| h.uri.clone()),
                hyperlink_id: link_id,
                semantic: cell.semantic_content(),
            }
        })
        .collect();
    DumpRow {
        cells,
        soft_wrapped: row.soft_wrapped(),
        wrap_continuation: row.wrap_continuation(),
        prompt: row.meta().prompt,
    }
}
