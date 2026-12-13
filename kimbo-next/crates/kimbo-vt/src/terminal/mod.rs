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
//! What this layer implements so far: printing with autowrap, CR, LF (and
//! VT, FF), BS, HT with 8-column tab stops, BEL, IND and NEL, CUP, CUU, CUD,
//! CUF, CUB, ED 0 to 3, EL 0 to 2, SGR, and scrolling into scrollback at the
//! bottom of the screen. Every character is one column wide until Unicode
//! widths arrive.

mod cursor;

#[cfg(test)]
mod tests;

pub use cursor::{CursorState, CursorStyle};

use cursor::Cursor;

use crate::dump::{DumpCell, DumpRow, GridDump};
use crate::event::Event;
use crate::parser::Parser;
use crate::storage::cell::{CellContent, Style, Wide};
use crate::storage::page_list::PageList;
use crate::storage::row::{PromptKind, RowMut, RowRef};

/// Distance between the default tab stops.
const TAB_INTERVAL: u16 = 8;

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

    /// Print one character.
    pub(crate) fn print(&mut self, c: char) {
        if self.cursor.pending_wrap {
            self.print_wrap();
        }
        let style = self.cursor.style;
        let x = self.cursor.x;
        self.pages
            .active_row_mut(self.cursor.y)
            .set_char(x, c, Wide::Narrow, &style);
        self.advance_after_print(x + 1);
    }

    /// Print a run of printable ASCII. Same result as printing each byte,
    /// but each row segment is written at once (see `RowMut::write_ascii`).
    pub(crate) fn print_ascii(&mut self, run: &[u8]) {
        self.print_run(run, |row, x, text, style| row.write_ascii(x, text, style));
    }

    /// Print a run of characters, each one column wide. Same result as
    /// printing each one, written a row segment at a time. Every character
    /// is one column wide until Unicode widths arrive (Task 9), which must
    /// split runs where widths differ.
    pub(crate) fn print_chars(&mut self, run: &[char]) {
        self.print_run(run, |row, x, text, style| row.write_chars(x, text, style));
    }

    #[inline(always)]
    fn print_run<T>(&mut self, run: &[T], write: impl Fn(&mut RowMut<'_>, u16, &[T], &Style)) {
        let cols = self.cols();
        let mut rest = run;
        while !rest.is_empty() {
            if self.cursor.pending_wrap {
                self.print_wrap();
            }
            let x = self.cursor.x;
            // x < cols, so at least one character fits.
            let n = rest.len().min(usize::from(cols - x));
            let style = self.cursor.style;
            write(
                &mut self.pages.active_row_mut(self.cursor.y),
                x,
                &rest[..n],
                &style,
            );
            self.advance_after_print(x + n as u16);
            rest = &rest[n..];
        }
    }

    /// Move the cursor to `end`, the column after the last one written. At
    /// the right edge the cursor stays on the last column with a pending
    /// wrap (autowrap is always on until modes arrive).
    fn advance_after_print(&mut self, end: u16) {
        let cols = self.cols();
        if end >= cols {
            self.cursor.x = cols - 1;
            self.cursor.pending_wrap = true;
        } else {
            self.cursor.x = end;
        }
    }

    /// Wrap to the start of the next row, marking this one soft-wrapped.
    fn print_wrap(&mut self) {
        self.pages
            .active_row_mut(self.cursor.y)
            .set_soft_wrapped(true);
        self.index();
        self.cursor.x = 0;
    }

    // Controls.

    pub(crate) fn bell(&mut self) {
        self.events.push(Event::Bell);
    }

    pub(crate) fn carriage_return(&mut self) {
        self.cursor.pending_wrap = false;
        self.cursor.x = 0;
    }

    /// LF, VT and FF. Linefeed mode (LNM) is not supported yet, so this is
    /// an index.
    pub(crate) fn linefeed(&mut self) {
        self.index();
    }

    /// Move down one row, scrolling the screen into scrollback at the
    /// bottom.
    pub(crate) fn index(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.y + 1 < self.rows() {
            self.cursor.y += 1;
            return;
        }
        self.pages.scroll_up(1);
        self.full_damage = true;
        // The new row takes the pen's background, as in Ghostty.
        let blank = self.cursor.blank_style();
        if !blank.is_default() {
            let (cols, y) = (self.cols(), self.rows() - 1);
            self.pages.active_row_mut(y).erase(0..cols, &blank);
        }
    }

    pub(crate) fn backspace(&mut self) {
        self.cursor_left(1);
    }

    /// Move to the next tab stop, or to the last column if there is none.
    pub(crate) fn horizontal_tab(&mut self) {
        let last = self.cols() - 1;
        while self.cursor.x < last {
            self.cursor.x += 1;
            if self.cursor.x.is_multiple_of(TAB_INTERVAL) {
                return;
            }
        }
    }

    // Cursor movement. Counts of 0 mean 1.

    pub(crate) fn cursor_up(&mut self, n: u16) {
        self.cursor.pending_wrap = false;
        self.cursor.y -= n.max(1).min(self.cursor.y);
    }

    pub(crate) fn cursor_down(&mut self, n: u16) {
        self.cursor.pending_wrap = false;
        let room = self.rows() - 1 - self.cursor.y;
        self.cursor.y += n.max(1).min(room);
    }

    pub(crate) fn cursor_left(&mut self, n: u16) {
        self.cursor.pending_wrap = false;
        self.cursor.x -= n.max(1).min(self.cursor.x);
    }

    pub(crate) fn cursor_right(&mut self, n: u16) {
        self.cursor.pending_wrap = false;
        let room = self.cols() - 1 - self.cursor.x;
        self.cursor.x += n.max(1).min(room);
    }

    /// CUP: 1-based row and column, 0 meaning 1, clamped to the screen.
    pub(crate) fn set_cursor_pos(&mut self, row: u16, col: u16) {
        self.cursor.pending_wrap = false;
        self.cursor.x = col.max(1).min(self.cols()) - 1;
        self.cursor.y = row.max(1).min(self.rows()) - 1;
    }

    // Erasing. Erased cells keep the pen's background.

    /// EL. `mode` 0 erases from the cursor to the end of the row, 1 from the
    /// start of the row through the cursor, 2 the whole row.
    pub(crate) fn erase_line(&mut self, mode: u16) {
        let cols = self.cols();
        let x = self.cursor.x;
        let (range, reset_wrap) = match mode {
            0 => (x..cols, true),
            1 => (0..x + 1, false),
            2 => (0..cols, true),
            _ => return,
        };
        self.cursor.pending_wrap = false;
        let blank = self.cursor.blank_style();
        let mut row = self.pages.active_row_mut(self.cursor.y);
        if reset_wrap {
            row.set_soft_wrapped(false);
        }
        row.erase(range, &blank);
    }

    /// ED. `mode` 0 erases below the cursor (and right of it), 1 above (and
    /// left of it), 2 the whole screen, 3 the scrollback. `selective` is the
    /// `CSI ? J` form (DECSED): it spares protected cells and, as in Ghostty,
    /// keeps the metadata (soft wrap, prompt mark) of the rows it clears.
    /// Nothing can be protected yet, so the cells go either way.
    pub(crate) fn erase_display(&mut self, mode: u16, selective: bool) {
        let reset_meta = !selective;
        match mode {
            0 => {
                self.erase_line(0);
                for y in self.cursor.y + 1..self.rows() {
                    self.clear_row(y, reset_meta);
                }
            }
            1 => {
                self.erase_line(1);
                for y in 0..self.cursor.y {
                    self.clear_row(y, reset_meta);
                }
            }
            2 => {
                for y in 0..self.rows() {
                    self.clear_row(y, reset_meta);
                }
                self.cursor.pending_wrap = false;
            }
            3 => {
                self.pages.set_scrollback_lines(0);
                self.pages.set_scrollback_lines(self.scrollback_lines);
            }
            _ => {}
        }
    }

    /// Blank a whole active row, and reset its metadata if `reset_meta`.
    fn clear_row(&mut self, y: u16, reset_meta: bool) {
        let blank = self.cursor.blank_style();
        let cols = self.cols();
        let mut row = self.pages.active_row_mut(y);
        row.erase(0..cols, &blank);
        if reset_meta {
            row.set_soft_wrapped(false);
            row.set_prompt(PromptKind::None);
        }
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
            copy_row(&old.row(i), &mut pages, y);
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

/// Copy a row into active row `y` of `pages`, cutting it at the new width.
fn copy_row(src: &RowRef<'_>, pages: &mut PageList, y: u16) {
    let cols = pages.cols().min(src.cells().len() as u16);
    let mut dst = pages.active_row_mut(y);
    for x in 0..cols {
        let cell = src.cell(x);
        let style = *src.style(cell.style_id());
        match cell.content() {
            CellContent::Empty => {
                if !style.is_default() {
                    dst.erase(x..x + 1, &style);
                }
            }
            CellContent::Char(c) => dst.set_char(x, c, cell.wide(), &style),
            CellContent::Grapheme(g) => dst.set_grapheme(x, src.grapheme(g), cell.wide(), &style),
        }
        if let Some(link) = src.hyperlink(x) {
            dst.set_hyperlink(x, Some(link));
        }
        if cell.protected() {
            dst.set_protected(x, true);
        }
    }
    dst.set_soft_wrapped(src.soft_wrapped());
    dst.set_prompt(src.meta().prompt);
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
