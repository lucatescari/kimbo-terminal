//! The pane layout tree: leaves are panes, splits hold two children and the
//! first child's share of the split's length.
//!
//! Dividers stay where they are when other panes close or split: a closed
//! pane's sibling takes the parent's slot with its own ratio, and no other
//! split is touched. Focus order is tree order, wrapping, whatever the
//! split directions (today's app cycles the leaves the same way).

use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{px, size, Pixels, Size};

use crate::look::metrics::{
    MIN_PANE, PANE_DIVIDER, PANE_HEAD_HEIGHT, TERMINAL_PAD_TOP, TERMINAL_PAD_X,
};
use crate::term_view::grid_for;

static NEXT_PANE: AtomicU32 = AtomicU32::new(1);
static NEXT_SPLIT: AtomicU32 = AtomicU32::new(1);

/// A pane's id: process-wide, never reused (the head shows it as `pty<N>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PaneId(pub u32);

impl PaneId {
    #[allow(clippy::should_implement_trait)]
    pub fn next() -> PaneId {
        PaneId(NEXT_PANE.fetch_add(1, Ordering::Relaxed))
    }
}

/// A split's id: process-wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SplitId(pub u32);

impl SplitId {
    #[allow(clippy::should_implement_trait)]
    pub fn next() -> SplitId {
        SplitId(NEXT_SPLIT.fetch_add(1, Ordering::Relaxed))
    }
}

/// `Right`: side by side (today's "vertical"). `Down`: stacked (today's
/// "horizontal").
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SplitDirection {
    Right,
    Down,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(PaneId),
    Split(Split),
}

/// `ratio` is the first child's share of the split's length, divider
/// included.
#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    pub id: SplitId,
    pub direction: SplitDirection,
    pub ratio: f32,
    pub first: Box<Node>,
    pub second: Box<Node>,
}

impl Node {
    fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split(s) => {
                s.first.collect(out);
                s.second.collect(out);
            }
        }
    }

    fn first_leaf(&self) -> PaneId {
        match self {
            Node::Leaf(id) => *id,
            Node::Split(s) => s.first.first_leaf(),
        }
    }

    fn contains(&self, id: PaneId) -> bool {
        match self {
            Node::Leaf(l) => *l == id,
            Node::Split(s) => s.first.contains(id) || s.second.contains(id),
        }
    }
}

pub struct PaneTree {
    root: Node,
}

fn split_leaf(
    node: &mut Node,
    target: PaneId,
    direction: SplitDirection,
    new: PaneId,
    id: SplitId,
) -> bool {
    match node {
        Node::Leaf(l) if *l == target => {
            *node = Node::Split(Split {
                id,
                direction,
                ratio: 0.5,
                first: Box::new(Node::Leaf(target)),
                second: Box::new(Node::Leaf(new)),
            });
            true
        }
        Node::Leaf(_) => false,
        Node::Split(s) => {
            split_leaf(&mut s.first, target, direction, new, id)
                || split_leaf(&mut s.second, target, direction, new, id)
        }
    }
}

/// Replaces the split that has `target` as a direct leaf child by the
/// other child. Returns that child's first leaf.
fn remove_leaf(node: &mut Node, target: PaneId) -> Option<PaneId> {
    let Node::Split(s) = node else { return None };
    let first_is = matches!(*s.first, Node::Leaf(l) if l == target);
    let second_is = matches!(*s.second, Node::Leaf(l) if l == target);
    if first_is || second_is {
        let sibling = if first_is {
            &mut s.second
        } else {
            &mut s.first
        };
        let promoted = std::mem::replace(&mut **sibling, Node::Leaf(target));
        let focus = promoted.first_leaf();
        *node = promoted;
        return Some(focus);
    }
    remove_leaf(&mut s.first, target).or_else(|| remove_leaf(&mut s.second, target))
}

fn find_split(node: &Node, id: SplitId) -> Option<&Split> {
    let Node::Split(s) = node else { return None };
    if s.id == id {
        return Some(s);
    }
    find_split(&s.first, id).or_else(|| find_split(&s.second, id))
}

fn find_split_mut(node: &mut Node, id: SplitId) -> Option<&mut Split> {
    let Node::Split(s) = node else { return None };
    if s.id == id {
        return Some(s);
    }
    // Two borrows of `s` cannot overlap, so test containment first.
    if find_split(&s.first, id).is_some() {
        find_split_mut(&mut s.first, id)
    } else {
        find_split_mut(&mut s.second, id)
    }
}

impl PaneTree {
    pub fn new(root: PaneId) -> Self {
        PaneTree {
            root: Node::Leaf(root),
        }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn len(&self) -> usize {
        self.leaves().len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn contains(&self, id: PaneId) -> bool {
        self.root.contains(id)
    }

    /// The tree as the session saves it: directions and ratios kept, each
    /// leaf as `leaf` gives it.
    pub fn shape(
        &self,
        leaf: impl Fn(PaneId) -> crate::session::ShapeNode,
    ) -> crate::session::ShapeNode {
        fn walk(
            n: &Node,
            leaf: &dyn Fn(PaneId) -> crate::session::ShapeNode,
        ) -> crate::session::ShapeNode {
            match n {
                Node::Leaf(id) => leaf(*id),
                Node::Split(s) => crate::session::ShapeNode::Split {
                    direction: s.direction,
                    ratio: s.ratio,
                    first: Box::new(walk(&s.first, leaf)),
                    second: Box::new(walk(&s.second, leaf)),
                },
            }
        }
        walk(&self.root, &leaf)
    }

    /// A tree in the layout of a saved `shape`: directions and ratios
    /// kept (a ratio outside the saved range is clamped, a non-finite one
    /// is 0.5), new split ids, and each leaf the pane `spawn` gives for
    /// it, called in leaf order.
    pub fn from_shape(
        shape: &crate::session::ShapeNode,
        mut spawn: impl FnMut(&crate::session::ShapeNode) -> PaneId,
    ) -> PaneTree {
        use crate::session::model::{MAX_RATIO, MIN_RATIO};
        use crate::session::ShapeNode;
        fn walk(n: &ShapeNode, spawn: &mut dyn FnMut(&ShapeNode) -> PaneId) -> Node {
            match n {
                ShapeNode::Leaf { .. } => Node::Leaf(spawn(n)),
                ShapeNode::Split {
                    direction,
                    ratio,
                    first,
                    second,
                } => {
                    let first = Box::new(walk(first, spawn));
                    let second = Box::new(walk(second, spawn));
                    Node::Split(Split {
                        id: SplitId::next(),
                        direction: *direction,
                        ratio: if ratio.is_finite() {
                            ratio.clamp(MIN_RATIO, MAX_RATIO)
                        } else {
                            0.5
                        },
                        first,
                        second,
                    })
                }
            }
        }
        PaneTree {
            root: walk(shape, &mut spawn),
        }
    }

    /// The panes in tree order (first child before second).
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.root.collect(&mut out);
        out
    }

    /// Splits `target`: it keeps the first slot, `new` takes the second,
    /// at equal sizes. False (tree unchanged) when `target` is absent.
    pub fn split(
        &mut self,
        target: PaneId,
        direction: SplitDirection,
        new: PaneId,
        id: SplitId,
    ) -> bool {
        split_leaf(&mut self.root, target, direction, new, id)
    }

    /// Closes `target`; its sibling takes the parent's slot as it is.
    /// Returns the first leaf of that sibling (the pane to focus). `None`,
    /// tree unchanged, when `target` is absent or the only pane.
    pub fn remove(&mut self, target: PaneId) -> Option<PaneId> {
        remove_leaf(&mut self.root, target)
    }

    /// The next (or previous) pane in tree order, wrapping.
    pub fn cycle(&self, from: PaneId, forward: bool) -> Option<PaneId> {
        let leaves = self.leaves();
        if leaves.len() < 2 {
            return None;
        }
        let i = leaves.iter().position(|l| *l == from)?;
        let n = leaves.len();
        Some(
            leaves[if forward {
                (i + 1) % n
            } else {
                (i + n - 1) % n
            }],
        )
    }

    pub fn set_ratio(&mut self, id: SplitId, ratio: f32) -> bool {
        match find_split_mut(&mut self.root, id) {
            Some(s) => {
                s.ratio = ratio;
                true
            }
            None => false,
        }
    }

    pub fn split_by_id(&self, id: SplitId) -> Option<&Split> {
        find_split(&self.root, id)
    }
}

/// The first child's new share when a divider is dragged `delta` px from
/// where it started at `start_ratio` of a split `container_len` long.
/// The first child keeps at least [`MIN_PANE`], and so does the second
/// unless the container is too short for both (then the first wins, as in
/// today's `max(MIN, ...)`).
pub fn dragged_ratio(start_ratio: f32, container_len: f32, delta: f32) -> f32 {
    if container_len <= 0.0 {
        return start_ratio;
    }
    let max = MIN_PANE.max(container_len - PANE_DIVIDER - MIN_PANE);
    let first = (start_ratio * container_len + delta).clamp(MIN_PANE, max);
    first / container_len
}

/// The grid the new half of a split will hold. `content` is the focused
/// pane's grid area; the pane is that plus its chrome, the new half is
/// `(pane_len - divider) / 2`, less the same chrome.
pub fn predicted_grid(
    content: Size<Pixels>,
    cell: Size<Pixels>,
    direction: SplitDirection,
) -> (u16, u16) {
    let pad_w = TERMINAL_PAD_X * 2.0;
    let pad_h = PANE_HEAD_HEIGHT + TERMINAL_PAD_TOP;
    let half = |len: f32, pad: f32| ((len + pad - PANE_DIVIDER) / 2.0 - pad).max(0.0);
    let (w, h) = (f32::from(content.width), f32::from(content.height));
    let new = match direction {
        SplitDirection::Right => size(px(half(w, pad_w)), content.height),
        SplitDirection::Down => size(content.width, px(half(h, pad_h))),
    };
    grid_for(new, cell)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_shape_keeps_directions_ratios_and_leaf_order() {
        use crate::session::ShapeNode;
        let shape = ShapeNode::Split {
            direction: SplitDirection::Right,
            ratio: 0.3,
            first: Box::new(ShapeNode::leaf(Some("/a".into()))),
            second: Box::new(ShapeNode::Split {
                direction: SplitDirection::Down,
                ratio: 0.6,
                first: Box::new(ShapeNode::leaf(Some("/b".into()))),
                second: Box::new(ShapeNode::leaf(Some("/c".into()))),
            }),
        };
        let mut seen = Vec::new();
        let mut next = 100;
        let tree = PaneTree::from_shape(&shape, |leaf| {
            if let ShapeNode::Leaf { cwd, .. } = leaf {
                seen.push(cwd.clone().unwrap());
            }
            next += 1;
            PaneId(next)
        });
        assert_eq!(seen, ["/a", "/b", "/c"]);
        assert_eq!(tree.leaves(), [PaneId(101), PaneId(102), PaneId(103)]);
        assert_eq!(tree.shape(|_| ShapeNode::leaf(None)), {
            let mut s = shape.clone();
            fn strip(n: &mut ShapeNode) {
                match n {
                    ShapeNode::Leaf { cwd, .. } => *cwd = None,
                    ShapeNode::Split { first, second, .. } => {
                        strip(first);
                        strip(second);
                    }
                }
            }
            strip(&mut s);
            s
        });
    }

    fn p(n: u32) -> PaneId {
        PaneId(n)
    }
    fn s(n: u32) -> SplitId {
        SplitId(n)
    }
    const A: PaneId = PaneId(101);
    const B: PaneId = PaneId(102);
    const C: PaneId = PaneId(103);

    /// [A | [B / C]]
    fn abc() -> PaneTree {
        let mut t = PaneTree::new(A);
        assert!(t.split(A, SplitDirection::Right, B, s(1)));
        assert!(t.split(B, SplitDirection::Down, C, s(2)));
        t
    }

    #[test]
    fn split_puts_new_pane_second_with_equal_sizes() {
        let mut t = PaneTree::new(A);
        assert!(t.split(A, SplitDirection::Right, B, s(1)));
        assert_eq!(
            *t.root(),
            Node::Split(Split {
                id: s(1),
                direction: SplitDirection::Right,
                ratio: 0.5,
                first: Box::new(Node::Leaf(A)),
                second: Box::new(Node::Leaf(B)),
            })
        );
        assert_eq!(t.leaves(), vec![A, B]);
    }

    #[test]
    fn nested_split_replaces_only_the_target_leaf() {
        let mut t = PaneTree::new(A);
        t.split(A, SplitDirection::Right, B, s(1));
        t.split(B, SplitDirection::Down, C, s(2));
        assert_eq!(t.leaves(), vec![A, B, C]);
        let Node::Split(root) = t.root() else {
            panic!()
        };
        assert_eq!(*root.first, Node::Leaf(A));
        let before = t.root().clone();
        assert!(!t.split(p(999), SplitDirection::Right, p(1000), s(3)));
        assert_eq!(*t.root(), before);
    }

    #[test]
    fn remove_promotes_sibling_and_names_its_first_leaf() {
        let mut t = abc();
        let inner = t.split_by_id(s(2)).unwrap().clone();
        assert_eq!(t.remove(A), Some(B));
        assert_eq!(t.leaves(), vec![B, C]);
        assert_eq!(*t.root(), Node::Split(inner));

        let mut t = abc();
        assert_eq!(t.remove(C), Some(B));
        assert_eq!(t.leaves(), vec![A, B]);
    }

    #[test]
    fn remove_keeps_other_dividers_where_they_are() {
        let mut t = abc();
        t.set_ratio(s(1), 0.3);
        t.set_ratio(s(2), 0.7);
        t.remove(C);
        assert_eq!(t.split_by_id(s(1)).unwrap().ratio, 0.3);
        let mut t = abc();
        t.set_ratio(s(2), 0.7);
        t.remove(A);
        assert_eq!(t.split_by_id(s(2)).unwrap().ratio, 0.7);
    }

    #[test]
    fn remove_refuses_last_and_unknown() {
        let mut t = PaneTree::new(A);
        assert_eq!(t.remove(A), None);
        assert_eq!(t.len(), 1);
        assert_eq!(t.remove(p(999)), None);
        let mut t = abc();
        assert_eq!(t.remove(p(999)), None);
        assert_eq!(t.len(), 3);
    }

    #[test]
    fn cycle_is_tree_order_and_wraps() {
        let t = abc();
        assert_eq!(t.cycle(A, true), Some(B));
        assert_eq!(t.cycle(B, true), Some(C));
        assert_eq!(t.cycle(C, true), Some(A));
        assert_eq!(t.cycle(A, false), Some(C));
        assert_eq!(t.cycle(C, false), Some(B));
        assert_eq!(PaneTree::new(A).cycle(A, true), None);
        assert_eq!(t.cycle(p(999), true), None);
    }

    #[test]
    fn pane_ids_are_process_wide_and_increasing() {
        let a = PaneId::next();
        let b = PaneId::next();
        assert_eq!(b.0, a.0 + 1);
        assert!(a.0 >= 1);
    }

    #[test]
    fn dragged_ratio_follows_pointer_and_clamps_at_80px() {
        assert!((dragged_ratio(0.5, 1000.0, 100.0) - 0.6).abs() < 1e-6);
        assert_eq!(dragged_ratio(0.5, 1000.0, -460.0), 80.0 / 1000.0);
        assert_eq!(
            dragged_ratio(0.5, 1000.0, 600.0),
            (1000.0 - 1.0 - 80.0) / 1000.0
        );
        assert_eq!(dragged_ratio(0.5, 100.0, 10.0), 80.0 / 100.0);
        assert_eq!(dragged_ratio(0.4, 0.0, 10.0), 0.4);
    }

    #[test]
    fn set_ratio_targets_one_split() {
        let mut t = abc();
        assert!(t.set_ratio(s(2), 0.3));
        assert_eq!(t.split_by_id(s(2)).unwrap().ratio, 0.3);
        assert_eq!(t.split_by_id(s(1)).unwrap().ratio, 0.5);
        assert!(!t.set_ratio(SplitId(u32::MAX), 0.3));
    }

    #[test]
    fn predicted_grid_halves_the_pane() {
        let cell = size(px(8.0), px(20.0));
        let content = size(px(1000.0), px(600.0));
        assert_eq!(
            predicted_grid(content, cell, SplitDirection::Right),
            (60, 30)
        );
        assert_eq!(
            predicted_grid(content, cell, SplitDirection::Down),
            (125, 14)
        );
        let tiny = size(px(10.0), px(10.0));
        assert_eq!(predicted_grid(tiny, cell, SplitDirection::Right), (1, 1));
        assert_eq!(predicted_grid(tiny, cell, SplitDirection::Down), (1, 1));
    }
}
