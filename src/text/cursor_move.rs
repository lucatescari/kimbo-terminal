//! Option+click moves the cursor (xterm's `altClickMovesCursor`): the
//! arrow keys that take the program's cursor to the clicked cell.
//!
//! On the primary screen only a cell on the cursor's logical line is
//! reachable (a shell's editing line, soft wraps included): one Left or
//! Right per character between the two cells. On the alternate screen the
//! program owns the whole grid: Up or Down for the row difference, then
//! Left or Right for the column difference.

use super::{logical_line, GridPoint, MAX_WRAP_ROWS};
use crate::engine::{CellWidth, KeyCode, RenderRow, TerminalEngine};

fn repeat(code: KeyCode, n: usize, out: &mut Vec<KeyCode>) {
    out.extend(std::iter::repeat_n(code, n));
}

/// The arrow keys that move the cursor to `target`, in the order to send
/// them. Empty when the click cannot be reached or the cursor is there.
pub fn cursor_moves(engine: &dyn TerminalEngine, target: GridPoint) -> Vec<KeyCode> {
    let cursor = engine.cursor();
    let from = GridPoint {
        y: cursor.y as isize,
        col: cursor.x,
    };
    let mut out = Vec::new();
    if engine.alt_screen() {
        let rows = (target.y - from.y).unsigned_abs();
        let code = if target.y < from.y {
            KeyCode::ArrowUp
        } else {
            KeyCode::ArrowDown
        };
        repeat(code, rows, &mut out);
        let cols = usize::from(target.col.abs_diff(from.col));
        let code = if target.col < from.col {
            KeyCode::ArrowLeft
        } else {
            KeyCode::ArrowRight
        };
        repeat(code, cols, &mut out);
        return out;
    }
    let Some(line) = logical_line(engine, from.y, MAX_WRAP_ROWS) else {
        return out;
    };
    if target.y < line.first_y || target.y > line.last_y {
        return out;
    }
    // Every cell a character can start on, in reading order: the second
    // half of a wide character is not one.
    let mut starts: Vec<GridPoint> = Vec::new();
    let mut row = RenderRow::default();
    let mut target = target;
    for y in line.first_y..=line.last_y {
        if !engine.read_row(y, &mut row) {
            return out;
        }
        for (x, cell) in row.cells.iter().enumerate() {
            let col = x as u16;
            if cell.width == CellWidth::Spacer {
                if y == target.y && col == target.col {
                    target.col = col.saturating_sub(1);
                }
                continue;
            }
            starts.push(GridPoint { y, col });
        }
    }
    let index = |p: GridPoint| starts.partition_point(|c| *c < p);
    let (a, b) = (index(from), index(target));
    let code = if b < a {
        KeyCode::ArrowLeft
    } else {
        KeyCode::ArrowRight
    };
    repeat(code, a.abs_diff(b), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::KimboVtEngine;

    /// Every engine built in: kimbo-vt, plus alacritty with the feature.
    fn fed(cols: u16, rows: u16, bytes: &str) -> Vec<Box<dyn TerminalEngine>> {
        #[allow(
            unused_mut,
            reason = "pushed to only with the engine-alacritty feature"
        )]
        let mut all: Vec<Box<dyn TerminalEngine>> =
            vec![Box::new(KimboVtEngine::new(cols, rows, 10))];
        #[cfg(feature = "engine-alacritty")]
        all.push(Box::new(crate::engine::AlacrittyEngine::new(
            cols, rows, 10,
        )));
        for e in &mut all {
            e.feed(bytes.as_bytes());
        }
        all
    }

    fn gp(y: isize, col: u16) -> GridPoint {
        GridPoint { y, col }
    }

    #[test]
    fn same_line_moves_by_characters() {
        for e in fed(30, 5, "$ héllo wörld") {
            assert_eq!(e.cursor().x, 13);
            assert_eq!(cursor_moves(&*e, gp(0, 2)), vec![KeyCode::ArrowLeft; 11]);
        }
        for e in fed(30, 5, "$ héllo wörld\x1b[8D") {
            assert_eq!(e.cursor().x, 5);
            assert_eq!(cursor_moves(&*e, gp(0, 9)), vec![KeyCode::ArrowRight; 4]);
        }
    }

    #[test]
    fn wide_chars_count_once() {
        for e in fed(30, 5, "$ 日本x") {
            assert_eq!(e.cursor().x, 7);
            assert_eq!(cursor_moves(&*e, gp(0, 2)), vec![KeyCode::ArrowLeft; 3]);
            // The second half of a wide character is the character.
            assert_eq!(cursor_moves(&*e, gp(0, 5)), vec![KeyCode::ArrowLeft; 2]);
        }
    }

    #[test]
    fn wrapped_line_moves_across_rows() {
        for e in fed(10, 5, "$ abcdefghijklmno") {
            assert_eq!((e.cursor().y, e.cursor().x), (1, 7));
            assert_eq!(cursor_moves(&*e, gp(0, 4)), vec![KeyCode::ArrowLeft; 13]);
        }
    }

    #[test]
    fn other_line_on_primary_does_nothing() {
        for e in fed(30, 5, "a\r\n$ b") {
            assert!(cursor_moves(&*e, gp(0, 0)).is_empty());
        }
    }

    #[test]
    fn alternate_screen_moves_both_ways() {
        for e in fed(30, 5, "\x1b[?1049h\x1b[3;3H") {
            assert_eq!(
                cursor_moves(&*e, gp(0, 5)),
                vec![
                    KeyCode::ArrowUp,
                    KeyCode::ArrowUp,
                    KeyCode::ArrowRight,
                    KeyCode::ArrowRight,
                    KeyCode::ArrowRight
                ]
            );
        }
    }
}
