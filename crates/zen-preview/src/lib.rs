//! Preview-pane logic: what kind of preview a file gets, bounded text loading, syntax
//! highlighting, Details-pane metadata formatting and a small LRU cache. No UI, no `unsafe`.
#![forbid(unsafe_code)]

mod cache;
mod highlight;
mod meta;
mod text;

pub use cache::{CacheKey, PreviewCache};
pub use highlight::{highlight, Span};
pub use meta::{details_sections, FsInfo, MetaSection, MetaValue};
pub use text::{classify, load_text, PreviewError, PreviewKind, TextPreview, MAX_BYTES, MAX_LINES, MAX_LINE_CHARS};
