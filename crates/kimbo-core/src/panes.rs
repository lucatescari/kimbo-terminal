//! The pane layout tree: leaves are panes, splits hold two children and the
//! first child's share of the split's length.
//!
//! Dividers stay where they are when other panes close or split: a closed
//! pane's sibling takes the parent's slot with its own ratio, and no other
//! split is touched. Focus order is tree order, wrapping, whatever the
//! split directions.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::session::ShapeNode;

static NEXT_PANE: AtomicU32 = AtomicU32::new(1);
static NEXT_SPLIT: AtomicU32 = AtomicU32::new(1);

/// A pane's id: process-wide, never reused (the head shows it as `pty<N>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PaneId(pub u32);

impl PaneId {
    pub fn next() -> PaneId {
        PaneId(NEXT_PANE.fetch_add(1, Ordering::Relaxed))
    }
}

/// A split's id: process-wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SplitId(pub u32);

impl SplitId {
    pub fn next() -> SplitId {
        SplitId(NEXT_SPLIT.fetch_add(1, Ordering::Relaxed))
    }
}

/// `Right`: side by side (Kimbo 1's "vertical"). `Down`: stacked (Kimbo 1's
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

#[derive(Clone, Debug)]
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
    pub fn shape(&self, leaf: impl Fn(PaneId) -> ShapeNode) -> ShapeNode {
        fn walk(n: &Node, leaf: &dyn Fn(PaneId) -> ShapeNode) -> ShapeNode {
            match n {
                Node::Leaf(id) => leaf(*id),
                Node::Split(s) => ShapeNode::Split {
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
    pub fn from_shape(shape: &ShapeNode, mut spawn: impl FnMut(&ShapeNode) -> PaneId) -> PaneTree {
        use crate::session::{MAX_RATIO, MIN_RATIO};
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

/// A tab's panes: their tree and the focused one, which is one of its
/// leaves.
#[derive(Clone, Debug)]
pub struct PaneLayout {
    tree: PaneTree,
    active: PaneId,
}

impl PaneLayout {
    /// `active` is focused, or the first leaf when it is not in the tree.
    pub fn new(tree: PaneTree, active: PaneId) -> Self {
        let active = if tree.contains(active) {
            active
        } else {
            tree.leaves()[0]
        };
        PaneLayout { tree, active }
    }

    pub fn active(&self) -> PaneId {
        self.active
    }

    pub fn tree(&self) -> &PaneTree {
        &self.tree
    }

    pub fn set_ratio(&mut self, split: SplitId, ratio: f32) -> bool {
        self.tree.set_ratio(split, ratio)
    }

    /// Focuses `id`. False (nothing changed) when it is not in the tree.
    pub fn focus(&mut self, id: PaneId) -> bool {
        let known = self.tree.contains(id);
        if known {
            self.active = id;
        }
        known
    }

    /// The pane after (or before) the focused one in tree order, wrapping;
    /// `None` with one pane.
    pub fn cycle(&self, forward: bool) -> Option<PaneId> {
        self.tree.cycle(self.active, forward)
    }

    /// Puts `new` in the second half of `target`, split in `direction`,
    /// and focuses it. False (nothing changed) when `target` is not in the
    /// tree.
    pub fn split(
        &mut self,
        target: PaneId,
        direction: SplitDirection,
        new: PaneId,
        split: SplitId,
    ) -> bool {
        let done = self.tree.split(target, direction, new, split);
        if done {
            self.active = new;
        }
        done
    }

    /// Takes `id` out: its sibling takes its place, and when `id` was
    /// focused the first leaf of that sibling takes the focus. False
    /// (nothing changed) for the last pane or an unknown one.
    pub fn remove(&mut self, id: PaneId) -> bool {
        let Some(promoted) = self.tree.remove(id) else {
            return false;
        };
        if self.active == id {
            self.active = promoted;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_shape_keeps_directions_ratios_and_leaf_order() {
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
    fn set_ratio_targets_one_split() {
        let mut t = abc();
        assert!(t.set_ratio(s(2), 0.3));
        assert_eq!(t.split_by_id(s(2)).unwrap().ratio, 0.3);
        assert_eq!(t.split_by_id(s(1)).unwrap().ratio, 0.5);
        assert!(!t.set_ratio(SplitId(u32::MAX), 0.3));
    }

    /// Pane 1 beside pane 2 over pane 3, `active` focused.
    fn three_panes(active: u32) -> PaneLayout {
        let mut layout = PaneLayout::new(PaneTree::new(PaneId(1)), PaneId(1));
        assert!(layout.split(PaneId(1), SplitDirection::Right, PaneId(2), SplitId(1)));
        assert_eq!(layout.active(), PaneId(2), "a new pane is focused");
        assert!(layout.split(PaneId(2), SplitDirection::Down, PaneId(3), SplitId(2)));
        assert!(layout.focus(PaneId(active)));
        layout
    }

    #[test]
    fn the_sibling_takes_the_focus_of_a_closed_pane() {
        let mut layout = three_panes(1);
        assert!(layout.remove(PaneId(1)));
        assert_eq!(layout.active(), PaneId(2), "the first leaf beside it");
        assert!(layout.remove(PaneId(3)));
        assert_eq!(layout.active(), PaneId(2), "not the closed one: stays");
        assert!(!layout.remove(PaneId(2)), "the last pane");
        assert_eq!(layout.tree().leaves(), [PaneId(2)]);
    }

    #[test]
    fn an_unknown_pane_changes_no_focus() {
        let mut layout = three_panes(3);
        assert!(!layout.focus(PaneId(9)));
        assert!(!layout.remove(PaneId(9)));
        assert!(!layout.split(PaneId(9), SplitDirection::Right, PaneId(4), SplitId(3)));
        assert_eq!(layout.active(), PaneId(3));
        let restored = PaneLayout::new(layout.tree().clone(), PaneId(9));
        assert_eq!(restored.active(), PaneId(1), "the first leaf");
    }
}
