//! What Kimbo's link features read from the engine: Cmd+click to open,
//! Cmd+Shift+click to reveal in Finder, hover image previews, bare file
//! names resolved against the working directory ([`Terminal::cwd`]), paths
//! joined across soft-wrapped rows, OSC 8 links and jumping between
//! prompts. Detection (what looks like a path, whether it exists) stays in
//! the app; the engine gives the text, where each character sits, which
//! row is which and the links on the cells.
//!
//! # Row identity
//!
//! A [`RowId`] names one row of one screen: a place in the grid and its
//! history, not the text on it. It follows the row while output scrolls it
//! into history and while lines are inserted or deleted around it. It
//! stops resolving (every lookup gives `None`) once the row itself is
//! gone: evicted from scrollback, removed by a line delete or a region
//! scroll, dropped by a reflow, or cleared away by a reset (RIS). Ids are
//! never reused, so a stale id never names another row.
//!
//! Rewriting a row in place keeps its id: printing over it, erasing in
//! the line or the display (EL, ED, ECH) and a program redrawing its part
//! of the screen (Claude Code does this all the time) change the text and
//! leave the id resolving. So a cached hover or link result keyed by a
//! `RowId` can be stale: read [`Terminal::row_text`] again (or compare it
//! with what was cached) before acting on a click. [`Terminal::take_damage`]
//! says which active rows changed since the renderer last asked.
//!
//! Through a resize, a row keeps its id unless a reflow splits or joins it
//! (see [`crate::storage::reflow`]). The primary and the alternate screen
//! count from different starts: content lookups ([`Terminal::row_text`],
//! [`Terminal::line_text`], [`Terminal::hyperlink_at`]) resolve an id on
//! the screen that made it, active or not, while positions
//! ([`Terminal::row_id_at`], [`Terminal::row_y`]) are on the active
//! screen. Finding a row by id reads the metadata of at most two rows
//! whatever edits came before (see
//! [`crate::storage::page_list::PageList::find_row`]); keeping it that
//! cheap costs output an amortized constant number of row reads per new
//! row (see `storage::row_index`).
//!
//! Ids, positions and prompt marks are row metadata, which compressed
//! history ([`Terminal::compress_cold`]) keeps uncompressed: `row_id_at`,
//! `row_y`, `prompt_rows` and `prompt_starts` never decode a page. Reading
//! a row's text or links decodes the one page that holds it (see
//! `storage::compress`).
//!
//! # Row text
//!
//! A row as text follows Ghostty's plain-text formatter: each character
//! once, at the cell it starts on, with every code point of a grapheme
//! cluster; the second half of a wide character and a spacer head (the
//! empty last cell of a row whose wide character moved to the next row)
//! are skipped; empty cells before text become spaces. Trailing empty
//! cells and spaces are trimmed, except on a soft-wrapped row: there every
//! cell up to the edge is kept (empty cells as spaces), because the line
//! goes on, so concatenating the rows of a soft-wrapped run gives the line
//! exactly, a space at the wrap point included. [`Terminal::line_text`]
//! does that join with the position of every character.
//!
//! A path a program breaks itself (Claude Code indents the rest of a long
//! path on the next lines) arrives as ordinary lines: the rows are not
//! soft-wrapped, and joining them is the app's decision.

use crate::storage::cell::{CellContent, Wide};
use crate::storage::page::HyperlinkId;
use crate::storage::page_list::PageList;
use crate::storage::prompt_iter::Direction;
use crate::storage::row::{PromptKind, RowId, RowRef};
use crate::terminal::Terminal;

/// One row as text (see the [module docs](self)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowText {
    pub text: String,
    /// `columns[i]` is the column the `i`-th character (not byte) of
    /// `text` starts on, so a match in the text maps back to cells.
    pub columns: Vec<u16>,
    /// The row continues on the next row (the program's text wrapped at
    /// the edge, it did not print a newline).
    pub soft_wrapped: bool,
}

impl RowText {
    /// The column of the character that starts at byte `byte` of `text`
    /// (a regex match's start, say), or `None` if no character starts
    /// there.
    pub fn column_at_byte(&self, byte: usize) -> Option<u16> {
        self.text
            .char_indices()
            .position(|(at, _)| at == byte)
            .map(|i| self.columns[i])
    }
}

/// A cell: a row and a column on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellPos {
    pub row: RowId,
    pub col: u16,
}

/// A logical line: the rows of one soft-wrapped run, joined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineText {
    /// The rows' texts concatenated (each as [`Terminal::row_text`] gives
    /// it).
    pub text: String,
    /// `cells[i]` is where the `i`-th character of `text` starts.
    pub cells: Vec<CellPos>,
    /// The rows, top to bottom.
    pub rows: Vec<RowId>,
    /// The first row starts the line: neither the row limit nor eviction
    /// of older rows cut the line above it.
    pub starts_line: bool,
    /// The last row ends the line (it is not soft-wrapped).
    pub ends_line: bool,
}

impl LineText {
    /// The cell of the character that starts at byte `byte` of `text`.
    pub fn cell_at_byte(&self, byte: usize) -> Option<CellPos> {
        self.text
            .char_indices()
            .position(|(at, _)| at == byte)
            .map(|i| self.cells[i])
    }
}

/// An OSC 8 hyperlink on a cell.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Hyperlink {
    pub uri: String,
    /// The `id=` the program gave, which ties the cells of one link
    /// together across rows. A link sent without one has no id here (the
    /// engine's own ids for those are internal).
    pub id: Option<String>,
}

impl Terminal {
    /// The id of row `y` of the active screen, counted over scrollback and
    /// active area, 0 being the oldest row kept. `None` past the last row.
    pub fn row_id_at(&self, y: usize) -> Option<RowId> {
        let list = &self.core.screen.pages;
        (y < list.total_rows()).then(|| list.row_meta(y).id)
    }

    /// Where row `id` is on the active screen, numbered as
    /// [`Self::row_id_at`] numbers rows. `None` once the row is gone, or
    /// for a row of the other screen.
    pub fn row_y(&self, id: RowId) -> Option<usize> {
        let list = &self.core.screen.pages;
        list.find_row(id)
    }

    /// Row `id` as text, with the column of every character. `None` once
    /// the row is gone.
    pub fn row_text(&self, id: RowId) -> Option<RowText> {
        let (list, y) = self.locate(id)?;
        let row = list.row(y);
        let mut text = String::new();
        let mut columns = Vec::new();
        push_row_text(&row, |c, col| {
            text.push(c);
            columns.push(col);
        });
        Some(RowText {
            text,
            columns,
            soft_wrapped: row.soft_wrapped(),
        })
    }

    /// The soft-wrapped run row `id` is part of, joined, with at most
    /// `max_rows` rows above and below row `id` (`usize::MAX` for the whole
    /// run). `None` once the row is gone.
    pub fn line_text(&self, id: RowId, max_rows: usize) -> Option<LineText> {
        let (list, y) = self.locate(id)?;
        let wraps = |y: usize| list.row_meta(y).soft_wrapped;
        let mut start = y;
        while start > 0 && y - start < max_rows && wraps(start - 1) {
            start -= 1;
        }
        let mut end = y;
        while end + 1 < list.total_rows() && end - y < max_rows && wraps(end) {
            end += 1;
        }
        // The oldest row kept may continue a row already evicted.
        let starts_line = if start == 0 {
            !list.row_meta(0).wrap_continuation
        } else {
            !wraps(start - 1)
        };
        let mut line = LineText {
            text: String::new(),
            cells: Vec::new(),
            rows: Vec::with_capacity(end - start + 1),
            starts_line,
            ends_line: !wraps(end),
        };
        for y in start..=end {
            let row = list.row(y);
            let id = row.id();
            line.rows.push(id);
            push_row_text(&row, |c, col| {
                line.text.push(c);
                line.cells.push(CellPos { row: id, col });
            });
        }
        Some(line)
    }

    /// The OSC 8 link on column `col` of row `id`, scrollback included.
    /// `None` without a link, past the edge, or once the row is gone.
    pub fn hyperlink_at(&self, id: RowId, col: u16) -> Option<Hyperlink> {
        let (list, y) = self.locate(id)?;
        if col >= list.cols() {
            return None;
        }
        let link = list.row(y).hyperlink(col)?;
        Some(Hyperlink {
            uri: link.uri.clone(),
            id: match &link.id {
                HyperlinkId::Explicit(id) => Some(id.clone()),
                HyperlinkId::Implicit(_) => None,
            },
        })
    }

    /// Every row of the active screen with an OSC 133 prompt mark, oldest
    /// first. Walks the whole screen, scrollback included.
    pub fn prompt_rows(&self) -> impl Iterator<Item = (RowId, PromptKind)> + '_ {
        let list = &self.core.screen.pages;
        (0..list.total_rows()).filter_map(move |y| {
            let meta = list.row_meta(y);
            (meta.prompt != PromptKind::None).then_some((meta.id, meta.prompt))
        })
    }

    /// The rows prompts start on, oldest first: a prompt row, skipping the
    /// continuation rows below it, or the first row of a run of
    /// continuations with no prompt row above it (Ghostty's
    /// `promptIterator(.right_down)` over the whole screen). Walks the
    /// whole screen.
    pub fn prompt_starts(&self) -> impl Iterator<Item = RowId> + '_ {
        let list = &self.core.screen.pages;
        list.prompts(Direction::Down, 0, None)
            .map(move |y| list.row_meta(y).id)
    }

    fn locate(&self, id: RowId) -> Option<(&PageList, usize)> {
        let list = self.core.pages_for(id)?;
        Some((list, list.find_row(id)?))
    }
}

/// Calls `put` with each character of `row` as text and the column it
/// starts on (see the module docs for the rules).
fn push_row_text(row: &RowRef<'_>, mut put: impl FnMut(char, u16)) {
    // Columns of blanks not written yet: they become spaces only if text
    // follows (or the row is soft-wrapped).
    let mut blanks: Vec<u16> = Vec::new();
    let flush = |blanks: &mut Vec<u16>, put: &mut dyn FnMut(char, u16)| {
        for col in blanks.drain(..) {
            put(' ', col);
        }
    };
    for (x, cell) in row.cells().iter().enumerate() {
        let x = x as u16;
        if matches!(cell.wide(), Wide::SpacerTail | Wide::SpacerHead) {
            continue;
        }
        match cell.content() {
            CellContent::Empty | CellContent::Char(' ') => blanks.push(x),
            CellContent::Char(c) => {
                flush(&mut blanks, &mut put);
                put(c, x);
            }
            CellContent::Grapheme(g) => {
                flush(&mut blanks, &mut put);
                for &c in row.grapheme(g) {
                    put(c, x);
                }
            }
        }
    }
    if row.soft_wrapped() {
        flush(&mut blanks, &mut put);
    }
}
