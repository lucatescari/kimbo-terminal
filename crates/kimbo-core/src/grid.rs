//! The reads the text rules make on a terminal grid.

use kimbo_vt::{RenderRow, RowId};

/// A terminal grid as the text rules read it: rows numbered `0` for the top
/// of the screen and negative for history (`-1` the newest).
pub trait Grid {
    /// `(cols, rows)`.
    fn size(&self) -> (u16, u16);
    /// Read row `y` into `out`: `0` is the top of the screen, negative rows
    /// are history (`-1` the newest). `false` leaves `out` as it was, for a
    /// row outside history and screen.
    ///
    /// Cell colours are unresolved (`Color::Default`, palette index or
    /// direct).
    /// `RenderCell::hyperlink` ids are engine specific: they name one link
    /// within this engine only (kimbo-vt keeps them per screen), mean
    /// nothing to another engine, and an engine without link support fills
    /// `None`. Compare them only with ids read from the same engine.
    fn read_row(&self, y: isize, out: &mut RenderRow) -> bool;
    /// How many rows of history there are.
    fn history_len(&self) -> usize;
    /// A name for row `y` (numbered as in [`Self::read_row`]) that keeps
    /// naming that row as output scrolls it into history, until it is
    /// evicted. `None` for a row outside history and screen. How long an id
    /// keeps resolving is engine specific: with row id support it
    /// follows the row until the row is gone; without, it may stop at the
    /// next change that can move rows.
    fn row_id_at(&self, y: isize) -> Option<RowId>;
    /// Where row `id` is now, numbered as in [`Self::read_row`]. `None`
    /// once the row is gone, or for a row of the other screen.
    fn row_y(&self, id: RowId) -> Option<isize>;
    /// The command line being typed at the shell's prompt (OSC 133:
    /// from the end of the prompt, `133;B`, to the last cell typed), as
    /// `(row, column)` pairs numbered as in [`Self::read_row`], both
    /// inclusive. `None` when the cursor is not in the input of a marked
    /// prompt, when nothing is typed, and for engines that do not track
    /// the marks' cells.
    fn command_input(&self) -> Option<((isize, u16), (isize, u16))> {
        None
    }
    /// The alternate screen is active.
    fn alt_screen(&self) -> bool;
    /// The cursor's `(x, y)` on the screen.
    fn cursor_pos(&self) -> (u16, u16);
}

impl Grid for kimbo_vt::Terminal {
    fn size(&self) -> (u16, u16) {
        kimbo_vt::Terminal::size(self)
    }

    fn read_row(&self, y: isize, out: &mut RenderRow) -> bool {
        kimbo_vt::Terminal::read_row(self, y, out)
    }

    fn history_len(&self) -> usize {
        kimbo_vt::Terminal::history_len(self)
    }

    fn row_id_at(&self, y: isize) -> Option<RowId> {
        let at = usize::try_from(kimbo_vt::Terminal::history_len(self) as isize + y).ok()?;
        // kimbo-vt counts scrollback and active area together; past the
        // screen's last row it has no row.
        kimbo_vt::Terminal::row_id_at(self, at)
    }

    fn row_y(&self, id: RowId) -> Option<isize> {
        let at = kimbo_vt::Terminal::row_y(self, id)?;
        Some(at as isize - kimbo_vt::Terminal::history_len(self) as isize)
    }

    fn command_input(&self) -> Option<((isize, u16), (isize, u16))> {
        kimbo_vt::Terminal::command_input(self)
    }

    fn alt_screen(&self) -> bool {
        self.alt_screen_active()
    }

    fn cursor_pos(&self) -> (u16, u16) {
        let c = self.cursor();
        (c.x, c.y)
    }
}

#[cfg(test)]
pub(crate) fn test_term(cols: u16, rows: u16, scrollback_lines: usize) -> kimbo_vt::Terminal {
    kimbo_vt::Terminal::new(
        cols,
        rows,
        kimbo_vt::Config {
            scrollback_lines,
            ..Default::default()
        },
    )
}
