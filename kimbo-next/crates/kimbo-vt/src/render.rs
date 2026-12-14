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
//! grapheme clusters allocates nothing once the vector has grown to the
//! width of the screen. Reading compressed history decodes the page that
//! holds the row and keeps the copy until the next
//! [`Terminal::compress_cold`].
//!
//! # Link ids
//!
//! [`RenderCell::hyperlink`] is a number that names one OSC 8 link for the
//! whole terminal: the same on every cell, row and page the link covers,
//! on both screens and through compression, and different for two links
//! that only share a URI (an OSC 8 without an `id=` starts a new link).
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
//! after output, once the table has grown to twice the size it had after
//! the last such pass (and at least `MIN_PRUNE` entries), it drops the
//! links no cell holds any more. That keeps it within the links of the
//! grid and costs an amortized constant per link added. A dropped id
//! stops resolving and is never given to another link (ids count up;
//! after 2^32 links they wrap and skip the ids still in use).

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
                        .intern(link);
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

/// The table may drop unused links once it holds this many.
pub(crate) const MIN_PRUNE: usize = 1024;

/// The terminal-wide link table (see the [module docs](self)).
pub(crate) struct LinkTable {
    ids: HashMap<Arc<PageLink>, u32>,
    links: HashMap<u32, Arc<PageLink>>,
    /// The id the next new link gets.
    next: u32,
    /// Drop unused links when the table reaches this many.
    prune_at: usize,
    /// Largest bucket counts the two maps have had.
    buckets: (usize, usize),
    /// Heap bytes of the links (the `Arc` allocations and their strings).
    heap: usize,
}

impl Default for LinkTable {
    fn default() -> Self {
        LinkTable {
            ids: HashMap::new(),
            links: HashMap::new(),
            next: 0,
            prune_at: MIN_PRUNE,
            buckets: (0, 0),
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

    /// The id of `link`, added if it is new.
    pub(crate) fn intern(&mut self, link: &PageLink) -> u32 {
        if let Some(&id) = self.ids.get(link) {
            return id;
        }
        let mut id = self.next;
        while self.links.contains_key(&id) {
            id = id.wrapping_add(1);
        }
        self.next = id.wrapping_add(1);
        let link = Arc::new(link.clone());
        self.heap += link_heap_bytes(&link);
        self.ids.insert(Arc::clone(&link), id);
        self.links.insert(id, link);
        self.buckets.0 = self.buckets.0.max(map_buckets(self.ids.capacity()));
        self.buckets.1 = self.buckets.1.max(map_buckets(self.links.capacity()));
        id
    }

    /// Whether the table has grown enough to look for unused links.
    pub(crate) fn wants_prune(&self) -> bool {
        self.links.len() >= self.prune_at
    }

    /// Keeps only the links whose ids are in `live`; the next pass comes
    /// when the table has doubled from here.
    pub(crate) fn retain(&mut self, live: &HashSet<u32>) {
        let mut heap = self.heap;
        self.links.retain(|id, link| {
            let keep = live.contains(id);
            if !keep {
                heap -= link_heap_bytes(link);
            }
            keep
        });
        self.heap = heap;
        self.ids.retain(|_, id| live.contains(id));
        self.prune_at = (2 * self.links.len()).max(MIN_PRUNE);
        // The maps keep their capacity: the table refills to `prune_at`
        // before the next pass, so shrinking would only reallocate.
    }

    /// Bytes allocated by the table.
    pub(crate) fn memory_bytes(&self) -> usize {
        map_bytes::<Arc<PageLink>, u32>(self.buckets.0)
            + map_bytes::<u32, Arc<PageLink>>(self.buckets.1)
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

    /// Drops the links no cell of either screen holds any more, when the
    /// table has grown enough since the last pass. Called after output.
    pub(crate) fn prune_links(&mut self) {
        let table = self.links.get_mut().unwrap_or_else(PoisonError::into_inner);
        if !table.wants_prune() {
            return;
        }
        let mut live = HashSet::new();
        for screen in [Some(&self.screen), self.other.as_ref()]
            .into_iter()
            .flatten()
        {
            screen.pages.for_each_hyperlink(|link| {
                if let Some(&id) = table.ids.get(link) {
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
        assert!(links(&t) < 2 * MIN_PRUNE, "{} links kept", links(&t));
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
}
