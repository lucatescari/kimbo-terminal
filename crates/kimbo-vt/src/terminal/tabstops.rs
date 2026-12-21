// Ported from Ghostty (MIT), src/terminal/Tabstops.zig at vt-1.0.2.

//! The tab stops: one bit per column.
//!
//! Room for 512 columns is kept from the start (64 bytes), which is more
//! than almost any screen needs, so resizing rarely allocates.

/// The columns room is kept for from the start.
const PREALLOC_COLUMNS: usize = 512;

const UNIT_BITS: usize = 8;

#[derive(Clone, Debug)]
pub(crate) struct Tabstops {
    /// The number of columns this manages; see [`Tabstops::resize`].
    cols: usize,
    units: Vec<u8>,
}

impl Tabstops {
    /// Tab stops for `cols` columns, one every `interval` columns.
    pub(super) fn new(cols: usize, interval: usize) -> Self {
        let mut tabstops = Tabstops {
            cols: 0,
            units: vec![0; PREALLOC_COLUMNS / UNIT_BITS],
        };
        tabstops.resize(cols);
        tabstops.reset(interval);
        tabstops
    }

    #[cfg(test)]
    pub(super) fn cols(&self) -> usize {
        self.cols
    }

    /// Set the tab stop at `col` (0-based). `col` must be within
    /// [`Tabstops::capacity`].
    pub(super) fn set(&mut self, col: usize) {
        self.units[col / UNIT_BITS] |= 1 << (col % UNIT_BITS);
    }

    /// Clear the tab stop at `col`. Clearing a column with no stop does
    /// nothing.
    pub(super) fn unset(&mut self, col: usize) {
        self.units[col / UNIT_BITS] &= !(1 << (col % UNIT_BITS));
    }

    #[inline]
    pub(super) fn get(&self, col: usize) -> bool {
        self.units[col / UNIT_BITS] & (1 << (col % UNIT_BITS)) != 0
    }

    /// Make room for `cols` columns. New room starts with no stops and
    /// existing stops are kept; see [`Tabstops::reset`] to set the
    /// default ones.
    pub(super) fn resize(&mut self, cols: usize) {
        let needed = cols.div_ceil(UNIT_BITS);
        if needed > self.units.len() {
            self.units.resize(needed, 0);
        }
        self.cols = cols;
    }

    /// The most columns this can hold without growing.
    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.units.len() * UNIT_BITS
    }

    /// Clear every stop, then set one every `interval` columns. An
    /// interval of 0 sets none.
    pub(super) fn reset(&mut self, interval: usize) {
        self.units.fill(0);
        if interval == 0 || self.cols <= 1 {
            return;
        }
        let mut i = interval;
        while i < self.cols - 1 {
            self.set(i);
            i += interval;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ghostty: Tabstops.zig "Tabstops: basic".
    #[test]
    fn basic() {
        let mut t = Tabstops::new(0, 0);
        assert_eq!(4 / UNIT_BITS, 0);
        assert_eq!(8 / UNIT_BITS, 1);
        assert_eq!(1 % UNIT_BITS, 1);
        assert_eq!(9 % UNIT_BITS, 1);

        assert!(!t.get(4));
        t.set(4);
        assert!(t.get(4));
        assert!(!t.get(3));

        t.reset(0);
        assert!(!t.get(4));

        t.set(4);
        assert!(t.get(4));
        t.unset(4);
        assert!(!t.get(4));

        // Unsetting a column with no tabstop should be a no-op, not a toggle.
        t.unset(4);
        assert!(!t.get(4));
    }

    // Ghostty: Tabstops.zig "Tabstops: dynamic allocations".
    #[test]
    fn dynamic_allocations() {
        let mut t = Tabstops::new(0, 0);

        // Grow by less than one unit to verify the allocation rounds up.
        let cap = t.capacity();
        t.resize(cap + 5);
        assert_eq!(t.capacity(), cap + UNIT_BITS);

        // Set something that was out of range of the first.
        t.set(cap + 4);
        assert!(t.get(cap + 4));
        assert!(!t.get(cap + 3));

        // Unsetting a column with no tabstop should be a no-op, not a toggle.
        t.unset(cap + 3);
        assert!(!t.get(cap + 3));

        // Growing again preserves existing stops and clears the new unit.
        t.resize(cap + UNIT_BITS + 1);
        assert!(t.get(cap + 4));
        assert!(!t.get(cap + UNIT_BITS));

        // Prealloc still works.
        assert!(!t.get(5));
    }

    // Ghostty: Tabstops.zig "Tabstops: resize to existing capacity does not
    // allocate". Rust has no allocator to hand in, so this checks the same
    // thing through the capacity: resizing to a size that fits changes
    // nothing.
    #[test]
    fn resize_to_existing_capacity_does_not_grow() {
        let mut t = Tabstops::new(0, 0);
        t.resize(PREALLOC_COLUMNS * 2);
        let cap = t.capacity();
        t.resize(PREALLOC_COLUMNS * 2);
        assert_eq!(t.capacity(), cap);
        t.resize(10);
        assert_eq!(t.capacity(), cap, "shrinking keeps the room");
    }

    // Ghostty: Tabstops.zig "Tabstops: interval".
    #[test]
    fn interval() {
        let t = Tabstops::new(80, 4);
        assert!(!t.get(0));
        assert!(t.get(4));
        assert!(!t.get(5));
        assert!(t.get(8));
    }

    // Ghostty: Tabstops.zig "Tabstops: interval with zero columns".
    #[test]
    fn interval_with_zero_columns() {
        let t = Tabstops::new(0, 8);
        assert_eq!(t.cols(), 0);
    }

    // Ghostty: Tabstops.zig "Tabstops: count on 80".
    #[test]
    fn count_on_80() {
        // https://superuser.com/questions/710019/why-there-are-11-tabstops-on-a-80-column-console
        let t = Tabstops::new(80, 8);
        let count = (0..80).filter(|&i| t.get(i)).count();
        assert_eq!(count, 9);
    }
}
