//! Rusk's workbench models.
//!
//! Sidebar and workspace state that every shell needs but no shell should
//! reimplement: the Files tree (scanning, ordering, filtering) and the Git
//! view around the open document. Everything here is plain Rust over
//! [`std::path`], so the shells only draw it and route input into it.

pub mod git;
pub mod tree;

pub use tree::{SortMode, TreeEntry};
