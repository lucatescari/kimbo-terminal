//! Row metadata and borrowed views of one row.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::cell::{Cell, GraphemeId, Style, StyleId, Wide};
use super::page::{Hyperlink, InternCounts, Page};

/// Stable identity of a row: a counter per `PageList`, never reused. It keeps
/// naming the same row while output scrolls, and stops resolving once the
/// row is gone (evicted, removed, reset). It names the row, not its text: a
/// row rewritten in place keeps its id (see [`crate::links`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RowId(pub u64);

/// Semantic prompt marking of a row (OSC 133), Ghostty's
/// `Row.semantic_prompt`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PromptKind {
    /// No prompt starts or continues on this row.
    #[default]
    None,
    /// A prompt starts on this row (`k=i` or `k=r`).
    Prompt,
    /// The row continues a prompt: a secondary prompt (`k=c`, `k=s`), a
    /// prompt that wrapped, or a new line typed while at a prompt.
    PromptContinuation,
}

impl PromptKind {
    /// Ghostty's `SemanticPrompt.combine`: a prompt start beats a
    /// continuation, which beats no mark. Used when cells of one row are
    /// copied into part of another.
    pub(crate) fn combine(self, other: PromptKind) -> PromptKind {
        use PromptKind::*;
        match (self, other) {
            (Prompt, _) | (_, Prompt) => Prompt,
            (PromptContinuation, _) | (_, PromptContinuation) => PromptContinuation,
            _ => None,
        }
    }
}

/// Per-row metadata, 16 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowMeta {
    pub id: RowId,
    /// The row continues on the next row (autowrap, not a newline).
    pub soft_wrapped: bool,
    /// The row continues a soft wrap from the row above (Ghostty's
    /// `wrap_continuation`). Set when text wraps onto it and cleared where
    /// Ghostty clears it; rows that move keep it, so it can differ from
    /// the row above's `soft_wrapped`.
    pub wrap_continuation: bool,
    /// Changed since the renderer last cleared the flag.
    pub dirty: bool,
    pub prompt: PromptKind,
}

impl RowMeta {
    pub(crate) fn new(id: RowId) -> Self {
        RowMeta {
            id,
            soft_wrapped: false,
            wrap_continuation: false,
            dirty: true,
            prompt: PromptKind::None,
        }
    }
}

/// A read-only view of one row and the page tables its cells refer to.
#[derive(Clone, Copy)]
pub struct RowRef<'a> {
    pub(crate) page: &'a Page,
    pub(crate) row: usize,
}

impl<'a> RowRef<'a> {
    pub fn id(&self) -> RowId {
        self.meta().id
    }

    pub fn meta(&self) -> &'a RowMeta {
        self.page.meta(self.row)
    }

    pub fn soft_wrapped(&self) -> bool {
        self.meta().soft_wrapped
    }

    pub fn wrap_continuation(&self) -> bool {
        self.meta().wrap_continuation
    }

    pub fn cells(&self) -> &'a [Cell] {
        self.page.cells(self.row)
    }

    /// The cell at column `x`. Panics if `x` is not below the page width.
    pub fn cell(&self, x: u16) -> Cell {
        self.cells()[x as usize]
    }

    /// The style a cell's `style_id` names, in this row's page.
    pub fn style(&self, id: StyleId) -> &'a Style {
        self.page.style(id)
    }

    /// References held on a style in this row's page (0 for the default).
    pub fn style_ref_count(&self, id: StyleId) -> u32 {
        self.page.style_ref_count(id)
    }

    /// The full cluster (base character first) of a grapheme cell.
    pub fn grapheme(&self, id: GraphemeId) -> &'a [char] {
        self.page.grapheme(id)
    }

    /// The hyperlink on column `x`, if any.
    pub fn hyperlink(&self, x: u16) -> Option<&'a Hyperlink> {
        self.page.hyperlink(self.row, x)
    }

    /// Live entries in the intern tables of this row's page.
    pub fn interned(&self) -> InternCounts {
        self.page.interned()
    }
}

/// A mutable view of one row. Every write marks the row dirty and keeps the
/// page's reference counts in step with its cells.
pub struct RowMut<'a> {
    pub(crate) page: &'a mut Page,
    pub(crate) row: usize,
}

impl RowMut<'_> {
    pub fn as_ref(&self) -> RowRef<'_> {
        RowRef {
            page: self.page,
            row: self.row,
        }
    }

    pub fn id(&self) -> RowId {
        self.page.meta(self.row).id
    }

    /// Writes one character, replacing the whole cell (its grapheme,
    /// hyperlink and protection are dropped).
    pub fn set_char(&mut self, x: u16, c: char, wide: Wide, style: &Style) {
        self.page.set_char(self.row, x, c, wide, style);
    }

    /// Writes `text` from column `x` on, one narrow cell per byte. The
    /// same result as [`Self::set_char`] for each byte, done as one write.
    /// Panics if the run does not fit in the row. Writes nothing and
    /// returns false if a cell in the range is part of a wide character,
    /// whose other half the caller must clean up cell by cell.
    pub fn write_ascii(&mut self, x: u16, text: &[u8], style: &Style) -> bool {
        self.page.write_ascii(self.row, x, text, style)
    }

    /// [`Self::write_ascii`] for any characters, one narrow cell each.
    pub fn write_chars(&mut self, x: u16, text: &[char], style: &Style) -> bool {
        self.page.write_chars(self.row, x, text, style)
    }

    /// Writes print-path cells (content and width) from column `x` on with
    /// `style` and the protected flag. Returns false and writes nothing
    /// if a cell in the range is part of a wide character.
    pub(crate) fn write_cells(
        &mut self,
        x: u16,
        cells: &[Cell],
        style: &Style,
        protected: bool,
    ) -> bool {
        self.page.write_cells(self.row, x, cells, style, protected)
    }

    /// Replaces one cell with a print-path cell, whatever was there.
    pub(crate) fn put_cell(&mut self, x: u16, cell: Cell, style: &Style, protected: bool) {
        self.page.put_cell(self.row, x, cell, style, protected);
    }

    /// Changes only the width role of a cell (a spacer head or tail is an
    /// empty cell with that role); does not mark the row dirty.
    pub fn set_wide(&mut self, x: u16, wide: Wide) {
        self.page.set_wide(self.row, x, wide);
    }

    /// Replaces the codepoints of a cell, keeping style, width and flags.
    pub(crate) fn set_cluster(&mut self, x: u16, cluster: &[char]) {
        self.page.set_cluster(self.row, x, cluster);
    }

    /// Adds a codepoint to a cell's cluster; does not mark the row dirty.
    pub(crate) fn append_grapheme(&mut self, x: u16, c: char) {
        self.page.append_grapheme(self.row, x, c);
    }

    /// Writes a cluster of codepoints, base character first. A single
    /// codepoint is stored as a plain character, an empty slice as an empty
    /// cell.
    pub fn set_grapheme(&mut self, x: u16, cluster: &[char], wide: Wide, style: &Style) {
        self.page.set_grapheme(self.row, x, cluster, wide, style);
    }

    /// Sets the hyperlink and the semantic content of the `n` cells from
    /// column `x` (see `Page::decorate`).
    pub(crate) fn decorate(
        &mut self,
        x: u16,
        n: u16,
        semantic: super::cell::SemanticContent,
        link: Option<&Hyperlink>,
    ) {
        self.page.decorate(self.row, x, n, semantic, link);
    }

    /// Sets or clears the hyperlink of one cell.
    pub fn set_hyperlink(&mut self, x: u16, link: Option<&Hyperlink>) {
        self.page.set_hyperlink(self.row, x, link);
    }

    /// Marks a cell protected from selective erase (DECSCA).
    pub fn set_protected(&mut self, x: u16, on: bool) {
        self.page.set_protected(self.row, x, on);
    }

    /// Blanks the columns in `cols`, giving them `style` (erase keeps the
    /// current background).
    pub fn erase(&mut self, cols: Range<u16>, style: &Style) {
        self.page.erase(self.row, cols, style);
    }

    pub fn set_soft_wrapped(&mut self, on: bool) {
        let meta = self.page.meta_mut(self.row);
        meta.soft_wrapped = on;
        meta.dirty = true;
    }

    /// Sets [`RowMeta::wrap_continuation`]. Does not mark the row dirty
    /// (Ghostty writes the flag directly).
    pub fn set_wrap_continuation(&mut self, on: bool) {
        self.page.meta_mut(self.row).wrap_continuation = on;
    }

    /// Sets the row's prompt mark. Does not mark the row dirty: the mark
    /// changes nothing drawn (Ghostty writes it directly).
    pub fn set_prompt(&mut self, prompt: PromptKind) {
        self.page.meta_mut(self.row).prompt = prompt;
    }

    pub fn mark_dirty(&mut self) {
        self.page.meta_mut(self.row).dirty = true;
    }

    pub fn clear_dirty(&mut self) {
        self.page.meta_mut(self.row).dirty = false;
    }
}

const _: () = assert!(std::mem::size_of::<RowMeta>() == 16);
