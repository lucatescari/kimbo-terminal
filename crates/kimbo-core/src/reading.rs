//! How the reader and the terminals share a tab: its width, and the keys.

use std::path::PathBuf;

use crate::panes::{PaneId, PaneTree};

/// A file to read, from a line on when one was named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub line: Option<u32>,
}

impl From<PathBuf> for Target {
    fn from(path: PathBuf) -> Self {
        Self { path, line: None }
    }
}

/// What has the keys in a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Pane(PaneId),
    Reader,
}

/// Where the keys go from `from` in a tab that shows the reader: through
/// the panes of `tree` in order (or back), then the reader, and around.
pub fn cycle(tree: &PaneTree, from: Stop, forward: bool) -> Option<Stop> {
    let leaves = tree.leaves();
    let (enter, leave) = if forward {
        (leaves.first(), leaves.last())
    } else {
        (leaves.last(), leaves.first())
    };
    match from {
        Stop::Reader => enter.copied().map(Stop::Pane),
        Stop::Pane(id) if leave == Some(&id) => Some(Stop::Reader),
        Stop::Pane(id) => tree.cycle(id, forward).map(Stop::Pane),
    }
}

/// The reader's share of the width until the user drags its edge.
pub const SHARE: f32 = 0.46;
/// Neither side gets narrower than this.
pub const MIN_WIDTH: f32 = 320.0;

/// The reader's width in `total`, for the `share` the user chose. `None`
/// when there is no room for both: the reader covers the terminals then.
pub fn width(total: f32, share: f32) -> Option<f32> {
    (total >= 2.0 * MIN_WIDTH).then(|| (total * share).clamp(MIN_WIDTH, total - MIN_WIDTH))
}

/// The share that puts the reader's left edge `x` into `total`.
pub fn share_at(total: f32, x: f32) -> f32 {
    if total > 0.0 {
        ((total - x) / total).clamp(0.0, 1.0)
    } else {
        SHARE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes::{SplitDirection, SplitId};

    #[test]
    fn the_reader_comes_after_the_last_pane() {
        let (a, b) = (PaneId(1), PaneId(2));
        let mut tree = PaneTree::new(a);
        let next = |tree: &PaneTree, from| cycle(tree, from, true);
        let back = |tree: &PaneTree, from| cycle(tree, from, false);
        assert_eq!(next(&tree, Stop::Pane(a)), Some(Stop::Reader));
        assert_eq!(back(&tree, Stop::Pane(a)), Some(Stop::Reader));
        assert_eq!(next(&tree, Stop::Reader), Some(Stop::Pane(a)));

        assert!(tree.split(a, SplitDirection::Right, b, SplitId(1)));
        assert_eq!(next(&tree, Stop::Pane(a)), Some(Stop::Pane(b)));
        assert_eq!(next(&tree, Stop::Pane(b)), Some(Stop::Reader));
        assert_eq!(next(&tree, Stop::Reader), Some(Stop::Pane(a)));
        assert_eq!(back(&tree, Stop::Reader), Some(Stop::Pane(b)));
        assert_eq!(back(&tree, Stop::Pane(a)), Some(Stop::Reader));
    }

    #[test]
    fn both_sides_keep_room() {
        assert_eq!(width(1000.0, 0.5), Some(500.0));
        assert_eq!(width(1000.0, 0.9), Some(680.0));
        assert_eq!(width(1000.0, 0.1), Some(320.0));
        assert_eq!(width(640.0, 0.5), Some(320.0));
        assert_eq!(width(639.0, 0.5), None);
    }

    #[test]
    fn the_edge_follows_the_pointer() {
        assert_eq!(share_at(1000.0, 600.0), 0.4);
        assert_eq!(share_at(1000.0, 1200.0), 0.0);
        assert_eq!(share_at(0.0, 5.0), SHARE);
    }
}
