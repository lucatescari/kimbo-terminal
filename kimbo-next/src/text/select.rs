//! The selection model: what a drag, a double or triple click, an Option
//! drag or Select All covers, held on row ids so it follows the text as
//! output scrolls it, and ends once its rows are gone.
//!
//! The rules are xterm.js 5's, today's app's defaults: a drag selects by
//! cell halves (a press and release on one boundary selects nothing), a
//! word is found as in xterm's `_getWordAt` with its default
//! [`WORD_SEPARATORS`], a line is the logical line (every row of a
//! soft-wrapped run), and a block takes the columns between the two
//! boundaries on every row between them.

use super::{anchor, locate, logical_line, text_in, GridPoint, TextPoint, MAX_WRAP_ROWS};
use crate::engine::{CellText, CellWidth, RenderRow, TerminalEngine};

/// xterm.js's default `wordSeparator`, which today's app keeps.
pub const WORD_SEPARATORS: &str = " ()[]{}',\"`";

/// Which half of a cell the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Left,
    Right,
}

/// A selection end: a cell, held by its row id, and the half of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelPoint {
    pub at: TextPoint,
    pub side: Side,
}

/// How a selection grows: by cell halves (a drag), words (a double
/// click), logical lines (a triple click) or as a rectangle (Option drag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionMode {
    Cell,
    Word,
    Line,
    Block,
}

/// The cells a selection covers now, both ends included. For a block,
/// columns `start.col..=end.col` on every row from `start.y` to `end.y`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: GridPoint,
    pub end: GridPoint,
    pub block: bool,
}

impl Span {
    /// Whether cell `p` is selected.
    pub fn contains(&self, p: GridPoint) -> bool {
        if self.block {
            (self.start.y..=self.end.y).contains(&p.y)
                && (self.start.col..=self.end.col).contains(&p.col)
        } else {
            self.start <= p && p <= self.end
        }
    }
}

/// A selection: where it started (`anchor`) and where the pointer is
/// (`head`), in either order.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub mode: SelectionMode,
    pub anchor: SelPoint,
    pub head: SelPoint,
}

impl Selection {
    /// A selection that starts and ends at `at` (its column clamped to the
    /// grid, as [`Self::extend`] clamps). In `Cell` and `Block` mode
    /// it covers nothing yet; in `Word` and `Line` mode the unit at `at`.
    /// `None` for a row outside history and screen.
    pub fn new(
        engine: &dyn TerminalEngine,
        at: GridPoint,
        side: Side,
        mode: SelectionMode,
    ) -> Option<Selection> {
        let at = GridPoint {
            col: at.col.min(engine.size().0.saturating_sub(1)),
            ..at
        };
        let point = SelPoint {
            at: anchor(engine, at)?,
            side,
        };
        Some(Selection {
            mode,
            anchor: point,
            head: point,
        })
    }

    /// Moves the head to `to`, clamped to history and screen. The head
    /// stays where it was when that row has no id.
    pub fn extend(&mut self, engine: &dyn TerminalEngine, to: GridPoint, side: Side) {
        let (cols, rows) = engine.size();
        let oldest = -(engine.history_len() as isize);
        let to = GridPoint {
            y: to.y.clamp(oldest, rows as isize - 1),
            col: to.col.min(cols.saturating_sub(1)),
        };
        if let Some(at) = anchor(engine, to) {
            self.head = SelPoint { at, side };
        }
    }

    /// The cells selected now. `None` when the selection is empty or
    /// either end's row is gone (evicted, or on the other screen).
    pub fn span(&self, engine: &dyn TerminalEngine) -> Option<Span> {
        let a = (locate(engine, self.anchor.at)?, self.anchor.side);
        let h = (locate(engine, self.head.at)?, self.head.side);
        match self.mode {
            SelectionMode::Cell => {
                let (first, last) = if a <= h { (a, h) } else { (h, a) };
                let cols = engine.size().0;
                let mut start = first.0;
                if first.1 == Side::Right {
                    start = next_cell(start, cols);
                }
                let mut end = last.0;
                if last.1 == Side::Left {
                    end = prev_cell(end, cols)?;
                }
                if start > end {
                    return None;
                }
                let start = widen_start(engine, start);
                let end = widen_end(engine, end);
                Some(Span {
                    start,
                    end,
                    block: false,
                })
            }
            SelectionMode::Word | SelectionMode::Line => {
                let unit = if self.mode == SelectionMode::Word {
                    word_at
                } else {
                    line_at
                };
                let (a0, a1) = unit(engine, a.0)?;
                let (h0, h1) = unit(engine, h.0)?;
                Some(Span {
                    start: a0.min(h0),
                    end: a1.max(h1),
                    block: false,
                })
            }
            SelectionMode::Block => {
                let edge = |(p, side): (GridPoint, Side)| p.col + u16::from(side == Side::Right);
                let (ea, eh) = (edge(a), edge(h));
                if ea == eh {
                    return None;
                }
                Some(Span {
                    start: GridPoint {
                        y: a.0.y.min(h.0.y),
                        col: ea.min(eh),
                    },
                    end: GridPoint {
                        y: a.0.y.max(h.0.y),
                        col: ea.max(eh) - 1,
                    },
                    block: true,
                })
            }
        }
    }

    /// The selected text by the copy rules ([`text_in`]). `None` when
    /// [`Self::span`] is.
    pub fn text(&self, engine: &dyn TerminalEngine) -> Option<String> {
        let span = self.span(engine)?;
        Some(text_in(engine, span.start, span.end, span.block))
    }

    /// Whether cell `p` is selected now.
    pub fn contains(&self, engine: &dyn TerminalEngine, p: GridPoint) -> bool {
        self.span(engine).is_some_and(|s| s.contains(p))
    }
}

/// The cell after `p` in reading order (the next row's first after a
/// row's last).
fn next_cell(p: GridPoint, cols: u16) -> GridPoint {
    if p.col + 1 >= cols {
        GridPoint { y: p.y + 1, col: 0 }
    } else {
        GridPoint {
            col: p.col + 1,
            ..p
        }
    }
}

/// The cell before `p` in reading order.
fn prev_cell(p: GridPoint, cols: u16) -> Option<GridPoint> {
    if p.col == 0 {
        Some(GridPoint {
            y: p.y - 1,
            col: cols.checked_sub(1)?,
        })
    } else {
        Some(GridPoint {
            col: p.col - 1,
            ..p
        })
    }
}

fn read(engine: &dyn TerminalEngine, y: isize) -> Option<RenderRow> {
    let mut row = RenderRow::default();
    engine.read_row(y, &mut row).then_some(row)
}

fn width(row: &RenderRow, col: usize) -> Option<CellWidth> {
    row.cells.get(col).map(|c| c.width)
}

/// `p`, moved onto its wide character when it is that character's second
/// half.
fn widen_start(engine: &dyn TerminalEngine, p: GridPoint) -> GridPoint {
    let Some(row) = read(engine, p.y) else {
        return p;
    };
    let col = p.col as usize;
    if col > 0
        && width(&row, col) == Some(CellWidth::Spacer)
        && width(&row, col - 1) == Some(CellWidth::Wide)
    {
        GridPoint {
            col: p.col - 1,
            ..p
        }
    } else {
        p
    }
}

/// `p`, moved onto the second half of its wide character when it is the
/// first.
fn widen_end(engine: &dyn TerminalEngine, p: GridPoint) -> GridPoint {
    let Some(row) = read(engine, p.y) else {
        return p;
    };
    let col = p.col as usize;
    if width(&row, col) == Some(CellWidth::Wide) && width(&row, col + 1) == Some(CellWidth::Spacer)
    {
        GridPoint {
            col: p.col + 1,
            ..p
        }
    } else {
        p
    }
}

/// How xterm's word search sees a cell.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    /// A blank, or a space.
    Space,
    /// One of [`WORD_SEPARATORS`] other than the space.
    Separator,
    Word,
}

/// One character on the grid: its row, its first and last column, and
/// its class.
#[derive(Clone, Copy)]
struct Unit {
    y: isize,
    from: u16,
    to: u16,
    class: Class,
}

fn class_of(text: &CellText) -> Class {
    let sep = |c: char| WORD_SEPARATORS.contains(c);
    match text {
        CellText::Empty | CellText::Char(' ') => Class::Space,
        CellText::Char(c) if sep(*c) => Class::Separator,
        CellText::Cluster(s) if s.chars().count() == 1 && s.chars().all(sep) => Class::Separator,
        _ => Class::Word,
    }
}

/// The characters of rows `first_y..=last_y`, in order. A wide character
/// is one unit over both its cells. A spacer with no wide character
/// before it (the empty last cell of a row whose wide character moved to
/// the next row) is left out, so a word goes on across it.
fn units(engine: &dyn TerminalEngine, first_y: isize, last_y: isize) -> Vec<Unit> {
    let mut out = Vec::new();
    let mut row = RenderRow::default();
    for y in first_y..=last_y {
        if !engine.read_row(y, &mut row) {
            continue;
        }
        for (x, cell) in row.cells.iter().enumerate() {
            if cell.width == CellWidth::Spacer {
                continue;
            }
            let wide =
                cell.width == CellWidth::Wide && width(&row, x + 1) == Some(CellWidth::Spacer);
            out.push(Unit {
                y,
                from: x as u16,
                to: x as u16 + u16::from(wide),
                class: class_of(&cell.text),
            });
        }
    }
    out
}

/// The word under `at`, as xterm's `_getWordAt` finds it: on a space, the
/// run of spaces around it on its row; on any other character, that
/// character and its neighbours that are not [`WORD_SEPARATORS`], across
/// soft wraps (over at most [`MAX_WRAP_ROWS`] rows each way). Both ends
/// included, a wide character's two cells whole. `None` for a row outside
/// history and screen.
pub fn word_at(engine: &dyn TerminalEngine, at: GridPoint) -> Option<(GridPoint, GridPoint)> {
    let line = logical_line(engine, at.y, MAX_WRAP_ROWS)?;
    let units = units(engine, line.first_y, line.last_y);
    let i = units
        .iter()
        .position(|u| u.y == at.y && u.from <= at.col && at.col <= u.to);
    let Some(i) = i else {
        // A spacer left out of `units`: the cell alone.
        return Some((at, at));
    };
    let on_space = units[i].class == Class::Space;
    let grows = |u: &Unit| {
        if on_space {
            u.class == Class::Space && u.y == at.y
        } else {
            u.class == Class::Word
        }
    };
    let mut first = i;
    while first > 0 && grows(&units[first - 1]) {
        first -= 1;
    }
    let mut last = i;
    while last + 1 < units.len() && grows(&units[last + 1]) {
        last += 1;
    }
    Some((
        GridPoint {
            y: units[first].y,
            col: units[first].from,
        },
        GridPoint {
            y: units[last].y,
            col: units[last].to,
        },
    ))
}

/// The logical line through `at`: every row of its soft-wrapped run (over
/// at most [`MAX_WRAP_ROWS`] rows each way), first to last column. `None`
/// for a row outside history and screen.
pub fn line_at(engine: &dyn TerminalEngine, at: GridPoint) -> Option<(GridPoint, GridPoint)> {
    let line = logical_line(engine, at.y, MAX_WRAP_ROWS)?;
    let last_col = engine.size().0.saturating_sub(1);
    Some((
        GridPoint {
            y: line.first_y,
            col: 0,
        },
        GridPoint {
            y: line.last_y,
            col: last_col,
        },
    ))
}

/// Everything: the oldest history row's first column to the bottom row's
/// last, by lines. `None` only for an engine with no rows.
pub fn select_all(engine: &dyn TerminalEngine) -> Option<Selection> {
    let (cols, rows) = engine.size();
    let mut sel = Selection::new(
        engine,
        GridPoint {
            y: -(engine.history_len() as isize),
            col: 0,
        },
        Side::Left,
        SelectionMode::Line,
    )?;
    sel.head = SelPoint {
        at: anchor(
            engine,
            GridPoint {
                y: rows as isize - 1,
                col: cols.saturating_sub(1),
            },
        )?,
        side: Side::Right,
    };
    Some(sel)
}

/// The command line being typed at a marked prompt (see
/// [`TerminalEngine::command_input`]), selected cell by cell; `None`
/// without one.
pub fn select_input(engine: &dyn TerminalEngine) -> Option<Selection> {
    let ((sy, sx), (ey, ex)) = engine.command_input()?;
    let mut sel = Selection::new(
        engine,
        GridPoint { y: sy, col: sx },
        Side::Left,
        SelectionMode::Cell,
    )?;
    sel.extend(engine, GridPoint { y: ey, col: ex }, Side::Right);
    Some(sel)
}

/// What ⌘A selects with `current` selected: the command line being typed
/// at a marked prompt ([`select_input`]), unless exactly that is selected
/// already (a second press); otherwise, and without a command line, the
/// whole buffer ([`select_all`]).
pub fn select_all_step(
    engine: &dyn TerminalEngine,
    current: Option<&Selection>,
) -> Option<Selection> {
    let input = select_input(engine);
    let shown = match (&input, current) {
        (Some(input), Some(current)) => {
            let span = input.span(engine);
            span.is_some() && span == current.span(engine)
        }
        _ => false,
    };
    match input {
        Some(input) if !shown => Some(input),
        _ => select_all(engine),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::KimboVtEngine;

    /// Every engine built in: kimbo-vt, plus alacritty with the feature.
    fn engines(cols: u16, rows: u16, scrollback: usize) -> Vec<Box<dyn TerminalEngine>> {
        #[allow(unused_mut)]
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

    fn word(e: &dyn TerminalEngine, at: GridPoint) -> String {
        let (s, t) = word_at(e, at).unwrap();
        text_in(e, s, t, false)
    }

    #[test]
    fn cell_selection_uses_cell_halves() {
        for e in fed(20, 3, 10, "hello world") {
            let e = &*e;
            let mut s = Selection::new(e, gp(0, 0), Side::Left, SelectionMode::Cell).unwrap();
            s.extend(e, gp(0, 4), Side::Right);
            assert_eq!(s.text(e).as_deref(), Some("hello"));
            assert!(s.contains(e, gp(0, 4)));
            assert!(!s.contains(e, gp(0, 5)));
            s.extend(e, gp(0, 4), Side::Left);
            assert_eq!(s.text(e).as_deref(), Some("hell"));
            assert!(!s.contains(e, gp(0, 4)));
            // A press and release on one boundary selects nothing.
            let mut s = Selection::new(e, gp(0, 2), Side::Right, SelectionMode::Cell).unwrap();
            s.extend(e, gp(0, 2), Side::Right);
            assert_eq!(s.span(e), None);
            assert_eq!(s.text(e), None);
            assert!(!s.contains(e, gp(0, 2)));
            s.extend(e, gp(0, 3), Side::Left);
            assert_eq!(s.span(e), None, "the same boundary from the next cell");
            // Right half of the last column to the left half of the next
            // row's first: the boundary between the rows, nothing.
            let mut s = Selection::new(e, gp(0, 19), Side::Right, SelectionMode::Cell).unwrap();
            s.extend(e, gp(1, 0), Side::Left);
            assert_eq!(s.span(e), None);
            s.extend(e, gp(1, 0), Side::Right);
            assert_eq!(
                s.span(e),
                Some(Span {
                    start: gp(1, 0),
                    end: gp(1, 0),
                    block: false
                })
            );
        }
    }

    #[test]
    fn backwards_drag_selects_the_same_text() {
        for e in fed(20, 3, 10, "hello world") {
            let e = &*e;
            let mut s = Selection::new(e, gp(0, 4), Side::Right, SelectionMode::Cell).unwrap();
            s.extend(e, gp(0, 0), Side::Left);
            assert_eq!(s.text(e).as_deref(), Some("hello"));
            assert_eq!(
                s.span(e),
                Some(Span {
                    start: gp(0, 0),
                    end: gp(0, 4),
                    block: false
                })
            );
        }
    }

    #[test]
    fn wide_char_edges_take_the_whole_char() {
        for e in fed(20, 3, 10, "a日b") {
            let e = &*e;
            // Both halves of the wide char's second cell.
            let mut s = Selection::new(e, gp(0, 2), Side::Left, SelectionMode::Cell).unwrap();
            s.extend(e, gp(0, 2), Side::Right);
            assert_eq!(
                s.span(e),
                Some(Span {
                    start: gp(0, 1),
                    end: gp(0, 2),
                    block: false
                })
            );
            assert_eq!(s.text(e).as_deref(), Some("日"));
            // Its first cell alone takes the second too.
            let mut s = Selection::new(e, gp(0, 1), Side::Left, SelectionMode::Cell).unwrap();
            s.extend(e, gp(0, 1), Side::Right);
            assert_eq!(
                s.span(e),
                Some(Span {
                    start: gp(0, 1),
                    end: gp(0, 2),
                    block: false
                })
            );
            assert_eq!(s.text(e).as_deref(), Some("日"));
        }
        for e in fed(20, 3, 10, "e\u{301}x") {
            let e = &*e;
            let mut s = Selection::new(e, gp(0, 0), Side::Left, SelectionMode::Cell).unwrap();
            s.extend(e, gp(0, 0), Side::Right);
            assert_eq!(s.text(e).as_deref(), Some("e\u{301}"));
        }
        // kimbo-vt keeps the emoji and its skin tone in one wide cell.
        let mut k = KimboVtEngine::new(20, 3, 10);
        k.feed("👍🏽x".as_bytes());
        let mut s = Selection::new(&k, gp(0, 0), Side::Left, SelectionMode::Cell).unwrap();
        s.extend(&k, gp(0, 0), Side::Right);
        assert_eq!(
            s.span(&k),
            Some(Span {
                start: gp(0, 0),
                end: gp(0, 1),
                block: false
            })
        );
        assert_eq!(s.text(&k).as_deref(), Some("👍🏽"));
        // alacritty puts the modifier in a wide cell of its own (ruling
        // T2-a), so the first wide cell is the thumb alone.
        #[cfg(feature = "engine-alacritty")]
        {
            let mut a = crate::engine::AlacrittyEngine::new(20, 3, 10);
            a.feed("👍🏽x".as_bytes());
            let mut s = Selection::new(&a, gp(0, 0), Side::Left, SelectionMode::Cell).unwrap();
            s.extend(&a, gp(0, 0), Side::Right);
            assert_eq!(
                s.span(&a),
                Some(Span {
                    start: gp(0, 0),
                    end: gp(0, 1),
                    block: false
                })
            );
            assert_eq!(s.text(&a).as_deref(), Some("👍"));
        }
    }

    #[test]
    fn word_follows_xterm_separators() {
        assert_eq!(WORD_SEPARATORS, " ()[]{}',\"`");
        for e in fed(40, 3, 10, "ls src/main.rs:12 (foo) 'bar' a=b") {
            let e = &*e;
            assert_eq!(word(e, gp(0, 7)), "src/main.rs:12");
            assert_eq!(word(e, gp(0, 20)), "foo");
            assert_eq!(word(e, gp(0, 26)), "bar");
            assert_eq!(word(e, gp(0, 31)), "a=b");
            // xterm: a separator itself grows over its non-separator
            // neighbours.
            assert_eq!(word(e, gp(0, 18)), "(foo");
            // Past the text: the blanks to the end of the row.
            assert_eq!(word_at(e, gp(0, 36)), Some((gp(0, 33), gp(0, 39))));
            assert_eq!(word_at(e, gp(3, 0)), None);
        }
        for e in fed(20, 3, 10, "a   b") {
            // A space grows over its neighbouring spaces only. Copy trims
            // trailing blanks, so check the cells.
            assert_eq!(word_at(&*e, gp(0, 2)), Some((gp(0, 1), gp(0, 3))));
        }
        for e in fed(20, 3, 10, "x 日本語 y") {
            // A wide char word, from either half of either char.
            assert_eq!(word_at(&*e, gp(0, 5)), Some((gp(0, 2), gp(0, 7))));
            assert_eq!(word(&*e, gp(0, 2)), "日本語");
        }
    }

    #[test]
    fn word_crosses_a_wrap() {
        for e in fed(8, 3, 10, "abc defghijkl") {
            let e = &*e;
            assert_eq!(word(e, gp(1, 0)), "defghijkl");
            assert_eq!(word(e, gp(0, 5)), "defghijkl");
            assert_eq!(word_at(e, gp(1, 2)), Some((gp(0, 4), gp(1, 4))));
            assert_eq!(word(e, gp(0, 1)), "abc");
        }
        // A run of spaces stays on its row, as in xterm.
        for e in fed(4, 3, 10, "ab    cd") {
            assert_eq!(word_at(&*e, gp(0, 3)), Some((gp(0, 2), gp(0, 3))));
            assert_eq!(word_at(&*e, gp(1, 0)), Some((gp(1, 0), gp(1, 1))));
        }
    }

    #[test]
    fn line_selects_the_logical_line() {
        let chars = "abcdefghijklmnopqrstuvwxy";
        for e in fed(10, 5, 10, &format!("{chars}\r\nnext")) {
            let e = &*e;
            assert_eq!(line_at(e, gp(1, 3)), Some((gp(0, 0), gp(2, 9))));
            let s = Selection::new(e, gp(1, 3), Side::Left, SelectionMode::Line).unwrap();
            assert_eq!(s.text(e).as_deref(), Some(chars));
            assert_eq!(line_at(e, gp(3, 0)), Some((gp(3, 0), gp(3, 9))));
            assert_eq!(line_at(e, gp(5, 0)), None);
        }
    }

    #[test]
    fn word_mode_extends_by_words() {
        for e in fed(20, 3, 10, "one two three") {
            let e = &*e;
            let mut s = Selection::new(e, gp(0, 1), Side::Left, SelectionMode::Word).unwrap();
            assert_eq!(s.text(e).as_deref(), Some("one"));
            s.extend(e, gp(0, 9), Side::Left);
            assert_eq!(s.text(e).as_deref(), Some("one two three"));
            s.extend(e, gp(0, 5), Side::Right);
            assert_eq!(s.text(e).as_deref(), Some("one two"));
            // Backwards from the anchor word.
            let mut s = Selection::new(e, gp(0, 9), Side::Left, SelectionMode::Word).unwrap();
            s.extend(e, gp(0, 5), Side::Left);
            assert_eq!(s.text(e).as_deref(), Some("two three"));
        }
    }

    #[test]
    fn block_mode_selects_a_rectangle() {
        for e in fed(20, 4, 10, "abcd\r\nefgh\r\nijkl") {
            let e = &*e;
            let mut s = Selection::new(e, gp(0, 1), Side::Left, SelectionMode::Block).unwrap();
            s.extend(e, gp(2, 2), Side::Right);
            assert_eq!(
                s.span(e),
                Some(Span {
                    start: gp(0, 1),
                    end: gp(2, 2),
                    block: true
                })
            );
            assert_eq!(s.text(e).as_deref(), Some("bc\nfg\njk"));
            assert!(s.contains(e, gp(1, 2)));
            assert!(!s.contains(e, gp(1, 3)), "outside the columns");
            assert!(!s.contains(e, gp(1, 0)));
            // Dragged up and left from the other corner: the same block.
            let mut s = Selection::new(e, gp(2, 2), Side::Right, SelectionMode::Block).unwrap();
            s.extend(e, gp(0, 1), Side::Left);
            assert_eq!(s.text(e).as_deref(), Some("bc\nfg\njk"));
            // Equal column boundaries: nothing.
            s.extend(e, gp(0, 3), Side::Left);
            assert_eq!(s.span(e), None);
        }
    }

    /// ⌘A (owner ruling, Kimbo Next UI bugs 5): at a marked prompt the
    /// first press selects the command line only, the second the whole
    /// buffer; without marks, or once the command runs, the whole buffer.
    #[test]
    fn cmd_a_selects_the_command_line_then_everything() {
        let marked = "old output\r\n\x1b]133;A\x07~ $ \x1b]133;B\x07echo hi there\x1b[3D";
        let mut e = KimboVtEngine::new(40, 4, 100);
        e.feed(marked.as_bytes());
        let e: &dyn TerminalEngine = &e;
        let first = select_all_step(e, None).expect("a selection");
        assert_eq!(first.text(e).as_deref(), Some("echo hi there"));
        assert_eq!(first.mode, SelectionMode::Cell);
        let second = select_all_step(e, Some(&first)).expect("a selection");
        assert_eq!(
            second.mode,
            SelectionMode::Line,
            "the second press selects all"
        );
        assert!(second
            .text(e)
            .unwrap()
            .starts_with("old output\n~ $ echo hi there"));
        // Any other selection: the first press is the command line again.
        let third = select_all_step(e, Some(&second)).expect("a selection");
        assert_eq!(third.text(e).as_deref(), Some("echo hi there"));

        // No marks: everything at once, on every engine.
        for e in fed(40, 4, 100, "old output\r\n~ $ echo hi") {
            let e = &*e;
            let s = select_all_step(e, None).expect("a selection");
            assert_eq!(s.mode, SelectionMode::Line);
            assert_eq!(s.text(e).unwrap().trim_end(), "old output\n~ $ echo hi");
        }

        // A command running (133;C, as Claude Code's input box is): all.
        let mut e = KimboVtEngine::new(40, 4, 100);
        e.feed(marked.as_bytes());
        e.feed(b"\r\n\x1b]133;C\x07> type here");
        let e: &dyn TerminalEngine = &e;
        assert_eq!(select_all_step(e, None).unwrap().mode, SelectionMode::Line);
    }

    #[test]
    fn select_all_covers_history_and_screen() {
        let text: Vec<String> = (1..=10).map(|i| format!("line {i}")).collect();
        for e in fed(80, 3, 100, &text.join("\r\n")) {
            let e = &*e;
            let s = select_all(e).unwrap();
            assert_eq!(s.mode, SelectionMode::Line);
            assert_eq!(
                s.span(e),
                Some(Span {
                    start: gp(-7, 0),
                    end: gp(2, 79),
                    block: false
                })
            );
            let all = s.text(e).unwrap();
            assert!(all.starts_with("line 1\n"), "{all:?}");
            assert!(all.ends_with("line 10"), "{all:?}");
            assert_eq!(all, text.join("\n"));
        }
    }

    #[test]
    fn selection_moves_with_output_then_dies() {
        let mut e = KimboVtEngine::new(20, 3, 5);
        e.feed(b"marker\r\nx\r\ny");
        let s = Selection::new(&e, gp(0, 0), Side::Left, SelectionMode::Line).unwrap();
        assert_eq!(s.text(&e).as_deref(), Some("marker"));
        e.feed(b"\r\n1\r\n2");
        assert_eq!(s.span(&e).unwrap().start.y, -2);
        assert_eq!(s.text(&e).as_deref(), Some("marker"));
        assert!(s.contains(&e, gp(-2, 3)));
        assert!(!s.contains(&e, gp(0, 3)));
        for i in 0..20 {
            e.feed(format!("\r\nmore {i}").as_bytes());
        }
        assert_eq!(s.span(&e), None);
        assert_eq!(s.text(&e), None);
        assert!(!s.contains(&e, gp(0, 0)));
    }

    #[cfg(feature = "engine-alacritty")]
    #[test]
    fn alacritty_selection_ends_at_scroll() {
        let mut e = crate::engine::AlacrittyEngine::new(20, 3, 5);
        e.feed(b"marker\r\nx\r\ny");
        e.take_damage();
        let s = Selection::new(&e, gp(0, 0), Side::Left, SelectionMode::Line).unwrap();
        assert_eq!(s.text(&e).as_deref(), Some("marker"));
        e.feed(b"\r\n1\r\n2");
        // Decision 24: alacritty has no row identity, so a selection ends
        // at the first change that can move rows.
        assert_eq!(s.span(&e), None);
        assert_eq!(s.text(&e), None);
    }

    #[test]
    fn rows_outside_give_none() {
        for e in fed(10, 3, 10, "x") {
            let e = &*e;
            assert_eq!(
                Selection::new(e, gp(3, 0), Side::Left, SelectionMode::Cell),
                None
            );
            assert_eq!(
                Selection::new(e, gp(-1, 0), Side::Left, SelectionMode::Word),
                None
            );
            // A drag past the bottom clamps to the last row.
            let mut s = Selection::new(e, gp(0, 0), Side::Left, SelectionMode::Cell).unwrap();
            s.extend(e, gp(9, 40), Side::Right);
            assert_eq!(
                s.span(e),
                Some(Span {
                    start: gp(0, 0),
                    end: gp(2, 9),
                    block: false
                })
            );
        }
    }

    /// Task 3 review: a press past the last column starts on the last
    /// column, as `extend` clamps the head.
    #[test]
    fn new_clamps_the_column() {
        for e in fed(10, 3, 10, "abcdefghij") {
            let e = &*e;
            let s = Selection::new(e, gp(0, 40), Side::Right, SelectionMode::Cell).unwrap();
            assert_eq!(s.anchor.at.col, 9);
            let mut s = Selection::new(e, gp(0, 40), Side::Left, SelectionMode::Cell).unwrap();
            s.extend(e, gp(0, 8), Side::Left);
            assert_eq!(s.text(e).as_deref(), Some("i"));
        }
    }

    /// Task 3 review: once the anchor's row is evicted while the head's
    /// row survives, the selection covers nothing (never a part of it).
    #[test]
    fn evicted_anchor_ends_the_selection() {
        let mut e = KimboVtEngine::new(20, 3, 5);
        e.feed(b"first\r\nsecond\r\nthird");
        let mut s = Selection::new(&e, gp(0, 0), Side::Left, SelectionMode::Cell).unwrap();
        s.extend(&e, gp(2, 4), Side::Right);
        assert!(s.span(&e).is_some());
        // Six more rows: "first" (now history) is evicted from a
        // scrollback of 5; "third" is still there.
        e.feed(b"\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6");
        assert!(locate(&e, s.head.at).is_some(), "the head's row survives");
        assert_eq!(locate(&e, s.anchor.at), None, "the anchor's row is gone");
        assert_eq!(s.span(&e), None);
        assert_eq!(s.text(&e), None);
    }
}
