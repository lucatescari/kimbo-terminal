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
//! What this layer implements so far: printing with autowrap, C0 controls,
//! all cursor movement and addressing (CUU to CUP, CHA, VPA, HPR, VPR, CNL,
//! CPL, DECSC and DECRC) with scrolling regions and left and right margins
//! (DECSTBM, DECSLRM), erasing (ED, EL, ECH, selective erase with protected
//! cells), inserting and deleting (ICH, DCH, IL, DL, DECIC, DECDC), scrolling
//! (IND, NEL, RI, SU, SD, DECBI, DECFI), DECALN, REP and SGR. Every
//! character is one column wide until Unicode widths arrive.
//!
//! Modes, alternate screen and charsets arrive with Task 7, which takes over
//! the few flags kept here for the margin and origin modes (`origin`,
//! `lr_margins`). Wide characters (Task 9) must add the boundary clean-up
//! Ghostty does where an edit would split a two-column character.
//!
//! Layout: `cursor` (movement and saved state), `edit` (erase, insert,
//! delete), `scroll` (regions, index, scrolling), this file (printing,
//! resize, damage, snapshots).

mod cursor;
mod edit;
mod scroll;

#[cfg(test)]
mod tests;

pub use cursor::{CursorState, CursorStyle};

pub(crate) use cursor::ProtectedMode;
use cursor::{Cursor, SavedCursor};
use scroll::Region;

use crate::dump::{DumpCell, DumpRow, GridDump};
use crate::event::Event;
use crate::parser::Parser;
use crate::storage::cell::{CellContent, Style, Wide};
use crate::storage::page_list::PageList;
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
        self.core.cursor.state()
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
        self.core.pages.memory_bytes()
    }
}

/// The terminal state and its operations: what the stream dispatch calls.
pub(crate) struct Core {
    pub(crate) pages: PageList,
    pub(crate) cursor: Cursor,
    pub(crate) events: Vec<Event>,
    pub(crate) pty_out: Vec<u8>,
    scrollback_lines: usize,
    /// The scrolling region (DECSTBM and DECSLRM), inclusive; the whole
    /// screen unless set.
    region: Region,
    /// Origin mode (DECOM): cursor addressing is relative to the region.
    origin: bool,
    /// Left and right margin mode (DECLRMM): DECSLRM is honoured.
    pub(crate) lr_margins: bool,
    /// The most recent protection mode set (SPA or DECSCA). It is never
    /// reset to off: whether ECH and the erases respect protection depends
    /// on which mode was set last.
    protected_mode: ProtectedMode,
    saved_cursor: Option<SavedCursor>,
    /// The last character printed, for REP.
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
        Core {
            pages: PageList::new(cols.max(1), rows.max(1), config.scrollback_lines),
            cursor: Cursor::new(),
            events: Vec::new(),
            pty_out: Vec::new(),
            scrollback_lines: config.scrollback_lines,
            region: Region::full(cols.max(1), rows.max(1)),
            origin: false,
            lr_margins: false,
            protected_mode: ProtectedMode::Off,
            saved_cursor: None,
            previous_char: None,
            full_damage: true,
            damage_cursor_y: 0,
            title: String::new(),
            cwd: None,
        }
    }

    fn cols(&self) -> u16 {
        self.pages.cols()
    }

    fn rows(&self) -> u16 {
        self.pages.rows()
    }

    // Printing.

    /// The column after the last one a character may be written to on this
    /// row: the right margin, unless the cursor is already right of it.
    #[inline(always)]
    fn right_limit(&self) -> u16 {
        if self.cursor.x > self.region.right {
            self.cols()
        } else {
            self.region.right + 1
        }
    }

    /// Print one character.
    #[inline]
    pub(crate) fn print(&mut self, c: char) {
        if self.cursor.pending_wrap {
            self.print_wrap();
        }
        let style = self.cursor.style;
        let x = self.cursor.x;
        let mut row = self.pages.active_row_mut(self.cursor.y);
        row.set_char(x, c, Wide::Narrow, &style);
        if self.cursor.protected {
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
        let mut rest = run;
        while !rest.is_empty() {
            if self.cursor.pending_wrap {
                self.print_wrap();
            }
            let x = self.cursor.x;
            let limit = self.right_limit();
            // x < limit, so at least one character fits.
            let n = rest.len().min(usize::from(limit - x));
            let style = self.cursor.style;
            let mut row = self.pages.active_row_mut(self.cursor.y);
            write(&mut row, x, &rest[..n], &style);
            if self.cursor.protected {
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

    /// Move the cursor to `end`, the column after the last one written. At
    /// the right limit the cursor stays on the last column with a pending
    /// wrap (autowrap is always on until modes arrive).
    #[inline(always)]
    fn advance_after_print(&mut self, end: u16, limit: u16) {
        if end >= limit {
            self.cursor.x = limit - 1;
            self.cursor.pending_wrap = true;
        } else {
            self.cursor.x = end;
        }
    }

    /// Wrap to the left margin of the next row. The row is marked
    /// soft-wrapped only when the text ran off the edge of the screen, not
    /// when it stopped at a right margin.
    #[inline(never)]
    fn print_wrap(&mut self) {
        if self.cursor.x == self.cols() - 1 {
            self.pages
                .active_row_mut(self.cursor.y)
                .set_soft_wrapped(true);
        }
        self.index();
        self.cursor.x = self.region.left;
    }

    // Controls.

    pub(crate) fn bell(&mut self) {
        self.events.push(Event::Bell);
    }

    /// LF, VT and FF. Linefeed mode (LNM) is not supported yet, so this is
    /// an index.
    pub(crate) fn linefeed(&mut self) {
        self.index();
    }

    pub(crate) fn backspace(&mut self) {
        self.cursor_left(1);
    }

    // Size, damage and snapshots.

    fn resize(&mut self, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 || (cols == self.cols() && rows == self.rows()) {
            return;
        }
        let old = &self.pages;
        let total = old.total_rows();
        let cursor_abs = old.scrollback_rows() + usize::from(self.cursor.y);

        // When the screen loses rows, blank rows below the cursor go first;
        // the rest move into scrollback.
        let mut end = total;
        let mut shrink = usize::from(old.rows()).saturating_sub(usize::from(rows));
        while shrink > 0 && end - 1 > cursor_abs && is_blank(&old.row(end - 1)) {
            end -= 1;
            shrink -= 1;
        }

        let mut pages = PageList::new(cols, rows, self.scrollback_lines);
        for i in 0..end {
            let y = if i < usize::from(rows) {
                i as u16
            } else {
                pages.scroll_up(1);
                rows - 1
            };
            pages.copy_active_row_from(y, &old.row(i));
        }
        // The active area is the last `rows` copied rows, or starts at the
        // first row when fewer were copied. A cursor whose row went into
        // scrollback stays on the top row.
        let active_start = end.saturating_sub(usize::from(rows));
        self.cursor.y = cursor_abs
            .saturating_sub(active_start)
            .min(usize::from(rows) - 1) as u16;
        self.cursor.x = self.cursor.x.min(cols - 1);
        self.cursor.pending_wrap = false;
        self.pages = pages;
        self.region = Region::full(cols, rows);
        self.full_damage = true;
    }

    fn take_damage(&mut self) -> Damage {
        let rows = self.rows();
        let damage = if self.full_damage {
            Damage::Full
        } else {
            let first = self.pages.scrollback_rows();
            let mut changed: Vec<u16> = (0..rows)
                .filter(|&y| self.pages.row(first + usize::from(y)).meta().dirty)
                .collect();
            if self.cursor.y != self.damage_cursor_y {
                // The cursor's old row may be outside the screen after a
                // resize, but a resize forces full damage.
                changed.push(self.damage_cursor_y);
                changed.push(self.cursor.y);
                changed.sort_unstable();
                changed.dedup();
            }
            Damage::Rows(changed)
        };
        for y in 0..rows {
            self.pages.active_row_mut(y).clear_dirty();
        }
        self.full_damage = false;
        self.damage_cursor_y = self.cursor.y;
        damage
    }

    fn dump(&self) -> GridDump {
        let first_active = self.pages.scrollback_rows();
        let rows: Vec<DumpRow> = (0..self.pages.total_rows())
            .map(|y| dump_row(&self.pages.row(y)))
            .collect();
        let mut scrollback = rows;
        let active = scrollback.split_off(first_active);
        GridDump {
            cols: self.cols(),
            rows: self.rows(),
            active,
            scrollback,
            cursor: self.cursor.state(),
            alt_screen: false,
            title: self.title.clone(),
            cwd: self.cwd.clone(),
        }
    }
}

fn is_blank(row: &RowRef<'_>) -> bool {
    !row.soft_wrapped() && row.cells().iter().all(|c| *c == Default::default())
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
