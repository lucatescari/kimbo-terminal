//! Grid and scrollback storage.

pub mod cell;
pub(crate) mod compress;
pub mod intern;
pub mod page;
pub mod page_list;
pub(crate) mod prompt_iter;
pub mod reflow;
pub mod row;
mod row_index;

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod reflow_pagelist_tests;
