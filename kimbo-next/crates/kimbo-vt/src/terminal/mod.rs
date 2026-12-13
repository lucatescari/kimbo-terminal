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
//! What this layer implements so far: printing with autowrap, insert mode
//! and character sets, C0 controls, all cursor movement and addressing
//! (CUU to CUP, CHA, VPA, HPR, VPR, CNL, CPL, tab stops, reverse wrap, DECSC
//! and DECRC) with scrolling regions and left and right margins (DECSTBM,
//! DECSLRM), erasing (ED, EL, ECH, selective erase with protected cells),
//! inserting and deleting (ICH, DCH, IL, DL, DECIC, DECDC), scrolling (IND,
//! NEL, RI, SU, SD, DECBI, DECFI), DECALN, REP, SGR, every mode (SM, RM,
//! DECSET, DECRST, XTSAVE, XTRESTORE), the alternate screen, DECSCUSR, RIS
//! and DECSTR, the full SGR walk and the colour state (the 256-colour palette and
//! the foreground, background and cursor colours, set, reset and queried
//! through OSC 4, 10 to 12, 104 and 110 to 112). Every character is one column
//! wide until Unicode widths arrive.
//!
//! Wide characters (Task 9) must add the boundary clean-up Ghostty does
//! where an edit would split a two-column character.
//!
//! Layout: `cursor` (movement, tab stops and saved state), `edit` (erase,
//! insert, delete), `scroll` (regions, index, scrolling), `screen` (the two
//! screens, mode effects, resets), `modes`, `charsets` and `tabstops` (their
//! data), `sgr` (the SGR walk), `palette` and `osc_color` (colours and their
//! OSCs), this file (printing, resize, damage, snapshots).

mod charsets;
mod cursor;
mod edit;
mod modes;
mod osc_color;
pub mod palette;
mod screen;
mod scroll;
pub(crate) mod sgr;
mod tabstops;
mod x11_colors;

#[cfg(test)]
mod mode_tests;
#[cfg(test)]
mod tests;

pub use cursor::{CursorState, CursorStyle};
pub use modes::{mode_from_int, Mode, Modes};
pub use palette::{Palette, Rgb};

pub(crate) use charsets::{ActiveSlot, Charset, Slot};
pub(crate) use cursor::ProtectedMode;
use cursor::TABSTOP_INTERVAL;
use screen::Screen;
use scroll::Region;
use tabstops::Tabstops;

use crate::dump::{DumpCell, DumpRow, GridDump};
use crate::event::Event;
use crate::parser::Parser;
use crate::storage::cell::{CellContent, Style, Wide};
use crate::storage::row::{RowMut, RowRef};

/// Terminal settings that are fixed at creation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Lines of history kept above the screen.
    pub scrollback_lines: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            scrollback_lines: 10_000,
        }
    }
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
    core: Core,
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
        self.parser.advance(bytes, &mut self.core);
    }

    /// Change the size. A zero dimension is ignored, as Ghostty rejects it.
    /// Lines are not reflowed yet: narrowing cuts rows off at the right edge.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.core.resize(cols, rows);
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

    /// The terminal modes.
    pub fn modes(&self) -> &Modes {
        &self.core.modes
    }

    /// Rows whose content changed since the last call, plus the rows the
    /// cursor left and entered if it changed rows. The cursor is not drawn
    /// into the grid; read it with [`Terminal::cursor`].
    pub fn take_damage(&mut self) -> Damage {
        self.core.take_damage()
    }

    /// A snapshot of the whole terminal in plain values.
    pub fn dump(&self) -> GridDump {
        self.core.dump()
    }

    /// Bytes allocated for the grid and its scrollback (cells, row
    /// metadata, intern tables, spare page). The parser and the event and
    /// reply buffers are small and not counted.
    pub fn memory_bytes(&self) -> usize {
        self.core.screen.pages.memory_bytes()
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
    other: Option<Screen>,
    alt_active: bool,
    pub(crate) modes: Modes,
    pub(crate) palette: Palette,
    tabstops: Tabstops,
    pub(crate) events: Vec<Event>,
    pub(crate) pty_out: Vec<u8>,
    /// The payload of the OSC being received (see `stream`).
    pub(crate) osc_buf: Vec<u8>,
    /// The OSC being received outgrew the buffer's limit (see `stream`) and
    /// is dropped.
    pub(crate) osc_overflow: bool,
    /// Scrollback lines of the primary screen; the alternate keeps none.
    scrollback_lines: usize,
    /// The scrolling region (DECSTBM and DECSLRM), inclusive; the whole
    /// screen unless set.
    region: Region,
    /// Printing needs no per-character mode work: no pending single shift,
    /// GL holds an unmapped set, insert mode is off and autowrap is on.
    /// Kept up to date by [`Core::update_print_path`]; the print path reads
    /// only this.
    print_plain: bool,
    /// The last character printed (before any charset mapping), for REP.
    previous_char: Option<char>,
    /// Rows moved or the size changed since the last `take_damage`.
    full_damage: bool,
    /// Cursor row at the last `take_damage`.
    damage_cursor_y: u16,
    title: String,
    cwd: Option<String>,
}

impl Core {
    fn new(cols: u16, rows: u16, config: Config) -> Self {
        let (cols, rows) = (cols.max(1), rows.max(1));
        Core {
            screen: Screen::new(cols, rows, config.scrollback_lines),
            other: None,
            alt_active: false,
            modes: Modes::default(),
            palette: Palette::default(),
            tabstops: Tabstops::new(usize::from(cols), TABSTOP_INTERVAL),
            events: Vec::new(),
            pty_out: Vec::new(),
            osc_buf: Vec::new(),
            osc_overflow: false,
            scrollback_lines: config.scrollback_lines,
            region: Region::full(cols, rows),
            print_plain: true,
            previous_char: None,
            full_damage: true,
            damage_cursor_y: 0,
            title: String::new(),
            cwd: None,
        }
    }

    /// Recompute [`Core::print_plain`]. Call after anything that changes
    /// the charsets, insert mode or autowrap, or switches screens.
    #[inline]
    pub(crate) fn update_print_path(&mut self) {
        self.print_plain = self.screen.charset.is_plain()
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

    // Printing.

    /// The column after the last one a character may be written to on this
    /// row: the right margin, unless the cursor is already right of it.
    #[inline(always)]
    fn right_limit(&self) -> u16 {
        if self.screen.cursor.x > self.region.right {
            self.cols()
        } else {
            self.region.right + 1
        }
    }

    /// Print one character.
    #[inline]
    pub(crate) fn print(&mut self, c: char) {
        if !self.print_plain {
            self.print_with_modes(c);
            return;
        }
        if self.screen.cursor.pending_wrap {
            self.print_wrap();
        }
        let style = self.screen.cursor.style;
        let x = self.screen.cursor.x;
        let mut row = self.screen.pages.active_row_mut(self.screen.cursor.y);
        row.set_char(x, c, Wide::Narrow, &style);
        if self.screen.cursor.protected {
            row.set_protected(x, true);
        }
        self.previous_char = Some(c);
        let limit = self.right_limit();
        self.advance_after_print(x + 1, limit);
    }

    /// Print a run of printable ASCII. Same result as printing each byte,
    /// but each row segment is written at once (see `RowMut::write_ascii`).
    #[inline(always)]
    pub(crate) fn print_ascii(&mut self, run: &[u8]) {
        self.print_run(run, |row, x, text, style| row.write_ascii(x, text, style));
    }

    /// Print a run of characters, each one column wide. Same result as
    /// printing each one, written a row segment at a time. Every character
    /// is one column wide until Unicode widths arrive (Task 9), which must
    /// split runs where widths differ.
    #[inline(always)]
    pub(crate) fn print_chars(&mut self, run: &[char]) {
        self.print_run(run, |row, x, text, style| row.write_chars(x, text, style));
    }

    #[inline(always)]
    fn print_run<T: Copy + Into<char>>(
        &mut self,
        run: &[T],
        write: impl Fn(&mut RowMut<'_>, u16, &[T], &Style),
    ) {
        if !self.print_plain {
            for &c in run {
                self.print_with_modes(c.into());
            }
            return;
        }
        let mut rest = run;
        while !rest.is_empty() {
            if self.screen.cursor.pending_wrap {
                self.print_wrap();
            }
            let x = self.screen.cursor.x;
            let limit = self.right_limit();
            // x < limit, so at least one character fits.
            let n = rest.len().min(usize::from(limit - x));
            let style = self.screen.cursor.style;
            let mut row = self.screen.pages.active_row_mut(self.screen.cursor.y);
            write(&mut row, x, &rest[..n], &style);
            if self.screen.cursor.protected {
                for px in x..x + n as u16 {
                    row.set_protected(px, true);
                }
            }
            self.advance_after_print(x + n as u16, limit);
            rest = &rest[n..];
        }
        if let Some(&last) = run.last() {
            self.previous_char = Some(last.into());
        }
    }

    /// [`Core::print`] when a mode applies: a character set maps the
    /// character, insert mode pushes the cells right of the cursor aside, or
    /// autowrap is off.
    #[inline(never)]
    fn print_with_modes(&mut self, c: char) {
        let set = self.screen.charset.take_print_set();
        // A pending single shift was used up, whether or not the character
        // takes a cell.
        self.update_print_path();
        let mapped = set.map(c);

        if self.screen.cursor.pending_wrap {
            if self.modes.get(Mode::Wraparound) {
                self.print_wrap();
            } else {
                // The cursor stays on the last column and the next
                // character overwrites it, as in xterm.
                self.screen.cursor.pending_wrap = false;
            }
        }
        // Insert mode only shifts when there is room right of the cursor
        // on the screen.
        if self.modes.get(Mode::Insert) && self.screen.cursor.x + 1 < self.cols() {
            self.insert_blanks(1);
        }

        let style = self.screen.cursor.style;
        let x = self.screen.cursor.x;
        let mut row = self.screen.pages.active_row_mut(self.screen.cursor.y);
        row.set_char(x, mapped, Wide::Narrow, &style);
        if self.screen.cursor.protected {
            row.set_protected(x, true);
        }
        self.previous_char = Some(c);
        let limit = self.right_limit();
        self.advance_after_print(x + 1, limit);
    }

    /// Move the cursor to `end`, the column after the last one written. At
    /// the right limit the cursor stays on the last column with a pending
    /// wrap.
    #[inline(always)]
    fn advance_after_print(&mut self, end: u16, limit: u16) {
        if end >= limit {
            self.screen.cursor.x = limit - 1;
            self.screen.cursor.pending_wrap = true;
        } else {
            self.screen.cursor.x = end;
        }
    }

    /// Wrap to the left margin of the next row. The row is marked
    /// soft-wrapped only when the text ran off the edge of the screen, not
    /// when it stopped at a right margin.
    #[inline(never)]
    fn print_wrap(&mut self) {
        if self.screen.cursor.x == self.cols() - 1 {
            self.screen
                .pages
                .active_row_mut(self.screen.cursor.y)
                .set_soft_wrapped(true);
        }
        self.index();
        self.screen.cursor.x = self.region.left;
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

    /// Resize both screens. The primary and the alternate are cut or
    /// extended the same way (see [`Screen::resize`]); the alternate keeps
    /// no scrollback. Tab stops go back to the default when the width
    /// changes, the scrolling region is reset, and synchronized output
    /// ends.
    pub(crate) fn resize(&mut self, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 {
            return;
        }
        self.modes.set(Mode::SynchronizedOutput, false);
        if cols == self.cols() && rows == self.rows() {
            return;
        }
        if cols != self.cols() {
            self.tabstops.resize(usize::from(cols));
            self.tabstops.reset(TABSTOP_INTERVAL);
        }
        let (active_lines, other_lines) = if self.alt_active {
            (0, self.scrollback_lines)
        } else {
            (self.scrollback_lines, 0)
        };
        self.screen.resize(cols, rows, active_lines);
        if let Some(other) = &mut self.other {
            other.resize(cols, rows, other_lines);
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
        }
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
            }
        })
        .collect();
    DumpRow {
        cells,
        soft_wrapped: row.soft_wrapped(),
    }
}
