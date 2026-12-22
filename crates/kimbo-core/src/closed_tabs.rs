//! Closed tabs a window can reopen: per window, in memory only, never
//! written. The app captures a closing tab's panes and puts the entry here;
//! its scrollback goes with the entry when it is reopened, pushed past the
//! cap, or the window goes.

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;

use crate::session::{ShapeNode, MAX_SESSION_BYTES};

/// The most closed tabs a window keeps.
pub const MAX_CLOSED: usize = 10;

/// The most scrollback one closed tab keeps, all its panes together; also
/// the most the whole stack keeps (the oldest entries go first).
pub const MAX_CLOSED_BYTES: usize = MAX_SESSION_BYTES;

/// One pane of a closed tab, in leaf order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClosedLeaf {
    pub cwd: Option<PathBuf>,
    pub scrollback: Vec<u8>,
    pub claude_resume: Option<String>,
}

/// A closed tab: its split tree (scrollback names `None`; the bytes are in
/// `leaves`), labels and where it was.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTab {
    pub shape: ShapeNode,
    pub leaves: Vec<ClosedLeaf>,
    pub name: Option<String>,
    pub user_name: Option<String>,
    pub title_override: Option<String>,
    pub original_index: usize,
    pub focused_leaf: usize,
}

impl ClosedTab {
    fn bytes(&self) -> usize {
        self.leaves.iter().map(|l| l.scrollback.len()).sum()
    }
}

/// One window's closed tabs, newest last, the captures still running and
/// the reopens waiting for them.
#[derive(Debug, Default)]
pub struct ClosedTabs {
    /// (capture order, entry), in capture order.
    entries: VecDeque<(u64, ClosedTab)>,
    next_seq: u64,
    /// The captures still running, by capture order.
    pending: BTreeSet<u64>,
    /// Reopens asked for, oldest first: each takes the newest entry among
    /// the captures begun before it was asked, once those have ended.
    reopens: VecDeque<u64>,
}

impl ClosedTabs {
    /// A capture starts: its place in the stack (by close order, whatever
    /// order the captures end in).
    pub fn begin(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.pending.insert(seq);
        seq
    }

    /// The capture `seq` ended: its entry goes in by close order; past
    /// [`MAX_CLOSED`] entries or [`MAX_CLOSED_BYTES`] the oldest go.
    pub fn finish(&mut self, seq: u64, tab: ClosedTab) {
        self.pending.remove(&seq);
        let at = self
            .entries
            .iter()
            .position(|(s, _)| *s > seq)
            .unwrap_or(self.entries.len());
        self.entries.insert(at, (seq, tab));
        while self.entries.len() > MAX_CLOSED
            || (self.entries.len() > 1 && self.bytes() > MAX_CLOSED_BYTES)
        {
            self.entries.pop_front();
        }
    }

    /// The capture `seq` ended without an entry (its window went).
    pub fn abandon(&mut self, seq: u64) {
        self.pending.remove(&seq);
    }

    /// Takes the newest entry.
    pub fn pop(&mut self) -> Option<ClosedTab> {
        self.entries.pop_back().map(|(_, tab)| tab)
    }

    /// ⌘⇧T: asks for a reopen, served by [`Self::next_reopen`] once the
    /// captures begun before now have ended (a tab closed a moment ago
    /// comes back, not the one before it). False, and nothing asked, when
    /// every entry and running capture is already asked for.
    pub fn request_reopen(&mut self) -> bool {
        if self.reopens.len() >= self.entries.len() + self.pending.len() {
            return false;
        }
        self.reopens.push_back(self.next_seq);
        true
    }

    /// The entry the oldest waiting reopen takes, if its captures have all
    /// ended. A reopen with nothing left to take is dropped.
    pub fn next_reopen(&mut self) -> Option<ClosedTab> {
        while let Some(&upto) = self.reopens.front() {
            if self.pending.range(..upto).next().is_some() {
                return None;
            }
            self.reopens.pop_front();
            if let Some(at) = self.entries.iter().rposition(|(s, _)| *s < upto) {
                return self.entries.remove(at).map(|(_, tab)| tab);
            }
        }
        None
    }

    /// Puts back an entry [`Self::pop`] gave (its reopen failed).
    pub fn push_back(&mut self, tab: ClosedTab) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push_back((seq, tab));
        while self.entries.len() > MAX_CLOSED {
            self.entries.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    fn bytes(&self) -> usize {
        self.entries.iter().map(|(_, t)| t.bytes()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(marker: u8, bytes: usize) -> ClosedTab {
        ClosedTab {
            shape: ShapeNode::Leaf {
                cwd: None,
                scrollback: None,
                claude: None,
            },
            leaves: vec![ClosedLeaf {
                cwd: None,
                scrollback: vec![marker; bytes],
                claude_resume: None,
            }],
            name: None,
            user_name: None,
            title_override: None,
            original_index: 0,
            focused_leaf: 0,
        }
    }

    fn marker(t: &ClosedTab) -> u8 {
        t.leaves[0].scrollback[0]
    }

    #[test]
    fn entries_go_in_close_order_whatever_order_captures_end() {
        let mut s = ClosedTabs::default();
        let (a, b) = (s.begin(), s.begin());
        assert_eq!(s.pending(), 2);
        s.finish(b, tab(2, 1));
        s.finish(a, tab(1, 1));
        assert_eq!(s.pending(), 0);
        assert_eq!(s.pop().map(|t| marker(&t)), Some(2));
        assert_eq!(s.pop().map(|t| marker(&t)), Some(1));
        assert!(s.pop().is_none());
    }

    #[test]
    fn reopen_waits_for_the_captures_begun_before_it() {
        let mut s = ClosedTabs::default();
        let b = s.begin();
        s.finish(b, tab(1, 1));
        let c = s.begin();
        assert!(s.request_reopen());
        assert!(s.next_reopen().is_none(), "c is still captured");
        // A tab closed after the press is not what the press asked for.
        let d = s.begin();
        s.finish(c, tab(2, 1));
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(2));
        assert!(s.request_reopen());
        assert!(s.next_reopen().is_none(), "d is still captured");
        s.finish(d, tab(3, 1));
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(3));
        assert!(s.request_reopen());
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(1));
        assert!(!s.request_reopen(), "nothing left to ask for");
    }

    #[test]
    fn queued_reopens_come_back_newest_first_bounded_by_the_stack() {
        let mut s = ClosedTabs::default();
        let (a, b) = (s.begin(), s.begin());
        assert!(s.request_reopen());
        assert!(s.request_reopen());
        assert!(!s.request_reopen(), "two captures, two reopens");
        s.finish(b, tab(2, 1));
        assert!(s.next_reopen().is_none(), "a is still captured");
        s.finish(a, tab(1, 1));
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(2));
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(1));
        assert!(s.next_reopen().is_none());
    }

    #[test]
    fn stack_drops_the_oldest_past_ten() {
        let mut s = ClosedTabs::default();
        for k in 1..=12u8 {
            let seq = s.begin();
            s.finish(seq, tab(k, 1));
        }
        assert_eq!(s.len(), MAX_CLOSED);
        let order: Vec<u8> = std::iter::from_fn(|| s.pop()).map(|t| marker(&t)).collect();
        assert_eq!(order, (3..=12).rev().collect::<Vec<u8>>());
    }

    #[test]
    fn stack_keeps_at_most_max_closed_bytes() {
        let mut s = ClosedTabs::default();
        let big = MAX_CLOSED_BYTES / 2 + 1;
        for k in 1..=3u8 {
            let seq = s.begin();
            s.finish(seq, tab(k, big));
        }
        assert_eq!(s.len(), 1, "two halves and a bit do not fit");
        assert_eq!(s.pop().map(|t| marker(&t)), Some(3));
    }
}
