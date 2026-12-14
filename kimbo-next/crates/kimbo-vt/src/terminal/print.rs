// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2.

//! Printing: putting characters into cells.
//!
//! [`Core::print_slow`] is Ghostty's `print`, one codepoint at a time with
//! every rule: character sets, insert mode, autowrap off, Unicode widths,
//! wide characters and their spacer cells, zero-width codepoints and, with
//! mode 2027 on, grapheme clustering. Every other path must give exactly
//! the result of calling it once per codepoint.
//!
//! The batched paths ([`Core::print_ascii`] and [`Core::print_chars`]) are
//! Ghostty's `printSlice`. When the print path is plain (no charset
//! mapping, no insert mode, autowrap on) they build the cells of a row
//! segment and write them at once. A codepoint they cannot place without
//! the full rules (a zero-width codepoint, one that joins the previous
//! cluster, a wide character in a one-column region) ends the batch and
//! goes through [`Core::print_slow`].
//!
//! Overwriting either half of a wide character clears the other half
//! (Ghostty's `writeCell`). A batched write first checks the cells it
//! replaces; if any of them is part of a wide character, the segment is
//! written cell by cell with that clean-up instead.

use super::{Core, Mode, StatusDisplay};
use crate::storage::cell::{Cell, CellContent, SemanticContent, StyleId, Wide};
use crate::storage::row::PromptKind;
use crate::unicode::{self, BreakState, GraphemeBreak, WidthEffect};

/// A narrow print-path cell: content and width only; the write adds the
/// pen's style and protection.
#[inline(always)]
fn narrow(c: char) -> Cell {
    Cell::with_char(c, StyleId::DEFAULT, Wide::Narrow)
}

/// An empty print-path cell with a width role.
#[inline(always)]
fn spacer(wide: Wide) -> Cell {
    Cell::blank_wide(StyleId::DEFAULT, wide)
}

/// Whether a codepoint can start a new cell after `prev` without the
/// grapheme rules: from the default break state, as Ghostty's batch does
/// for a previous cell holding one codepoint.
#[inline(always)]
fn breaks(prev: GraphemeBreak, next: GraphemeBreak) -> bool {
    unicode::grapheme_break(prev, next, &mut BreakState::default())
}

impl Core {
    /// The column after the last one a character may be written to on this
    /// row: the right margin, unless the cursor is already right of it.
    #[inline(always)]
    pub(super) fn right_limit(&self) -> u16 {
        if self.screen.cursor.x > self.region.right {
            self.cols()
        } else {
            self.region.right + 1
        }
    }

    /// Print one character.
    #[inline]
    pub(crate) fn print(&mut self, c: char) {
        self.print_chars(std::slice::from_ref(&c));
    }

    /// Print a run of printable ASCII. Same result as printing each byte,
    /// but each row segment is written at once (see `RowMut::write_ascii`).
    /// ASCII is always one column and never joins a cluster, so this never
    /// looks at the Unicode tables.
    #[inline(always)]
    pub(crate) fn print_ascii(&mut self, run: &[u8]) {
        if !self.print_plain {
            for &b in run {
                self.print_slow(char::from(b));
            }
            return;
        }
        let mut rest = run;
        while !rest.is_empty() {
            if self.screen.cursor.pending_wrap {
                self.print_wrap();
            }
            let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
            let limit = self.right_limit();
            // x < limit, so at least one character fits.
            let n = rest.len().min(usize::from(limit - x));
            let text = &rest[..n];
            let style = self.screen.cursor.style;
            let protected = self.screen.cursor.protected;
            let mut row = self.screen.pages.active_row_mut(y);
            if !row.write_ascii(x, text, &style) {
                self.write_ascii_cells(y, x, text);
            } else {
                if protected {
                    for px in x..x + n as u16 {
                        row.set_protected(px, true);
                    }
                }
                if self.screen.cursor.decorates() {
                    self.decorate(y, x, n as u16);
                }
            }
            self.advance_after_print(x + n as u16, limit);
            rest = &rest[n..];
        }
        if let Some(&last) = run.last() {
            self.previous_char = Some(char::from(last));
        }
    }

    /// [`Core::print_ascii`] over part of a wide character: one cell at a
    /// time, with the clean-up.
    #[cold]
    #[inline(never)]
    fn write_ascii_cells(&mut self, y: u16, x: u16, text: &[u8]) {
        for (k, &b) in text.iter().enumerate() {
            self.write_cell(y, x + k as u16, narrow(char::from(b)));
        }
    }

    /// Print a run of characters. Same result as printing each one.
    #[inline]
    pub(crate) fn print_chars(&mut self, run: &[char]) {
        if !self.print_plain {
            for &c in run {
                self.print_slow(c);
            }
            return;
        }
        let cluster = self.modes.get(Mode::GraphemeCluster);
        // With mode 2027 and a left margin, a character after a wrap
        // would be checked against the cell left of the margin, which the
        // batch does not track; leave anything above U+00FF to
        // `print_slow` then (Ghostty's `allow_unicode`).
        let unicode = !cluster || self.region.left == 0;
        let mut rest = run;
        while let Some(&c) = rest.first() {
            let n = self.print_batch(rest, cluster, unicode);
            if n == 0 {
                self.print_slow(c);
                rest = &rest[1..];
            } else {
                rest = &rest[n..];
            }
        }
    }

    /// Prints the longest prefix of `run` the batch can place and returns
    /// its length; 0 when the first character needs [`Core::print_slow`].
    /// Only called on the plain print path.
    fn print_batch(&mut self, run: &[char], cluster: bool, unicode: bool) -> usize {
        let c0 = run[0];
        let props = unicode::props(c0);
        // The grapheme break property of the last character placed, for
        // the break check of the next one.
        let mut gb = props.grapheme_break();
        let mut width = if u32::from(c0) <= 0xFF {
            1
        } else {
            if !unicode || (cluster && !self.starts_cluster(gb)) {
                return 0;
            }
            props.width()
        };
        if width == 0 {
            return 0;
        }

        // Cells of the current row segment, written to the row at once.
        // Sized for a whole row plus the spacer tail written past a narrow
        // cell (overwritten by the next cell or left out of the write).
        let mut buf = std::mem::take(&mut self.batch);
        let need = usize::from(self.cols()) + 1;
        if buf.len() < need {
            buf.resize(need, Cell::EMPTY);
        }
        let templates = [
            Cell::char_template(StyleId::DEFAULT, Wide::Narrow),
            Cell::char_template(StyleId::DEFAULT, Wide::Narrow),
            Cell::char_template(StyleId::DEFAULT, Wide::Wide),
        ];
        let tail = spacer(Wide::SpacerTail);
        let mut i = 0;
        let consumed = loop {
            // One row segment: `run[i]` has `width` and starts a new cell.
            if self.screen.cursor.pending_wrap {
                self.print_wrap();
            }
            let y = self.screen.cursor.y;
            let limit = self.right_limit();
            let start = self.screen.cursor.x;
            let mut col = start;
            let end = loop {
                if col + u16::from(width) > limit {
                    // A wide character with no room for both columns: the
                    // cell left over becomes a spacer head (or a blank at
                    // a right margin) and the character goes to the next
                    // row.
                    self.flush(y, start, &buf[..usize::from(col - start)]);
                    self.screen.cursor.x = col;
                    if limit - self.region.left <= 1 {
                        break Some(i);
                    }
                    let head = if limit == self.cols() {
                        Wide::SpacerHead
                    } else {
                        Wide::Narrow
                    };
                    self.write_cell(y, col, spacer(head));
                    self.print_wrap();
                    break None;
                }
                let n = usize::from(col - start);
                buf[n] = Cell::narrow_from_template(templates[usize::from(width)], run[i] as u32);
                buf[n + 1] = tail;
                col += u16::from(width);
                i += 1;
                if i == run.len() {
                    self.flush(y, start, &buf[..usize::from(col - start)]);
                    self.advance_after_print(col, limit);
                    break Some(i);
                }
                (width, gb) = batch_width(gb, run[i], cluster, unicode);
                if width == 0 {
                    self.flush(y, start, &buf[..usize::from(col - start)]);
                    self.advance_after_print(col, limit);
                    break Some(i);
                }
                if col >= limit {
                    self.flush(y, start, &buf[..usize::from(col - start)]);
                    self.advance_after_print(col, limit);
                    break None;
                }
            };
            if let Some(consumed) = end {
                break consumed;
            }
        };
        self.batch = buf;
        if consumed > 0 {
            self.previous_char = Some(run[consumed - 1]);
        }
        consumed
    }

    /// With mode 2027 on, whether a codepoint above U+00FF printed now
    /// starts a new cell, decided the way Ghostty's batch does; false when
    /// only [`Core::print_slow`] can tell.
    fn starts_cluster(&self, gb: GraphemeBreak) -> bool {
        let cursor = &self.screen.cursor;
        if cursor.pending_wrap {
            return false;
        }
        if cursor.x == 0 {
            return true;
        }
        let row = self.active_row(cursor.y);
        let mut prev = row.cell(cursor.x - 1);
        if prev.wide() == Wide::SpacerTail && cursor.x >= 2 {
            prev = row.cell(cursor.x - 2);
        }
        match prev.content() {
            CellContent::Empty => true,
            CellContent::Grapheme(_) => false,
            CellContent::Char(p) => breaks(unicode::props(p).grapheme_break(), gb),
        }
    }

    /// Writes batch cells at `(x, y)`: at once when no cell they replace is
    /// part of a wide character, otherwise one at a time with
    /// [`Core::write_cell`].
    #[inline(always)]
    fn flush(&mut self, y: u16, x: u16, cells: &[Cell]) {
        if cells.is_empty() {
            return;
        }
        let style = self.screen.cursor.style;
        let protected = self.screen.cursor.protected;
        let mut row = self.screen.pages.active_row_mut(y);
        if !row.write_cells(x, cells, &style, protected) {
            for (k, &cell) in cells.iter().enumerate() {
                self.write_cell(y, x + k as u16, cell);
            }
        } else if self.screen.cursor.decorates() {
            self.decorate(y, x, cells.len() as u16);
        }
    }

    /// Gives the `n` cells just written from `(x, y)` the cursor's
    /// hyperlink and semantic content (Ghostty's `printCell` sets both on
    /// every cell it writes, spacers included).
    #[cold]
    #[inline(never)]
    fn decorate(&mut self, y: u16, x: u16, n: u16) {
        let screen = &mut self.screen;
        let cursor = &screen.cursor;
        screen.pages.active_row_mut(y).decorate(
            x,
            n,
            cursor.semantic_content,
            cursor.hyperlink.as_ref(),
        );
    }

    /// Ghostty's `writeCell`: replaces cell `(x, y)` with a print-path cell
    /// in the pen's style and protection. Replacing one half of a wide
    /// character with something of another width clears the other half,
    /// and near the left edge also turns a spacer head at the end of the
    /// row above into a plain cell.
    #[inline(never)]
    pub(super) fn write_cell(&mut self, y: u16, x: u16, cell: Cell) {
        let cols = self.cols();
        let old = self.active_row(y).cell(x).wide();
        if old != cell.wide() {
            match old {
                Wide::Wide if x < cols - 1 => {
                    self.clear_cells(y, x + 1..x + 2);
                    self.unwrap_spacer_head_above(y, x);
                }
                Wide::SpacerTail if x > 0 => {
                    self.clear_cells(y, x - 1..x);
                    self.unwrap_spacer_head_above(y, x);
                }
                _ => {}
            }
        }
        let style = self.screen.cursor.style;
        let protected = self.screen.cursor.protected;
        self.screen
            .pages
            .active_row_mut(y)
            .put_cell(x, cell, &style, protected);
        if self.screen.cursor.decorates() {
            self.decorate(y, x, 1);
        }
    }

    /// Blanks `cols` of row `y` with the pen's background (Ghostty's
    /// `clearCells` with `blankCell`).
    pub(super) fn clear_cells(&mut self, y: u16, cols: std::ops::Range<u16>) {
        let blank = self.screen.cursor.blank_style();
        self.screen.pages.active_row_mut(y).erase(cols, &blank);
    }

    /// A wide character written at column 0 or 1 of row `y` may have
    /// wrapped there from the row above, leaving a spacer head at its
    /// end. When that character is overwritten the head becomes a plain
    /// cell. Ghostty does not mark the row dirty for this; it looks the
    /// same either way.
    fn unwrap_spacer_head_above(&mut self, y: u16, x: u16) {
        if y == 0 || x > 1 {
            return;
        }
        let last = self.cols() - 1;
        let mut row = self.screen.pages.active_row_mut(y - 1);
        if row.as_ref().cell(last).wide() == Wide::SpacerHead {
            row.set_wide(last, Wide::Narrow);
        }
    }

    /// Ghostty's `print`: one codepoint with every rule (see the module
    /// docs).
    #[inline(never)]
    pub(crate) fn print_slow(&mut self, c: char) {
        // Ghostty draws nothing on the status line: printing is dropped
        // before anything else, so a single shift stays pending.
        if self.reports.status_display != StatusDisplay::Main {
            return;
        }
        let set = self.screen.charset.take_print_set();
        // A pending single shift was used up, whether or not the character
        // takes a cell.
        self.update_print_path();

        let cluster = self.modes.get(Mode::GraphemeCluster);
        if u32::from(c) > 0xFF && cluster && self.screen.cursor.x > 0 && self.join_cluster(c) {
            return;
        }

        // Latin-1 is always one column; Ghostty skips the table for it.
        let width = if u32::from(c) <= 0xFF {
            1
        } else {
            unicode::width(c)
        };
        if width == 0 {
            // With mode 2027 a zero-width codepoint that did not join the
            // previous cluster is dropped.
            if !cluster {
                self.attach_zero_width(c);
            }
            return;
        }

        self.previous_char = Some(c);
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
        if self.modes.get(Mode::Insert) && self.screen.cursor.x + u16::from(width) < self.cols() {
            self.insert_blanks(u16::from(width));
        }

        let mut limit = self.right_limit();
        let mapped = set.map(c);
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
        if width == 1 {
            self.write_cell(y, x, narrow(mapped));
        } else if limit - self.region.left > 1 {
            if x == limit - 1 {
                // Without autowrap a wide character that does not fit is
                // not printed and the cursor stays, as in xterm.
                if !self.modes.get(Mode::Wraparound) {
                    return;
                }
                let head = if limit == self.cols() {
                    Wide::SpacerHead
                } else {
                    Wide::Narrow
                };
                self.write_cell(y, x, spacer(head));
                self.print_wrap();
                limit = self.right_limit();
            }
            let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
            self.write_cell(y, x, Cell::with_char(mapped, StyleId::DEFAULT, Wide::Wide));
            self.screen.cursor.x += 1;
            self.write_cell(y, x + 1, spacer(Wide::SpacerTail));
        } else {
            // A one-column region cannot hold a wide character; Ghostty
            // writes an empty cell.
            self.write_cell(y, x, spacer(Wide::Narrow));
        }

        if self.screen.cursor.x == limit - 1 {
            self.screen.cursor.pending_wrap = true;
        } else {
            self.screen.cursor.x += 1;
        }
    }

    /// Mode 2027: if `c` continues the cluster of the previous cell, add it
    /// there (applying its width effect) and return true. False when `c`
    /// starts a new cluster. The cursor is not at column 0.
    fn join_cluster(&mut self, c: char) -> bool {
        let cols = self.cols();
        let mut limit = self.right_limit();
        let wraparound = self.modes.get(Mode::Wraparound);
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);

        // The cell holding the previous cluster: left of the cursor, or
        // under it when the cursor waits to wrap (or, without autowrap,
        // sits on a written last column).
        let mut left = if wraparound {
            u16::from(!self.screen.cursor.pending_wrap)
        } else if x != limit - 1 {
            1
        } else {
            u16::from(self.active_row(y).cell(x).content() == CellContent::Empty)
        };
        if self.active_row(y).cell(x - left).wide() == Wide::SpacerTail && x > left {
            left += 1;
        }
        let px = x - left;
        let prev = self.active_row(y).cell(px);
        let cps: Vec<char> = match prev.content() {
            CellContent::Empty => return false,
            CellContent::Char(base) => vec![base],
            CellContent::Grapheme(g) => self.active_row(y).grapheme(g).to_vec(),
        };

        // Replay the stored codepoints: with mode 2027 off they were
        // attached without the break rules, so the cell may hold breaks,
        // which reset the state.
        let mut state = BreakState::default();
        let mut last = cps[0];
        for &next in &cps[1..] {
            unicode::grapheme_break(
                unicode::props(last).grapheme_break(),
                unicode::props(next).grapheme_break(),
                &mut state,
            );
            last = next;
        }
        if unicode::grapheme_break(
            unicode::props(last).grapheme_break(),
            unicode::props(c).grapheme_break(),
            &mut state,
        ) {
            return false;
        }

        // Where the cluster ends up.
        let (mut cx, mut cy) = (px, y);
        match unicode::width_effect(last, c) {
            WidthEffect::Ignore => return true,
            WidthEffect::Wide if prev.wide() != Wide::Wide => {
                self.screen.cursor.x = px;
                if px == limit - 1 {
                    // No room for the second column: move the cluster to
                    // the next row.
                    if !wraparound {
                        return true;
                    }
                    let head = if limit == cols {
                        self.screen.pages.active_row_mut(y).set_soft_wrapped(true);
                        Wide::SpacerHead
                    } else {
                        Wide::Narrow
                    };
                    self.write_cell(y, px, spacer(head));
                    self.print_wrap();
                    limit = self.right_limit();
                    (cx, cy) = (self.screen.cursor.x, self.screen.cursor.y);
                    self.write_cell(
                        cy,
                        cx,
                        Cell::with_char(cps[0], StyleId::DEFAULT, Wide::Wide),
                    );
                    if cps.len() > 1 {
                        self.screen.pages.active_row_mut(cy).set_cluster(cx, &cps);
                    }
                } else {
                    self.screen.pages.active_row_mut(y).set_wide(px, Wide::Wide);
                }
                self.screen.cursor.x += 1;
                let (tx, ty) = (self.screen.cursor.x, self.screen.cursor.y);
                self.write_cell(ty, tx, spacer(Wide::SpacerTail));
                if tx == limit - 1 {
                    self.screen.cursor.pending_wrap = true;
                } else {
                    self.screen.cursor.x += 1;
                }
            }
            WidthEffect::Narrow if prev.wide() == Wide::Wide => {
                let mut row = self.screen.pages.active_row_mut(y);
                row.set_wide(px, Wide::Narrow);
                if px < cols - 1 {
                    row.set_wide(px + 1, Wide::Narrow);
                }
                self.screen.cursor.pending_wrap = false;
                self.screen.cursor.x = (px + 1).min(limit - 1);
            }
            _ => {}
        }

        let cursor_y = self.screen.cursor.y;
        self.screen.pages.active_row_mut(cursor_y).mark_dirty();
        self.screen.pages.active_row_mut(cy).append_grapheme(cx, c);
        true
    }

    /// Mode 2027 off: attach a zero-width codepoint to the cell before the
    /// cursor (or under it while a wrap is pending), if that cell has text.
    /// A variation selector attaches only to an emoji.
    fn attach_zero_width(&mut self, c: char) {
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
        let left =
            u16::from(!(self.modes.get(Mode::Wraparound) && self.screen.cursor.pending_wrap));
        if x < left {
            return;
        }
        let mut px = x - left;
        if self.active_row(y).cell(px).wide() == Wide::SpacerTail {
            if px == 0 {
                return;
            }
            px -= 1;
        }
        let base = match self.active_row(y).cell(px).content() {
            CellContent::Empty => return,
            CellContent::Char(b) => b,
            CellContent::Grapheme(g) => self.active_row(y).grapheme(g)[0],
        };
        if (c == unicode::VS15 || c == unicode::VS16)
            && unicode::props(base).grapheme_break() != GraphemeBreak::ExtendedPictographic
        {
            return;
        }
        let mut row = self.screen.pages.active_row_mut(y);
        row.append_grapheme(px, c);
        // Ghostty leaves the row clean here. The cell's text changed, and
        // the renderer redraws only dirty rows, so kimbo-vt marks it.
        row.mark_dirty();
    }

    /// Move the cursor to `end`, the column after the last one written. At
    /// the right limit the cursor stays on the last column with a pending
    /// wrap.
    #[inline(always)]
    pub(super) fn advance_after_print(&mut self, end: u16, limit: u16) {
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
    pub(super) fn print_wrap(&mut self) {
        let mark_wrap = self.screen.cursor.x == self.cols() - 1;
        if mark_wrap {
            self.screen
                .pages
                .active_row_mut(self.screen.cursor.y)
                .set_soft_wrapped(true);
        }
        // The line feed may end input started with OSC 133 `I`; a wrap is
        // not the end of the line, so the cursor keeps what it writes. A
        // prompt that wraps continues on the new row.
        let semantic = self.screen.cursor.semantic_content;
        let clear_eol = self.screen.cursor.semantic_clear_eol;
        self.index();
        self.screen.cursor.x = self.region.left;
        if semantic != SemanticContent::Output {
            self.screen.cursor.semantic_content = semantic;
            self.screen.cursor.semantic_clear_eol = clear_eol;
            if semantic == SemanticContent::Prompt {
                let y = self.screen.cursor.y;
                self.screen
                    .pages
                    .active_row_mut(y)
                    .set_prompt(PromptKind::PromptContinuation);
            }
        }
        if mark_wrap {
            self.screen
                .pages
                .active_row_mut(self.screen.cursor.y)
                .set_wrap_continuation(true);
        }
    }
}

/// The width of `c` printed right after a character whose grapheme break
/// property is `prev_gb` in the same batch, or 0 if the batch must stop
/// before it: a zero-width codepoint, one that joins the previous cluster
/// (mode 2027), or anything above U+00FF when the batch may not place it.
/// Also returns `c`'s grapheme break property.
#[inline(always)]
fn batch_width(
    prev_gb: GraphemeBreak,
    c: char,
    cluster: bool,
    unicode: bool,
) -> (u8, GraphemeBreak) {
    let props = unicode::props(c);
    let gb = props.grapheme_break();
    if u32::from(c) <= 0xFF {
        return (1, gb);
    }
    if !unicode || (cluster && !breaks(prev_gb, gb)) {
        return (0, gb);
    }
    (props.width(), gb)
}
