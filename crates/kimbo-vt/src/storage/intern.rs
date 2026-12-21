// Ported from Ghostty (MIT), src/terminal/page.zig at vt-1.0.2.

//! Reference-counted intern tables, one set per page.
//!
//! Every cell that uses an entry holds one reference. When the count drops
//! to zero the entry is freed and its id goes on a free list for reuse.
//! Deduplication goes through a map from the value's hash to its id, so each
//! value (including the strings of a hyperlink) is stored once. On a hash
//! collision the second value simply gets its own entry: deduplication is an
//! optimisation, never a correctness requirement.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, DefaultHasher, Hash, Hasher};

use super::compress::{Reader, Writer};

/// A value that can live in an [`Intern`] table.
pub(crate) trait InternValue: Eq + Hash {
    /// Heap bytes owned by the value, for [`Intern::memory_bytes`].
    fn heap_bytes(&self) -> usize {
        0
    }
}

pub(crate) type FixedHasher = BuildHasherDefault<DefaultHasher>;

/// Hashes the integer keys the engine makes itself: row ids (handed out in
/// order, one per new row) and cell indexes within a page (below the
/// page's cell count). Program input decides which rows and cells are
/// used but not the key values, and a map of cell indexes holds at most
/// one page's cells, so chosen collisions cannot grow a probe beyond that
/// bound. One multiply (Fibonacci hashing) and a fold of the high half,
/// instead of SipHash. Sequential keys spread over both the low bits (the
/// bucket) and the high bits (the tag) of the table.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct IdHasher(u64);

impl Hasher for IdHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }

    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.write_u64(u64::from(n));
    }

    #[inline]
    fn write_u64(&mut self, n: u64) {
        let h = (self.0 ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = h ^ (h >> 32);
    }
}

pub(crate) type IdHashBuilder = BuildHasherDefault<IdHasher>;

struct Slot<T> {
    value: Option<T>,
    refs: u32,
}

/// A reference-counted table of values addressed by `u16` ids.
pub(crate) struct Intern<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u16>,
    index: HashMap<u64, u16, FixedHasher>,
    live: usize,
    /// Sum of `heap_bytes` over live values.
    heap: usize,
    /// Largest bucket count `index` has had; see [`map_buckets`].
    index_buckets: usize,
}

impl<T> Default for Intern<T> {
    fn default() -> Self {
        Intern {
            slots: Vec::new(),
            free: Vec::new(),
            index: HashMap::default(),
            live: 0,
            heap: 0,
            index_buckets: 0,
        }
    }
}

impl<T: InternValue> Intern<T> {
    /// Ids are `u16`, so a table holds at most this many live entries.
    pub(crate) const MAX_ENTRIES: usize = u16::MAX as usize + 1;

    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn hash_of(value: &T) -> u64 {
        let mut h = DefaultHasher::new();
        value.hash(&mut h);
        h.finish()
    }

    /// The id holding `value`, if it is in the table, found by reference
    /// (no clone, no reference taken). Like [`Self::try_insert`], it only
    /// finds the value its hash is indexed under.
    pub(crate) fn find(&self, value: &T) -> Option<u16> {
        let &id = self.index.get(&Self::hash_of(value))?;
        (self.slots[id as usize].value.as_ref() == Some(value)).then_some(id)
    }

    /// Takes one reference to `value`, adding it if needed. `None` if the
    /// value is new and the table already holds [`Self::MAX_ENTRIES`].
    pub(crate) fn try_insert(&mut self, value: T) -> Option<u16> {
        let hash = Self::hash_of(&value);
        if let Some(&id) = self.index.get(&hash) {
            let slot = &mut self.slots[id as usize];
            if slot.value.as_ref() == Some(&value) {
                slot.refs += 1;
                return Some(id);
            }
        }
        let id = match self.free.pop() {
            Some(id) => id,
            None if self.slots.len() < Self::MAX_ENTRIES => {
                self.slots.push(Slot {
                    value: None,
                    refs: 0,
                });
                (self.slots.len() - 1) as u16
            }
            None => return None,
        };
        self.heap += value.heap_bytes();
        self.slots[id as usize] = Slot {
            value: Some(value),
            refs: 1,
        };
        self.index.entry(hash).or_insert(id);
        self.index_buckets = self.index_buckets.max(map_buckets(self.index.capacity()));
        self.live += 1;
        Some(id)
    }

    /// Like [`Self::try_insert`]; panics when the table is full.
    #[cfg(test)]
    pub(crate) fn insert(&mut self, value: T) -> u16 {
        self.try_insert(value).expect("intern table is full")
    }

    /// The value for a live id. Panics on a freed id.
    pub(crate) fn get(&self, id: u16) -> &T {
        self.slots[id as usize]
            .value
            .as_ref()
            .expect("intern id is not live")
    }

    /// Adds a reference to a live id.
    #[cfg(test)]
    pub(crate) fn retain(&mut self, id: u16) {
        let slot = &mut self.slots[id as usize];
        assert!(slot.value.is_some(), "retain of a freed intern id");
        slot.refs += 1;
    }

    /// Adds `n` references to a live id at once.
    pub(crate) fn retain_n(&mut self, id: u16, n: u32) {
        let slot = &mut self.slots[id as usize];
        assert!(slot.value.is_some(), "retain of a freed intern id");
        slot.refs += n;
    }

    /// Drops one reference; the entry is freed when none are left.
    pub(crate) fn release(&mut self, id: u16) {
        let slot = &mut self.slots[id as usize];
        assert!(slot.refs > 0, "release of a freed intern id");
        slot.refs -= 1;
        if slot.refs > 0 {
            return;
        }
        let value = slot.value.take().expect("live slot has a value");
        self.heap -= value.heap_bytes();
        let hash = Self::hash_of(&value);
        if self.index.get(&hash) == Some(&id) {
            self.index.remove(&hash);
        }
        self.free.push(id);
        self.live -= 1;
    }

    /// Takes another reference to `id` if it is live and holds `value`.
    /// No hashing: callers that remember the id of the value they inserted
    /// last use this to skip the lookup in [`Self::try_insert`].
    pub(crate) fn retain_if_eq(&mut self, id: u16, value: &T) -> bool {
        match self.slots.get_mut(id as usize) {
            Some(slot) if slot.value.as_ref() == Some(value) => {
                slot.refs += 1;
                true
            }
            _ => false,
        }
    }

    /// References held on `id` (0 if it is not live).
    pub(crate) fn ref_count(&self, id: u16) -> u32 {
        self.slots.get(id as usize).map_or(0, |s| s.refs)
    }

    /// Freed ids waiting for reuse.
    #[cfg(test)]
    pub(crate) fn free_count(&self) -> usize {
        self.free.len()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().filter_map(|slot| slot.value.as_ref())
    }

    pub(crate) fn len(&self) -> usize {
        self.live
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Bytes allocated by the table: vector and map capacities plus the heap
    /// memory of live values.
    pub(crate) fn memory_bytes(&self) -> usize {
        let slots = self.slots.capacity() * std::mem::size_of::<Slot<T>>();
        let free = self.free.capacity() * std::mem::size_of::<u16>();
        slots + free + map_bytes::<u64, u16>(self.index_buckets) + self.heap
    }
}

impl<T: InternValue> Intern<T> {
    /// Writes the table exactly as it is (every slot with its reference
    /// count, the free list in order, the hash index), for a cold page.
    /// Ids, and the ids later inserts get, are the same after
    /// [`Self::decode`].
    pub(crate) fn encode(&self, w: &mut Writer<'_>, value: impl Fn(&mut Writer<'_>, &T)) {
        w.len(self.slots.len());
        for slot in &self.slots {
            // A slot holds a value exactly while it has references.
            debug_assert_eq!(slot.refs > 0, slot.value.is_some());
            w.u32(slot.refs);
            if let Some(v) = &slot.value {
                value(w, v);
            }
        }
        w.len(self.free.len());
        for &id in &self.free {
            w.u16(id);
        }
        w.len(self.index.len());
        for (&hash, &id) in &self.index {
            w.u64(hash);
            w.u16(id);
        }
    }

    /// Reads a table [`Self::encode`] wrote. Its vectors and map are
    /// sized to fit, so it may report less memory than before encoding.
    pub(crate) fn decode(r: &mut Reader<'_>, value: impl Fn(&mut Reader<'_>) -> T) -> Self {
        let mut table = Intern::default();
        let n = r.len();
        table.slots.reserve_exact(n);
        for _ in 0..n {
            let refs = r.u32();
            let value = (refs > 0).then(|| value(r));
            if let Some(v) = &value {
                table.heap += v.heap_bytes();
                table.live += 1;
            }
            table.slots.push(Slot { value, refs });
        }
        let n = r.len();
        table.free.reserve_exact(n);
        for _ in 0..n {
            table.free.push(r.u16());
        }
        let n = r.len();
        table.index.reserve(n);
        for _ in 0..n {
            let hash = r.u64();
            table.index.insert(hash, r.u16());
        }
        table.index_buckets = map_buckets(table.index.capacity());
        table
    }
}

/// Bucket count behind a std `HashMap` reporting `capacity`: buckets are a
/// power of two with a 7/8 load factor. Removals leave tombstones that lower
/// the reported capacity without freeing buckets, and the table never
/// shrinks on its own, so callers keep the largest value seen after inserts.
pub(crate) fn map_buckets(capacity: usize) -> usize {
    if capacity == 0 {
        0
    } else {
        (capacity * 8).div_ceil(7).next_power_of_two()
    }
}

/// Bytes allocated by `buckets` buckets of a std `HashMap<K, V>`: one entry
/// plus one control byte each.
pub(crate) fn map_bytes<K, V>(buckets: usize) -> usize {
    buckets * (std::mem::size_of::<(K, V)>() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::{Color, Style, StyleFlags};
    use crate::storage::page::{Hyperlink, HyperlinkId};

    #[test]
    fn find_looks_up_by_reference_without_taking_a_reference() {
        let mut t: Intern<Hyperlink> = Intern::new();
        let a = Hyperlink {
            id: HyperlinkId::Explicit("a".into()),
            uri: "http://a".into(),
        };
        let b = Hyperlink {
            id: HyperlinkId::Implicit(1),
            uri: "http://a".into(),
        };
        assert_eq!(t.find(&a), None);
        let id = t.insert(a.clone());
        assert_eq!(t.find(&a), Some(id));
        assert_eq!(t.ref_count(id), 1);
        assert_eq!(t.find(&b), None);
        t.release(id);
        assert_eq!(t.find(&a), None);
    }

    fn red() -> Style {
        Style {
            fg: Color::Rgb(255, 0, 0),
            ..Style::default()
        }
    }

    #[test]
    fn insert_dedups_and_counts_refs() {
        let mut t = Intern::new();
        let a = t.insert(red());
        let b = t.insert(red());
        assert_eq!(a, b);
        assert_eq!(t.len(), 1);
        assert_eq!(t.ref_count(a), 2);
        assert_eq!(*t.get(a), red());
        let c = t.insert(Style::default());
        assert_ne!(a, c);
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn release_frees_entry() {
        let mut t = Intern::new();
        let a = t.insert(red());
        t.insert(red());
        t.release(a);
        assert_eq!(t.len(), 1, "one reference left");
        assert_eq!(*t.get(a), red());
        t.release(a);
        assert_eq!(t.len(), 0, "ref count 0 removes the entry");
        assert_eq!(t.ref_count(a), 0);
        // A fresh insert of the same value is a new entry with one ref.
        let b = t.insert(red());
        assert_eq!(t.ref_count(b), 1);
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn retain_adds_a_reference() {
        let mut t = Intern::new();
        let a = t.insert(red());
        t.retain(a);
        t.release(a);
        assert_eq!(t.len(), 1);
        t.release(a);
        assert!(t.is_empty());
    }

    // Ghostty: style.zig "Set basic usage". Dropped: `id > 0`; the table's
    // ids start at 0 and the page maps them to style ids that start at 1,
    // keeping 0 for the default style.
    #[test]
    fn set_basic_usage() {
        let bold = Style {
            flags: StyleFlags::BOLD,
            ..Style::default()
        };
        let italic = Style {
            flags: StyleFlags::ITALIC,
            ..Style::default()
        };
        let mut set = Intern::new();

        // Add a style.
        let id = set.insert(bold);

        // A second add returns the same id.
        assert_eq!(set.insert(bold), id);

        // Look it up.
        assert!(set.get(id).flags.contains(StyleFlags::BOLD));
        assert_eq!(set.get(id), set.get(id));

        // Add a second style.
        let id2 = set.insert(italic);
        assert!(set.get(id2).flags.contains(StyleFlags::ITALIC));

        // Reference counts.
        assert_eq!(set.ref_count(id), 2);
        assert_eq!(set.ref_count(id2), 1);

        // Release.
        set.release(id);
        assert_eq!(set.ref_count(id), 1);
        set.release(id2);
        assert_eq!(set.ref_count(id2), 0);

        // The first one was added twice.
        set.release(id);
        assert_eq!(set.ref_count(id), 0);
    }

    // Ghostty: style.zig "Set capacities": at least this many styles fit.
    #[test]
    fn set_capacities() {
        const { assert!(Intern::<Style>::MAX_ENTRIES >= 16384) };
    }

    // Ghostty: page.zig "Page insertHyperlink reclaims dead IDs once IDs run out".
    #[test]
    fn insert_reclaims_dead_ids_once_ids_run_out() {
        let link = |p: &str, x: usize| Hyperlink {
            id: HyperlinkId::Explicit(format!("{p}{x}")),
            uri: format!("https://example.com/{p}/{x}"),
        };
        let mut t = Intern::new();
        let n = Intern::<Hyperlink>::MAX_ENTRIES;
        let ids: Vec<u16> = (0..n).map(|x| t.insert(link("a", x))).collect();
        assert_eq!(t.len(), n);
        assert!(t.try_insert(link("full", 0)).is_none(), "table is full");

        // Memory with every id handed out. Reusing dead ids must stay within
        // it: no new slots, no larger index.
        let full = t.memory_bytes();
        for x in (0..n).step_by(2) {
            t.release(ids[x]);
        }
        assert_eq!(t.len(), n / 2);
        for x in (0..8).step_by(2) {
            let id = t.insert(link("b", x));
            assert!(
                ids.iter().step_by(2).any(|&dead| dead == id),
                "reused a dead id"
            );
            assert_eq!(t.get(id).uri, format!("https://example.com/b/{x}"));
            assert!(t.memory_bytes() <= full, "reuse does not grow the table");
        }
        // Live entries keep their id and value.
        for x in (1..n).step_by(2) {
            assert_eq!(*t.get(ids[x]), link("a", x));
        }
    }
}
