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
//! [`PageList`]: super::page_list::PageList
//! [`PageList::find_row`]: super::page_list::PageList::find_row

use std::collections::{HashMap, VecDeque};

use super::intern::{map_buckets, map_bytes, FixedHasher};
use super::row::RowId;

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
    moved: HashMap<RowId, u64, FixedHasher>,
    /// Largest bucket count `moved` has had (see [`map_buckets`]).
    moved_buckets: usize,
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
        // A row can join a run only if its id is below every id after it:
        // those rows have increasing ids, the rest (typically the fresh ids
        // of split rows, which are above every older id) go into the map.
        let mut keep = vec![false; ids.len()];
        let mut min = u64::MAX;
        for (k, id) in keep.iter_mut().zip(ids).rev() {
            *k = id.0 < min;
            min = min.min(id.0);
        }
        for (&id, keep) in ids.iter().zip(keep) {
            let slot = self.end;
            self.end += 1;
            if !(keep && self.extend_runs(slot, id)) {
                self.insert_moved(id, slot);
            }
        }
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
        if self.moved.get(&id) == Some(&slot) {
            self.moved.remove(&id);
        }
    }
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
        // `scroll_above`'s pattern: the top row goes into history and the
        // rows below the cursor are moved back down, so every row that
        // reaches history was made by `blank_row`.
        let mut list = PageList::new(20, 10, 500);
        for _ in 0..2_000 {
            list.scroll_up(1);
            for from in (7..9).rev() {
                list.move_row(from, from + 1);
            }
            list.blank_row(7, &Style::default());
        }
        assert_index(&list, &[], "region scroll");
        for y in 0..list.total_rows() {
            let (_, n) = probes(&list, list.row(y).id());
            assert!(n <= 2, "row {y} read {n} rows");
        }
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
                8 => {
                    // `scroll_above` from row y.
                    list.scroll_up(1);
                    for from in (y..rows - 1).rev() {
                        list.move_row(from, from + 1);
                    }
                    list.blank_row(y, &Style::default());
                }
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
