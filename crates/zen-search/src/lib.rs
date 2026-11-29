//! Search engine: query syntax, metadata filters, recursive folder search (ripgrep's `ignore`
//! walker + `grep-searcher` for contents) and Spotlight search via `mdfind`. No `unsafe`.
#![forbid(unsafe_code)]

mod filter;
mod folder;
mod query;
mod spotlight;

pub use filter::{has_tags, matches};
pub use folder::search_folder;
pub use query::{DateFilter, Kind, Query, SizeFilter};
pub use spotlight::{mdfind_query, search_spotlight};

use std::path::PathBuf;
use std::time::Duration;
use zen_core::Entry;

/// Hard cap on results per search.
pub const MAX_RESULTS: usize = 50_000;
/// Matching lines kept per file for content searches.
pub const MAX_MATCHES_PER_FILE: usize = 5;
/// Files larger than this are skipped by content search unless `ignored:yes`.
pub const MAX_CONTENT_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    /// `entry.name` is the path relative to the search *base* (unique across results), so
    /// `base.join(entry.name)` is the real file.
    pub entry: Entry,
    /// Folder column text: relative parent (folder search) or `~`-shortened parent (Spotlight).
    pub location: String,
    /// (1-based line number, line text) for content searches.
    pub matches: Vec<(u64, String)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOpts {
    /// The user's "Hidden items" setting.
    pub show_hidden: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub total: usize,
    pub elapsed: Duration,
    pub unreadable: usize,
    pub capped: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SearchEvent {
    Hits(Vec<Hit>),
    Progress { scanned: usize },
    Done(Summary),
    Error(String),
}
