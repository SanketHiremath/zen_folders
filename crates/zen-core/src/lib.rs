//! Core model for Zen Folders: directory entries, listing, sorting, grouping,
//! filtering, navigation history and path utilities. No UI, no `unsafe`.
#![forbid(unsafe_code)]

pub mod batch;
pub mod entry;
pub mod format;
pub mod history;
pub mod i18n;
pub mod listing;
pub mod paths;
pub mod sort;
pub mod tags;

pub use entry::{Entry, EntryFlags, EntryKind};
pub use history::History;
pub use listing::{list_dir, ListError};
pub use sort::{Filter, GroupBy, SortColumn, SortSpec};
