//! Where a row is, by its id: the index behind [`PageList::find_row`].
//!
//! Hover and click resolve a [`RowId`] on every pointer event, so a lookup
//! must not scan. Ids are handed out in increasing order and new rows are
//! appended at the bottom, so most rows sit in runs: consecutive rows with
//! consecutive ids, stored as one `(slot, id, len)` entry. Edits break
//! runs (a row blanked or moved in the middle of the screen, the fresh ids
//! of rows a reflow split); such rows are kept in a map from id to slot.
//!
//! A slot is a row's position counted from the first row the index has
//! seen: row `y` of the list is slot `top + y`, where `top` counts the rows
//! evicted from the top since the index was built. Slots do not change
//! while rows scroll into history and are evicted, so neither does the
//! index.
//!
//! Runs are in slot order and in id order, and their id ranges do not
//! overlap, so the run that may hold an id is found by binary search. A
//! lookup reads at most two rows (the map's candidate, then the run's) to
//! check the id is really there; a run keeps naming ids its rows have since
//! lost, and the check is what makes that harmless.
//!
//! Every change to the rows goes through [`PageList`], which tells the
//! index: rows appended at the bottom, removed from the bottom, evicted from
//! the top, blanked with a fresh id, or moved onto another row. A resize
//! that rebuilds the list rebuilds the index from the rows (linear, as the
//! reflow itself is).
//!
//! Lookups are cheap whatever came before; keeping them so is paid on
//! writes. Rows that reach history outside any run (a region scrolling
//! under a status line) collect in the map until a rebuild folds them back
//! into runs. A rebuild reads every row's id, so it waits until the map
//! has grown by a fixed fraction of all rows ([`RowIndex::wants_rebuild`]):
//! amortized, a constant number of row reads per new row, however long
//! the scrollback. Ids are row metadata, which compressed pages keep
//! uncompressed, so neither lookups nor rebuilds decode a page.
//!
//! [`PageList`]: super::page_list::PageList
//! [`PageList::find_row`]: super::page_list::PageList::find_row

use std::collections::{HashMap, VecDeque};

use super::intern::{map_buckets, map_bytes, IdHashBuilder};
use super::row::RowId;

/// New map entries since the last rebuild that start
/// [`RowIndex::wants_rebuild`] asking for another, at the least.
const REBUILD_MIN: usize = 1024;

/// A rebuild also waits for at least `rows / REBUILD_FRACTION` new map
/// entries, `rows` being all rows kept, so its cost (one metadata read per
/// row) is at most this many reads per new row, amortized.
const REBUILD_FRACTION: usize = 8;

/// Rows at slots `slot..slot + len` have ids `id..id + len`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Run {
    slot: u64,
    id: u64,
    len: u64,
}

#[derive(Debug, Default)]
pub(super) struct RowIndex {
    /// Slot of row 0.
    top: u64,
    /// Slot the next appended row takes.
    end: u64,
    runs: VecDeque<Run>,
    /// Rows outside any run, by id.
    moved: HashMap<RowId, u64, IdHashBuilder>,
    /// Largest bucket count `moved` has had (see [`map_buckets`]).
    moved_buckets: usize,
    /// Entries in `moved` right after the last rebuild.
    moved_at_rebuild: usize,
    /// Not kept up to date: a list being built by a resize, whose rows are
    /// indexed once when the resize adopts them.
    off: bool,
}

impl RowIndex {
    /// An index that ignores every change until [`Self::rebuild`].
    pub(super) fn off() -> Self {
        RowIndex {
            off: true,
            ..RowIndex::default()
        }
    }

    /// Index `ids`, the ids of the rows top to bottom.
    pub(super) fn rebuild(&mut self, ids: &[RowId]) {
        *self = RowIndex::default();
        self.end = ids.len() as u64;
        // The maximal runs of consecutive ids, in slot order.
        let mut found: Vec<Run> = Vec::new();
        for (slot, id) in ids.iter().enumerate() {
            match found.last_mut() {
                Some(run) if run.id + run.len == id.0 => run.len += 1,
                _ => found.push(Run {
                    slot: slot as u64,
                    id: id.0,
                    len: 1,
                }),
            }
        }
        // Keep the runs that cover the most rows while staying in id order;
        // the rows of the others go into the map. Typically these are the
        // few rows whose ids are out of order: the fresh ids of rows a
        // reflow split, a status line held below a scroll region.
        let keep = heaviest_increasing(&found);
        let mut kept = keep.iter().peekable();
        for (i, run) in found.iter().enumerate() {
            if kept.peek() == Some(&&i) {
                kept.next();
                self.runs.push_back(*run);
            } else {
                for k in 0..run.len {
                    self.insert_moved(RowId(run.id + k), run.slot + k);
                }
            }
        }
        self.moved_at_rebuild = self.moved.len();
    }

    /// Whether the map has grown enough that indexing the rows again
    /// would shrink it: rows that reached history outside any run (a
    /// region scrolling under a status line puts every row there) stay in
    /// the map until evicted. The list rebuilds the index when this says
    /// so, reading the id of each of its `rows` rows. A rebuild waits for
    /// at least as many new entries as the map had after the last one, at
    /// least [`REBUILD_MIN`] and at least `rows / REBUILD_FRACTION`; each
    /// new row adds at most one entry, so a rebuild costs at most
    /// [`REBUILD_FRACTION`] row reads per new row, amortized, however long
    /// the scrollback. The map stays below about twice that many entries.
    pub(super) fn wants_rebuild(&self, rows: usize) -> bool {
        let growth = REBUILD_MIN
            .max(self.moved_at_rebuild)
            .max(rows / REBUILD_FRACTION);
        self.moved.len() > self.moved_at_rebuild + growth
    }

    /// Row `id` was appended at the bottom.
    #[inline]
    pub(super) fn push(&mut self, id: RowId) {
        if self.off {
            return;
        }
        let slot = self.end;
        self.end += 1;
        if !self.extend_runs(slot, id) {
            self.insert_moved(id, slot);
        }
    }

    /// A row with id `id` was inserted at row `y`: the rows that were at
    /// `y` and below (ids `shifted`, top to bottom) are one row further
    /// down. Runs over the shifted rows are cut back and those rows go into
    /// the map (a region scroll under a status line shifts only the status
    /// rows), so the new row can extend the run above it.
    pub(super) fn insert(&mut self, y: usize, id: RowId, shifted: &[RowId]) {
        if self.off {
            return;
        }
        let slot = self.top + y as u64;
        debug_assert_eq!(slot + shifted.len() as u64, self.end);
        self.end += 1;
        while let Some(run) = self.runs.back_mut() {
            if run.slot >= slot {
                self.runs.pop_back();
                continue;
            }
            run.len = run.len.min(slot - run.slot);
            break;
        }
        for (k, &moved) in shifted.iter().enumerate() {
            self.insert_moved(moved, slot + 1 + k as u64);
        }
        if !self.extend_runs(slot, id) {
            self.insert_moved(id, slot);
        }
    }

    /// The bottom row, `id`, was removed.
    pub(super) fn pop(&mut self, id: RowId) {
        if self.off {
            return;
        }
        self.end -= 1;
        let slot = self.end;
        self.remove_at(slot, id);
        if let Some(run) = self.runs.back_mut() {
            if run.slot + run.len > slot {
                run.len = slot - run.slot;
                if run.len == 0 {
                    self.runs.pop_back();
                }
            }
        }
    }

    /// The top row, `id`, was evicted.
    #[inline]
    pub(super) fn evict(&mut self, id: RowId) {
        if self.off {
            return;
        }
        let slot = self.top;
        self.top += 1;
        self.remove_at(slot, id);
        if let Some(run) = self.runs.front_mut() {
            if run.slot == slot {
                run.slot += 1;
                run.id += 1;
                run.len -= 1;
                if run.len == 0 {
                    self.runs.pop_front();
                }
            }
        }
    }

    /// Row `y`, which had id `old`, now has id `new`: blanked with a fresh
    /// id, or another row moved onto it. A moved row's old place keeps its
    /// id until it is overwritten too; lookups find the new place.
    pub(super) fn replace(&mut self, y: usize, old: RowId, new: RowId) {
        if self.off {
            return;
        }
        let slot = self.top + y as u64;
        self.remove_at(slot, old);
        if self.run_id_at(slot) == Some(new.0) {
            self.moved.remove(&new);
        } else {
            self.insert_moved(new, slot);
        }
    }

    /// Where row `id` may be: at most two candidates, each checked with
    /// `is_at(y)` (does row `y` have this id?).
    pub(super) fn find(&self, id: RowId, is_at: impl Fn(usize) -> bool) -> Option<usize> {
        debug_assert!(!self.off, "the index of a list being rebuilt");
        if let Some(y) = self.moved.get(&id).and_then(|&slot| self.y(slot)) {
            if is_at(y) {
                return Some(y);
            }
        }
        let i = self.runs.partition_point(|run| run.id <= id.0);
        let run = self.runs.get(i.checked_sub(1)?)?;
        let offset = id.0 - run.id;
        if offset >= run.len {
            return None;
        }
        let y = self.y(run.slot + offset)?;
        is_at(y).then_some(y)
    }

    /// Bytes allocated: the runs and the map.
    pub(super) fn memory_bytes(&self) -> usize {
        self.runs.capacity() * std::mem::size_of::<Run>()
            + map_bytes::<RowId, u64>(self.moved_buckets)
    }

    fn y(&self, slot: u64) -> Option<usize> {
        (slot >= self.top && slot < self.end).then(|| (slot - self.top) as usize)
    }

    /// Adds the row at `slot` (the new bottom) to the last run, or starts a
    /// run with it. False if neither keeps the runs in id order.
    #[inline]
    fn extend_runs(&mut self, slot: u64, id: RowId) -> bool {
        match self.runs.back_mut() {
            Some(run) if run.slot + run.len == slot && run.id + run.len == id.0 => {
                run.len += 1;
                true
            }
            Some(run) if id.0 < run.id + run.len => false,
            _ => {
                self.runs.push_back(Run {
                    slot,
                    id: id.0,
                    len: 1,
                });
                true
            }
        }
    }

    /// The id the run over `slot` gives it, if a run covers it.
    fn run_id_at(&self, slot: u64) -> Option<u64> {
        let i = self.runs.partition_point(|run| run.slot <= slot);
        let run = self.runs.get(i.checked_sub(1)?)?;
        (slot < run.slot + run.len).then(|| run.id + (slot - run.slot))
    }

    fn insert_moved(&mut self, id: RowId, slot: u64) {
        self.moved.insert(id, slot);
        self.moved_buckets = self.moved_buckets.max(map_buckets(self.moved.capacity()));
    }

    /// Forgets `id` if the map places it at `slot` (it was overwritten
    /// there).
    fn remove_at(&mut self, slot: u64, id: RowId) {
        // Most lists have no moved rows: skip the hashing.
        if !self.moved.is_empty() && self.moved.get(&id) == Some(&slot) {
            self.moved.remove(&id);
        }
    }
}

/// Indexes into `runs` (in slot order) of a subsequence whose id ranges
/// increase, covering as many rows as possible (a heaviest increasing
/// subsequence, in O(n log n) with a Fenwick tree of prefix maxima over
/// the runs' last ids).
fn heaviest_increasing(runs: &[Run]) -> Vec<usize> {
    let mut lasts: Vec<u64> = runs.iter().map(|r| r.id + r.len - 1).collect();
    lasts.sort_unstable();
    // tree[i]: (rows covered, run index) of the best chain ending in a run
    // whose last id ranks in the range tree node i covers.
    let mut tree: Vec<(u64, usize)> = vec![(0, usize::MAX); lasts.len() + 1];
    let mut prev = vec![usize::MAX; runs.len()];
    let mut best = (0, usize::MAX);
    for (j, run) in runs.iter().enumerate() {
        // Best chain among runs whose last id is below this run's first.
        let mut i = lasts.partition_point(|&last| last < run.id);
        let mut before = (0, usize::MAX);
        while i > 0 {
            before = before.max(tree[i]);
            i &= i - 1;
        }
        prev[j] = before.1;
        let chain = (before.0 + run.len, j);
        best = best.max(chain);
        let mut i = lasts.partition_point(|&last| last < run.id + run.len - 1) + 1;
        while i < tree.len() {
            tree[i] = tree[i].max(chain);
            i += 1 << i.trailing_zeros();
        }
    }
    let mut chain = Vec::new();
    let mut j = best.1;
    while j != usize::MAX {
        chain.push(j);
        j = prev[j];
    }
    chain.reverse();
    chain
}

#[cfg(test)]
mod tests {
    use crate::storage::cell::{Style, Wide};
    use crate::storage::page_list::PageList;
    use crate::storage::row::RowId;

    /// A small xorshift generator: the same edits on every run.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// Writes `len` characters at the start of active row `y`.
    fn write(list: &mut PageList, y: u16, len: u16) {
        let len = len.min(list.cols());
        let mut row = list.active_row_mut(y);
        for x in 0..len {
            row.set_char(x, 'x', Wide::Narrow, &Style::default());
        }
    }

    /// Checks every live row against `find_row`, and that `dead` ids
    /// (issued earlier, no longer on any row) resolve to nothing.
    fn assert_index(list: &PageList, dead: &[RowId], step: &str) {
        let live: std::collections::HashSet<RowId> =
            (0..list.total_rows()).map(|y| list.row(y).id()).collect();
        for y in 0..list.total_rows() {
            let id = list.row(y).id();
            assert_eq!(list.find_row(id), Some(y), "{step}: row {y}");
        }
        for &id in dead.iter().filter(|id| !live.contains(id)) {
            assert_eq!(list.find_row(id), None, "{step}: dead {id:?}");
        }
    }

    fn probes(list: &PageList, id: RowId) -> (Option<usize>, usize) {
        list.find_row_probes.set(0);
        let found = list.find_row(id);
        (found, list.find_row_probes.get())
    }

    #[test]
    fn rebuild_keeps_the_runs_that_cover_most_rows() {
        use super::{heaviest_increasing, Run};
        let run = |slot, id, len| Run { slot, id, len };
        // A small id at the bottom (a status line) and a big one in the
        // middle (a split row) must not cost the long runs.
        let runs = [
            run(0, 100, 50),
            run(50, 9_000, 1),
            run(51, 150, 40),
            run(91, 3, 1),
        ];
        assert_eq!(heaviest_increasing(&runs), [0, 2]);
        assert_eq!(heaviest_increasing(&[]), Vec::<usize>::new());
        // Equal ends never chain: ids must strictly increase.
        assert_eq!(heaviest_increasing(&[run(0, 5, 1), run(1, 5, 1)]).len(), 1);
    }

    #[test]
    fn find_row_reads_at_most_two_rows_after_a_narrowing_reflow() {
        let mut list = PageList::new(80, 24, 10_000);
        for i in 0..12_000 {
            // Every fourth line is long enough to split at 50 columns.
            write(&mut list, 23, if i % 4 == 0 { 66 } else { 5 });
            list.scroll_up(1);
        }
        let old: Vec<RowId> = (0..list.total_rows()).map(|y| list.row(y).id()).collect();
        list.resize(50, 24, true, &mut []);
        assert_eq!(list.total_rows(), 10_024);
        let ids: Vec<RowId> = (0..list.total_rows()).map(|y| list.row(y).id()).collect();
        let mut worst = 0;
        for (y, &id) in ids.iter().enumerate() {
            let (found, n) = probes(&list, id);
            assert_eq!(found, Some(y));
            worst = worst.max(n);
        }
        assert!(worst <= 2, "a lookup read {worst} rows");
        // Ids that no longer resolve cost no more.
        let gone = old.iter().find(|id| !ids.contains(id)).copied().unwrap();
        for id in [gone, RowId(u64::MAX), RowId(0)] {
            let (found, n) = probes(&list, id);
            assert_eq!(found, None);
            assert!(n <= 2, "a miss read {n} rows");
        }
    }

    #[test]
    fn find_row_stays_cheap_while_a_region_scrolls_under_a_status_line() {
        // `scroll_above`: the top row goes into history and the rows below
        // the cursor are moved back down, so every row that reaches
        // history was the blank row once, and the status rows below keep
        // their old ids.
        let mut list = PageList::new(20, 10, 5_000);
        for _ in 0..12_000 {
            list.scroll_above(7, &Style::default());
        }
        assert_index(&list, &[], "region scroll");
        // The index stays small: history is one run, and the map is
        // emptied by a rebuild whenever it grows past its threshold.
        let bytes = list.index.memory_bytes();
        assert!(
            bytes < 64 * 1024,
            "index {bytes} bytes for 5k rows of history"
        );
        for y in 0..list.total_rows() {
            let (_, n) = probes(&list, list.row(y).id());
            assert!(n <= 2, "row {y} read {n} rows");
        }
    }

    // With a long scrollback, a status line held below a scrolling region
    // sends every row into history outside any run, so the map fills and
    // the index is rebuilt again and again, each rebuild reading every
    // row. That must stay a constant number of reads per line however
    // long the scrollback, not grow with it.
    #[test]
    fn index_rebuilds_read_a_constant_number_of_rows_per_line() {
        let mut list = PageList::new(20, 10, 30_000);
        for _ in 0..32_000 {
            list.scroll_above(7, &Style::default());
        }
        list.index_rebuild_reads.set(0);
        let lines = 20_000;
        for _ in 0..lines {
            list.scroll_above(7, &Style::default());
        }
        let per_line = list.index_rebuild_reads.get() as f64 / lines as f64;
        println!("index rebuilds: {per_line:.1} row reads per line");
        assert!(per_line <= 10.0, "{per_line:.1} row reads per line");
        assert_index(&list, &[], "after the region scroll");
    }

    // The rows a region scroll under a status line sends into history
    // carry consecutive ids in consecutive places, so they extend the
    // history's run: only the status rows below the region sit in the map,
    // and no rebuild is ever needed.
    #[test]
    fn region_scroll_under_a_status_line_keeps_history_in_one_run() {
        let mut list = PageList::new(20, 10, 30_000);
        list.index_rebuild_reads.set(0);
        for _ in 0..40_000 {
            list.scroll_above(7, &Style::default());
        }
        assert_eq!(list.index_rebuild_reads.get(), 0, "rebuilds ran");
        assert!(
            list.index.moved.len() <= 2,
            "{} rows in the map",
            list.index.moved.len()
        );
        assert!(list.index.runs.len() <= 3, "{} runs", list.index.runs.len());
        assert_index(&list, &[], "region scroll");
    }

    #[test]
    fn find_row_matches_every_row_through_random_edits() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut list = PageList::new(12, 6, 40);
        let mut seen: Vec<RowId> = Vec::new();
        // Ids that were on a row once and are gone: never handed out again.
        let mut retired = std::collections::HashSet::new();
        let mut live: std::collections::HashSet<RowId> = std::collections::HashSet::new();
        for step in 0..3_000 {
            let rows = list.rows();
            let y = rng.below(usize::from(rows)) as u16;
            let op = rng.below(14);
            let name = format!("step {step} op {op}");
            match op {
                0..=2 => {
                    write(&mut list, rows - 1, rng.below(13) as u16);
                    list.scroll_up(1 + rng.below(3) as u16);
                }
                3 => list.erase_row(y),
                4 => list.erase_row_bounded(y, rng.below(5) as u16),
                5 => list.erase_active(y),
                6 => list.blank_row(y, &Style::default()),
                7 => {
                    // Insert a line (IL): rows from y down move one down.
                    for from in (y..rows - 1).rev() {
                        list.move_row(from, from + 1);
                    }
                    list.blank_row(y, &Style::default());
                }
                8 => list.scroll_above(y, &Style::default()),
                9 => {
                    write(&mut list, y, 12);
                    list.active_row_mut(y).set_soft_wrapped(rng.below(2) == 0);
                    let cols = 3 + rng.below(16) as u16;
                    let rows = 2 + rng.below(8) as u16;
                    let mut pins = [Some(crate::storage::reflow::Pin {
                        y: list.scrollback_rows() + usize::from(y),
                        x: 0,
                    })];
                    list.resize(cols, rows, rng.below(4) != 0, &mut pins);
                }
                10 => list.set_scrollback_lines(rng.below(60)),
                11 => list.erase_history(),
                12 => {
                    list.scroll_clear();
                }
                _ => {
                    if rng.below(10) == 0 {
                        list.reset();
                    } else {
                        write(&mut list, y, rng.below(13) as u16);
                    }
                }
            }
            let now: std::collections::HashSet<RowId> =
                (0..list.total_rows()).map(|y| list.row(y).id()).collect();
            assert_eq!(now.len(), list.total_rows(), "{name}: an id on two rows");
            if let Some(id) = now.iter().find(|id| retired.contains(*id)) {
                panic!("{name}: {id:?} was reused");
            }
            retired.extend(live.difference(&now).copied());
            live = now;
            seen.extend((0..list.total_rows()).map(|y| list.row(y).id()));
            if seen.len() > 4_000 {
                seen.drain(..2_000);
            }
            assert_index(&list, &seen, &name);
        }
    }
}
