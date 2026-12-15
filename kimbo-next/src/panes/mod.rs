//! Panes and splits as plain data: no gpui entity, so the layout rules
//! (split, close, focus order, divider drags) are unit testable.

mod cwd;
mod tree;

pub use cwd::osc7_path;
pub use tree::{
    dragged_ratio, predicted_grid, Node, PaneId, PaneTree, Split, SplitDirection, SplitId,
};
