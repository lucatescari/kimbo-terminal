//! The tabs of one window: their order, which one is in front, and which
//! one comes to front when it closes. What a tab holds is the caller's.

use std::ops::{Index, IndexMut};

use crate::workspace::TabId;

/// A tab of a [`TabList`].
pub trait HasTabId {
    fn tab_id(&self) -> TabId;
}

/// Tabs in order. One of them is in front, unless there is none.
#[derive(Debug)]
pub struct TabList<T> {
    tabs: Vec<T>,
    active: usize,
    next_id: u64,
}

impl<T> Default for TabList<T> {
    fn default() -> Self {
        TabList {
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
        }
    }
}

impl<T: HasTabId> TabList<T> {
    /// An id no tab of this list had before.
    pub fn new_id(&mut self) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        id
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// The index of the tab in front (0 with no tab).
    pub fn active(&self) -> usize {
        self.active
    }

    pub fn front(&self) -> Option<&T> {
        self.tabs.get(self.active)
    }

    pub fn front_mut(&mut self) -> Option<&mut T> {
        self.tabs.get_mut(self.active)
    }

    pub fn get(&self, ix: usize) -> Option<&T> {
        self.tabs.get(ix)
    }

    pub fn get_mut(&mut self, ix: usize) -> Option<&mut T> {
        self.tabs.get_mut(ix)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.tabs.iter()
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.tabs.iter_mut()
    }

    /// Where tab `id` is now (`None` once it closed).
    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.tab_id() == id)
    }

    /// Puts `tab` at `at` (at most the end) and returns where it is. The
    /// tab in front stays in front; the first tab is.
    pub fn insert(&mut self, at: usize, tab: T) -> usize {
        let at = at.min(self.tabs.len());
        if at <= self.active && !self.tabs.is_empty() {
            self.active += 1;
        }
        self.tabs.insert(at, tab);
        at
    }

    /// Brings tab `ix` to front. Returns the index of the tab that was, or
    /// `None` when nothing changed.
    pub fn activate(&mut self, ix: usize) -> Option<usize> {
        if ix >= self.tabs.len() || ix == self.active {
            return None;
        }
        Some(std::mem::replace(&mut self.active, ix))
    }

    /// The index of the tab after (or before) the one in front, wrapping.
    pub fn neighbour(&self, forward: bool) -> Option<usize> {
        let len = self.tabs.len();
        let step = if forward { 1 } else { len.checked_sub(1)? };
        (len > 0).then(|| (self.active + step) % len)
    }

    /// Whether tab `ix` can be taken: it is there and not the last one,
    /// which goes with its window.
    pub fn can_take(&self, ix: usize) -> bool {
        ix < self.tabs.len() && self.tabs.len() > 1
    }

    /// Takes tab `ix` off the list ([`Self::can_take`]). When it was in
    /// front, the tab after it (or before, at the end) comes to front, and
    /// the second value is true.
    pub fn take(&mut self, ix: usize) -> Option<(T, bool)> {
        if !self.can_take(ix) {
            return None;
        }
        let tab = self.tabs.remove(ix);
        let was_front = ix == self.active;
        if ix < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        Some((tab, was_front))
    }

    /// Moves tab `from` to index `to` (the others close up). The tab in
    /// front stays in front wherever it ends up. False when nothing moved.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        let len = self.tabs.len();
        if from >= len || to >= len || from == to {
            return false;
        }
        let front = self.tabs[self.active].tab_id();
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.index_of(front).unwrap_or(0);
        true
    }
}

impl<T> Index<usize> for TabList<T> {
    type Output = T;

    fn index(&self, ix: usize) -> &T {
        &self.tabs[ix]
    }
}

impl<T> IndexMut<usize> for TabList<T> {
    fn index_mut(&mut self, ix: usize) -> &mut T {
        &mut self.tabs[ix]
    }
}

impl<'a, T> IntoIterator for &'a TabList<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.tabs.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl HasTabId for TabId {
        fn tab_id(&self) -> TabId {
            *self
        }
    }

    /// Tabs 0 to `n - 1`, `front` in front.
    fn tabs(n: usize, front: usize) -> TabList<TabId> {
        let mut list = TabList::default();
        for ix in 0..n {
            let id = list.new_id();
            list.insert(ix, id);
        }
        list.activate(front);
        list
    }

    /// The tabs' ids in order, and the id of the one in front.
    fn state(list: &TabList<TabId>) -> (Vec<u64>, u64) {
        (
            list.iter().map(|id| id.0).collect(),
            list.front().expect("a tab").0,
        )
    }

    #[test]
    fn a_new_tab_leaves_the_one_in_front_there() {
        let mut list = tabs(3, 1);
        let id = list.new_id();
        assert_eq!(list.insert(0, id), 0);
        assert_eq!(state(&list), (vec![3, 0, 1, 2], 1));
        let id = list.new_id();
        assert_eq!(list.insert(99, id), 4, "at most the end");
        assert_eq!(state(&list), (vec![3, 0, 1, 2, 4], 1));
    }

    #[test]
    fn activate_tells_which_tab_was_in_front() {
        let mut list = tabs(3, 1);
        assert_eq!(list.activate(2), Some(1));
        assert_eq!(list.activate(2), None);
        assert_eq!(list.activate(3), None, "no such tab");
        assert_eq!(list.active(), 2);
    }

    #[test]
    fn next_and_previous_wrap() {
        assert_eq!(tabs(3, 2).neighbour(true), Some(0));
        assert_eq!(tabs(3, 0).neighbour(false), Some(2));
        assert_eq!(tabs(3, 1).neighbour(false), Some(0));
        assert_eq!(tabs(1, 0).neighbour(true), Some(0));
        assert_eq!(TabList::<TabId>::default().neighbour(true), None);
        assert_eq!(TabList::<TabId>::default().neighbour(false), None);
    }

    #[test]
    fn closing_the_front_tab_shows_the_one_after_it() {
        let mut list = tabs(3, 1);
        assert_eq!(list.take(1), Some((TabId(1), true)));
        assert_eq!(state(&list), (vec![0, 2], 2));
        assert_eq!(list.take(1), Some((TabId(2), true)), "at the end");
        assert_eq!(state(&list), (vec![0], 0), "the one before it");
        assert_eq!(list.take(0), None, "the last one goes with its window");
    }

    #[test]
    fn closing_another_tab_leaves_the_front_one_there() {
        let mut list = tabs(4, 2);
        assert_eq!(list.take(0), Some((TabId(0), false)));
        assert_eq!(state(&list), (vec![1, 2, 3], 2));
        assert_eq!(list.take(2), Some((TabId(3), false)));
        assert_eq!(state(&list), (vec![1, 2], 2));
        assert_eq!(list.take(7), None);
    }

    #[test]
    fn a_moved_tab_leaves_the_front_one_in_front() {
        let mut list = tabs(4, 1);
        assert!(list.move_tab(1, 3));
        assert_eq!(state(&list), (vec![0, 2, 3, 1], 1));
        assert!(list.move_tab(0, 2));
        assert_eq!(state(&list), (vec![2, 3, 0, 1], 1));
        assert!(!list.move_tab(1, 1));
        assert!(!list.move_tab(0, 4));
    }

    #[test]
    fn ids_are_never_reused() {
        let mut list = tabs(2, 0);
        list.take(1);
        assert_eq!(list.new_id(), TabId(2));
    }
}
