//! Compressed cold scrollback.
//!
//! A full 10_000 line scrollback is 6.5 MiB at 80 columns and 16 MiB at
//! 200, too much for ten tabs in the app's memory budget. A page that is
//! entirely history rarely changes, so [`PageList::compress_cold`] (called
//! by the app through `Terminal::compress_cold` when a tab is hidden and
//! idle) stores such pages compressed. Nothing else compresses: writes
//! never do it implicitly.
//!
//! A page is a [`PageSlot`]: either hot (a plain [`Page`]) or cold
//! ([`ColdPage`]). A cold page keeps its row metadata ([`RowMeta`]: id,
//! wrap and prompt marks, 16 bytes a row) as it is, so row ids, positions,
//! eviction, the row index and prompt walks never decode anything. The
//! cells (byte planes, see below), the intern tables with their reference
//! counts and free lists, and the hyperlink map are serialised explicitly
//! and compressed with LZ4 (`lz4_flex`, safe encoder and decoder).
//!
//! Reading a cold page (any read of its cells: row text, links, dumps,
//! rendering) decodes it into a copy the page keeps next to the compressed
//! bytes, so later reads of the same page cost nothing. Only the pages
//! actually read are decoded: hovering a row of old history decodes that
//! row's page (about 41 KiB at 80 columns), not the history. The copy is
//! counted by `memory_bytes`, and the next `compress_cold` drops it again
//! (no compression work: the compressed bytes are still there). Writing
//! to a cold page (rare: only the newest history row can be edited, by a
//! wrap fix-up or a prompt redraw) turns it back into a hot page.
//! Evicting a cold page from the top of the scrollback frees it without
//! decoding it.
//!
//! A resize works page by page: a cold page is decoded, changed or
//! reflowed, and the result compressed again before the next page is
//! decoded, so a resize of compressed history never holds the whole of it
//! decoded.
//!
//! Cells are written as eight byte planes (every cell's lowest byte, then
//! every cell's second byte, and so on) before compression. A cell is a
//! `u64` whose upper bytes (style id, flags, the high bytes of the code
//! point) repeat from cell to cell, so the planes are long runs that LZ4
//! compresses well; interleaved, the varying low byte breaks every match.
//!
//! [`PageList::compress_cold`]: super::page_list::PageList::compress_cold

use std::ops::{Deref, DerefMut};
use std::sync::OnceLock;

use super::cell::{Cell, Color, Style, StyleFlags, Underline};
use super::page::{Hyperlink, HyperlinkId, InternCounts, Page, ROWS_PER_PAGE};
use super::row::RowMeta;

/// A page of a [`PageList`](super::page_list::PageList): hot or
/// compressed. It dereferences to the [`Page`]: reading decodes a cold
/// page into the copy it keeps, writing makes it hot (see the module
/// docs). The metadata methods here never decode.
// A hot page is stored inline: boxing it would add a pointer chase to
// every cell access, and a list has a few hundred slots at most.
#[expect(
    clippy::large_enum_variant,
    reason = "a hot page lives inline on purpose; boxing it adds a pointer chase per row"
)]
pub(crate) enum PageSlot {
    Hot(Page),
    Cold(ColdPage),
}

#[cfg(test)]
thread_local! {
    /// Rows of cold pages decoded on this thread, for the tests that keep
    /// background work (the link table's pruning) from decoding history
    /// over and over.
    pub(crate) static DECODED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A compressed page.
pub(crate) struct ColdPage {
    cols: u16,
    stride: u16,
    /// The rows' metadata, kept uncompressed.
    rows: Vec<RowMeta>,
    /// Live intern entries, so counting them needs no decode.
    counts: InternCounts,
    /// The LZ4 block (with its decoded size in front) of the cells and
    /// tables, as [`Page::encode_body`] writes them.
    packed: Box<[u8]>,
    /// The page decoded by a read, kept until the next compression or
    /// until a write makes the page hot.
    cache: OnceLock<Box<Page>>,
}

impl From<Page> for PageSlot {
    fn from(page: Page) -> Self {
        PageSlot::Hot(page)
    }
}

impl Deref for PageSlot {
    type Target = Page;

    #[inline]
    fn deref(&self) -> &Page {
        match self {
            PageSlot::Hot(page) => page,
            PageSlot::Cold(cold) => cold.page(),
        }
    }
}

impl DerefMut for PageSlot {
    #[inline]
    fn deref_mut(&mut self) -> &mut Page {
        self.make_hot()
    }
}

impl PageSlot {
    pub(crate) fn is_cold(&self) -> bool {
        matches!(self, PageSlot::Cold(_))
    }

    /// A cold page holding a decoded copy.
    #[cfg(test)]
    pub(crate) fn is_decoded(&self) -> bool {
        matches!(self, PageSlot::Cold(cold) if cold.cache.get().is_some())
    }

    /// The page, hot from now on (decoded if it was cold).
    #[inline]
    pub(crate) fn make_hot(&mut self) -> &mut Page {
        if let PageSlot::Cold(cold) = self {
            let page = cold.take_page();
            *self = PageSlot::Hot(page);
        }
        match self {
            PageSlot::Hot(page) => page,
            PageSlot::Cold(_) => unreachable!("the page was just made hot"),
        }
    }

    /// Compresses the page; a page already cold drops its decoded copy.
    /// `scratch` is a buffer reused between pages.
    pub(crate) fn compress(&mut self, scratch: &mut Vec<u8>) {
        match self {
            PageSlot::Hot(page) => *self = PageSlot::Cold(ColdPage::new(page, scratch)),
            PageSlot::Cold(cold) => cold.cache = OnceLock::new(),
        }
    }

    /// Drops the decoded copy a read left of a compressed page.
    pub(crate) fn drop_decoded(&mut self) {
        if let PageSlot::Cold(cold) = self {
            cold.cache = OnceLock::new();
        }
    }

    /// Runs `f` on the page and leaves it compressed again if it was.
    /// Resizes, which change every page, use this so compressed history
    /// is never decoded all at once. `f` may replace the page.
    pub(crate) fn edit_in_place(&mut self, scratch: &mut Vec<u8>, f: impl FnOnce(&mut Page)) {
        match self {
            PageSlot::Hot(page) => f(page),
            PageSlot::Cold(cold) => {
                let mut page = cold.take_page();
                f(&mut page);
                *self = PageSlot::Cold(ColdPage::new(&page, scratch));
            }
        }
    }

    /// The page as hot, for reuse as a spare: `None` for a cold page,
    /// which has no cell allocation to reuse.
    pub(crate) fn into_hot(self) -> Option<Page> {
        match self {
            PageSlot::Hot(page) => Some(page),
            PageSlot::Cold(_) => None,
        }
    }

    // Metadata: never decodes.

    pub(crate) fn row_count(&self) -> usize {
        match self {
            PageSlot::Hot(page) => page.row_count(),
            PageSlot::Cold(cold) => cold.rows.len(),
        }
    }

    pub(crate) fn is_full(&self) -> bool {
        self.row_count() == ROWS_PER_PAGE
    }

    pub(crate) fn stride(&self) -> u16 {
        match self {
            PageSlot::Hot(page) => page.stride(),
            PageSlot::Cold(cold) => cold.stride,
        }
    }

    pub(crate) fn meta(&self, row: usize) -> &RowMeta {
        match self {
            PageSlot::Hot(page) => page.meta(row),
            PageSlot::Cold(cold) => &cold.rows[row],
        }
    }

    /// The metadata of row `row`, writable. A cold page stays cold; its
    /// decoded copy is dropped, since it holds the metadata too.
    pub(crate) fn meta_mut(&mut self, row: usize) -> &mut RowMeta {
        match self {
            PageSlot::Hot(page) => page.meta_mut(row),
            PageSlot::Cold(cold) => {
                cold.cache = OnceLock::new();
                &mut cold.rows[row]
            }
        }
    }

    pub(crate) fn interned(&self) -> InternCounts {
        match self {
            PageSlot::Hot(page) => page.interned(),
            PageSlot::Cold(cold) => cold.counts,
        }
    }

    /// What [`Self::for_each_hyperlink`] costs, in links visited plus rows
    /// decoded (a cold page with links and no decoded copy is decoded
    /// whole). Reads only metadata.
    pub(crate) fn link_scan_cost(&self) -> usize {
        let links = self.interned().hyperlinks;
        match self {
            PageSlot::Cold(cold) if links > 0 && cold.cache.get().is_none() => {
                links + cold.rows.len()
            }
            _ => links,
        }
    }

    /// Calls `f` with every link in the page's hyperlink table. A cold
    /// page with links and no decoded copy is decoded for this call only:
    /// no copy is kept, so the page's memory does not change. A cold page
    /// without links is not decoded at all.
    pub(crate) fn for_each_hyperlink(&self, f: &mut impl FnMut(&Hyperlink)) {
        match self {
            PageSlot::Hot(page) => page.hyperlinks().for_each(f),
            PageSlot::Cold(cold) if cold.counts.hyperlinks == 0 => {}
            PageSlot::Cold(cold) => match cold.cache.get() {
                Some(page) => page.hyperlinks().for_each(f),
                None => cold.decode().hyperlinks().for_each(f),
            },
        }
    }

    /// Bytes allocated by the page. A cold page counts its metadata, the
    /// compressed bytes and the decoded copy if a read made one. The copy
    /// is boxed, so its `Page` struct is an allocation of its own:
    /// `Page::memory_bytes` counts it (its `size_of::<Page>()` term).
    pub(crate) fn memory_bytes(&self) -> usize {
        match self {
            // Inline: the slot's size is counted by the page list.
            PageSlot::Hot(page) => page.heap_bytes(),
            PageSlot::Cold(cold) => {
                cold.rows.capacity() * std::mem::size_of::<RowMeta>()
                    + cold.packed.len()
                    + cold.cache.get().map_or(0, |page| page.memory_bytes())
            }
        }
    }

    /// [`Page::assert_refs_consistent`]; for a cold page on a fresh decode
    /// and on the kept copy, which must also agree with the metadata and
    /// counts kept outside the compressed bytes.
    pub(crate) fn assert_refs_consistent(&self) {
        match self {
            PageSlot::Hot(page) => page.assert_refs_consistent(),
            PageSlot::Cold(cold) => {
                let fresh = cold.decode();
                fresh.assert_refs_consistent();
                assert_eq!(fresh.interned(), cold.counts, "cold page counts");
                if let Some(page) = cold.cache.get() {
                    page.assert_refs_consistent();
                    assert_eq!(page.metas(), &cold.rows[..], "decoded copy metadata");
                }
            }
        }
    }
}

impl ColdPage {
    fn new(page: &Page, scratch: &mut Vec<u8>) -> ColdPage {
        scratch.clear();
        page.encode_body(&mut Writer(scratch));
        let packed = lz4_flex::block::compress_prepend_size(scratch).into_boxed_slice();
        ColdPage {
            cols: page.cols(),
            stride: page.stride(),
            rows: page.metas().to_vec(),
            counts: page.interned(),
            packed,
            cache: OnceLock::new(),
        }
    }

    fn decode(&self) -> Page {
        #[cfg(test)]
        DECODED_ROWS.with(|n| n.set(n.get() + self.rows.len()));
        let bytes = lz4_flex::block::decompress_size_prepended(&self.packed)
            .expect("a cold page decompresses");
        let mut r = Reader(&bytes);
        let page = Page::decode_body(self.cols, self.stride, self.rows.clone(), &mut r);
        assert!(r.0.is_empty(), "a cold page decodes to its end");
        page
    }

    fn page(&self) -> &Page {
        self.cache.get_or_init(|| Box::new(self.decode()))
    }

    /// The decoded page (the kept copy if there is one), with the capacity
    /// of a hot page so it can grow without reallocating.
    fn take_page(&mut self) -> Page {
        let mut page = match self.cache.take() {
            Some(page) => *page,
            None => self.decode(),
        };
        page.reserve_full();
        page
    }
}

/// Appends values to a buffer, little-endian.
pub(crate) struct Writer<'a>(pub(crate) &'a mut Vec<u8>);

impl Writer<'_> {
    pub(crate) fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    pub(crate) fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn len(&mut self, n: usize) {
        self.u32(u32::try_from(n).expect("a length that fits in u32"));
    }

    fn str(&mut self, s: &str) {
        self.len(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }

    /// Cells as eight byte planes (see the module docs).
    pub(crate) fn cells(&mut self, cells: &[Cell]) {
        self.len(cells.len());
        for shift in (0..64).step_by(8) {
            self.0
                .extend(cells.iter().map(|cell| (cell.bits() >> shift) as u8));
        }
    }

    fn color(&mut self, color: Color) {
        let bytes = match color {
            Color::Default => [0, 0, 0, 0],
            Color::Palette(i) => [1, i, 0, 0],
            Color::Rgb(r, g, b) => [2, r, g, b],
        };
        self.0.extend_from_slice(&bytes);
    }

    pub(crate) fn style(&mut self, style: &Style) {
        self.color(style.fg);
        self.color(style.bg);
        self.color(style.underline_color);
        self.u8(match style.underline {
            Underline::None => 0,
            Underline::Single => 1,
            Underline::Double => 2,
            Underline::Curly => 3,
            Underline::Dotted => 4,
            Underline::Dashed => 5,
        });
        self.u8(style.flags.bits());
    }

    pub(crate) fn grapheme(&mut self, cluster: &[char]) {
        self.len(cluster.len());
        for &c in cluster {
            self.u32(u32::from(c));
        }
    }

    pub(crate) fn hyperlink(&mut self, link: &Hyperlink) {
        match &link.id {
            HyperlinkId::Explicit(id) => {
                self.u8(0);
                self.str(id);
            }
            HyperlinkId::Implicit(n) => {
                self.u8(1);
                self.u32(*n);
            }
        }
        self.str(&link.uri);
    }
}

/// Reads what a [`Writer`] wrote. The bytes are the engine's own, so a
/// malformed buffer is a bug: it panics.
pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.0.split_first_chunk::<N>().expect("a complete page");
        self.0 = rest;
        *head
    }

    pub(crate) fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }

    pub(crate) fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }

    pub(crate) fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }

    pub(crate) fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take())
    }

    pub(crate) fn len(&mut self) -> usize {
        self.u32() as usize
    }

    fn bytes(&mut self, n: usize) -> &[u8] {
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        head
    }

    fn string(&mut self) -> String {
        let n = self.len();
        String::from_utf8(self.bytes(n).to_vec()).expect("UTF-8 as written")
    }

    pub(crate) fn cells(&mut self) -> Vec<Cell> {
        let n = self.len();
        let mut bits = vec![0u64; n];
        for shift in (0..64).step_by(8) {
            for (b, &byte) in bits.iter_mut().zip(self.bytes(n)) {
                *b |= u64::from(byte) << shift;
            }
        }
        bits.into_iter().map(Cell::from_bits).collect()
    }

    fn color(&mut self) -> Color {
        match self.take::<4>() {
            [0, ..] => Color::Default,
            [1, i, ..] => Color::Palette(i),
            [2, r, g, b] => Color::Rgb(r, g, b),
            other => panic!("colour tag {other:?}"),
        }
    }

    pub(crate) fn style(&mut self) -> Style {
        Style {
            fg: self.color(),
            bg: self.color(),
            underline_color: self.color(),
            underline: match self.u8() {
                0 => Underline::None,
                1 => Underline::Single,
                2 => Underline::Double,
                3 => Underline::Curly,
                4 => Underline::Dotted,
                5 => Underline::Dashed,
                other => panic!("underline tag {other}"),
            },
            flags: StyleFlags::from_bits_retain(self.u8()),
        }
    }

    pub(crate) fn grapheme(&mut self) -> Box<[char]> {
        let n = self.len();
        (0..n)
            .map(|_| char::from_u32(self.u32()).expect("a char as written"))
            .collect()
    }

    pub(crate) fn hyperlink(&mut self) -> Hyperlink {
        let id = match self.u8() {
            0 => HyperlinkId::Explicit(self.string()),
            1 => HyperlinkId::Implicit(self.u32()),
            other => panic!("hyperlink id tag {other}"),
        };
        Hyperlink {
            id,
            uri: self.string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::{CellContent, SemanticContent, Wide};
    use crate::storage::page_list::PageList;
    use crate::storage::reflow::Pin;
    use crate::storage::row::{PromptKind, RowId};

    fn fg(i: u8) -> Style {
        Style {
            fg: Color::Rgb(i, 0, 0),
            bg: if i.is_multiple_of(3) {
                Color::Palette(i)
            } else {
                Color::Default
            },
            underline: if i.is_multiple_of(2) {
                Underline::Curly
            } else {
                Underline::None
            },
            flags: StyleFlags::from_bits_retain(i),
            ..Style::default()
        }
    }

    fn link(i: u32) -> Hyperlink {
        Hyperlink {
            id: if i.is_multiple_of(2) {
                HyperlinkId::Explicit(format!("id{i}"))
            } else {
                HyperlinkId::Implicit(i)
            },
            uri: format!("https://example.com/{i}"),
        }
    }

    /// A full page of styled text, graphemes, wide characters, links,
    /// protected and semantic cells, with entries freed in every table
    /// (so the free lists are not empty) and row marks set.
    fn busy_page() -> Page {
        let mut page = Page::new(20);
        for y in 0..ROWS_PER_PAGE {
            page.push_row(RowId(1000 + y as u64));
        }
        let mut k = 3u32;
        for y in 0..ROWS_PER_PAGE {
            for x in 0..20u16 {
                k = k.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let style = fg((k >> 8) as u8);
                match (k >> 16) % 7 {
                    0 => {
                        let mark = char::from_u32(0x300 + k % 20).unwrap();
                        page.set_grapheme(y, x, &['e', '\u{301}', mark], Wide::Narrow, &style);
                    }
                    1 if x + 1 < 20 => {
                        page.set_char(y, x, '日', Wide::Wide, &style);
                        page.set_wide(y, x + 1, Wide::SpacerTail);
                    }
                    2 => {
                        page.set_char(y, x, 'l', Wide::Narrow, &style);
                        page.set_hyperlink(y, x, Some(&link(k % 30)));
                    }
                    3 => page.erase(y, x..x + 1, &style),
                    _ => page.set_char(
                        y,
                        x,
                        char::from(b'a' + (k % 26) as u8),
                        Wide::Narrow,
                        &style,
                    ),
                }
                if k.is_multiple_of(11) {
                    page.set_protected(y, x, true);
                }
                if k.is_multiple_of(13) {
                    page.decorate(y, x, 1, SemanticContent::Input, None);
                }
            }
            let meta = page.meta_mut(y);
            meta.soft_wrapped = y % 3 == 0;
            meta.wrap_continuation = y % 3 == 1;
            meta.prompt = [
                PromptKind::None,
                PromptKind::Prompt,
                PromptKind::PromptContinuation,
            ][y % 3];
        }
        // Free entries of every table: overwrite most rows.
        for y in 10..ROWS_PER_PAGE {
            for x in 0..20 {
                page.set_char(y, x, 'z', Wide::Narrow, &Style::default());
            }
        }
        page
    }

    /// Free entries in the style, grapheme and hyperlink tables.
    fn busy_page_free_counts(page: &Page) -> [usize; 3] {
        page.free_counts()
    }

    /// Everything a page holds that a reader or a later write can tell:
    /// raw cells (ids included), resolved values, reference counts.
    fn state(page: &Page) -> String {
        let mut out = format!("{:?} {:?}\n", page.interned(), page.metas());
        for y in 0..page.row_count() {
            let row = page.row(y);
            for (x, cell) in row.cells().iter().enumerate() {
                let content = match cell.content() {
                    CellContent::Grapheme(g) => format!("{:?}", row.grapheme(g)),
                    other => format!("{other:?}"),
                };
                out += &format!(
                    "{y},{x}: {:x} {content} {:?} refs {} {:?}\n",
                    cell.bits(),
                    row.style(cell.style_id()),
                    row.style_ref_count(cell.style_id()),
                    row.hyperlink(x as u16),
                );
            }
        }
        out
    }

    fn compressed(page: &Page) -> PageSlot {
        PageSlot::Cold(ColdPage::new(page, &mut Vec::new()))
    }

    #[test]
    fn compressed_page_round_trips_exactly() {
        let page = busy_page();
        page.assert_refs_consistent();
        let free = busy_page_free_counts(&page);
        assert!(free.iter().all(|&n| n >= 2), "free entries {free:?}");
        let mut slot = compressed(&page);
        assert!(slot.is_cold());
        slot.assert_refs_consistent();
        assert_eq!(state(&slot), state(&page), "decoded on read");
        assert_eq!(slot.interned(), page.interned());

        // The same writes on the original and on the decoded page give
        // the same raw cells: reused ids come off the free lists in the
        // same order, and the hash index finds the same entries.
        let mut original = page;
        let decoded = slot.make_hot();
        for p in [&mut original, decoded] {
            for x in 0..20u16 {
                p.set_char(6, x, 'n', Wide::Narrow, &fg(x as u8 + 50));
                p.set_grapheme(
                    7,
                    x,
                    &['a', '\u{308}', char::from(b'a' + x as u8)],
                    Wide::Narrow,
                    &fg(1),
                );
                p.set_hyperlink(8, x, Some(&link(100 + u32::from(x) % 3)));
                p.set_char(9, x, 'o', Wide::Narrow, &fg(3));
            }
            p.assert_refs_consistent();
        }
        assert_eq!(state(decoded), state(&original), "after the same writes");
    }

    #[test]
    fn compression_shrinks_a_page() {
        let page = busy_page();
        let slot = compressed(&page);
        assert!(
            slot.memory_bytes() * 2 < page.memory_bytes(),
            "{} compressed vs {}",
            slot.memory_bytes(),
            page.memory_bytes()
        );
    }

    /// A list with `lines` rows of history, every row a little different.
    fn list_with_history(lines: usize) -> PageList {
        let mut list = PageList::new(12, 4, 10_000);
        for i in 0..lines {
            let mut row = list.active_row_mut(3);
            row.set_char(
                0,
                char::from(b'a' + (i % 26) as u8),
                Wide::Narrow,
                &fg((i % 7) as u8),
            );
            row.set_soft_wrapped(i % 4 == 0);
            if i % 9 == 0 {
                row.set_prompt(PromptKind::Prompt);
            }
            row.set_hyperlink(1, Some(&link(i as u32 % 5)));
            list.scroll_up(1);
        }
        list
    }

    fn cold_and_decoded(list: &PageList) -> (usize, usize) {
        let cold = list.pages.iter().filter(|p| p.is_cold()).count();
        let decoded = list.pages.iter().filter(|p| p.is_decoded()).count();
        (cold, decoded)
    }

    #[test]
    fn metadata_reads_and_eviction_decode_nothing() {
        let mut list = list_with_history(1_000);
        list.compress_cold();
        let (cold, decoded) = cold_and_decoded(&list);
        assert!(cold >= 15, "{cold} pages compressed");
        assert_eq!(decoded, 0);
        for y in 0..list.total_rows() {
            let id = list.row_meta(y).id;
            assert_eq!(list.find_row(id), Some(y));
        }
        assert!(
            list.prompts(crate::storage::prompt_iter::Direction::Down, 0, None)
                .count()
                > 100
        );
        list.rebuild_index();
        assert_eq!(cold_and_decoded(&list), (cold, 0), "metadata reads");

        // Evict most of the history from the top: whole compressed pages go,
        // the first one left loses rows, none is decoded.
        list.set_scrollback_lines(300);
        let (left, decoded) = cold_and_decoded(&list);
        assert!(left < cold && left >= 4, "{left} pages compressed");
        assert_eq!(decoded, 0, "eviction decoded a page");
        list.assert_refs_consistent();
    }

    #[test]
    fn a_reflow_of_compressed_history_compresses_what_it_builds() {
        let mut list = list_with_history(1_000);
        list.compress_cold();
        let (before, _) = cold_and_decoded(&list);
        for (cols, rows) in [(7u16, 6u16), (30, 3)] {
            let mut pins = [Some(Pin {
                y: list.total_rows() - 1,
                x: 0,
            })];
            list.resize(cols, rows, true, &mut pins);
            list.assert_refs_consistent();
            let (cold, decoded) = cold_and_decoded(&list);
            assert_eq!(decoded, 0, "{cols}x{rows}: a decoded copy left over");
            assert!(
                cold * 10 >= before * 7,
                "{cols}x{rows}: {cold} pages compressed, {before} before"
            );
            // The pages with active rows are hot.
            let first_active = (list.front + list.scrollback_rows()) / ROWS_PER_PAGE;
            assert!(list.pages.iter().skip(first_active).all(|p| !p.is_cold()));
        }
    }
}
