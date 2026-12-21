//! Serialise a pane's history and screen to ANSI that replays into a fresh
//! engine (the saved scrollback of a session).
//!
//! The output is built from the styling and link sequences this module
//! writes itself. Text from cells never reaches the output unfiltered: a
//! control character in a cell (C0, DEL, C1) becomes a space, so a saved
//! scrollback cannot carry cursor moves, OSC strings or any other control
//! sequence into the engine that replays it. A link URI with a control
//! character, or longer than [`MAX_URI_BYTES`], is dropped (the text stays).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use crate::engine::{
    CellText, CellWidth, Color, RenderCell, RenderRow, Style, StyleFlags, TerminalEngine, Underline,
};

/// The most bytes one pane's saved scrollback takes.
pub const MAX_PANE_BYTES: usize = 2 * 1024 * 1024;

/// Rows read per engine lock.
pub const CHUNK_ROWS: usize = 512;

/// Longest hyperlink URI kept.
pub const MAX_URI_BYTES: usize = 2048;

/// Serialise `engine`: history from the oldest row to the last non-blank
/// screen row (history only on the alternate screen, which the engine
/// reports as having none), at most `max_bytes`, oldest whole lines
/// dropped first.
pub fn serialise(engine: &dyn TerminalEngine, max_bytes: usize) -> Vec<u8> {
    serialise_with(|f| f(engine), max_bytes)
}

/// Like [`serialise`], for an engine behind a lock. `with_engine` runs the
/// closure it is given with the engine, holding the lock for that call
/// only; it is called once for the shape and once per [`CHUNK_ROWS`] rows.
pub fn serialise_with(
    mut with_engine: impl FnMut(&mut dyn FnMut(&dyn TerminalEngine)),
    max_bytes: usize,
) -> Vec<u8> {
    // Shape: the first and one-past-last row to write.
    let mut range = (0isize, 0isize);
    with_engine(&mut |e| {
        let (_, screen_rows) = e.size();
        let screen_rows = screen_rows as isize;
        let mut end = 0;
        if !e.alt_screen() {
            let mut row = RenderRow::default();
            let mut y = screen_rows - 1;
            while y >= 0 {
                if e.read_row(y, &mut row) && !row_is_blank(&row) {
                    end = y + 1;
                    break;
                }
                y -= 1;
            }
            // The cursor line is the prompt the new shell redraws.
            if end > 0 && e.cursor().y as isize == end - 1 {
                end -= 1;
            }
        }
        range = (-(e.history_len() as isize), end);
    });
    let uris: RefCell<HashMap<u32, Option<String>>> = RefCell::new(HashMap::new());
    let rows = ChunkedRows {
        with_engine: RefCell::new(&mut with_engine),
        uris: &uris,
        lo: range.0,
        hi: range.1,
        front: VecDeque::new(),
        back: VecDeque::new(),
    };
    serialise_rows(
        rows,
        |id| uris.borrow().get(&id).cloned().flatten(),
        max_bytes,
    )
}

struct ChunkedRows<'a, 'b> {
    #[expect(
        clippy::type_complexity,
        reason = "the engine borrow callback, used in this one struct"
    )]
    with_engine: RefCell<&'a mut dyn FnMut(&mut dyn FnMut(&dyn TerminalEngine))>,
    uris: &'b RefCell<HashMap<u32, Option<String>>>,
    lo: isize,
    hi: isize,
    front: VecDeque<RenderRow>,
    back: VecDeque<RenderRow>,
}

impl ChunkedRows<'_, '_> {
    /// Read rows `[from, to)` and the URIs they name under one lock.
    fn read(&self, from: isize, to: isize) -> VecDeque<RenderRow> {
        let mut out = VecDeque::new();
        (self.with_engine.borrow_mut())(&mut |e| {
            let mut uris = self.uris.borrow_mut();
            for y in from..to {
                let mut row = RenderRow::default();
                if !e.read_row(y, &mut row) {
                    continue;
                }
                for cell in &row.cells {
                    if let Some(id) = cell.hyperlink {
                        uris.entry(id).or_insert_with(|| e.hyperlink_uri(id));
                    }
                }
                out.push_back(row);
            }
        });
        out
    }
}

impl Iterator for ChunkedRows<'_, '_> {
    type Item = RenderRow;
    fn next(&mut self) -> Option<RenderRow> {
        if self.front.is_empty() && self.lo < self.hi {
            let to = (self.lo + CHUNK_ROWS as isize).min(self.hi);
            self.front = self.read(self.lo, to);
            self.lo = to;
        }
        self.front.pop_front().or_else(|| self.back.pop_front())
    }
}

impl DoubleEndedIterator for ChunkedRows<'_, '_> {
    fn next_back(&mut self) -> Option<RenderRow> {
        if self.back.is_empty() && self.lo < self.hi {
            let from = (self.hi - CHUNK_ROWS as isize).max(self.lo);
            self.back = self.read(from, self.hi);
            self.hi = from;
        }
        self.back.pop_back().or_else(|| self.front.pop_back())
    }
}

fn is_blank_cell(c: &RenderCell) -> bool {
    c.style.is_default()
        && c.hyperlink.is_none()
        && matches!(c.text, CellText::Empty | CellText::Char(' '))
}

fn row_is_blank(row: &RenderRow) -> bool {
    row.cells.iter().all(is_blank_cell)
}

/// The pure core: `rows` oldest first, `uri` resolves link ids. Builds
/// newest first and stops reading once `max_bytes` would be passed.
pub fn serialise_rows(
    mut rows: impl DoubleEndedIterator<Item = RenderRow>,
    uri: impl Fn(u32) -> Option<String>,
    max_bytes: usize,
) -> Vec<u8> {
    let mut lines: VecDeque<Vec<u8>> = VecDeque::new();
    let mut total = 0usize;
    // newest first
    let mut cur: Vec<RenderRow> = Vec::new();
    let mut full = false;
    let mut flush = |cur: &mut Vec<RenderRow>, full: &mut bool| {
        cur.reverse();
        let line = write_line(cur, &uri);
        cur.clear();
        if total + line.len() > max_bytes {
            *full = true;
        } else {
            total += line.len();
            lines.push_front(line);
        }
    };
    while let Some(row) = rows.next_back() {
        // A row that is not soft wrapped ends its logical line, so the rows
        // collected so far start the next one.
        if !cur.is_empty() && !row.wrapped {
            flush(&mut cur, &mut full);
            if full {
                break;
            }
        }
        cur.push(row);
    }
    if !full && !cur.is_empty() {
        flush(&mut cur, &mut full);
    }
    lines.into_iter().flatten().collect()
}

fn valid_uri(uri: &str) -> bool {
    uri.len() <= MAX_URI_BYTES && !uri.chars().any(char::is_control)
}

/// One logical line: its rows' cells, trailing blanks trimmed, then
/// `ESC[0m CR LF`.
fn write_line(rows: &[RenderRow], uri: &dyn Fn(u32) -> Option<String>) -> Vec<u8> {
    let mut cells: Vec<&RenderCell> = rows
        .iter()
        .flat_map(|r| r.cells.iter())
        .filter(|c| c.width != CellWidth::Spacer)
        .collect();
    while cells.last().is_some_and(|c| is_blank_cell(c)) {
        cells.pop();
    }
    let mut out = Vec::new();
    let mut style = Style::default();
    let mut link: Option<u32> = None;
    // The last id looked up, and the URI it gave when usable.
    let mut looked: Option<(u32, Option<String>)> = None;
    for cell in cells {
        let want = match cell.hyperlink {
            None => None,
            Some(id) => {
                if looked.as_ref().map(|l| l.0) != Some(id) {
                    looked = Some((id, uri(id).filter(|u| valid_uri(u))));
                }
                looked.as_ref().and_then(|l| l.1.as_ref().map(|_| id))
            }
        };
        if want != link {
            if link.is_some() {
                out.extend_from_slice(b"\x1b]8;;\x1b\\");
            }
            if let (Some(_), Some((_, Some(u)))) = (want, &looked) {
                out.extend_from_slice(b"\x1b]8;;");
                out.extend_from_slice(u.as_bytes());
                out.extend_from_slice(b"\x1b\\");
            }
            link = want;
        }
        if cell.style != style {
            write_sgr(&mut out, &cell.style);
            style = cell.style;
        }
        match &cell.text {
            CellText::Empty => out.push(b' '),
            CellText::Char(c) => push_char(&mut out, *c),
            CellText::Cluster(g) => {
                let before = out.len();
                for c in g.chars().filter(|c| !c.is_control()) {
                    push_char(&mut out, c);
                }
                if out.len() == before {
                    out.push(b' ');
                }
            }
        }
    }
    if link.is_some() {
        out.extend_from_slice(b"\x1b]8;;\x1b\\");
    }
    out.extend_from_slice(b"\x1b[0m\r\n");
    out
}

fn push_char(out: &mut Vec<u8>, c: char) {
    let c = if c.is_control() { ' ' } else { c };
    let mut buf = [0u8; 4];
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}

fn write_sgr(out: &mut Vec<u8>, s: &Style) {
    use std::fmt::Write;
    let mut p = String::from("\x1b[0");
    let flags = [
        (StyleFlags::BOLD, "1"),
        (StyleFlags::FAINT, "2"),
        (StyleFlags::ITALIC, "3"),
        (StyleFlags::BLINK, "5"),
        (StyleFlags::INVERSE, "7"),
        (StyleFlags::INVISIBLE, "8"),
        (StyleFlags::STRIKETHROUGH, "9"),
        (StyleFlags::OVERLINE, "53"),
    ];
    for (flag, code) in flags {
        if s.flags.contains(flag) {
            let _ = write!(p, ";{code}");
        }
    }
    let n = match s.underline {
        Underline::None => 0,
        Underline::Single => 1,
        Underline::Double => 2,
        Underline::Curly => 3,
        Underline::Dotted => 4,
        Underline::Dashed => 5,
    };
    if n != 0 {
        let _ = write!(p, ";4:{n}");
    }
    for (color, base) in [(s.fg, 38), (s.bg, 48), (s.underline_color, 58)] {
        match color {
            Color::Default => {}
            Color::Palette(i) => {
                let _ = write!(p, ";{base};5;{i}");
            }
            Color::Rgb(r, g, b) => {
                let _ = write!(p, ";{base};2;{r};{g};{b}");
            }
        }
    }
    p.push('m');
    out.extend_from_slice(p.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str, style: Style, wrapped: bool) -> RenderRow {
        RenderRow {
            wrapped,
            cells: text
                .chars()
                .map(|c| RenderCell {
                    text: if c == ' ' {
                        CellText::Empty
                    } else {
                        CellText::Char(c)
                    },
                    style,
                    width: CellWidth::Narrow,
                    hyperlink: None,
                })
                .collect(),
            ..RenderRow::default()
        }
    }

    fn run(rows: Vec<RenderRow>, max: usize) -> Vec<u8> {
        serialise_rows(rows.into_iter(), |_| None, max)
    }

    #[test]
    fn plain_lines_round_trip() {
        let d = Style::default();
        let out = run(
            vec![row("a", d, false), row("", d, false), row("b  ", d, false)],
            1 << 20,
        );
        assert_eq!(out, b"a\x1b[0m\r\n\x1b[0m\r\nb\x1b[0m\r\n");
    }

    #[test]
    fn cap_drops_oldest_whole_lines() {
        let rows: Vec<RenderRow> = (0..10_000)
            .map(|i| {
                let s = Style {
                    fg: Color::Palette((i % 200) as u8),
                    ..Style::default()
                };
                row(&format!("line {i}"), s, false)
            })
            .collect();
        let newest = run(vec![rows[9_999].clone()], 1 << 20);
        let out = run(rows, 4096);
        assert!(out.len() <= 4096 && out.len() > 3000, "len {}", out.len());
        assert!(out.starts_with(b"\x1b[0;38;5;"), "starts at a line start");
        assert!(out.ends_with(b"\r\n"));
        assert!(std::str::from_utf8(&out).is_ok());
        assert!(out.ends_with(&newest), "the newest line is kept whole");
    }

    #[test]
    fn soft_wrapped_rows_join_into_one_line() {
        let d = Style::default();
        let out = run(vec![row("abc", d, true), row("de", d, false)], 1 << 20);
        assert_eq!(out, b"abcde\x1b[0m\r\n");
    }

    #[test]
    fn control_characters_in_cells_and_uris_cannot_reach_the_output() {
        let d = Style::default();
        let mut r = row("a", d, false);
        for t in [
            CellText::Char('\x1b'),
            CellText::Char('\u{9b}'),
            CellText::Cluster("x\x07\x1b".into()),
            CellText::Char('\x1b'),
        ] {
            r.cells.push(RenderCell {
                text: t,
                style: d,
                width: CellWidth::Narrow,
                hyperlink: None,
            });
        }
        r.cells.push(RenderCell {
            text: CellText::Char('z'),
            style: d,
            width: CellWidth::Narrow,
            hyperlink: Some(7),
        });
        let out = serialise_rows(
            vec![r].into_iter(),
            |_| Some("https://x/\x1b]0;pwn\x07".into()),
            1 << 20,
        );
        assert_eq!(out, "a  x z\x1b[0m\r\n".as_bytes());
    }

    #[test]
    fn hyperlinks_open_and_close_and_long_uris_drop() {
        let d = Style::default();
        let mut r = row("ab", d, false);
        r.cells[0].hyperlink = Some(1);
        r.cells[1].hyperlink = Some(2);
        let long = "h".repeat(MAX_URI_BYTES + 1);
        let out = serialise_rows(
            vec![r].into_iter(),
            |id| {
                Some(if id == 1 {
                    "https://a/".into()
                } else {
                    long.clone()
                })
            },
            1 << 20,
        );
        assert_eq!(out, b"\x1b]8;;https://a/\x1b\\a\x1b]8;;\x1b\\b\x1b[0m\r\n");
    }
}
