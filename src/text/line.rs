//! Rows as text, logical lines and the copy rules.
//!
//! A row as text follows kimbo-vt's `links.rs` (Ghostty's plain-text
//! formatter): each character once, at the cell it starts on, with every
//! code point of its grapheme cluster; [`CellWidth::Spacer`] cells (the
//! second half of a wide character, or the empty last cell of a row whose
//! wide character moved to the next row) are skipped; blank cells become
//! spaces only when text follows on the row or the row is soft-wrapped;
//! trailing blanks are trimmed except on a soft-wrapped row, so joining the
//! rows of a soft-wrapped run gives the line exactly.
//!
//! Copy ([`text_in`]) applies the same rules to the selected cells: each
//! row is cut to the selected cells and trimmed, except a soft-wrapped row
//! that goes on into the selection, which keeps every cell and is joined to
//! the next row without a newline; rows are joined with `\n`; U+00A0
//! becomes a space; a rectangle copies each row's columns, trimmed.

use super::GridPoint;
use crate::engine::{CellText, CellWidth, RenderRow, TerminalEngine};

/// How many rows above and below a row a logical line is joined over.
pub const MAX_WRAP_ROWS: usize = 16;

/// A soft-wrapped run of rows as one line of text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogicalLine {
    pub text: String,
    /// `cells[i]` is the cell the `i`-th char of `text` starts on (every
    /// code point of a cluster names the cluster's cell).
    pub cells: Vec<GridPoint>,
    pub first_y: isize,
    pub last_y: isize,
    /// The first row starts the line: the row above it is not
    /// soft-wrapped into it. `false` when the join stopped at the
    /// `max_rows` cap. The oldest history row counts as a start.
    pub starts_line: bool,
    /// The last row ends the line (it is not soft-wrapped).
    pub ends_line: bool,
}

/// Calls `put` with each char of `row`'s columns `from..=to` and the column
/// it starts on. Blanks become spaces only before text, or at the end too
/// when `keep_blanks`.
fn row_chars(
    row: &RenderRow,
    from: usize,
    to: usize,
    keep_blanks: bool,
    mut put: impl FnMut(char, u16),
) {
    let mut blanks: Vec<u16> = Vec::new();
    let end = to.min(row.cells.len().saturating_sub(1));
    for x in from..=end {
        let Some(cell) = row.cells.get(x) else { break };
        if cell.width == CellWidth::Spacer {
            continue;
        }
        let col = x as u16;
        match &cell.text {
            CellText::Empty | CellText::Char(' ') => blanks.push(col),
            CellText::Char(c) => {
                blanks.drain(..).for_each(|b| put(' ', b));
                put(*c, col);
            }
            CellText::Cluster(s) => {
                blanks.drain(..).for_each(|b| put(' ', b));
                s.chars().for_each(|c| put(c, col));
            }
        }
    }
    if keep_blanks {
        blanks.drain(..).for_each(|b| put(' ', b));
    }
}

/// `from`, moved onto the wide character when it is that character's
/// second half.
fn widen_start(row: &RenderRow, from: usize) -> usize {
    match (
        row.cells.get(from),
        from.checked_sub(1).and_then(|p| row.cells.get(p)),
    ) {
        (Some(c), Some(prev)) if c.width == CellWidth::Spacer && prev.width == CellWidth::Wide => {
            from - 1
        }
        _ => from,
    }
}

fn read(engine: &dyn TerminalEngine, y: isize) -> Option<RenderRow> {
    let mut row = RenderRow::default();
    engine.read_row(y, &mut row).then_some(row)
}

fn line_of(rows: &[RenderRow], first_y: isize, starts_line: bool) -> LogicalLine {
    let mut line = LogicalLine {
        text: String::new(),
        cells: Vec::new(),
        first_y,
        last_y: first_y + rows.len() as isize - 1,
        starts_line,
        ends_line: !rows.last().is_some_and(|r| r.wrapped),
    };
    for (i, row) in rows.iter().enumerate() {
        let y = first_y + i as isize;
        row_chars(row, 0, usize::MAX, row.wrapped, |c, col| {
            line.text.push(c);
            line.cells.push(GridPoint { y, col });
        });
    }
    line
}

/// Row `y` alone as text. `None` for a row outside history and screen.
pub fn row_line(engine: &dyn TerminalEngine, y: isize) -> Option<LogicalLine> {
    let row = read(engine, y)?;
    let above = y > -(engine.history_len() as isize);
    let starts_line = !(above && read(engine, y - 1).is_some_and(|r| r.wrapped));
    Some(line_of(&[row], y, starts_line))
}

/// The soft-wrapped run through row `y`, joined, over at most `max_rows`
/// rows above and below `y`. `None` for a row outside history and screen.
pub fn logical_line(engine: &dyn TerminalEngine, y: isize, max_rows: usize) -> Option<LogicalLine> {
    let oldest = -(engine.history_len() as isize);
    let mut rows = vec![read(engine, y)?];
    let mut first_y = y;
    let mut starts_line = true;
    // Rows above are pushed newest first, then put in order.
    while first_y > oldest {
        let Some(prev) = read(engine, first_y - 1).filter(|r| r.wrapped) else {
            break;
        };
        if (y - first_y) as usize >= max_rows {
            starts_line = false;
            break;
        }
        rows.push(prev);
        first_y -= 1;
    }
    rows.reverse();
    let mut last_y = y;
    while rows.last().is_some_and(|r| r.wrapped) && ((last_y - y) as usize) < max_rows {
        let Some(next) = read(engine, last_y + 1) else {
            break;
        };
        rows.push(next);
        last_y += 1;
    }
    Some(line_of(&rows, first_y, starts_line))
}

/// The text of the cells from `start` to `end`, both included, by the copy
/// rules (see the [module docs](self)). With `block`, the columns between
/// the two points on every row between them.
pub fn text_in(
    engine: &dyn TerminalEngine,
    start: GridPoint,
    end: GridPoint,
    block: bool,
) -> String {
    let (start, end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let (left, right) = (
        start.col.min(end.col) as usize,
        start.col.max(end.col) as usize,
    );
    let mut out = String::new();
    let mut row = RenderRow::default();
    let mut joined = false;
    let mut first = true;
    let oldest = -(engine.history_len() as isize);
    let bottom = engine.size().1 as isize - 1;
    for y in start.y.max(oldest)..=end.y.min(bottom) {
        if !engine.read_row(y, &mut row) {
            continue;
        }
        let (from, to) = if block {
            (left, right)
        } else {
            (
                if y == start.y { start.col as usize } else { 0 },
                if y == end.y {
                    end.col as usize
                } else {
                    usize::MAX
                },
            )
        };
        let from = if block || y == start.y {
            widen_start(&row, from)
        } else {
            from
        };
        if !first && !joined {
            out.push('\n');
        }
        first = false;
        joined = !block && row.wrapped && y != end.y;
        row_chars(&row, from, to, joined, |c, _| {
            out.push(if c == '\u{a0}' { ' ' } else { c })
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::KimboVtEngine;
    use crate::text::{anchor, locate};

    /// Every engine built in: kimbo-vt, plus alacritty with the feature.
    fn engines(cols: u16, rows: u16, scrollback: usize) -> Vec<Box<dyn TerminalEngine>> {
        #[allow(
            unused_mut,
            reason = "pushed to only with the engine-alacritty feature"
        )]
        let mut all: Vec<Box<dyn TerminalEngine>> =
            vec![Box::new(KimboVtEngine::new(cols, rows, scrollback))];
        #[cfg(feature = "engine-alacritty")]
        all.push(Box::new(crate::engine::AlacrittyEngine::new(
            cols, rows, scrollback,
        )));
        all
    }

    fn fed(cols: u16, rows: u16, scrollback: usize, bytes: &str) -> Vec<Box<dyn TerminalEngine>> {
        let mut all = engines(cols, rows, scrollback);
        for e in &mut all {
            e.feed(bytes.as_bytes());
        }
        all
    }

    fn gp(y: isize, col: u16) -> GridPoint {
        GridPoint { y, col }
    }

    #[test]
    fn wide_and_clustered_text_maps_to_cells() {
        fn cols_of(e: &mut dyn TerminalEngine) -> Vec<u16> {
            e.feed("a日b👍🏽c".as_bytes());
            let line = row_line(e, 0).unwrap();
            assert_eq!(line.text, "a日b👍🏽c");
            assert_eq!(line.cells.len(), line.text.chars().count());
            assert!(line.cells.iter().all(|p| p.y == 0));
            let mut cols: Vec<u16> = line.cells.iter().map(|p| p.col).collect();
            cols.dedup();
            cols
        }
        // kimbo-vt clusters the emoji and its skin tone in one cell.
        assert_eq!(cols_of(&mut KimboVtEngine::new(20, 3, 10)), [0, 1, 3, 4, 6]);
        // alacritty has no grapheme clustering: the modifier U+1F3FD takes a
        // wide cell of its own, so its grid holds `c` at column 8. Each char
        // is still copied once.
        #[cfg(feature = "engine-alacritty")]
        assert_eq!(
            cols_of(&mut crate::engine::AlacrittyEngine::new(20, 3, 10)),
            [0, 1, 3, 4, 6, 8]
        );
    }

    #[test]
    fn wrapped_rows_join_into_one_line() {
        for e in fed(10, 4, 10, "0123456789abc") {
            let line = logical_line(&*e, 1, 16).unwrap();
            assert_eq!(line.text, "0123456789abc");
            assert_eq!((line.first_y, line.last_y), (0, 1));
            assert!(line.starts_line && line.ends_line);
            assert_eq!(line.cells[10], gp(1, 0));
            // The same run from its first row.
            assert_eq!(logical_line(&*e, 0, 16).unwrap(), line);
            assert_eq!(row_line(&*e, 0).unwrap().text, "0123456789");
            let second = row_line(&*e, 1).unwrap();
            assert_eq!(second.text, "abc");
            assert!(!second.starts_line);
        }
    }

    #[test]
    fn wide_char_moved_to_next_row_skips_spacer() {
        for e in fed(5, 4, 10, "abcd日") {
            let line = logical_line(&*e, 0, 16).unwrap();
            assert_eq!(line.text, "abcd日");
            assert_eq!(line.cells[4], gp(1, 0));
            assert_eq!(text_in(&*e, gp(0, 0), gp(1, 1), false), "abcd日");
        }
    }

    #[test]
    fn trailing_blanks_trimmed_but_kept_at_wrap() {
        for e in fed(6, 6, 10, "ab   cd\r\nx   \r\n") {
            let line = logical_line(&*e, 0, 16).unwrap();
            assert_eq!(line.text, "ab   cd");
            assert_eq!(row_line(&*e, 0).unwrap().text, "ab   c");
            assert_eq!(row_line(&*e, 2).unwrap().text, "x");
            assert_eq!(row_line(&*e, 3).unwrap().text, "");
        }
        // A space right at the wrap point stays.
        for e in fed(4, 4, 10, "abc d") {
            assert_eq!(logical_line(&*e, 1, 16).unwrap().text, "abc d");
        }
        for e in fed(4, 4, 10, "abcd e") {
            assert_eq!(logical_line(&*e, 0, 16).unwrap().text, "abcd e");
        }
    }

    #[test]
    fn text_in_follows_copy_rules() {
        for e in fed(20, 4, 10, "foo   \r\nbar baz") {
            assert_eq!(text_in(&*e, gp(0, 0), gp(1, 6), false), "foo\nbar baz");
            // Reversed points copy the same.
            assert_eq!(text_in(&*e, gp(1, 6), gp(0, 0), false), "foo\nbar baz");
            // Cut to the selected cells.
            assert_eq!(text_in(&*e, gp(0, 1), gp(1, 2), false), "oo\nbar");
            // Past the text: trimmed.
            assert_eq!(text_in(&*e, gp(0, 0), gp(0, 19), false), "foo");
        }
        for e in fed(20, 4, 10, "a\u{a0}b") {
            assert_eq!(text_in(&*e, gp(0, 0), gp(0, 19), false), "a b");
        }
        for e in fed(20, 4, 10, "abcd\r\nefgh") {
            assert_eq!(text_in(&*e, gp(0, 1), gp(1, 2), true), "bc\nfg");
            // The corners can be given either way round.
            assert_eq!(text_in(&*e, gp(0, 2), gp(1, 1), true), "bc\nfg");
        }
        for e in fed(20, 4, 10, "日x") {
            // A start on the second half of the wide char takes all of it.
            assert_eq!(text_in(&*e, gp(0, 1), gp(0, 2), false), "日x");
            // An end on its first half copies it once.
            assert_eq!(text_in(&*e, gp(0, 0), gp(0, 0), false), "日");
        }
        // A soft-wrapped row joins the next without a newline and keeps its
        // blanks; a wrapped last row of the selection is trimmed.
        for e in fed(4, 4, 10, "ab  cd  efgh") {
            assert_eq!(text_in(&*e, gp(0, 0), gp(2, 3), false), "ab  cd  efgh");
            assert_eq!(text_in(&*e, gp(0, 0), gp(1, 3), false), "ab  cd");
        }
        // The cursor's row past the end of the text copies nothing more.
        for e in fed(10, 4, 10, "one\r\ntwo\r\n") {
            assert_eq!(text_in(&*e, gp(0, 0), gp(3, 9), false), "one\ntwo\n\n");
        }
    }

    #[test]
    fn max_rows_caps_the_join() {
        let chars: String = (0..100).map(|i| (b'a' + (i % 26) as u8) as char).collect();
        for e in fed(4, 20, 100, &chars) {
            assert_eq!(e.history_len(), 5);
            let line = logical_line(&*e, 12, 16).unwrap();
            assert_eq!(line.first_y, -4);
            assert_eq!(line.last_y, 19);
            assert!(line.last_y - line.first_y <= 32);
            assert!(!line.starts_line, "the join stopped at the cap");
            assert!(line.ends_line);
            assert_eq!(line.text.len(), 24 * 4);
            assert_eq!(line.text, chars[4..]);
            // Uncapped from the oldest row: the whole run, starting there.
            let all = logical_line(&*e, -5, 100).unwrap();
            assert_eq!(all.text, chars);
            assert!(all.starts_line);
            // A cap of 0 is the row itself.
            let one = logical_line(&*e, 12, 0).unwrap();
            assert_eq!((one.first_y, one.last_y), (12, 12));
        }
    }

    #[test]
    fn anchor_and_locate_round_trip() {
        let mut text = String::new();
        for i in 0..30 {
            text.push_str(&format!("line {i}\r\n"));
        }
        for e in fed(20, 5, 100, &text) {
            let history = e.history_len() as isize;
            assert!(history > 0);
            for y in -history..5 {
                for col in [0, 7, 19] {
                    let p = gp(y, col);
                    let t = anchor(&*e, p).unwrap();
                    assert_eq!(locate(&*e, t), Some(p));
                }
            }
            assert_eq!(anchor(&*e, gp(-history - 1, 0)), None);
            assert_eq!(anchor(&*e, gp(5, 0)), None);
        }
    }

    #[test]
    fn text_points_follow_rows_as_output_scrolls() {
        let mut e = KimboVtEngine::new(20, 5, 100);
        e.feed(b"first\r\n");
        let t = anchor(&e, gp(0, 2)).unwrap();
        e.feed(b"a\r\nb\r\nc\r\nd\r\ne\r\n");
        let now = locate(&e, t).unwrap();
        assert_eq!(now, gp(-2, 2));
        assert_eq!(row_line(&e, now.y).unwrap().text, "first");
    }

    #[test]
    fn rows_outside_give_none() {
        for e in fed(10, 3, 10, "x") {
            assert!(row_line(&*e, 3).is_none());
            assert!(logical_line(&*e, -1, 16).is_none());
            assert_eq!(text_in(&*e, gp(5, 0), gp(6, 0), false), "");
            // A range far past history and screen reads only the rows that
            // exist (without the clamp this loops over every number).
            let far = gp(isize::MIN / 2, 0);
            assert_eq!(text_in(&*e, far, gp(isize::MAX / 2, 0), false), "x\n\n");
        }
    }
}
