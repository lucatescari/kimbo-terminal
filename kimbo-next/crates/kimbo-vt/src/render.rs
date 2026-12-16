//! What the renderer reads: one row at a time, each cell's text, style,
//! width and link ([`Terminal::read_row`]).
//!
//! # Rows
//!
//! Rows are numbered from the top of the active area of the active screen:
//! `0` is the top row of the screen, `rows - 1` the bottom one, and
//! negative numbers reach into history, `-1` being the newest history row
//! (the one just above the screen) and `-history_len()` the oldest. The
//! app keeps its own viewport into history and reads the rows it shows;
//! [`Terminal::take_damage`] says which active rows changed since the last
//! frame. A row read gives the [`RowId`] of the row too, which follows the
//! row as it scrolls (see [`crate::links`]).
//!
//! [`Terminal::read_row`] fills a [`RenderRow`] the caller keeps and
//! reuses: the cell vector keeps its capacity, so reading a row without
//! grapheme clusters or links read for the first time allocates nothing
//! once the vector has grown to the width of the screen. Reading compressed history decodes the page that
//! holds the row and keeps the copy until the next
//! [`Terminal::compress_cold`].
//!
//! # Link ids
//!
//! [`RenderCell::hyperlink`] is a number that names one OSC 8 link for the
//! whole terminal: the same on every cell, row and page the link covers
//! and through compression, and different for two links that only share
//! a URI (an OSC 8 without an `id=` starts a new link). The primary and
//! the alternate screen number their implicit links separately, so a link
//! on one screen never shares an id with a link on the other.
//! The renderer can compare ids to underline a whole link on hover and
//! resolves one with [`Terminal::hyperlink_by_id`] on a click.
//!
//! The storage keeps a table of links per page, whose ids mean nothing
//! outside the page. The terminal keeps one more table, from each link to
//! its terminal-wide id, filled as reads meet links: a link gets its id the
//! first time a row holding it is read. Only links the renderer has shown
//! take room there; compressed history the renderer never reads costs
//! nothing. (Filling it when a program opens a link would keep a second,
//! uncompressed copy of every link in history: 2.6 MB for the 18,000 links
//! of a full 10,000 line test history at 80 columns, more than the 2.2 MB
//! the whole compressed history takes.) Filling it on a read is a write
//! from a `&self` read, so the table sits behind a `Mutex`: uncontended
//! (the app already holds the terminal behind its own lock), taken once
//! per row read that has a link and per [`Terminal::hyperlink_by_id`], and
//! it keeps the terminal `Send` and `Sync`. Writes reach the table without
//! locking (`Mutex::get_mut`).
//!
//! A program can open a new link on every line (`ls --hyperlink`), so
//! after output the table drops the links no cell holds any more. That
//! pass walks the link tables of every page, decoding each compressed page
//! that has links, so it waits until the table has taken in, since the
//! last pass, at least as many new links as the pass will cost (links
//! visited plus rows decoded, known from page metadata without decoding),
//! and at least `MIN_PRUNE` and as many as it kept last time. So each pass
//! is paid for by the links added before it: an amortized constant per
//! link, however much compressed history there is. Between passes the
//! table holds the links the last pass kept plus at most the larger of
//! that number, `MIN_PRUNE` and the pass cost.
//! The compressed format is one LZ4 block per page holding the cells and
//! the tables together, so a page's links cannot be read without
//! decompressing all of it. A dropped id stops resolving and is not given
//! to another link until the `u32` counter wraps: after 2^32 links an id
//! no longer in the table can be reused (ids still in it are skipped).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, MutexGuard, PoisonError};

use crate::links::Hyperlink;
use crate::storage::cell::{CellContent, Style, Wide};
use crate::storage::intern::{map_buckets, map_bytes};
use crate::storage::page::{Hyperlink as PageLink, HyperlinkId};
use crate::storage::row::RowId;
use crate::terminal::{Core, Terminal};

/// One cell as the renderer draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderCell {
    pub text: CellText,
    /// The cell's full style. Colours are unresolved (default, palette
    /// index or direct), as the program set them.
    pub style: Style,
    pub width: CellWidth,
    /// The cell's OSC 8 link, as a terminal-wide id (see the
    /// [module docs](self)); resolve it with [`Terminal::hyperlink_by_id`].
    pub hyperlink: Option<u32>,
}

/// What a cell shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellText {
    /// Nothing: a blank cell, or the column a wide character covers.
    Empty,
    /// One character.
    Char(char),
    /// A grapheme cluster of more than one code point (a combining mark,
    /// a flag, an emoji sequence), base character first.
    Cluster(Box<str>),
}

/// How much of the row a cell takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellWidth {
    /// One column.
    Narrow,
    /// The first of the two columns a wide character takes.
    Wide,
    /// A column drawn by the cell before it: the second half of a wide
    /// character, or the empty last column of a row whose wide character
    /// did not fit and moved to the next row.
    Spacer,
}

/// One row as the renderer reads it (see [`Terminal::read_row`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderRow {
    pub id: RowId,
    /// The row continues on the next one: the text wrapped at the edge,
    /// the program did not print a newline.
    pub wrapped: bool,
    /// One cell per column.
    pub cells: Vec<RenderCell>,
}

impl Default for RenderRow {
    /// An empty row to read into. Its `id` means nothing until a read.
    fn default() -> Self {
        RenderRow {
            id: RowId(0),
            wrapped: false,
            cells: Vec::new(),
        }
    }
}

impl Terminal {
    /// Reads row `y` of the active screen into `out`: `0` is the top row
    /// of the screen and negative rows are history, `-1` the newest (see
    /// the [module docs](self)). Returns `false`, leaving `out` as it was,
    /// when `y` is above the oldest history row or below the screen.
    ///
    /// `out.cells` is cleared and refilled, keeping its capacity.
    pub fn read_row(&self, y: isize, out: &mut RenderRow) -> bool {
        let list = &self.core.screen.pages;
        let Some(index) = list.scrollback_rows().checked_add_signed(y) else {
            return false;
        };
        if index >= list.total_rows() {
            return false;
        }
        let row = list.row(index);
        out.id = row.id();
        out.wrapped = row.soft_wrapped();
        out.cells.clear();
        // Neighbouring cells usually share a link (one entry of the page's
        // table): look its id up once per run. The table is locked at the
        // first link of the row, if any.
        let mut table: Option<MutexGuard<'_, LinkTable>> = None;
        let mut last: Option<(*const PageLink, u32)> = None;
        for (x, cell) in row.cells().iter().enumerate() {
            let text = match cell.content() {
                CellContent::Empty => CellText::Empty,
                CellContent::Char(c) => CellText::Char(c),
                CellContent::Grapheme(g) => {
                    CellText::Cluster(row.grapheme(g).iter().collect::<String>().into())
                }
            };
            let width = match cell.wide() {
                Wide::Narrow => CellWidth::Narrow,
                Wide::Wide => CellWidth::Wide,
                Wide::SpacerTail | Wide::SpacerHead => CellWidth::Spacer,
            };
            let hyperlink = row.hyperlink(x as u16).map(|link| match last {
                Some((ptr, id)) if std::ptr::eq(ptr, link) => id,
                _ => {
                    let id = table
                        .get_or_insert_with(|| self.core.lock_links())
                        .intern(self.core.alt_active, link);
                    last = Some((link, id));
                    id
                }
            });
            out.cells.push(RenderCell {
                text,
                style: *row.style(cell.style_id()),
                width,
                hyperlink,
            });
        }
        true
    }

    /// The command line being typed at the shell's prompt, as OSC 133
    /// marks it: from the cell after the prompt (where `133;B` ended it)
    /// to the last cell typed, as `(row, column)` pairs numbered like
    /// [`Self::read_row`]'s rows, both inclusive. `None` on the alternate
    /// screen, when the cursor is not writing input (no marks, or a
    /// program's output after `133;C`), when no prompt cell precedes the
    /// cursor within [`INPUT_SCAN_ROWS`] rows, or when nothing is typed.
    pub fn command_input(&self) -> Option<((isize, u16), (isize, u16))> {
        use crate::storage::cell::SemanticContent;
        if self.core.alt_active {
            return None;
        }
        let cursor = &self.core.screen.cursor;
        if cursor.semantic_content != SemanticContent::Input {
            return None;
        }
        let list = &self.core.screen.pages;
        let base = list.scrollback_rows();
        let cursor_row = base + usize::from(cursor.y);
        if cursor_row >= list.total_rows() {
            return None;
        }
        // The input starts after the last prompt cell before the cursor.
        let mut start = None;
        'back: for index in (cursor_row.saturating_sub(INPUT_SCAN_ROWS)..=cursor_row).rev() {
            let row = list.row(index);
            let cells = row.cells();
            let upto = if index == cursor_row {
                usize::from(cursor.x).min(cells.len())
            } else {
                cells.len()
            };
            for x in (0..upto).rev() {
                if cells[x].semantic_content() == SemanticContent::Prompt {
                    start = Some(if x + 1 < cells.len() {
                        (index, x + 1)
                    } else {
                        (index + 1, 0)
                    });
                    break 'back;
                }
            }
        }
        let (start_row, start_x) = start?;
        // It ends at the last typed cell from there, before any prompt
        // cell (a right prompt, or the next prompt).
        let mut end = None;
        'forward: for index in start_row..list.total_rows() {
            let row = list.row(index);
            let from = if index == start_row { start_x } else { 0 };
            for (x, cell) in row.cells().iter().enumerate().skip(from) {
                match cell.semantic_content() {
                    SemanticContent::Prompt => break 'forward,
                    SemanticContent::Input if !matches!(cell.content(), CellContent::Empty) => {
                        end = Some((index, x));
                    }
                    _ => {}
                }
            }
        }
        let (end_row, end_x) = end?;
        let y = |index: usize| index as isize - base as isize;
        Some(((y(start_row), start_x as u16), (y(end_row), end_x as u16)))
    }

    /// Rows of history on the active screen: [`Self::read_row`] reads
    /// rows `-history_len()` to `-1` there.
    pub fn history_len(&self) -> usize {
        self.core.screen.pages.scrollback_rows()
    }

    /// The link a [`RenderCell::hyperlink`] id names. `None` once no cell
    /// holds the link any more and the terminal has dropped it (see the
    /// [module docs](self)).
    pub fn hyperlink_by_id(&self, id: u32) -> Option<Hyperlink> {
        let table = self.core.lock_links();
        let link = table.get(id)?;
        Some(Hyperlink {
            uri: link.uri.clone(),
            id: match &link.id {
                HyperlinkId::Explicit(id) => Some(id.clone()),
                HyperlinkId::Implicit(_) => None,
            },
        })
    }
}

/// How far above the cursor [`Terminal::command_input`] looks for the end
/// of the prompt: a command line longer than this many rows is not one.
pub const INPUT_SCAN_ROWS: usize = 200;

/// A pruning pass waits for at least this many new links.
pub(crate) const MIN_PRUNE: usize = 1024;

/// The terminal-wide link table (see the [module docs](self)).
pub(crate) struct LinkTable {
    /// Each link's id, per screen: `[primary, alternate]`.
    ids: [HashMap<Arc<PageLink>, u32>; 2],
    links: HashMap<u32, Arc<PageLink>>,
    /// The id the next new link gets.
    next: u32,
    /// Links kept by the last pruning pass.
    kept: usize,
    /// Look at pruning when the table holds this many links.
    prune_at: usize,
    /// Largest bucket counts the maps have had.
    buckets: [usize; 3],
    /// Heap bytes of the links (the `Arc` allocations and their strings).
    heap: usize,
}

impl Default for LinkTable {
    fn default() -> Self {
        LinkTable {
            ids: Default::default(),
            links: HashMap::new(),
            next: 0,
            kept: 0,
            prune_at: MIN_PRUNE,
            buckets: [0; 3],
            heap: 0,
        }
    }
}

impl LinkTable {
    /// The link id `id` names.
    pub(crate) fn get(&self, id: u32) -> Option<&PageLink> {
        self.links.get(&id).map(|link| &**link)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.links.len()
    }

    /// The id of `link` on the primary (`alt` false) or the alternate
    /// screen, added if it is new.
    pub(crate) fn intern(&mut self, alt: bool, link: &PageLink) -> u32 {
        let ids = &mut self.ids[usize::from(alt)];
        if let Some(&id) = ids.get(link) {
            return id;
        }
        let mut id = self.next;
        while self.links.contains_key(&id) {
            id = id.wrapping_add(1);
        }
        self.next = id.wrapping_add(1);
        let link = Arc::new(link.clone());
        self.heap += link_heap_bytes(&link);
        ids.insert(Arc::clone(&link), id);
        let screen_buckets = map_buckets(ids.capacity());
        self.links.insert(id, link);
        let b = &mut self.buckets;
        b[usize::from(alt)] = b[usize::from(alt)].max(screen_buckets);
        b[2] = b[2].max(map_buckets(self.links.capacity()));
        id
    }

    /// The table size at which a pass costing `cost` is paid for by the
    /// links added since the last pass (see the [module docs](self)).
    fn due_at(&self, cost: usize) -> usize {
        self.kept + MIN_PRUNE.max(self.kept).max(cost)
    }

    /// Keeps only the links whose ids are in `live`.
    fn retain(&mut self, live: &HashSet<u32>) {
        let mut heap = self.heap;
        self.links.retain(|id, link| {
            let keep = live.contains(id);
            if !keep {
                heap -= link_heap_bytes(link);
            }
            keep
        });
        self.heap = heap;
        for ids in &mut self.ids {
            ids.retain(|_, id| live.contains(id));
        }
        self.kept = self.links.len();
        self.prune_at = self.due_at(0);
        // The maps keep their capacity: the table refills to `prune_at`
        // before the next pass, so shrinking would only reallocate.
    }

    /// Bytes allocated by the table.
    pub(crate) fn memory_bytes(&self) -> usize {
        map_bytes::<Arc<PageLink>, u32>(self.buckets[0] + self.buckets[1])
            + map_bytes::<u32, Arc<PageLink>>(self.buckets[2])
            + self.heap
    }
}

/// An `Arc<PageLink>` allocation: two counts, the link and its strings.
fn link_heap_bytes(link: &PageLink) -> usize {
    2 * std::mem::size_of::<usize>()
        + std::mem::size_of::<PageLink>()
        + link.uri.capacity()
        + match &link.id {
            HyperlinkId::Explicit(id) => id.capacity(),
            HyperlinkId::Implicit(_) => 0,
        }
}

impl Core {
    /// The link table, locked. A panic while it was held cannot leave it
    /// inconsistent in a way a read would notice (at worst an id without
    /// its link, which resolves to nothing), so a poisoned lock is used as
    /// it is.
    pub(crate) fn lock_links(&self) -> MutexGuard<'_, LinkTable> {
        self.links.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drops the links no cell of either screen holds any more, once the
    /// links added since the last pass pay for this one (see the
    /// [module docs](self)). Called after output.
    pub(crate) fn prune_links(&mut self) {
        let table = self.links.get_mut().unwrap_or_else(PoisonError::into_inner);
        if table.links.len() < table.prune_at {
            return;
        }
        // Each screen with whether it is the alternate one.
        let other = self.other.as_ref().map(|s| (!self.alt_active, s));
        let screens = || std::iter::once((self.alt_active, &self.screen)).chain(other);
        let cost = screens().map(|(_, s)| s.pages.link_scan_cost()).sum();
        let due = table.due_at(cost);
        if table.links.len() < due {
            table.prune_at = due;
            return;
        }
        let mut live = HashSet::new();
        for (alt, screen) in screens() {
            let ids = &table.ids[usize::from(alt)];
            screen.pages.for_each_hyperlink(|link| {
                if let Some(&id) = ids.get(link) {
                    live.insert(id);
                }
            });
        }
        table.retain(&live);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    fn links(t: &Terminal) -> usize {
        t.core.lock_links().len()
    }

    /// Reads every row on the screen, as the renderer does each frame.
    fn draw(t: &Terminal) {
        let mut row = RenderRow::default();
        for y in 0..t.size().1 as isize {
            assert!(t.read_row(y, &mut row));
        }
    }

    // A link without an `id=` open across a resize starts again as a new
    // link (a new implicit id); cells printed after it still resolve.
    #[test]
    fn a_link_open_across_a_resize_resolves() {
        let mut t = Terminal::new(20, 4, Config::default());
        t.feed(b"\x1b]8;;http://open\x07ab");
        t.resize(30, 5);
        t.feed(b"cd\x1b]8;;\x07");
        let mut row = RenderRow::default();
        assert!(t.read_row(0, &mut row));
        let (before, after) = (
            row.cells[0].hyperlink.unwrap(),
            row.cells[2].hyperlink.unwrap(),
        );
        assert_ne!(before, after, "the resize started a new link");
        for id in [before, after] {
            assert_eq!(t.hyperlink_by_id(id).unwrap().uri, "http://open");
        }
        t.assert_consistent();
    }

    #[test]
    fn pruning_keeps_live_links_and_drops_the_rest() {
        let mut t = Terminal::new(
            20,
            4,
            Config {
                scrollback_lines: 10,
                ..Config::default()
            },
        );
        t.feed(b"\x1b]8;id=keep;http://keep\x07kept\x1b]8;;\x07\r\n");
        let mut row = RenderRow::default();
        assert!(t.read_row(0, &mut row));
        let keep = row.cells[0].hyperlink.expect("the kept link is on row 0");
        // Flood the alternate screen with links, drawing each frame; the
        // primary screen keeps its cells, and the kept link with them,
        // while it is hidden.
        t.feed(b"\x1b[?1049h");
        for i in 0..3 * MIN_PRUNE {
            t.feed(format!("\x1b]8;;http://gone/{i}\x07g\x1b]8;;\x07\r\n").as_bytes());
            draw(&t);
        }
        // The table holds the links still in the grid plus at most the
        // links a pass waits for: here the four on the alternate screen and
        // the kept one, and fewer than `MIN_PRUNE` added since.
        let mut live = HashSet::from([keep]);
        for y in 0..4 {
            assert!(t.read_row(y, &mut row));
            live.extend(row.cells.iter().filter_map(|c| c.hyperlink));
        }
        let live = live.len();
        assert!(
            links(&t) <= live + MIN_PRUNE.max(live),
            "{} links kept, {live} live",
            links(&t)
        );
        assert_eq!(t.hyperlink_by_id(keep).unwrap().uri, "http://keep");
        // The first flood link got id 1 and was dropped; ids of links read
        // later never reuse it.
        assert_eq!(t.hyperlink_by_id(1), None);
        t.feed(b"\x1b[?1049l");
        for i in 0..10 {
            t.feed(format!("\x1b]8;;http://new/{i}\x07n\x1b]8;;\x07").as_bytes());
            draw(&t);
        }
        assert_eq!(t.hyperlink_by_id(1), None);
        assert_eq!(t.hyperlink_by_id(keep).unwrap().uri, "http://keep");
    }

    // Each screen numbers its implicit links with its own counter, so the
    // same URI opened without an `id=` on each screen can be the same
    // stored value on both: two links, which must not share an id. Here
    // the alternate screen takes the primary's counter on 1049 entry, and
    // the primary keeps its own when 1049 restores the cursor (the saved
    // cursor has no counter), so both screens' next link gets number 1.
    #[test]
    fn equal_links_on_the_two_screens_get_their_own_ids() {
        let mut t = Terminal::new(20, 4, Config::default());
        let mut row = RenderRow::default();
        let open = b"\x1b[H\x1b]8;;http://x\x07z\x1b]8;;\x07";
        t.feed(open);
        t.feed(b"\x1b[?1049h");
        t.feed(open);
        let on_alternate = t.active_hyperlink(0, 0).cloned();
        assert!(t.read_row(0, &mut row));
        let alternate = row.cells[0].hyperlink.unwrap();
        t.feed(b"\x1b[?1049l");
        t.feed(open);
        assert_eq!(
            t.active_hyperlink(0, 0).cloned(),
            on_alternate,
            "same stored link"
        );
        assert!(t.read_row(0, &mut row));
        let primary = row.cells[0].hyperlink.unwrap();
        assert_ne!(primary, alternate);
        // Back to the alternate screen without clearing it (mode 47).
        t.feed(b"\x1b[?47h");
        assert!(t.read_row(0, &mut row));
        assert_eq!(
            row.cells[0].hyperlink,
            Some(alternate),
            "the alternate keeps its id"
        );
    }

    // A compressed history full of links, the renderer reading only the
    // screen while new links stream in: pruning passes must not decode the
    // history over and over. Each pass waits for as many new links as it
    // costs, so rows decoded stay within a small constant per new link.
    #[test]
    fn pruning_does_not_redecode_compressed_history() {
        let mut t = Terminal::new(
            40,
            24,
            Config {
                scrollback_lines: 10_000,
                ..Config::default()
            },
        );
        let line = |i: usize| format!("\x1b]8;;file:///tmp/f{i}\x07f{i}\x1b]8;;\x07\r\n");
        let history: String = (0..10_500).map(line).collect();
        t.feed(history.as_bytes());
        assert!(t.compress_cold() > 0);
        crate::storage::compress::DECODED_ROWS.with(|n| n.set(0));
        let first = t.core.lock_links().next;
        let mut row = RenderRow::default();
        for i in 10_500..15_500 {
            t.feed(line(i).as_bytes());
            for y in 0..24 {
                assert!(t.read_row(y, &mut row));
            }
        }
        let added = (t.core.lock_links().next - first) as usize;
        let decoded = crate::storage::compress::DECODED_ROWS.with(|n| n.get());
        println!("{decoded} rows decoded for {added} new links");
        assert!(added >= 5_000, "{added} links added");
        assert!(
            decoded <= 2 * added,
            "{decoded} rows decoded for {added} new links"
        );
    }

    #[test]
    fn command_input_is_what_was_typed_after_the_prompt() {
        let mut t = Terminal::new(20, 4, Config::default());
        // No marks: no input.
        t.feed(b"$ ls");
        assert_eq!(t.command_input(), None);
        // A marked prompt, then typed input; the cursor moved back into it.
        t.feed(b"\r\n\x1b]133;A\x07~ $ \x1b]133;B\x07echo hi\x1b[3D");
        assert_eq!(t.command_input(), Some(((1, 4), (1, 10))));
        // Nothing typed at a fresh prompt.
        let mut empty = Terminal::new(20, 4, Config::default());
        empty.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        assert_eq!(empty.command_input(), None);
        // Input wrapping onto the next row.
        let mut long = Terminal::new(10, 4, Config::default());
        long.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07abcdefghijk");
        assert_eq!(long.command_input(), Some(((0, 2), (1, 2))));
        // Once the command runs (133;C) its output is not input.
        t.feed(b"\r\n\x1b]133;C\x07hi\r\n");
        assert_eq!(t.command_input(), None);
        // The alternate screen has none.
        let mut alt = Terminal::new(20, 4, Config::default());
        alt.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07vim\x1b[?1049h");
        assert_eq!(alt.command_input(), None);
    }
}
