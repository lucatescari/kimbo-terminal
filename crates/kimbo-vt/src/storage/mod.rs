//! Grid and scrollback storage.

pub(crate) mod cell;
pub(crate) mod compress;
pub(crate) mod intern;
pub(crate) mod page;
pub(crate) mod page_list;
pub(crate) mod prompt_iter;
pub(crate) mod reflow;
pub(crate) mod row;
mod row_index;

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod reflow_pagelist_tests;
